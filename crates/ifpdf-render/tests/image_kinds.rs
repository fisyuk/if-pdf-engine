//! Image kinds by the gs measurement for the diff review of S1-17 part 3, item 10
//! (`docs/tasks/S1-17/method/m_short.py`). Relations:
//! - an invisible image (a clip without pixels) with short data gives the same kind as a visible
//!   one (gs: 'recoverable image error' in both cases);
//! - a `/Mask` mask with kind G does not draw the image partially: in the 'draft' the sheet is
//!   empty, and with a full mask it is not;
//! - a mask enlargement with short data — R7+ without G 'less data' (gs is silent), in the 'draft'
//!   it is not drawn.
//! - JPX `colr` 18 (sYCC) without `/ColorSpace` is drawn by IEC 61966-2-1/Amd 1, Annex F: the plates
//!   of the same image as `/DeviceRGB` samples of the Annex F values (brief S1-280 S6).
//! - JPX without `/ColorSpace` whose `colr` boxes are EnumCS 19 (CIEJab) or method 4 only: the
//!   Device space of its channel count (ISO 32000-2 §7.4.9; brief S1-172, D2, T2).
//! - `/Matte` over a parent space the compositor holds no group of: the pre-blended image is its
//!   twin before pre-blending ([`matte`]).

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

/// The refusal kinds as `(task, kind)`; on a drawn page (S1-263 P5-5: an `R7+` kind leaves its
/// image out) the records as `(reason, text)`.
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

/// The refusal kinds, or (S1-96 P2: a short image is drawn as gs draws it) the `pdf.gs_repair`
/// texts of a drawn page as `("drawn", text)`.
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
                .any(|(task, kind)| task == "Ilya" || kind.contains("data is less than W·H")),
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
    // S1-96 P2 (rules R on masks and T): the mask rows 0–3 and the row 4 completed by the LF
    // before `endstream` (0x0A: 6 of 8 samples 0) open; rows 5–7 do not: 38 of 64 samples.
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
    // S1-96 P2 (rules T and U): the LF before `endstream` (0x0A) completes row 4, every missing
    // sample is 1: drawn as the whole mask with those samples; the E1 kind among the repairs, no
    // refusal.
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

/// JPX `colr` 18 (sYCC, ISO 32000-2 §7.4.9) without `/ColorSpace` is drawn (brief S1-280 S6): Y, Cb,
/// Cr into sR′G′B′ by IEC 61966-2-1/Amd 1:2003, Annex F, (F.2) and (F.3), then the `colr` 16 path.
/// The lossless 2 × 1 fixture (`jpx_sycc_2x1.jp2`: Y 128 128, Cb 128 64, Cr 255 192) gives the
/// plates of the same image as 8-bit `/DeviceRGB` samples of the Annex F values, rounded: R 128 +
/// 1.402·127 clamped to 255, G 128 − 0.7141·127 = 37.3, B 128; R 128 + 1.402·64 = 217.7, G 128 +
/// 0.3441·64 − 0.7141·64 = 104.3, B 128 − 1.772·64 = 14.6. gs draws 255 37 128 and 217 104 14
/// (S1-280 measure `jpx_sycc_gs`): within 1.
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

/// T2 (brief S1-172, D2): `colr` boxes of EnumCS 19 or method 4 are passed over in file order. With
/// no other box, 3 colour channels read as `/DeviceRGB`, with the `pdf.by_standard` note; with a
/// `colr` 16 after them, that box decides; 2 colour channels keep a refusal that names them.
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
        found.iter().any(|(reason, text)| reason == "unmodelled"
            && text.contains("JPX colr 19 or method 4 with 2 colour channels")),
        "{found:?}"
    );
}

/// The kind G of an image is marked with the prefix 'image: ' in both modes (census of the corpus
/// kinds, step 8): the 'Ilya' refusal carries the same text as the `pdf.gs_repair` complaint of the
/// 'draft'; a content complaint (too few operands of `re`) gets no prefix.
#[test]
fn image_repair_is_marked_in_both_modes() {
    let bytes = page("q 64 0 0 64 0 0 cm /Im0 Do Q", GRAY, &[0u8; 32], None);
    // S1-96 P2: short data is drawn as gs draws it, the kind in the repairs of both modes.
    let refused = marks(&go(&bytes, false));
    let image: Vec<&String> = refused
        .iter()
        .filter(|(task, _)| task == "Ilya" || task == "drawn")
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

/// S1-180 P2 T3 N4 (D2, `s1180_p2`, `im_width`, `im_decode`, `im_mask`, `im_smask`): a 2 x 2 RGB
/// image (red, green / blue, white) whose key is the chain 6 -> 7 -> value: the `pdf.by_standard`
/// note; `/Decode`, the colour-key `/Mask` and `/SMask` drawn as their twins with the value written
/// in place (ISO 32000-2 §7.3.10). Catches the `/Decode` refusal and the three one-level reads
/// (`data.rs` twice, `image.rs` `soft_mask`).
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

/// `/Matte` over a parent space the compositor holds no group of (brief S1-252, P3c, D8): by ISO
/// 32000-2 11.6.5.2 the parent's colours c were pre-blended with the matte m by the mask's α,
/// c′ = m + α·(c − m), and the de-matte c = m + (c′ − m)/α runs on the component values after
/// Filter and Decode, before conversion; for an Indexed parent on the base colours of its table.
/// Relation: the pre-blended image with `/Matte` and its twin, the image of the colours before
/// pre-blending with the same `/SMask` and no `/Matte`, give the same plates. Every pixel has its
/// own colour and no α is 1, so a de-matte after conversion, on the index or none misses it.
mod matte {
    use super::common::*;
    use ifpdf_render::{Options, Samples, render};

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
    fn lab_profile() -> Vec<u8> {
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

    /// A DeviceRGB parent in the content of a luminosity soft mask (S1-280 P2, D7; ISO 32000-2
    /// 11.6.5.2): the pre-blended image with `/Matte` is its twin there, the colours before
    /// pre-blending under the same α without `/Matte`.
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

    /// An ICCBased parent whose profile has Lab data (S1-280 P2, D8): no image group builds over
    /// it, the pre-blended image with `/Matte` is its twin outside any mask. The components and
    /// the matte are in the Lab range of the profile, the default `/Decode` of such a space
    /// (`ifpdf_image::default_decode`, S1-252 I1).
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

    /// A `/Matte` DeviceRGB image whose image group builds (S1-280 P2, D8), on the CMYK page under
    /// `/Perceptual ri`: the group's buffer link is built once, so the Ts4 count (a buffer
    /// conversion at an intent other than relative colorimetric, `ifpdf_render::ColorKind::IntentDo`)
    /// is exactly 1.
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

    /// A `/Matte` that is not an array is read as absent (Table 144; gs draws it so, S1-252-P3c
    /// measure `review`): the page gives the plates of its twin without `/Matte`, and a
    /// `pdf.content` note naming Table 144.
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
