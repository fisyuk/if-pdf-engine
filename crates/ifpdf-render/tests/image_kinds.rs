//! Relations:
//!
//! - an invisible image (a clip without pixels) with short data gives the same kind as a visible
//!   one (gs: 'recoverable image error' in both cases);
//! - a `/Mask` mask with kind G does not draw the image partially: in the 'draft' the sheet is
//!   empty, and with a full mask it is not;
//! - a mask enlargement with short data — R7+ without G 'less data' (gs is silent), in the 'draft'
//!   it is not drawn.
//! - JPX `colr` 18 (sYCC) without `/ColorSpace` is drawn by IEC 61966-2-1/Amd 1, Annex F: the plates
//!   of the same image as `/DeviceRGB` samples of the Annex F values.
//! - JPX without `/ColorSpace` whose `colr` boxes are EnumCS 19 (CIEJab) or method 4 only: the
//!   Device space of its channel count (ISO 32000-2 §7.4.9).
//! - `/Matte` over a parent space the compositor holds no group of: the pre-blended image is its
//!   twin before pre-blending ([`matte`]).
//! - The opacity channel of a JPX (`/SMaskInData` 1 and 2) is the same image with that channel as an
//!   `/SMask` ([`jpx_opacity`]).
//! - JPX without `/ColorSpace` beyond DeviceRGB and DeviceCMYK (`colr` 16 under another RGB profile,
//!   `colr` 17, `colr` method 2) is drawn in its JPX space by ISO 32000-2
//!   §7.4.9: the same codestream with that space as a file `/ICCBased` ([`jpx_space`]).

mod common;

use common::*;
use ifpdf_render::{Error, Options, Rendered, Samples, render};

fn page(content: &str, dict: &str, data: &[u8], extra: Option<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 64 64", content);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    pdf.objects.push(stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    ));
    pdf.objects.extend(extra);
    pdf.bytes()
}

fn go(bytes: &[u8], draft: bool) -> Result<Rendered, Error> {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.draft = draft;
    render(&doc, &page, &options)
}

/// The refusal kinds as `(task, kind)`; on a drawn page (an `R7+` kind leaves its image out)
/// the records as `(reason, text)`.
fn kinds(result: &Result<Rendered, Error>) -> Vec<(String, String)> {
    match result {
        Err(Error::NotReady(missing)) => missing
            .iter()
            .flat_map(|m| m.kinds.iter().map(|k| (m.task.to_string(), k.clone())))
            .collect(),
        Ok(rendered) => (rendered.omitted.list.iter())
            .map(|o| (o.reason.to_string(), o.text.clone()))
            .collect(),
        other => panic!("expected render.not_ready, got {:?}", other.as_ref().err()),
    }
}

/// The refusal kinds, or (a short image is drawn as gs draws it) the `pdf.gs_repair` texts of
/// a drawn page as `("drawn", text)`.
fn marks(result: &Result<Rendered, Error>) -> Vec<(String, String)> {
    match result {
        Ok(rendered) => rendered
            .repairs
            .iter()
            .filter(|w| w.code == "pdf.gs_repair")
            .map(|w| ("drawn".to_string(), w.text.clone()))
            .collect(),
        other => kinds(other),
    }
}

fn inked(rendered: &Rendered) -> usize {
    rendered
        .plates
        .planes
        .iter()
        .map(|p| match &p.samples {
            Samples::U8(v) => v.iter().filter(|&&x| x != 0).count(),
            Samples::U16(v) => v.iter().filter(|&&x| x != 0).count(),
        })
        .sum()
}

const GRAY: &str = "/Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8";

#[test]
fn invisible_image_has_the_same_kind() {
    for (name, dict, data) in [
        ("короткие данные", GRAY.to_string(), vec![0u8; 32]),
        (
            "broken Flate",
            format!("{GRAY} /Filter /FlateDecode"),
            b"\x78\x9c\xff\xff\xff\xff".to_vec(),
        ),
        (
            "ImageMask, short",
            "/Width 8 /Height 8 /ImageMask true".into(),
            vec![0u8; 4],
        ),
    ] {
        let visible = marks(&go(
            &page("q 64 0 0 64 0 0 cm /Im0 Do Q", &dict, &data, None),
            false,
        ));
        let hidden = marks(&go(
            &page(
                "q 0 0 0 0 re W n 64 0 0 64 0 0 cm /Im0 Do Q",
                &dict,
                &data,
                None,
            ),
            false,
        ));
        assert!(
            visible
                .iter()
                .any(|(task, kind)| task == "gs-repair" || kind.contains("data is less than W·H")),
            "{name}: {visible:?}"
        );
        assert_eq!(hidden, visible, "{name}");
    }
}

#[test]
fn short_mask_paints_under_whole_rows_only() {
    let mask = |data: &[u8]| stream("/Type /XObject /Subtype /Image /Width 8 /Height 8", data);
    let dict = format!("{GRAY} /Mask 6 0 R");
    let full = go(
        &page(
            "q 64 0 0 64 0 0 cm /Im0 Do Q",
            &dict,
            &[0u8; 64],
            Some(mask(&[0; 8])),
        ),
        true,
    )
    .unwrap();
    assert!(inked(&full) > 0);
    let short = page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        &dict,
        &[0u8; 64],
        Some(mask(&[0; 4])),
    );
    // The mask rows 0–3 and the row 4 completed by the LF before `endstream` (0x0A: 6 of 8
    // samples 0) open; rows 5–7 do not: 38 of 64 samples.
    for draft in [false, true] {
        let drawn = go(&short, draft).unwrap();
        assert_eq!(inked(&drawn) * 64, inked(&full) * 38, "draft {draft}");
    }
}

#[test]
fn short_mask_upscale_pads_missing_samples_with_ones() {
    let mask = |data: &[u8]| {
        page(
            "0 g q 64 0 0 64 0 0 cm /Im0 Do Q",
            "/Width 8 /Height 8 /ImageMask true /Interpolate true",
            data,
            None,
        )
    };
    // The LF before `endstream` (0x0A) completes row 4, every missing sample is 1: drawn as the
    // whole mask with those samples; the E1 kind among the repairs, no refusal.
    //
    let drawn = go(&mask(b"\xff\x00\xff\x00"), false).unwrap();
    assert!(
        drawn
            .repairs
            .iter()
            .any(|w| w.code == "pdf.gs_repair" && w.text.contains("data is less than W·H")),
        "{:?}",
        drawn.repairs
    );
    let whole = go(&mask(b"\xff\x00\xff\x00\x0a\xff\xff\xff"), false).unwrap();
    assert_eq!(drawn.plates.planes, whole.plates.planes);
}

/// A JPX fixture of `ifpdf-jpx` and the offset of its single `colr` box (method 1).
fn jp2_fixture(name: &str) -> (Vec<u8>, usize) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures")
        .join(name);
    let original = std::fs::read(path).unwrap();
    let at = original
        .windows(5)
        .position(|w| w == b"colr\x01")
        .expect("colr");
    (original, at)
}

/// A JPX image of 96 × 64 (`rgb8_97_ict.jp2`) with `dict` beside it.
fn jpx_page(jp2: &[u8], dict: &str) -> Vec<u8> {
    page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        &format!("/Width 96 /Height 64 /Filter /JPXDecode {dict}"),
        jp2,
        None,
    )
}

/// JPX `colr` 18 (sYCC, ISO 32000-2 §7.4.9) without `/ColorSpace` is drawn: Y, Cb, Cr into sR′G′B′
/// by IEC 61966-2-1/Amd 1:2003, Annex F, (F.2) and (F.3), then the `colr` 16 path. The lossless 2 ×
/// 1 fixture (`jpx_sycc_2x1.jp2`: Y 128 128, Cb 128 64, Cr 255 192) gives the plates of the same
/// image as 8-bit `/DeviceRGB` samples of the Annex F values, rounded: R 128 + 1.402·127 clamped to
/// 255, G 128 − 0.7141·127 = 37.3, B 128; R 128 + 1.402·64 = 217.7, G 128 + 0.3441·64 − 0.7141·64 =
/// 104.3, B 128 − 1.772·64 = 14.6. gs draws 255 37 128 and 217 104 14: within 1.
///
#[test]
fn jpx_sycc_is_drawn_by_annex_f() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jpx_sycc_2x1.jp2");
    let jp2 = std::fs::read(path).unwrap();
    let sycc = page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        "/Width 2 /Height 1 /Filter /JPXDecode",
        &jp2,
        None,
    );
    let rgb = page(
        "q 64 0 0 64 0 0 cm /Im0 Do Q",
        "/Width 2 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
        &[255, 37, 128, 218, 104, 15],
        None,
    );
    let drawn = go(&sycc, false);
    let found = kinds(&drawn);
    assert!(found.is_empty(), "{found:?}");
    let drawn = drawn.expect("drawn");
    let twin = go(&rgb, false).expect("drawn");
    assert_eq!(drawn.plates.planes, twin.plates.planes);
}

/// `colr` boxes of EnumCS 19 or method 4 are passed over in file order. With no other box, 3 colour
/// channels read as `/DeviceRGB`, with the `pdf.by_standard` note; with a `colr` 16 after them,
/// that box decides; 2 colour channels keep a refusal that names them.
#[test]
fn jpx_unsupported_colr_is_passed_over() {
    let (original, at) = jp2_fixture("rgb8_97_ict.jp2");
    let planes = |bytes: &[u8]| {
        let rendered = go(bytes, false).expect("drawn");
        let noted = rendered
            .warnings
            .iter()
            .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains("read as /DeviceRGB"));
        (rendered.plates.planes, noted)
    };
    let device = planes(&jpx_page(&original, "/ColorSpace /DeviceRGB"));
    let colr16 = planes(&jpx_page(&original, ""));
    // `colr` 16 is drawn as DeviceRGB under the recipe sRGB (`image_space`): the note tells it apart
    // from the fallback.
    // `colr` 19, and method 4 (the box keeps its length: METH, PREC, APPROX, 4 bytes).
    let mut jab = original.clone();
    jab[at + 7..at + 11].copy_from_slice(&19u32.to_be_bytes());
    let mut vendor = original.clone();
    vendor[at + 4] = 4;
    for (name, jp2) in [("colr 19", &jab), ("method 4", &vendor)] {
        assert_eq!(
            planes(&jpx_page(jp2, "")),
            (device.0.clone(), true),
            "{name}"
        );
    }
    // Method 4 before `colr` 16: a new box at the `colr` one, the `jp2h` length grown by it.
    let mut both = original[..at + 11].to_vec();
    both[at + 4] = 4;
    both.extend_from_slice(&original[at - 4..]);
    let jp2h = original
        .windows(4)
        .position(|w| w == b"jp2h")
        .expect("jp2h")
        - 4;
    let length = u32::from_be_bytes(original[jp2h..jp2h + 4].try_into().unwrap()) + 15;
    both[jp2h..jp2h + 4].copy_from_slice(&length.to_be_bytes());
    assert_eq!(
        planes(&jpx_page(&both, "")),
        (colr16.0.clone(), false),
        "method 4, colr 16"
    );
    // 2 colour channels: `gray_alpha_cdef.jp2` (24 × 12) with its opacity row made colour.
    let (mut two, at) = jp2_fixture("gray_alpha_cdef.jp2");
    two[at + 7..at + 11].copy_from_slice(&19u32.to_be_bytes());
    let cdef = two.windows(4).position(|w| w == b"cdef").expect("cdef");
    assert_eq!(
        two[cdef + 4..cdef + 18],
        [0, 2, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0]
    );
    two[cdef + 15] = 0;
    let found = kinds(&go(
        &page(
            "q 64 0 0 64 0 0 cm /Im0 Do Q",
            "/Width 24 /Height 12 /Filter /JPXDecode",
            &two,
            None,
        ),
        false,
    ));
    assert!(
        found.iter().any(|(reason, text)| reason == "image_data"
            && text.contains("no supported colr box and 2 colour channels")),
        "{found:?}"
    );
}

/// The kind G of an image is marked with the prefix 'image: ' in both modes (census of the corpus
/// kinds, step 8): the 'gs-repair' refusal carries the same text as the `pdf.gs_repair` complaint of the
/// 'draft'; a content complaint (too few operands of `re`) gets no prefix.
#[test]
fn image_repair_is_marked_in_both_modes() {
    let bytes = page("q 64 0 0 64 0 0 cm /Im0 Do Q", GRAY, &[0u8; 32], None);
    // Short data is drawn as gs draws it, the kind in the repairs of both modes.
    let refused = marks(&go(&bytes, false));
    let image: Vec<&String> = refused
        .iter()
        .filter(|(task, _)| task == "gs-repair" || task == "drawn")
        .map(|(_, k)| k)
        .collect();
    assert!(
        !image.is_empty() && image.iter().all(|k| k.starts_with("image: ")),
        "{refused:?}"
    );
    let draft = go(&bytes, true).expect("'draft'");
    let repairs: Vec<&str> = draft
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect();
    for k in &image {
        assert!(repairs.contains(&k.as_str()), "{k} is not in {repairs:?}");
    }
    let content = page("0 0 10 re 0 0 10 10 re f", GRAY, &[0u8; 64], None);
    let other = go(&content, true).expect("'draft'");
    let texts: Vec<&str> = other
        .repairs
        .iter()
        .filter(|w| w.code == "pdf.gs_repair")
        .map(|w| w.text.as_str())
        .collect();
    assert!(
        !texts.is_empty() && texts.iter().all(|t| !t.starts_with("image: ")),
        "{texts:?}"
    );
}

/// A 2 x 2 RGB image (red, green / blue, white) whose key is the chain 6 -> 7 -> value: the
/// `pdf.by_standard` note; `/Decode`, the colour-key `/Mask` and `/SMask` drawn as their twins with
/// the value written in place (ISO 32000-2 §7.3.10). Catches the `/Decode` refusal and the three
/// one-level reads (`data.rs` twice, `image.rs` `soft_mask`).
///
#[test]
fn image_keys_by_a_chain_read_at_the_end() {
    const RGB: &[u8] = &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    const IMAGE: &str = "/ColorSpace /DeviceRGB /BitsPerComponent 8";
    let smask = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
        &[255, 0, 128, 255],
    );
    // The image 5 with `/key value` written by `put`; the objects 6, 7 and the grey image 8.
    let image = |put: &str, more: &[Vec<u8>]| {
        let mut pdf = Pdf::new("0 0 64 64", "q 40 0 0 40 10 10 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Image {IMAGE} {put}"),
            RGB,
        ));
        pdf.objects.extend(more.iter().cloned());
        pdf.bytes()
    };
    let chain = |value: &[u8]| vec![b"7 0 R".to_vec(), value.to_vec(), smask.clone()];
    // `end`: 7, or for `/SMask` the image 8 that 7 refers to.
    let note = |key: &str, end: u32| {
        format!(
            "standard: an image's /{key} refers to object 6 0, whose value is a reference: the \
             value is object {end} 0 at the chain's end (§7.3.10)"
        )
    };
    let by_standard = |rendered: &Rendered| -> Vec<String> {
        rendered
            .warnings
            .iter()
            .chain(&rendered.repairs)
            .filter(|w| w.code == "pdf.by_standard")
            .map(|w| w.text.clone())
            .collect()
    };
    let width = image("/Width 6 0 R /Height 2", &chain(b"2"));
    let rendered = go(&width, false).unwrap();
    assert_eq!(by_standard(&rendered), [note("Width", 7)]);
    for (key, value, direct, end) in [
        ("Decode", "[1 0 1 0 1 0]", "[1 0 1 0 1 0]", 7),
        ("Mask", "[200 255 0 50 0 50]", "[200 255 0 50 0 50]", 7),
        ("SMask", "8 0 R", "8 0 R", 8),
    ] {
        let more = chain(value.as_bytes());
        let chained = image(&format!("/Width 2 /Height 2 /{key} 6 0 R"), &more);
        let rendered = go(&chained, false).unwrap();
        assert_eq!(by_standard(&rendered), [note(key, end)]);
        let twin = image(&format!("/Width 2 /Height 2 /{key} {direct}"), &more);
        let twin = go(&twin, false).unwrap();
        assert_eq!(rendered.plates.planes.len(), twin.plates.planes.len());
        for (plane, expected) in rendered.plates.planes.iter().zip(&twin.plates.planes) {
            assert!(plane.samples == expected.samples, "/{key}");
        }
    }
}

/// `/Matte` over a parent space the compositor holds no group of: by ISO 32000-2 11.6.5.2 the
/// parent's colours c were pre-blended with the matte m by the mask's α, c′ = m + α·(c − m), and
/// the de-matte c = m + (c′ − m)/α runs on the component values after Filter and Decode, before
/// conversion; for an Indexed parent on the base colours of its table. Relation: the pre-blended
/// image with `/Matte` and its twin, the image of the colours before pre-blending with the same
/// `/SMask` and no `/Matte`, give the same plates. Every pixel has its own colour and no α is 1,
/// so a de-matte after conversion, on the index or none misses it.
mod matte {
    use super::common::*;
    use ifpdf_render::{Options, Process, Profiles, Samples, render};
    use std::sync::Arc;

    const DRAW: &str = "q 12 0 0 12 2 2 cm /Im Do Q";

    /// The mask's α per pixel of the 2 × 2 image, as 8-bit samples.
    const ALPHA: [u8; 4] = [230, 204, 128, 77];

    /// A parent space: its `/ColorSpace` for colours of `n` components, each with its default
    /// `/Decode` range, the colour c of each pixel and the matte m in component values.
    struct Parent {
        name: &'static str,
        space: &'static str,
        ranges: &'static [(f64, f64)],
        colors: [&'static [f64]; 4],
        matte: &'static [f64],
    }

    /// Four RGB colours, one per pixel.
    const RGB: [&[f64]; 4] = [
        &[0.2, 0.5, 0.8],
        &[0.9, 0.1, 0.3],
        &[0.4, 0.7, 0.1],
        &[0.6, 0.3, 0.9],
    ];

    const PARENTS: [Parent; 3] = [
        Parent {
            name: "Lab",
            space: "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]",
            ranges: &[(0.0, 100.0), (-100.0, 100.0), (-100.0, 100.0)],
            colors: [
                &[60.0, 30.0, -40.0],
                &[40.0, -50.0, 20.0],
                &[75.0, 10.0, 60.0],
                &[25.0, 45.0, -10.0],
            ],
            matte: &[100.0, 0.0, 0.0],
        },
        Parent {
            name: "Separation",
            space: "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                    /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>]",
            ranges: &[(0.0, 1.0)],
            colors: [&[0.8], &[0.3], &[0.95], &[0.55]],
            matte: &[0.1],
        },
        Parent {
            name: "CalRGB",
            space: "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]",
            ranges: &[(0.0, 1.0), (0.0, 1.0), (0.0, 1.0)],
            colors: RGB,
            matte: &[1.0, 1.0, 1.0],
        },
    ];

    /// The 8-bit sample of the value `v` in `range`.
    fn byte(v: f64, range: (f64, f64)) -> u8 {
        ((v - range.0) / (range.1 - range.0) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    }

    /// c′ = m + α·(c − m).
    fn blended(c: f64, m: f64, alpha: u8) -> f64 {
        m + f64::from(alpha) / 255.0 * (c - m)
    }

    /// A page of the image `space` with `data` (2 × 2, 8 bits), the mask of [`ALPHA`] and `matte`;
    /// `keys` more keys of the image.
    fn page(space: &str, data: &[u8], matte: Option<&[f64]>, keys: &str) -> Vec<u8> {
        page_with(DRAW, space, data, matte, keys)
    }

    /// [`page`] with the page content `content` drawing `/Im`.
    fn page_with(
        content: &str,
        space: &str,
        data: &[u8],
        matte: Option<&[f64]>,
        keys: &str,
    ) -> Vec<u8> {
        let mut pdf = Pdf::new("0 0 16 16", content);
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects.extend(images(space, data, matte, keys, 6));
        pdf.bytes()
    }

    /// The image objects of [`page`]: the image, its `/SMask` the object `smask`.
    fn images(
        space: &str,
        data: &[u8],
        matte: Option<&[f64]>,
        keys: &str,
        smask: usize,
    ) -> [Vec<u8>; 2] {
        let matte = matte.map_or(String::new(), |m| {
            let numbers: Vec<String> = m.iter().map(f64::to_string).collect();
            format!("/Matte [{}]", numbers.join(" "))
        });
        [
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                     /ColorSpace {space} /SMask {smask} 0 R {keys}"
                ),
                data,
            ),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                     /ColorSpace /DeviceGray {matte}"
                ),
                &ALPHA,
            ),
        ]
    }

    /// The image of [`page`] drawn in the content of a luminosity soft mask (`/CS /DeviceGray`)
    /// over a K fill of the page.
    fn in_mask(space: &str, data: &[u8], matte: Option<&[f64]>) -> Vec<u8> {
        let mut pdf = Pdf::new("0 0 16 16", "q /M gs 0 0 0 1 k 0 0 16 16 re f Q");
        pdf.resources = "/ExtGState << /M 5 0 R >>".into();
        pdf.objects.push(
            b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
        );
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 16 16] \
             /Group << /S /Transparency /CS /DeviceGray >> /Resources << /XObject << /Im 7 0 R >> >>",
            DRAW.as_bytes(),
        ));
        pdf.objects.extend(images(space, data, matte, "", 8));
        pdf.bytes()
    }

    /// The pre-blended samples and the twin's samples of `colors` over `ranges` with `matte`.
    fn samples(colors: &[&[f64]], ranges: &[(f64, f64)], matte: &[f64]) -> (Vec<u8>, Vec<u8>) {
        let mut preblended = Vec::new();
        let mut twin = Vec::new();
        for (color, alpha) in colors.iter().zip(ALPHA) {
            for (c, (&v, &m)) in color.iter().zip(matte).enumerate() {
                preblended.push(byte(blended(v, m, alpha), ranges[c]));
                twin.push(byte(v, ranges[c]));
            }
        }
        (preblended, twin)
    }

    /// An ICC v2 profile with Lab data and PCS (class `spac`): `wtpt` D50 and an identity lut16
    /// `A2B0` of grid 2 (ICC.1:2001-04 §6.5.7; as `standard/colour.rs` `lab_profile`).
    pub(super) fn lab_profile() -> Vec<u8> {
        let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
        let d50: Vec<u8> = [0.9642, 1.0, 0.8249].iter().flat_map(|&v| s15(v)).collect();
        let mut wtpt = b"XYZ \0\0\0\0".to_vec();
        wtpt.extend(&d50);
        let mut lut = b"mft2\0\0\0\0".to_vec();
        lut.extend([3u8, 3, 2, 0]);
        for r in 0..3 {
            for c in 0..3 {
                lut.extend(s15(if r == c { 1.0 } else { 0.0 }));
            }
        }
        lut.extend(2u16.to_be_bytes());
        lut.extend(2u16.to_be_bytes());
        let ends: Vec<u8> = (0..3).flat_map(|_| [0u8, 0, 0xff, 0xff]).collect();
        lut.extend(&ends);
        for i in 0..8u32 {
            for k in [2u32, 1, 0] {
                lut.extend((65535 * (((i >> k) & 1) as u16)).to_be_bytes());
            }
        }
        lut.extend(&ends);
        let offset = 128 + 4 + 12 * 2;
        let mut table = Vec::new();
        let mut body: Vec<u8> = Vec::new();
        for (sig, data) in [(b"wtpt", &wtpt), (b"A2B0", &lut)] {
            table.extend(sig);
            table.extend(((offset + body.len()) as u32).to_be_bytes());
            table.extend((data.len() as u32).to_be_bytes());
            body.extend(data.iter());
            while !body.len().is_multiple_of(4) {
                body.push(0);
            }
        }
        let mut out = ((offset + body.len()) as u32).to_be_bytes().to_vec();
        out.extend([0u8; 4]);
        out.extend(0x0210_0000u32.to_be_bytes());
        out.extend(b"spacLab Lab ");
        out.extend([0u8; 12]);
        out.extend(b"acsp");
        out.extend([0u8; 28]);
        out.extend(&d50);
        out.extend([0u8; 48]);
        out.extend(2u32.to_be_bytes());
        out.extend(table);
        out.extend(body);
        out
    }

    /// The plates of a page by name, as 16-bit samples.
    fn plates(bytes: &[u8]) -> Vec<(String, Vec<u16>)> {
        let doc = open(bytes);
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(&doc, &page, &Options::new(72)).expect("the page renders");
        rendered
            .plates
            .planes
            .iter()
            .map(|plane| {
                let samples = match &plane.samples {
                    Samples::U8(v) => v.iter().map(|&s| u16::from(s)).collect(),
                    Samples::U16(v) => v.clone(),
                };
                (
                    String::from_utf8_lossy(plane.name.as_bytes()).into_owned(),
                    samples,
                )
            })
            .collect()
    }

    /// The two pages give the same plates within 2 (the 8-bit pre-blend and the de-matte round),
    /// and some ink.
    fn same(what: &str, a: &[u8], b: &[u8]) {
        let (a, b) = (plates(a), plates(b));
        assert_eq!(
            a.iter().map(|p| &p.0).collect::<Vec<_>>(),
            b.iter().map(|p| &p.0).collect::<Vec<_>>(),
            "{what}: the plates differ"
        );
        let mut inked = false;
        for ((name, x), (_, y)) in a.iter().zip(&b) {
            assert_eq!(x.len(), y.len(), "{what}: plate {name} sizes differ");
            inked |= x.iter().any(|&s| s != x[0]);
            if let Some((k, (p, q))) = x
                .iter()
                .zip(y)
                .enumerate()
                .find(|(_, (p, q))| p.abs_diff(**q) > 2)
            {
                panic!("{what}: plate {name} differs at sample {k}: {p} against {q}");
            }
        }
        assert!(inked, "{what}: no ink");
    }

    /// Lab, Separation and CalRGB parents: the pre-blended image with `/Matte` is its twin.
    #[test]
    fn matte_is_the_image_before_preblending() {
        for parent in &PARENTS {
            let mut preblended = Vec::new();
            let mut twin = Vec::new();
            for (color, alpha) in parent.colors.iter().zip(ALPHA) {
                for (c, (&v, &m)) in color.iter().zip(parent.matte).enumerate() {
                    preblended.push(byte(blended(v, m, alpha), parent.ranges[c]));
                    twin.push(byte(v, parent.ranges[c]));
                }
            }
            same(
                parent.name,
                &page(parent.space, &preblended, Some(parent.matte), ""),
                &page(parent.space, &twin, None, ""),
            );
        }
    }

    /// A DeviceRGB parent in the content of a luminosity soft mask (ISO 32000-2 11.6.5.2): the
    /// pre-blended image with `/Matte` is its twin there, the colours before pre-blending
    /// under the same α without `/Matte`.
    #[test]
    fn matte_in_a_soft_mask_is_the_image_before_preblending() {
        let matte = [0.9, 0.1, 0.4];
        let (preblended, twin) = samples(&RGB, &[(0.0, 1.0); 3], &matte);
        same(
            "DeviceRGB in a soft mask",
            &in_mask("/DeviceRGB", &preblended, Some(&matte)),
            &in_mask("/DeviceRGB", &twin, None),
        );
    }

    /// An ICCBased parent whose profile has Lab data: no image group builds over it, the
    /// pre-blended image with `/Matte` is its twin outside any mask. The components and the
    /// matte are in the Lab range of the profile, the default `/Decode` of such a space
    /// (`ifpdf_image::default_decode`).
    #[test]
    fn matte_over_an_icc_lab_profile_is_the_image_before_preblending() {
        let profile = lab_profile();
        let colors: [&[f64]; 4] = [
            &[60.0, 30.0, -40.0],
            &[40.0, -50.0, 20.0],
            &[75.0, 10.0, 60.0],
            &[25.0, 45.0, -10.0],
        ];
        let matte = [100.0, 0.0, 0.0];
        let ranges = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
        let (preblended, twin) = samples(&colors, &ranges, &matte);
        let page = |data: &[u8], matte: Option<&[f64]>| -> Vec<u8> {
            let mut pdf = Pdf::new("0 0 16 16", DRAW);
            pdf.resources = "/XObject << /Im 5 0 R >>".into();
            pdf.objects
                .extend(images("[/ICCBased 7 0 R]", data, matte, "", 6));
            pdf.objects.push(stream("/N 3", &profile));
            pdf.bytes()
        };
        same(
            "ICCBased Lab data",
            &page(&preblended, Some(&matte)),
            &page(&twin, None),
        );
    }

    /// An 8-bit image with `/SMask` over an ICCBased space whose profile has Lab data (ISO 32000-2
    /// Table 66 allows Lab data for `/N` 3), drawn on the RGB process as `png16m`, against the same samples in a
    /// `/Lab` space with the profile's white point and the default range of such a space
    /// (`ifpdf_image::default_decode`): within 1 at every pixel (P2's `matte` tests draw this space on
    /// CMYK only). So is one whose profile is not processed, an RGB header without tags, with a Lab
    /// `/Alternate` and its `/Range` (Table 65): the numbers are those of the alternate, though the
    /// header names RGB data. And so is one with a Lab header, a Lab `/Alternate` and no `/Range`, of a
    /// version or a class not processed, or that does not open: the space clamps to the Lab range the
    /// default `/Decode` takes from that header (D5).
    #[test]
    fn icc_lab_data_image_on_rgb_is_its_lab_twin() {
        const LAB: &str = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
        let mut tagless = lab_profile();
        tagless.truncate(132);
        tagless[0..4].copy_from_slice(&132u32.to_be_bytes());
        tagless[12..24].copy_from_slice(b"mntrRGB XYZ ");
        tagless[128..132].fill(0);
        let alternate = format!("/N 3 /Range [0 100 -128 127 -128 127] /Alternate {LAB}");
        let refused = |at: usize, bytes: &[u8]| {
            let mut profile = lab_profile();
            profile[at..at + bytes.len()].copy_from_slice(bytes);
            stream(&format!("/N 3 /Alternate {LAB}"), &profile)
        };
        let ranges = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
        let colors: [[f64; 3]; 4] = [
            [60.0, 30.0, -40.0],
            [40.0, -50.0, 20.0],
            [75.0, 10.0, 60.0],
            [25.0, 45.0, -10.0],
        ];
        let data: Vec<u8> = colors
            .iter()
            .flat_map(|c| c.iter().zip(ranges).map(|(&v, r)| byte(v, r)))
            .collect();
        let page = |space: &str, extra: Option<Vec<u8>>| -> Vec<u8> {
            let mut pdf = Pdf::new("0 0 16 16", DRAW);
            pdf.resources = "/XObject << /Im 5 0 R >>".into();
            pdf.objects.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                     /ColorSpace {space} /SMask 6 0 R"
                ),
                &data,
            ));
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray",
                &ALPHA,
            ));
            pdf.objects.extend(extra);
            pdf.bytes()
        };
        let rgb = |bytes: &[u8]| -> Vec<u8> {
            let doc = open(bytes);
            let page = doc.page(1).unwrap().unwrap();
            let mut options = Options::new(72);
            options.profiles = Profiles::new(
                Arc::from(GREY),
                Arc::from(SRGB),
                Arc::from(ISOCOATED),
                Arc::from(SRGB),
            );
            options.process = Process::Rgb;
            // As the CLI sets it on `png16m` (`Options::contone_samples`).
            options.contone_samples = true;
            let rendered = render(&doc, &page, &options).expect("the page renders");
            let mut out = Vec::new();
            for plane in &rendered.plates.planes {
                match &plane.samples {
                    Samples::U8(v) => out.extend_from_slice(v),
                    Samples::U16(v) => out.extend(v.iter().map(|&s| (s >> 8) as u8)),
                }
            }
            out
        };
        let lab = rgb(&page(LAB, None));
        assert!(
            lab.iter().any(|&s| s != lab[0]),
            "the Lab twin draws no picture"
        );
        for (what, icc) in [
            ("Lab data", stream("/N 3", &lab_profile())),
            ("a Lab /Alternate", stream(&alternate, &tagless)),
            ("version 5", refused(8, &[5, 0])),
            ("class abst", refused(12, b"abst")),
            ("a profile that does not open", refused(128, &[0xff; 4])),
        ] {
            let icc = rgb(&page("[/ICCBased 7 0 R]", Some(icc)));
            assert_eq!(icc.len(), lab.len());
            if let Some((k, (a, b))) = icc
                .iter()
                .zip(&lab)
                .enumerate()
                .find(|(_, (a, b))| a.abs_diff(**b) > 1)
            {
                panic!("sample {k}: ICCBased, {what}: {a} against /Lab {b}");
            }
        }
    }

    /// An image over an ICCBased space with Lab data in a luminosity soft mask on a 16-bit stack is
    /// its Lab twin there, within 1 of 255: the mask value of an RGB image does not take its
    /// numbers.
    #[test]
    fn icc_lab_data_image_in_a_16_bit_mask_is_its_lab_twin() {
        let page = |space: &str| -> Vec<u8> {
            let mut pdf = Pdf::new("0 0 16 16", "q /M gs 0 0 0 1 k 0 0 16 16 re f Q");
            pdf.resources = "/ExtGState << /M 5 0 R >>".into();
            pdf.objects.push(
                b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >>".to_vec(),
            );
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 16 16] /Group << /S /Transparency \
                 /CS /DeviceRGB >> /Resources << /XObject << /Im 7 0 R >> >>",
                DRAW.as_bytes(),
            ));
            pdf.objects.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 3 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace {space}"
                ),
                &[204, 168, 88, 77, 118, 138, 128, 128, 128],
            ));
            pdf.objects.push(stream("/N 3", &lab_profile()));
            pdf.bytes()
        };
        let render16 = |space: &str| -> Vec<Vec<u16>> {
            let doc = open(&page(space));
            let page = doc.page(1).unwrap().unwrap();
            let mut options = Options::new(72);
            options.bits = ifpdf_render::Bits::Sixteen;
            let rendered = render(&doc, &page, &options).expect("the page renders");
            let planes = rendered.plates.planes.iter();
            planes
                .map(|plane| match &plane.samples {
                    Samples::U8(_) => panic!("8-bit samples"),
                    Samples::U16(v) => v.clone(),
                })
                .collect()
        };
        let icc = render16("[/ICCBased 8 0 R]");
        let lab = render16("[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]");
        assert_eq!(icc.len(), lab.len());
        assert!(
            lab.iter().any(|p| p.iter().any(|s| *s != p[0])),
            "the twin draws no picture"
        );
        for (a, b) in icc.iter().flatten().zip(lab.iter().flatten()) {
            assert!(a.abs_diff(*b) <= 257, "{a} against {b}");
        }
    }

    /// A `/Matte` DeviceRGB image whose image group builds, on the CMYK page under `/Perceptual ri`:
    /// the group's buffer link is built once, so the Ts4 count (a buffer conversion at an intent
    /// other than relative colorimetric, `ifpdf_render::ColorKind::IntentDo`) is exactly 1.
    ///
    #[test]
    fn matte_image_group_is_built_once() {
        let (preblended, _) = samples(&RGB, &[(0.0, 1.0); 3], &[1.0, 1.0, 1.0]);
        let bytes = page_with(
            &format!("/Perceptual ri {DRAW}"),
            "/DeviceRGB",
            &preblended,
            Some(&[1.0, 1.0, 1.0]),
            "",
        );
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(&doc, &page, &Options::new(72)).expect("the page renders");
        assert_eq!(
            rendered.spent.color_gs_differs[ifpdf_render::ColorKind::IntentDo.index()],
            1,
            "image group conversions"
        );
    }

    /// The image of [`matte_image_group_is_built_once`] with file profiles, its `/SMask` of a kind
    /// gs does not draw (Flate data that do not inflate): the image is consumed, not drawn, so no
    /// image group's buffer link builds and no `intent_do` event counts.
    #[test]
    fn matte_image_of_an_undrawn_mask_builds_no_group() {
        let (preblended, _) = samples(&RGB, &[(0.0, 1.0); 3], &[1.0, 1.0, 1.0]);
        let mut pdf = Pdf::new("0 0 16 16", &format!("/Perceptual ri {DRAW}"));
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
             /ColorSpace /DeviceRGB /SMask 6 0 R",
            &preblended,
        ));
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray /Matte [1 1 1] /Filter /FlateDecode",
            b"not a deflate stream",
        ));
        let bytes = pdf.bytes();
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let mut options = Options::new(72);
        options.profiles = Profiles::new(
            Arc::from(GREY),
            Arc::from(SRGB),
            Arc::from(ISOCOATED),
            Arc::from(ISOCOATED),
        );
        let rendered = render(&doc, &page, &options).expect("the page renders");
        let inked = rendered
            .plates
            .planes
            .iter()
            .any(|plane| match &plane.samples {
                Samples::U8(v) => v.iter().any(|&s| s != 0),
                Samples::U16(v) => v.iter().any(|&s| s != 0),
            });
        assert!(!inked, "the image of an undrawn mask is drawn");
        assert_eq!(
            rendered.spent.color_gs_differs[ifpdf_render::ColorKind::IntentDo.index()],
            0,
            "image group conversions"
        );
    }

    /// An Indexed parent over DeviceRGB: its table holds the pre-blended colours, one entry per
    /// pixel; the twin's table the colours before pre-blending. The matte has the base's three
    /// numbers.
    #[test]
    fn indexed_matte_is_the_table_before_preblending() {
        let matte = [1.0, 1.0, 1.0];
        let table = |pre: bool| -> String {
            let mut hex = String::new();
            for (color, alpha) in RGB.iter().zip(ALPHA) {
                for (&v, &m) in color.iter().zip(&matte) {
                    let v = if pre { blended(v, m, alpha) } else { v };
                    hex.push_str(&format!("{:02X}", byte(v, (0.0, 1.0))));
                }
            }
            format!("[/Indexed /DeviceRGB 3 <{hex}>]")
        };
        same(
            "Indexed",
            &page(&table(true), &[0, 1, 2, 3], Some(&matte), ""),
            &page(&table(false), &[0, 1, 2, 3], None, ""),
        );
    }

    /// A `/Mask` beside the own `/SMask` keeps its `pdf.by_standard` note (ISO 32000-1, Table 89,
    /// `SMask`) through the de-matte: the Lab image with `/Matte` gives the notes of its twin
    /// without `/Matte`, the note among them.
    #[test]
    fn matte_keeps_the_note_of_the_mask() {
        let lab = &PARENTS[0];
        let data: Vec<u8> = lab
            .colors
            .iter()
            .flat_map(|color| {
                color
                    .iter()
                    .enumerate()
                    .map(|(c, &v)| byte(v, lab.ranges[c]))
            })
            .collect();
        let notes = |matte: Option<&[f64]>| -> Vec<String> {
            let bytes = page(lab.space, &data, matte, "/Mask [0 0 0 0 0 0]");
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            let rendered = render(&doc, &page, &Options::new(72)).expect("the page renders");
            rendered
                .warnings
                .iter()
                .filter(|w| w.code == "pdf.by_standard")
                .map(|w| w.text.clone())
                .collect()
        };
        let twin = notes(None);
        assert!(
            twin.iter().any(|t| t.contains("cancels the /Mask")),
            "{twin:?}"
        );
        assert_eq!(notes(Some(lab.matte)), twin);
    }

    /// A `/Matte` that is not an array is read as absent (Table 144; gs draws it so): the page
    /// gives the plates of its twin without `/Matte`, and a `pdf.content` note naming Table 144.
    ///
    #[test]
    fn matte_not_an_array_is_absent() {
        let sep = &PARENTS[1];
        let data: Vec<u8> = sep
            .colors
            .iter()
            .map(|c| byte(c[0], sep.ranges[0]))
            .collect();
        let array = page(sep.space, &data, Some(&[0.5]), "");
        let (from, to) = (b"/Matte [0.5]", b"/Matte 0.5  ");
        let at = array
            .windows(from.len())
            .position(|w| w == from)
            .expect("the /Matte of the mask");
        let mut number = array.clone();
        number[at..at + to.len()].copy_from_slice(to);
        same("Matte 0.5", &number, &page(sep.space, &data, None, ""));
        let doc = open(&number);
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(&doc, &page, &Options::new(72)).expect("the page renders");
        assert!(
            rendered
                .warnings
                .iter()
                .any(|w| w.code == "pdf.content" && w.text.contains("Table 144")),
            "{:?}",
            rendered.warnings
        );
    }
}

/// A JPX image without `/ColorSpace` that the gs tables do not cover is drawn in its JPX space (ISO
/// 32000-2 §7.4.9: sRGB, the gray of the sRGB curve, the file's `colr` profile), as the same
/// codestream with that space given by the dictionary as a file `/ICCBased` (a JPX `colr` has no
/// effect beside `/ColorSpace`, §7.4.9). Each test catches its image left out (a record) and a
/// space other than the twin's.
mod jpx_space {
    use super::common::*;
    use ifpdf_render::{Options, Process, Profiles, Samples, render};
    use std::sync::Arc;

    /// An RGB profile that is not the recipe's sRGB.
    const WIDE: &[u8] = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");

    /// A JPX fixture of `ifpdf-jpx`.
    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-jpx/tests/fixtures")
            .join(name);
        std::fs::read(path).unwrap()
    }

    /// The JPX image `jp2` of `w` × `h` over the page, with `dict`, and the profile `icc` of `n`
    /// components as object 6 (the twin's `/ColorSpace [/ICCBased 6 0 R]`).
    fn page(jp2: &[u8], w: u32, h: u32, dict: &str, icc: Option<(u8, &[u8])>) -> Vec<u8> {
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /Filter /JPXDecode {dict}"
            ),
            jp2,
        ));
        if let Some((n, profile)) = icc {
            pdf.objects.push(stream(&format!("/N {n}"), profile));
        }
        pdf.bytes()
    }

    /// The plates' samples (high bytes) under `options`, the page's records refused.
    fn drawn(bytes: &[u8], options: &Options) -> Vec<u8> {
        let doc = open(bytes);
        let page = doc.page(1).unwrap().unwrap();
        let rendered = render(&doc, &page, options).expect("the page renders");
        assert!(
            rendered.omitted.is_empty(),
            "the image is left out: {:?}",
            rendered.omitted
        );
        let mut out = Vec::new();
        for plane in &rendered.plates.planes {
            match &plane.samples {
                Samples::U8(v) => out.extend_from_slice(v),
                Samples::U16(v) => out.extend(v.iter().map(|&s| (s >> 8) as u8)),
            }
        }
        out
    }

    /// The case and its twin draw the same plates, and a picture.
    fn same(case: &[u8], twin: &[u8], options: &Options) {
        let a = drawn(case, options);
        let b = drawn(twin, options);
        assert!(b.iter().any(|&s| s != b[0]), "the twin draws no picture");
        assert!(a == b, "the JPX space differs from its ICCBased twin");
    }

    fn profiles(rgb: &[u8], output: &[u8]) -> Profiles {
        Profiles::new(
            Arc::from(GREY),
            Arc::from(rgb),
            Arc::from(ISOCOATED),
            Arc::from(output),
        )
    }

    /// `colr` 16 under an RGB profile that is not the recipe's sRGB is sRGB, not DeviceRGB.
    ///
    #[test]
    fn colr16_under_another_rgb_profile_is_srgb() {
        let jp2 = fixture("rgb8_97_ict.jp2");
        let mut options = Options::new(72);
        options.profiles = profiles(WIDE, ISOCOATED);
        same(
            &page(&jp2, 96, 64, "", None),
            &page(
                &jp2,
                96,
                64,
                "/ColorSpace [/ICCBased 6 0 R]",
                Some((3, SRGB)),
            ),
            &options,
        );
    }

    /// `colr` 17 of 16 bits is the gray of the sRGB curve (`sGrey-v4.icc`).
    #[test]
    fn colr17_of_16_bits_is_its_gray() {
        let jp2 = fixture("gray16_97.jp2");
        same(
            &page(&jp2, 48, 40, "", None),
            &page(
                &jp2,
                48,
                40,
                "/ColorSpace [/ICCBased 6 0 R]",
                Some((1, GREY)),
            ),
            &Options::new(72),
        );
    }

    /// `colr` 17 of 8 bits is that gray too, on the page and as the group of a luminosity mask.
    /// Catches a table of gs in its place, and the space of the mask's group.
    #[test]
    fn colr17_of_8_bits_is_its_gray() {
        let jp2 = fixture("gray8_53.jp2");
        let twin = "/ColorSpace [/ICCBased 6 0 R]";
        let options = Options::new(72);
        same(
            &page(&jp2, 37, 23, "", None),
            &page(&jp2, 37, 23, twin, Some((1, GREY))),
            &options,
        );
        let masked = |dict: &str| {
            let mut pdf = Pdf::new("0 0 64 64", "/G gs 0 1 0 0 k 0 0 64 64 re f");
            pdf.resources = "/ExtGState << /G << /SMask << /S /Luminosity /G 7 0 R >> >> >>".into();
            pdf.objects.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 37 /Height 23 /Filter /JPXDecode {dict}"
                ),
                &jp2,
            ));
            pdf.objects.push(stream("/N 1", GREY));
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 64 64] /Resources << /XObject \
                 << /Im0 5 0 R >> >> /Group << /S /Transparency /CS /DeviceGray >>",
                b"q 64 0 0 64 0 0 cm /Im0 Do Q",
            ));
            pdf.bytes()
        };
        same(&masked(""), &masked(twin), &options);
    }

    /// Beside `/ColorSpace` the `/Decode` of a JPX acts (ISO 32000-2 §7.4.9, Table 87: it is
    /// ignored only without `/ColorSpace`): the raw samples inverted.
    #[test]
    fn decode_acts_beside_color_space() {
        let jp2 = include_bytes!("fixtures/jpx_index_alpha.jp2");
        let inverted: Vec<u8> = (0..48u8).map(|k| 255 - 5 * k).collect();
        let mut twin = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
        twin.resources = "/XObject << /Im0 5 0 R >>".into();
        twin.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &inverted,
        ));
        same(
            &page(jp2, 8, 6, "/ColorSpace /DeviceGray /Decode [1 0]", None),
            &twin.bytes(),
            &Options::new(72),
        );
    }

    /// `colr` 17 under an output profile that is not the recipe's (an RGB target, as `png16m`) is
    /// its gray too; its `/Decode` has no effect (§7.4.9), the twin has none.
    #[test]
    fn colr17_off_the_recipe_output_is_its_gray() {
        let jp2 = fixture("gray8_53.jp2");
        let mut options = Options::new(72);
        options.profiles = profiles(SRGB, SRGB);
        options.process = Process::Rgb;
        options.contone_samples = true;
        same(
            &page(&jp2, 37, 23, "/Decode [0.2 0.8]", None),
            &page(
                &jp2,
                37,
                23,
                "/ColorSpace [/ICCBased 6 0 R]",
                Some((1, GREY)),
            ),
            &options,
        );
    }

    /// M4.5: `/DefaultRGB` replaces DeviceRGB only (ISO 32000-2 §8.6.5.6); a `colr` 18 (sYCC) image
    /// is not DeviceRGB, so the page with a `/DefaultRGB` draws it as the page without, and notes
    /// that gs replaces it (gs 576 px off on `tiffsep`).
    #[test]
    fn colr18_is_not_replaced_by_default_rgb() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/jpx_sycc_2x1.jp2");
        let jp2 = std::fs::read(path).unwrap();
        let sycc = |default: bool| {
            let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
            pdf.resources = "/XObject << /Im0 5 0 R >>".into();
            if default {
                pdf.resources += " /ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >>";
            }
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /Filter /JPXDecode",
                &jp2,
            ));
            pdf.objects.push(stream("/N 3", WIDE));
            let bytes = pdf.bytes();
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            let rendered = render(&doc, &page, &Options::new(72)).expect("the page renders");
            let noted = rendered.warnings.iter().any(|w| {
                w.code == ifpdf_content::BY_STANDARD
                    && w.text.contains("not replaced by /DefaultRGB")
            });
            (rendered.plates.planes, noted)
        };
        let (with, noted) = sycc(true);
        let (without, plain) = sycc(false);
        assert!(with == without, "/DefaultRGB replaced the colr 18 space");
        assert!(
            noted,
            "no pdf.by_standard note on the page with /DefaultRGB"
        );
        assert!(!plain, "the note on the page without /DefaultRGB");
    }

    /// `jp2` with the body of its `colr` box replaced, the `jp2h` length with it.
    fn with_colr(jp2: &[u8], body: &[u8]) -> Vec<u8> {
        let length = |at: usize| u32::from_be_bytes(jp2[at..at + 4].try_into().unwrap()) as usize;
        let start = |name: &[u8]| jp2.windows(4).position(|w| w == name).unwrap() - 4;
        let (jp2h, colr) = (start(b"jp2h"), start(b"colr"));
        let old = length(colr);
        let mut out = jp2[..colr].to_vec();
        out.extend(((8 + body.len()) as u32).to_be_bytes());
        out.extend(b"colr");
        out.extend(body);
        out.extend(&jp2[colr + old..]);
        let grown = (length(jp2h) + 8 + body.len() - old) as u32;
        out[jp2h..jp2h + 4].copy_from_slice(&grown.to_be_bytes());
        out
    }

    /// The body of an enumerated `colr` box (T.800 I.5.3.3) with the parameters `ep`.
    fn enumerated(space: u32, ep: &[u32]) -> Vec<u8> {
        let mut body = vec![1, 0, 0];
        body.extend([&[space], ep].concat().iter().flat_map(|v| v.to_be_bytes()));
        body
    }

    /// `colr` method 2 is its profile: the `colr` 16 box of `rgb8_97_ict.jp2` replaced by one
    /// holding `WideGamutCompat-v4.icc` (T.800 I.5.3.3: METH 2, PREC, APPROX, the profile).
    #[test]
    fn colr_icc_is_its_profile() {
        let original = fixture("rgb8_97_ict.jp2");
        let jp2 = with_colr(&original, &[&[2, 0, 0], WIDE].concat());
        same(
            &page(&jp2, 96, 64, "", None),
            &page(
                &original,
                96,
                64,
                "/ColorSpace [/ICCBased 6 0 R]",
                Some((3, WIDE)),
            ),
            &Options::new(72),
        );
    }

    /// `colr` method 3, any ICC profile (T.801), and a profile of Lab data are the ICCBased space
    /// of the profile.
    #[test]
    fn colr_any_icc_and_lab_are_their_profile() {
        let original = fixture("rgb8_97_ict.jp2");
        let lab = super::matte::lab_profile();
        for (method, profile, options) in [
            (3, WIDE, Options::new(72)),
            (2, &lab[..], png16m()),
            (3, &lab[..], png16m()),
        ] {
            let jp2 = with_colr(&original, &[&[method, 0, 0], profile].concat());
            let space = "/ColorSpace [/ICCBased 6 0 R]";
            same(
                &page(&jp2, 96, 64, "", None),
                &page(&original, 96, 64, space, Some((3, profile))),
                &options,
            );
        }
    }

    /// `png16m`: an RGB target of 8 bits.
    fn png16m() -> Options {
        let mut options = Options::new(72);
        options.profiles = profiles(SRGB, SRGB);
        options.process = Process::Rgb;
        options.contone_samples = true;
        options
    }

    /// The `/ColorSpace` of CIELab under D50 with the `/Range` [amin amax bmin bmax].
    fn lab_space(range: [f64; 4]) -> String {
        let [a0, a1, b0, b1] = range;
        format!(
            "/ColorSpace [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [{a0:.5} {a1:.5} {b0:.5} \
             {b1:.5}] >>]"
        )
    }

    /// The lowest and the highest value R·(v − O)/(2^8 − 1) of 8-bit codes (T.801 Annex M).
    fn ends(range: f64, offset: f64) -> [f64; 2] {
        [-offset, 255.0 - offset].map(|v| range * v / 255.0)
    }

    /// `colr` 14 without parameters: the default ranges and offsets of its box at 8 bits (a*: 170
    /// from code 128, b*: 200 from code 96), on both kinds of target.
    #[test]
    fn colr14_default_is_lab_twin() {
        let jp2 = fixture("enum14.jp2");
        let ([a0, a1], [b0, b1]) = (ends(170.0, 128.0), ends(200.0, 96.0));
        let twin = page(&jp2, 96, 64, &lab_space([a0, a1, b0, b1]), None);
        for options in [Options::new(72), png16m()] {
            same(&page(&jp2, 96, 64, "", None), &twin, &options);
        }
    }

    /// `colr` 14 with the seven parameters of its box. The second set moves L* off 0…100 (80 from
    /// code 32, the values below 0 clipped): the twin holds the codes of [`grid`] as 16 bits.
    #[test]
    fn colr14_ep_params_match_lab_twin() {
        const D50: u32 = 0x0044_3530;
        let original = fixture("enum14.jp2");
        let jp2 = with_colr(
            &original,
            &enumerated(14, &[100, 0, 200, 128, 160, 100, D50]),
        );
        let ([a0, a1], [b0, b1]) = (ends(200.0, 128.0), ends(160.0, 100.0));
        let range = lab_space([a0, a1, b0, b1]);
        let twin = page(&original, 96, 64, &range, None);
        same(&page(&jp2, 96, 64, "", None), &twin, &Options::new(72));

        let jp2 = with_colr(SUB_420, &enumerated(14, &[80, 32, 200, 128, 160, 100, D50]));
        let codes: Vec<u8> = grid(16, (2, 2))
            .iter()
            .flat_map(|&[l, a, b]| {
                let l = (80.0 * (f64::from(l) - 32.0) / 255.0).max(0.0) / 100.0;
                [
                    (l * 65535.0).round() as u16,
                    u16::from(a) * 257,
                    u16::from(b) * 257,
                ]
            })
            .flat_map(u16::to_be_bytes)
            .collect();
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 16 /Height 16 /BitsPerComponent 16 {range}"
            ),
            &codes,
        ));
        same(
            &page(&jp2, 16, 16, "", None),
            &pdf.bytes(),
            &Options::new(72),
        );
    }

    /// `colr` 21 (ROMM RGB): the twin is a Flate `/Lab` image of the same colours computed here
    /// by ISO 22028-2 (the curve, the primaries under D50) and CIE 1976 L*a*b*, so the profile of
    /// the engine is not checked against itself. Within 2 levels: 3 of the 256 pixels are 2 off
    /// next to the zero of a plate, where the two spaces fall between other nodes of the output
    /// profile's table.
    #[test]
    fn colr21_is_romm_rgb_twin() {
        let jp2 = with_colr(SUB_420, &enumerated(21, &[]));
        // The rows of RGB → XYZ (ISO 22028-2, the primaries and D50 above), Y of white is 1.
        const WHITE: [f64; 3] = [0.9642, 1.0, 0.8249];
        const XYZ: [[f64; 3]; 3] = [
            [0.797_664, 0.135_193, 0.031_342],
            [0.288_036, 0.711_878, 0.000_086],
            [0.0, 0.0, 0.8249],
        ];
        let codes: Vec<u8> = grid(16, (2, 2))
            .iter()
            .flat_map(|p| {
                let rgb = p.map(|v| {
                    let v = f64::from(v) / 255.0;
                    if v < 16.0 / 512.0 {
                        v / 16.0
                    } else {
                        v.powf(1.8)
                    }
                });
                let [x, y, z] = [0, 1, 2].map(|i| {
                    let v: f64 = XYZ[i].iter().zip(rgb).map(|(m, c)| m * c).sum();
                    let t = v / WHITE[i];
                    if t > 216.0 / 24389.0 {
                        t.cbrt()
                    } else {
                        (24389.0 / 27.0 * t + 16.0) / 116.0
                    }
                });
                [
                    (116.0 * y - 16.0) / 100.0,
                    (500.0 * (x - y) + 128.0) / 255.0,
                    (200.0 * (y - z) + 128.0) / 255.0,
                ]
                .map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
            })
            .flat_map(u16::to_be_bytes)
            .collect();
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 16 /Height 16 /BitsPerComponent 16 {}",
                lab_space([-128.0, 127.0, -128.0, 127.0])
            ),
            &codes,
        ));
        let (case, twin) = (page(&jp2, 16, 16, "", None), pdf.bytes());
        let (a, b) = (
            drawn(&case, &Options::new(72)),
            drawn(&twin, &Options::new(72)),
        );
        assert_eq!(a.len(), b.len());
        let off = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(off <= Some(2), "off the Lab twin by {off:?}");
        let rgb = drawn(&page(SUB_420, 16, 16, "", None), &Options::new(72));
        assert!(a != rgb, "colr 21 is drawn as sRGB");
    }

    /// 16 × 16 of `colr` 16, the components 1 and 2 of 8 × 8: [`grid`] of (2, 2) without the
    /// repeats, reversible (`opj_compress` 2.5.4).
    const SUB_420: &[u8] = b"\
        \x00\x00\x00\x0c\x6a\x50\x20\x20\x0d\x0a\x87\x0a\x00\x00\x00\x14\x66\x74\x79\x70\
        \x6a\x70\x32\x20\x00\x00\x00\x00\x6a\x70\x32\x20\x00\x00\x00\x2d\x6a\x70\x32\x68\
        \x00\x00\x00\x16\x69\x68\x64\x72\x00\x00\x00\x10\x00\x00\x00\x10\x00\x03\x07\x07\
        \x00\x00\x00\x00\x00\x0f\x63\x6f\x6c\x72\x01\x00\x00\x00\x00\x00\x10\x00\x00\x01\
        \x78\x6a\x70\x32\x63\xff\x4f\xff\x51\x00\x2f\x00\x00\x00\x00\x00\x10\x00\x00\x00\
        \x10\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x10\x00\x00\x00\x10\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x03\x07\x01\x01\x07\x02\x02\x07\x02\x02\xff\x52\x00\x0c\
        \x00\x00\x00\x01\x00\x01\x04\x04\x00\x01\xff\x5c\x00\x07\x40\x40\x48\x48\x50\xff\
        \x64\x00\x25\x00\x01\x43\x72\x65\x61\x74\x65\x64\x20\x62\x79\x20\x4f\x70\x65\x6e\
        \x4a\x50\x45\x47\x20\x76\x65\x72\x73\x69\x6f\x6e\x20\x32\x2e\x35\x2e\x34\xff\x90\
        \x00\x0a\x00\x00\x00\x00\x00\xfd\x00\x01\xff\x93\xdf\x81\xd8\x57\x0c\x08\x90\x03\
        \x66\x6f\x1f\x09\xc7\x2d\xd5\xb2\xb4\x35\x91\x8a\x45\xb4\x4a\xe3\x9f\x7f\x48\x48\
        \xaf\x96\x9f\xee\x92\xa2\x33\x48\x10\x51\x2d\x77\x40\x84\x78\x0a\xd4\x62\x5c\xaf\
        \x83\xae\xe7\xa9\x06\x6e\x22\x7f\xa1\xff\x13\xef\x54\x3f\xcf\xb4\x44\x1a\x17\x75\
        \x13\xfd\xdd\xbd\x79\x86\xec\x53\x57\x8f\x23\x4c\xe3\xcf\xdf\x80\x98\x1d\xc7\x9a\
        \x12\x43\xb9\x71\xdc\x21\x24\xe6\x25\xf3\xfd\x2c\xfc\xe7\x09\xf7\xcf\xc0\x4e\x3e\
        \xd1\x38\xfc\x02\x80\x56\xdf\x06\x80\xac\x93\x76\x09\x19\xf6\xa1\x62\x4c\x36\x56\
        \x52\x18\x07\x1f\x59\x64\x0f\x5a\xdc\x7d\xed\x0d\x58\x57\xbf\x64\x29\xdd\x67\x94\
        \x7d\x5e\x7d\x38\x8f\xe8\x51\x13\x94\x14\x9b\xb6\xdf\xc3\xea\x09\x87\xd4\x13\x3f\
        \x30\x50\x1f\x0c\x1c\xe7\x72\x62\xe4\x8b\x9f\x1f\x5f\x46\x0d\xe0\x6d\x52\xc3\x7f\
        \x1f\x77\xe9\x1f\x0d\xcf\xc0\x3e\x7e\x01\xf1\xf8\x03\x80\x21\xc4\x43\x2b\xf7\xc2\
        \x7c\x5f\xdd\xd0\x0f\x47\x1b\xca\x3f\x01\x15\x11\x59\x5b\xd7\x56\x17\x57\x75\x38\
        \xe9\xc0\xda\xaf\x09\x54\xd5\xf8\x97\xe5\xea\xff\xd9\
        ";
    /// 12 × 12 of `colr` 16, the components 1 and 2 of 6 × 4: [`grid`] of (2, 3), as above.
    const SUB_2X3: &[u8] = b"\
        \x00\x00\x00\x0c\x6a\x50\x20\x20\x0d\x0a\x87\x0a\x00\x00\x00\x14\x66\x74\x79\x70\
        \x6a\x70\x32\x20\x00\x00\x00\x00\x6a\x70\x32\x20\x00\x00\x00\x2d\x6a\x70\x32\x68\
        \x00\x00\x00\x16\x69\x68\x64\x72\x00\x00\x00\x0c\x00\x00\x00\x0c\x00\x03\x07\x07\
        \x00\x00\x00\x00\x00\x0f\x63\x6f\x6c\x72\x01\x00\x00\x00\x00\x00\x10\x00\x00\x00\
        \xf2\x6a\x70\x32\x63\xff\x4f\xff\x51\x00\x2f\x00\x00\x00\x00\x00\x0c\x00\x00\x00\
        \x0c\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x0c\x00\x00\x00\x0c\x00\x00\x00\
        \x00\x00\x00\x00\x00\x00\x03\x07\x01\x01\x07\x02\x03\x07\x02\x03\xff\x52\x00\x0c\
        \x00\x00\x00\x01\x00\x01\x04\x04\x00\x01\xff\x5c\x00\x07\x40\x40\x48\x48\x50\xff\
        \x64\x00\x25\x00\x01\x43\x72\x65\x61\x74\x65\x64\x20\x62\x79\x20\x4f\x70\x65\x6e\
        \x4a\x50\x45\x47\x20\x76\x65\x72\x73\x69\x6f\x6e\x20\x32\x2e\x35\x2e\x34\xff\x90\
        \x00\x0a\x00\x00\x00\x00\x00\x77\x00\x01\xff\x93\xcf\xb4\x7c\x10\xe1\x09\xca\x9c\
        \xb9\x89\x7a\x7b\x8a\x1a\xb6\xa0\xab\xc3\xab\x73\xec\x63\xef\x52\x83\x51\x5d\x65\
        \xff\x1a\x12\x40\x0a\xaf\xc7\xd4\x0e\x07\x77\x25\x45\xf2\x13\xdf\xcf\xb4\x1c\x0e\
        \xea\x72\x09\x49\xb9\xfb\xc0\xf9\x02\x40\x7c\x21\x80\x2c\x5f\xd0\x7f\x36\x49\xcb\
        \xc0\xf9\x01\x40\xf9\x01\x80\x11\x39\x0b\x38\xf7\xcf\xc0\x1a\x7e\x00\xf3\xf3\x04\
        \x14\xd0\x0c\xa4\x35\x7f\x14\xbc\x86\xb7\xcb\xe1\xef\x13\xaf\x30\xb7\xff\xd9\
        ";

    /// The pixels of [`SUB_420`] and [`SUB_2X3`] after replication: the sample of the components 1
    /// and 2 repeats over its `step`.
    fn grid(side: usize, step: (usize, usize)) -> Vec<[u8; 3]> {
        let at = |c: usize, x: usize, y: usize| {
            let (dx, dy) = if c == 0 { (1, 1) } else { step };
            ((40 + c * 50 + x / dx * (11 + 4 * c) + y / dy * (7 + 6 * c)) % 256) as u8
        };
        (0..side * side)
            .map(|i| [0, 1, 2].map(|c| at(c, i % side, i / side)))
            .collect()
    }

    /// An uncompressed DeviceRGB image over the page: the twin of a JPX of `side` × `side`.
    fn plain(side: usize, pixels: &[[u8; 3]]) -> Vec<u8> {
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} /BitsPerComponent 8 \
                 /ColorSpace /DeviceRGB"
            ),
            pixels.as_flattened(),
        ));
        pdf.bytes()
    }

    /// Subsampled components are replicated to the image grid (gs gives the replicated twin
    /// exactly, not an interpolated one).
    #[test]
    fn jpx_sub420_matches_gs() {
        same(
            &page(SUB_420, 16, 16, "/ColorSpace /DeviceRGB", None),
            &plain(16, &grid(16, (2, 2))),
            &Options::new(72),
        );
    }

    /// As above with different steps by x and y.
    #[test]
    fn jpx_sub2x3_matches_gs() {
        same(
            &page(SUB_2X3, 12, 12, "/ColorSpace /DeviceRGB", None),
            &plain(12, &grid(12, (2, 3))),
            &Options::new(72),
        );
    }

    /// `colr` 18: the replication first, then sYCC → sRGB per pixel (IEC 61966-2-1 Amd 1, the
    /// matrix of 8 bits), as gs (`m_j3_sub`).
    #[test]
    fn jpx_sub420_colr18_upsamples_before_sycc() {
        let mut jp2 = SUB_420.to_vec();
        let colr = jp2.windows(5).position(|w| w == b"colr\x01").unwrap();
        jp2[colr + 7..colr + 11].copy_from_slice(&18u32.to_be_bytes());
        let pixels: Vec<[u8; 3]> = grid(16, (2, 2))
            .iter()
            .map(|p| {
                let [y, cb, cr] = [
                    f64::from(p[0]),
                    f64::from(p[1]) - 128.0,
                    f64::from(p[2]) - 128.0,
                ];
                [
                    y + 1.402 * cr,
                    y - 0.3441 * cb - 0.7141 * cr,
                    y + 1.772 * cb,
                ]
                .map(|v| v.clamp(0.0, 255.0).round() as u8)
            })
            .collect();
        same(
            &page(&jp2, 16, 16, "", None),
            &plain(16, &pixels),
            &Options::new(72),
        );
    }
}

/// The opacity channel of a JPX (`/SMaskInData`, ISO 32000-2 §7.4.9, Table 87) and the `colr`
/// boxes passed over. The fixtures `jpx_*_alpha.jp2` and `jpx_cmyk_premultiplied.jp2` are
/// lossless, 8 × 6; their samples are the formulas [`ink`] and [`alpha`].
mod jpx_opacity {
    use super::common::*;
    use ifpdf_render::{Options, Plates, render};

    const CMYK: &[u8] = include_bytes!("fixtures/jpx_cmyk_alpha.jp2");
    const CMYK_PRE: &[u8] = include_bytes!("fixtures/jpx_cmyk_premultiplied.jp2");
    const RGB: &[u8] = include_bytes!("fixtures/jpx_rgb_alpha.jp2");
    const INDEX: &[u8] = include_bytes!("fixtures/jpx_index_alpha.jp2");

    fn grid() -> impl Iterator<Item = (u32, u32)> {
        (0..48).map(|k| (k % 8, k / 8))
    }

    /// The opacity: 0 at the first sample, full at the last ones.
    fn alpha() -> Vec<u8> {
        grid()
            .map(|(x, y)| (40 * x + 5 * y).min(255) as u8)
            .collect()
    }

    /// The samples of `n` colour components.
    fn ink(n: u32) -> Vec<u8> {
        grid()
            .flat_map(|(x, y)| {
                (0..n).map(move |k| ((37 * (k + 1) * x + 11 * (k + 2) * y + 60 * k) % 256) as u8)
            })
            .collect()
    }

    /// [`ink`] multiplied by the opacity and divided by it again, as ITU-T T.800 (06/2019), (I-5)
    /// is undone: 0 where the opacity is.
    fn divided(n: u32) -> Vec<u8> {
        ink(n)
            .chunks(n as usize)
            .zip(alpha())
            .flat_map(|(px, a)| {
                let a = u32::from(a);
                px.iter()
                    .map(|&c| {
                        let pre = (u32::from(c) * a + 127) / 255;
                        ((pre * 255 + a / 2).checked_div(a).unwrap_or(0)).min(255) as u8
                    })
                    .collect::<Vec<u8>>()
            })
            .collect()
    }

    /// A page of a cyan ground and the image `dict`, `data` over it, 1 pt a sample; the objects 6
    /// and 7: a soft mask of `soft` with [`alpha`], and `last`.
    fn page(dict: &str, data: &[u8], soft: &str, last: Vec<u8>) -> Vec<u8> {
        let mut pdf = Pdf::new(
            "0 0 12 10",
            "0.6 0 0 0.1 k 0 0 6 10 re f q 8 0 0 6 2 2 cm /Im0 Do Q",
        );
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Image /Width 8 /Height 6 {dict}"),
            data,
        ));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 {soft}"
            ),
            &alpha(),
        ));
        pdf.objects.push(last);
        pdf.bytes()
    }

    /// The plates of `tiffsep` at 72 ppi and the notes `(code, text)`; nothing is left out.
    fn drawn(bytes: &[u8]) -> (Plates, Vec<(&'static str, String)>) {
        let doc = open(bytes);
        let first = doc.page(1).unwrap().unwrap();
        let r = render(&doc, &first, &Options::new(72)).expect("the page renders");
        assert!(r.omitted.is_empty(), "{:?}", r.omitted);
        let notes = (r.repairs.iter().chain(&r.warnings))
            .map(|w| (w.code, w.text.clone()))
            .collect();
        (r.plates, notes)
    }

    /// T7: an image with its opacity in the JPX against the raw image of the same samples with an
    /// `/SMask`: equal plates. A `/Mask` in the JPX dictionary has no effect beside the opacity
    /// (§11.6.4.3): here it would hide every sample or cut the image. Value 2 is divided before
    /// `/Decode`; over an Indexed space the base colours are (§11.6.5.2, `/Matte`), not the indices.
    #[test]
    fn opacity_is_the_smask_twin() {
        let whole = stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ImageMask true",
            &[0xFF, 0xF0, 0xFF, 0xF0, 0xFF, 0xF0],
        );
        let icc = stream("/N 3", SRGB);
        let none = || b"null".to_vec();
        let table: String = (0..256u32)
            .map(|i| format!("{:02X}{:02X}{:02X}", i, 255 - i, (i * 7) % 256))
            .collect();
        let indexed = format!("/ColorSpace [/Indexed /DeviceRGB 255 <{table}>]");
        let index: Vec<u8> = (0..48u8).map(|k| 5 * k).collect();
        let decode = "/ColorSpace /DeviceCMYK /Decode [1 0 0.2 0.8 0 1 0 0.5]";
        for (name, jpx, twin) in [
            (
                "CMYK, 1, /Mask",
                page(
                    "/Filter /JPXDecode /ColorSpace /DeviceCMYK /SMaskInData 1 /Mask 7 0 R",
                    CMYK,
                    "",
                    whole,
                ),
                page(
                    "/BitsPerComponent 8 /ColorSpace /DeviceCMYK /SMask 6 0 R",
                    &ink(4),
                    "",
                    none(),
                ),
            ),
            (
                "colr 16, 1, colour key",
                page(
                    "/Filter /JPXDecode /SMaskInData 1 /Mask [0 255 0 255 0 255]",
                    RGB,
                    "",
                    none(),
                ),
                page(
                    "/BitsPerComponent 8 /ColorSpace [/ICCBased 7 0 R] /SMask 6 0 R",
                    &ink(3),
                    "",
                    icc,
                ),
            ),
            (
                "CMYK, 2, /Decode",
                page(
                    &format!("/Filter /JPXDecode {decode} /SMaskInData 2"),
                    CMYK_PRE,
                    "",
                    none(),
                ),
                page(
                    &format!("/BitsPerComponent 8 {decode} /SMask 6 0 R"),
                    &divided(4),
                    "",
                    none(),
                ),
            ),
            // An `/SMask` that is no stream is none (§7.3.9; the kinds as gs draws them), and a real
            // is the integer it equals.
            (
                "CMYK, 2, /SMask null",
                page(
                    &format!("/Filter /JPXDecode {decode} /SMaskInData 2 /SMask null"),
                    CMYK_PRE,
                    "",
                    none(),
                ),
                page(
                    &format!("/BitsPerComponent 8 {decode} /SMask 6 0 R"),
                    &divided(4),
                    "",
                    none(),
                ),
            ),
            (
                "CMYK, 2.0",
                page(
                    &format!("/Filter /JPXDecode {decode} /SMaskInData 2.0"),
                    CMYK_PRE,
                    "",
                    none(),
                ),
                page(
                    &format!("/BitsPerComponent 8 {decode} /SMask 6 0 R"),
                    &divided(4),
                    "",
                    none(),
                ),
            ),
            (
                "Indexed, 2",
                page(
                    &format!("/Filter /JPXDecode {indexed} /SMaskInData 2"),
                    INDEX,
                    "",
                    none(),
                ),
                page(
                    &format!("/BitsPerComponent 8 {indexed} /SMask 6 0 R"),
                    &index,
                    "/Matte [0 0 0]",
                    none(),
                ),
            ),
        ] {
            let (plates, notes) = drawn(&jpx);
            assert!(plates == drawn(&twin).0, "{name}: ≠ the /SMask twin");
            assert!(
                !notes.iter().any(|(_, text)| text.contains("both /SMask")),
                "{name}: {notes:?}"
            );
        }
    }

    /// A JP2 file of the codestream of `jp2` with the `colr` bodies `colr` and the `cdef` rows
    /// `cdef` (channel, kind, association); `jpx` — the brand of T.801, M.8, where PREC acts.
    fn boxed(jp2: &[u8], components: u16, jpx: bool, colr: &[&[u8]], cdef: &[[u16; 3]]) -> Vec<u8> {
        let wrap = |kind: &[u8], body: &[u8]| {
            [&((8 + body.len()) as u32).to_be_bytes()[..], kind, body].concat()
        };
        let mut ihdr = [6u32, 8].map(u32::to_be_bytes).concat();
        ihdr.extend(components.to_be_bytes());
        ihdr.extend([7, 7, 0, 0]);
        let mut head = wrap(b"ihdr", &ihdr);
        for body in colr {
            head.extend(wrap(b"colr", body));
        }
        if !cdef.is_empty() {
            let mut body = (cdef.len() as u16).to_be_bytes().to_vec();
            body.extend(cdef.iter().flatten().flat_map(|v| v.to_be_bytes()));
            head.extend(wrap(b"cdef", &body));
        }
        let brand: &[u8] = if jpx {
            b"jpx \0\0\0\0jp2 jpx "
        } else {
            b"jp2 \0\0\0\0jp2 "
        };
        [
            wrap(b"jP  ", b"\r\n\x87\n"),
            wrap(b"ftyp", brand),
            wrap(b"jp2h", &head),
            wrap(b"jp2c", code(jp2)),
        ]
        .concat()
    }

    /// The codestream of `jp2`, its last box.
    fn code(jp2: &[u8]) -> &[u8] {
        let at = jp2.windows(4).position(|w| w == b"jp2c").expect("jp2c");
        &jp2[at + 4..]
    }

    /// The body of an enumerated `colr` box of `space` with the precedence `prec`.
    fn named(space: u32, prec: u8) -> Vec<u8> {
        [&[1, prec, 0][..], &space.to_be_bytes()].concat()
    }

    const DRAWN: &str = "pdf.gs_repair";
    const STANDARD: &str = ifpdf_content::BY_STANDARD;

    /// The case draws the plates of its twin (`dict`, `data`; the object 6 is [`alpha`], 7 the first
    /// component of [`INDEX`]) and has a note of `code` with `text`.
    #[track_caller]
    fn row(case: (&str, &[u8]), twin: (&str, &[u8]), code: &str, text: &str) {
        let of = |(dict, data): (&str, &[u8])| {
            let index: Vec<u8> = (0..48u8).map(|k| 5 * k).collect();
            let index = stream(
                "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
                &index,
            );
            drawn(&page(
                &format!("/Filter /JPXDecode {dict}"),
                data,
                "",
                index,
            ))
        };
        let ((plates, notes), (want, _)) = (of(case), of(twin));
        assert!(plates == want, "{text}: ≠ the twin");
        assert!(
            notes.iter().any(|(c, t)| *c == code && t.contains(text)),
            "{text}: {notes:?}"
        );
    }

    /// T12 (D4): a `colr` box the engine does not draw gives way to the next one, and without any
    /// to the device space of the channel count (§7.4.9), with a note naming it; the twin has the
    /// box that decides alone.
    #[test]
    fn colr_boxes_passed_over() {
        let sixteen = named(16, 0);
        let one = |body: &[u8]| boxed(RGB, 4, false, &[body], RGBA);
        let twin = one(&sixteen);
        let device = ("/ColorSpace /DeviceRGB", &twin[..]);
        for (name, boxes, jpx) in [
            ("colr 99", [named(99, 0), sixteen.clone()], false),
            ("colr 20", [sixteen.clone(), named(20, 1)], true),
        ] {
            let bodies: Vec<&[u8]> = boxes.iter().map(Vec::as_slice).collect();
            let case = boxed(RGB, 4, jpx, &bodies, RGBA);
            row(
                ("", &case),
                ("", &twin),
                STANDARD,
                &format!("({name}) is not one PDF supports: the next colr box is read"),
            );
        }
        let broken = [&[2, 0, 0][..], b"no profile"].concat();
        for (body, text) in [
            (
                &named(99, 0),
                "(colr 99) is not one PDF supports: read as /DeviceRGB",
            ),
            (
                &broken,
                "(bytes of no ICC profile) is not one PDF supports: read as /DeviceRGB",
            ),
        ] {
            row(("", &one(body)), device, STANDARD, text);
        }
        let without = boxed(RGB, 4, false, &[], RGBA);
        row(
            ("", &without),
            device,
            STANDARD,
            "JPX without a colr box: read as /DeviceRGB",
        );
    }

    const RGBA: &[[u16; 3]] = &[[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 1, 0]];

    /// T12 (A5): each kind of opacity outside the standard is drawn as gs draws it, with
    /// `pdf.gs_repair` naming the kind, and the two kinds inside it by the standard. The twin is
    /// the same file without the key, opaque or with [`alpha`] as its `/SMask`.
    #[test]
    fn opacity_kinds() {
        let rgb = named(16, 0);
        let of = |cdef: &[[u16; 3]]| boxed(RGB, 4, false, &[&rgb], cdef);
        let plain = of(RGBA);
        let soft = ("/SMask 6 0 R", &plain[..]);
        let opaque = ("", &plain[..]);
        // No `cdef`: the fourth component is no opacity channel.
        let bare = of(&[]);
        for key in ["/SMaskInData 1", "/SMaskInData 2"] {
            row(
                (key, &bare),
                opaque,
                DRAWN,
                "/SMaskInData without an opacity channel",
            );
        }
        // Two for the whole image: five components, the fourth and the fifth; the rows in either
        // order.
        let mut five = [[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 1, 0], [4, 1, 0]];
        let two = |cdef: &[[u16; 3]]| boxed(CMYK, 5, false, &[&rgb], cdef);
        for _ in 0..2 {
            let case = two(&five);
            row(
                ("/SMaskInData 1", &case),
                ("/SMask 6 0 R", &case),
                DRAWN,
                "two opacity channels",
            );
            five.swap(3, 4);
        }
        row(
            (
                "/SMaskInData 1",
                &of(&[[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 1, 1]]),
            ),
            soft,
            DRAWN,
            "the opacity channel of one colour only",
        );
        row(
            ("/SMaskInData 6", &plain),
            soft,
            DRAWN,
            "/SMaskInData 6 (ISO 32000-2 Table 87: 0, 1 or 2): read as 1",
        );
        for key in ["/SMaskInData 1 /SMask 6 0 R", "/SMaskInData 2 /SMask 6 0 R"] {
            row((key, &plain), soft, DRAWN, "both /SMask and /SMaskInData");
        }
        row(
            ("/SMaskInData 1 /SMask /None", &plain),
            soft,
            "pdf.content",
            "/SMask is a name (ISO 32000-2 Table 87: a stream): drawn by /SMaskInData",
        );
        let pre = of(&[[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 2, 0]]);
        row(
            ("/SMaskInData 1", &pre),
            soft,
            DRAWN,
            "/SMaskInData 1 against the opacity type of cdef",
        );
        // Against gs: the opacity first, and sYCC beside it.
        let gray = named(17, 0);
        let first = boxed(INDEX, 2, false, &[&gray], &[[0, 1, 0], [1, 0, 1]]);
        row(
            ("/SMaskInData 1", &first),
            ("/SMask 7 0 R", &first),
            STANDARD,
            "an opacity channel before the colour channels",
        );
        let sycc = boxed(RGB, 4, false, &[&named(18, 0)], RGBA);
        row(
            ("/SMaskInData 1", &sycc),
            ("/SMask 6 0 R", &sycc),
            STANDARD,
            "JPX colr 18 (sYCC) beside an opacity channel",
        );
    }
}
