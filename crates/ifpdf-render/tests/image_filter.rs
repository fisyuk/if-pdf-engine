//! [`Options::image_filter`], own relations, without gs: `Off` draws a file with `/Interpolate
//! true` as the file without the key; under it a reduction in a tiling pattern cell keeps the
//! sample values, which the gs mode averages without the key too and the default only with it; and
//! the sites where a stencil mask is not filtered by default. Pages of 48 × 48 pt at 72 ppi.
//!

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use common::{Pdf, open, stream};
use ifpdf_render::{Error, ImageFilter, Options, Profiles, Rendered, Samples};

/// `key` where `on`, else as many spaces: the twin files differ in no offset.
fn key(on: bool, key: &str) -> String {
    if on {
        key.into()
    } else {
        " ".repeat(key.len())
    }
}

fn interpolate(on: bool) -> String {
    key(on, "/Interpolate true")
}

/// A gray image of two levels, 40 and C0: any third value on the plate comes from a filter.
fn gray(side: usize, on: bool, rest: &str) -> Vec<u8> {
    let samples: Vec<u8> = (0..side * side)
        .map(|i| (i % side, i / side))
        .map(|(x, y)| [0xC0, 0x40, 0x40][(x * 7 + y * 5 + x * y) % 3])
        .collect();
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceGray \
             /BitsPerComponent 8 {} {rest}",
            interpolate(on)
        ),
        &samples,
    )
}

fn stencil(side: usize, on: bool) -> Vec<u8> {
    let rows: Vec<u8> = (0..side)
        .flat_map(|y| {
            let mut row = vec![0u8; side.div_ceil(8)];
            for x in (0..side).filter(|x| (x + 2 * y) % 5 >= 2) {
                row[x / 8] |= 0x80 >> (x % 8);
            }
            row
        })
        .collect();
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /ImageMask true /Width {side} /Height {side} \
             /BitsPerComponent 1 {}",
            interpolate(on)
        ),
        &rows,
    )
}

/// A coloured tiling pattern with a square cell of `side` pt; its `/I` is the object 5.
fn tiling(side: u32, content: &str) -> Vec<u8> {
    stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {side} {side}] \
             /XStep {side} /YStep {side} /Resources << /XObject << /I 5 0 R >> >>"
        ),
        content.as_bytes(),
    )
}

fn page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new("0 0 48 48", content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

fn render(pdf: &Pdf, filter: ImageFilter) -> Result<Rendered, Error> {
    render_in(pdf, filter, false)
}

fn render_in(pdf: &Pdf, filter: ImageFilter, gs_mode: bool) -> Result<Rendered, Error> {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("the page").expect("the page reads");
    let mut options = Options::new(72);
    options.image_filter = filter;
    options.smooth_mask = true;
    options.gs_mode = gs_mode;
    ifpdf_render::render(&doc, &page, &options)
}

/// No transparency: every way an image or a stencil mask with the key is drawn or refused.
fn plain_page(on: bool) -> Pdf {
    let inline = format!(
        "BI /W 2 /H 2 /CS /G /BPC 8 /F /AHx {} ID 40C0C040> EI",
        key(on, "/I true")
    );
    page(
        &[
            "q 20 0 0 20 1.3 1.3 cm /Up Do Q",
            "q 10 0 0 10 22.3 1.3 cm /Down Do Q",
            &format!("q 10 0 0 10 34.3 1.3 cm {inline} Q"),
            "0 0 0 0.6 k",
            "q 15 0 0 15 1.3 22.3 cm /St3 Do Q",
            "q 12 0 0 12 17.3 22.3 cm /St8 Do Q",
            "q 10 0 0 10 1.3 37.3 cm /Masked Do Q",
            "q 10 0 0 10 13.3 37.3 cm /Indexed Do Q",
            "/Pattern cs /P scn q 15 0 0 15 31.3 22.3 cm /St3 Do Q",
        ]
        .join("\n"),
        "/XObject << /Up 5 0 R /Down 6 0 R /St3 7 0 R /St8 8 0 R /Masked 9 0 R /Indexed 11 0 R >> \
         /Pattern << /P 12 0 R >>",
        vec![
            gray(4, on, ""),
            gray(25, on, ""),
            stencil(3, on),
            stencil(8, on),
            gray(2, on, "/Mask 10 0 R"),
            stencil(2, false),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace [/Indexed \
                     /DeviceGray 255 <{}>] /BitsPerComponent 8 /Decode [255 0] {}",
                    "2060A0E0".repeat(64),
                    interpolate(on)
                ),
                &[0, 1, 2, 3],
            ),
            tiling(6, "0 0 0 1 k 0 0 4 4 re f"),
        ],
    )
}

/// Under the compositor: a soft mask image, a luminosity group and a stencil mask.
fn composed_page(on: bool) -> Pdf {
    page(
        &[
            "q 20 0 0 20 1.3 1.3 cm /Base Do Q",
            "0 0 0 1 k",
            "q /Group gs 0 0 48 48 re f Q",
            "/Half gs q 15 0 0 15 1.3 25.3 cm /St3 Do Q",
        ]
        .join("\n"),
        "/XObject << /Base 5 0 R /St3 8 0 R >> /ExtGState << /Half << /ca 0.5 >> /Group << /SMask \
         << /Type /Mask /S /Luminosity /G 9 0 R >> >> >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /SMask 6 0 R",
                &[0],
            ),
            gray(4, on, ""),
            gray(4, on, ""),
            stencil(3, on),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 48 48] /Group << /S /Transparency /CS \
                 /DeviceGray >> /Resources << /XObject << /I 7 0 R >> >>",
                b"q 20 0 0 20 25.3 25.3 cm /I Do Q",
            ),
        ],
    )
}

/// T1. `Off` on a file with the key is the default on the file without it: plates, warnings,
/// refusals, the counters of the render and the 'smooth colour' mask. Catches a place that still
/// reads the key. `Rendered::content` is left out: the interpreter counts the key of an inline
/// image.
#[test]
fn off_is_the_key_absent() {
    let text = |pdf: Pdf, filter: ImageFilter| {
        let r = render(&pdf, filter).expect("the page draws");
        format!(
            "{:?}",
            (
                r.plates, r.warnings, r.repairs, r.skipped, r.spent, r.smooth
            )
        )
    };
    for (name, build) in [
        ("plain", plain_page as fn(bool) -> Pdf),
        ("composed", composed_page),
    ] {
        let off = text(build(true), ImageFilter::Off);
        let absent = text(build(false), ImageFilter::Document);
        assert!(off == absent, "{name}: Off differs from the key absent");
    }
}

/// The samples of every plate.
fn plates(pdf: &Pdf, filter: ImageFilter) -> Vec<Vec<u8>> {
    plate_samples(render(pdf, filter))
}

fn plate_samples(rendered: Result<Rendered, Error>) -> Vec<Vec<u8>> {
    let plates = rendered.expect("the page draws").plates;
    plates
        .planes
        .into_iter()
        .map(|plane| match plane.samples {
            Samples::U8(samples) => samples.to_vec(),
            Samples::U16(_) => panic!("8 bits asked"),
        })
        .collect()
}

/// The values on the plates of a page filled with a tiling pattern whose cell paints `object` at
/// 20 × 20 pixels.
fn cell_values(object: Vec<u8>, filter: ImageFilter, gs_mode: bool) -> BTreeSet<u8> {
    let pdf = page(
        "/Pattern cs /P scn 0 0 48 48 re f",
        "/Pattern << /P 6 0 R >>",
        vec![object, cell()],
    );
    let plates = plate_samples(render_in(&pdf, filter, gs_mode));
    plates.concat().into_iter().collect()
}

fn cell() -> Vec<u8> {
    tiling(24, "0 0 0 0.6 k q 20 0 0 20 2 2 cm /I Do Q")
}

/// T2. A reduction in a tiling pattern cell paints sample values only under `Off`, in both modes.
/// Without `Off` an image is averaged there: in the gs mode without the key too, as gs does, by
/// default only with `/Interpolate true`, since by the pixel centres (ISO 32000-2, 10.7.4) a pixel
/// takes one sample; a stencil mask never is. Catches `Off` written as the key cleared, which
/// leaves the filter of the image in the gs mode, the rule of the mask applied to images, and the
/// averaging without the key back in the default mode.
#[test]
fn off_in_a_pattern_cell_keeps_sample_values() {
    type Build = fn(usize, bool) -> Vec<u8>;
    let objects = [
        ("image", (|side, on| gray(side, on, "")) as Build),
        ("stencil", stencil),
    ];
    for (name, object) in objects {
        for (gs_mode, on) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("{name}, gs mode {gs_mode}, key {on}");
            let levels = cell_values(object(4, false), ImageFilter::Document, gs_mode);
            let off = cell_values(object(50, on), ImageFilter::Off, gs_mode);
            assert!(
                off.is_subset(&levels),
                "{case}: {off:?}, samples {levels:?}"
            );
            let document = cell_values(object(50, on), ImageFilter::Document, gs_mode);
            assert_eq!(
                !document.is_subset(&levels),
                name == "image" && (gs_mode || on),
                "{case}, by the document: {document:?}, samples {levels:?}"
            );
        }
    }
}

/// A Type 3 font whose glyph `a` is the object `proc`, in a box of `side`.
fn font(side: u32, proc: u32, resources: &str) -> Vec<u8> {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 {side} {side}] /FontMatrix [1 0 0 1 0 0] \
         /CharProcs << /a {proc} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [{side}] /Resources << {resources} >> >>"
    )
    .into_bytes()
}

/// A page that draws the stencil mask `mask` at a site, 20 pixels wide. `composed`: an unused
/// `/ca 0.5` in the page resources puts the drawing under the compositor.
fn site(name: &str, mask: Vec<u8>, composed: bool) -> Pdf {
    const SHOW: &str = "0 0 0 1 k BT /F 1 Tf 2.3 2.3 Td (a) Tj ET";
    const IMAGE: &str = "/XObject << /I 5 0 R >>";
    let glyph = |side: u32, head: &str| {
        let content = format!("{head} q {side} 0 0 {side} 0 0 cm /I Do Q");
        stream("", content.as_bytes())
    };
    let (content, resources, objects) = match name {
        "cell" => (
            "/Pattern cs /P scn 0 0 48 48 re f",
            "/Pattern << /P 6 0 R >>".into(),
            vec![mask, cell()],
        ),
        "pattern colour" => (
            "/Pattern cs /P scn q 20 0 0 20 2.3 2.3 cm /I Do Q",
            format!("{IMAGE} /Pattern << /P 6 0 R >>"),
            vec![mask, tiling(6, "0 0 0 1 k 0 0 4 4 re f")],
        ),
        "d1" => (
            SHOW,
            "/Font << /F 6 0 R >>".into(),
            vec![mask, font(20, 7, IMAGE), glyph(20, "20 0 0 0 20 20 d1")],
        ),
        "d0" => (
            SHOW,
            "/Font << /F 6 0 R >>".into(),
            vec![mask, font(20, 7, IMAGE), glyph(20, "20 0 d0")],
        ),
        "d0 in d1" => (
            SHOW,
            "/Font << /F 8 0 R >>".into(),
            vec![
                mask,
                font(20, 7, IMAGE),
                glyph(20, "20 0 d0"),
                font(24, 9, "/Font << /F 6 0 R >>"),
                stream("", format!("24 0 0 0 24 24 d1 {SHOW}").as_bytes()),
            ],
        ),
        // 257 pixels with the margin of the cache, one over the size it takes.
        "d1 not cached" => (
            SHOW,
            "/Font << /F 6 0 R >>".into(),
            vec![
                mask,
                font(254, 7, IMAGE),
                glyph(254, "254 0 0 0 254 254 d1"),
            ],
        ),
        _ => panic!("no site {name}"),
    };
    let sign = if composed {
        "/ExtGState << /Half << /ca 0.5 >> >>"
    } else {
        ""
    };
    page(content, &format!("{resources} {sign}"), objects)
}

/// T6. The sites where gs does not filter a stencil mask: the default draws there as
/// `OffMasksSmoothed`, and the same under the compositor as without it. Catches a filter left at a
/// site, with the key or without; the mask that vanished without a note under the compositor (its
/// coverage went past it); the filter taken from every Type 3 glyph, also from one that the glyph
/// cache does not hold.
#[test]
fn stencil_masks_not_filtered_at_their_sites() {
    for name in ["cell", "pattern colour", "d1", "d0 in d1"] {
        // 0.4, 2.5 and 5 pixels per sample.
        for side in [50, 8, 4] {
            for on in [false, true] {
                let plain = plates(&site(name, stencil(side, on), false), ImageFilter::Document);
                let case = format!("{name}, {side} samples, key {on}");
                assert!(plain.iter().flatten().any(|&v| v != 0), "{case}: no ink");
                let smoothed = plates(
                    &site(name, stencil(side, on), false),
                    ImageFilter::OffMasksSmoothed,
                );
                assert!(plain == smoothed, "{case}: filtered by default");
                let composed = plates(&site(name, stencil(side, on), true), ImageFilter::Document);
                assert!(
                    composed == plain,
                    "{case}: another drawing under the compositor"
                );
            }
        }
    }
    for name in ["d0", "d1 not cached"] {
        let pdf = site(name, stencil(4, true), false);
        let filtered = plates(&pdf, ImageFilter::Document);
        assert!(
            filtered != plates(&pdf, ImageFilter::OffMasksSmoothed),
            "{name}: not filtered by default"
        );
    }
}

// The stream filters of an image that reached the `unmodelled` record are broken input, drawn as
// gs draws them (measure `i5_filters`): an 8 × 8 gray image on a 64 pt page. Each case catches a
// record of the `unmodelled` class.

/// The records of a page drawing `/Im` of the dictionary `filter` and the data `data`.
fn filter_records(filter: &str, data: &[u8]) -> Vec<&'static str> {
    let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im Do Q");
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter {filter}"
        ),
        data,
    )];
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("the page").expect("the page reads");
    let rendered = ifpdf_render::render(&doc, &page, &Options::new(72)).expect("the page is drawn");
    rendered.omitted.list.iter().map(|r| r.reason).collect()
}

fn samples() -> Vec<u8> {
    (0..64u32)
        .map(|i| ((i % 8) * 32 + (i / 8) * 4) as u8)
        .collect()
}

fn hex(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = data
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .collect();
    out.push(b'>');
    out
}

/// A filter name outside ISO 32000-2 Table 6: gs draws the page without the image.
#[test]
fn unknown_filter_is_broken_input() {
    assert_eq!(filter_records("/FooDecode", &[b'@'; 64]), ["image_data"]);
}

/// Five general filters, past the chain `ifpdf-cos` decodes: gs draws the page without the image.
#[test]
fn long_filter_chain_is_left_out_as_gs() {
    let mut data = samples();
    for _ in 0..5 {
        data = hex(&data);
    }
    let chain = ["/ASCIIHexDecode"; 5].join(" ");
    assert_eq!(filter_records(&format!("[{chain}]"), &data), ["image_data"]);
}

/// A Flate stream cut inside a stored block: the rows before the cut, as gs.
#[test]
fn truncated_flate_is_no_unmodelled_record() {
    let mut data = vec![0x78, 0x01, 0x01, 64, 0, !64, 0xFF];
    data.extend_from_slice(&samples()[..24]);
    assert!(!filter_records("/FlateDecode", &data).contains(&"unmodelled"));
}

/// An LZW code past the table (9-bit codes: clear, twenty literals, 300).
#[test]
fn lzw_bad_code_is_no_unmodelled_record() {
    let codes: Vec<u32> = [256].into_iter().chain([64; 20]).chain([300]).collect();
    let mut data = vec![0u8; (codes.len() * 9).div_ceil(8)];
    for (i, code) in codes.iter().enumerate() {
        for bit in 0..9 {
            if code >> (8 - bit) & 1 != 0 {
                let at = i * 9 + bit;
                data[at / 8] |= 0x80 >> (at % 8);
            }
        }
    }
    assert!(!filter_records("/LZWDecode", &data).contains(&"unmodelled"));
}

// The greatest tint. Images of 100 × 100 samples on 10 × 10 pixels.

/// An image of 100 × 100 samples of 8 bits and `comps` components, `rest` all but one, which is
/// `dot` and lies in the pixel (5, 5) of the image off its centre.
fn lone(space: &str, dot: &[u8], rest: &[u8], keys: &str) -> Vec<u8> {
    let samples: Vec<u8> = (0..100 * 100)
        .flat_map(|i| if i == 52 * 100 + 52 { dot } else { rest })
        .copied()
        .collect();
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 100 /Height 100 /ColorSpace {space} \
             /BitsPerComponent 8 {keys}"
        ),
        &samples,
    )
}

/// The same as a stencil mask: the dot alone paints, with `turned` all but the dot.
fn lone_stencil(turned: bool) -> Vec<u8> {
    stencil_of(100, turned)
}

/// [`lone_stencil`] of `rows` rows.
fn stencil_of(height: usize, turned: bool) -> Vec<u8> {
    let mut rows = vec![if turned { 0 } else { 0xFF }; 13 * height];
    rows[52 * height / 100 * 13 + 52 / 8] ^= 0x80 >> (52 % 8);
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /ImageMask true /Width 100 /Height {height} \
             /BitsPerComponent 1"
        ),
        &rows,
    )
}

/// A form with the group `group` that draws the image `/I`, the object `image`, at (4, 4).
fn group_of(group: &str, image: u32) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 48 48] /Group << /S /Transparency {group} >> \
             /Resources << /XObject << /I {image} 0 R >> >>"
        ),
        b"0 g q 10 0 0 10 4 4 cm /I Do Q",
    )
}

/// The sample in percent of the plate `plane` at the pixel (x, y); no such plate: 0.
fn percent(planes: &[Vec<u8>], plane: usize, (x, y): (usize, usize)) -> f64 {
    planes
        .get(plane)
        .map_or(0.0, |p| f64::from(p[y * 48 + x]) / 2.55)
}

/// T3. One sample of 1 / 10 pixel, off every pixel centre, at every site with code of its own: by
/// the centres nothing of it is there, by the greatest tint its pixel has the tint of the sample.
/// Catches a site that goes round the filter, a mask reduced the wrong way, and a `/Matte` left
/// to the pop of the group.
#[test]
fn a_lone_dot_is_there_at_every_site() {
    const DRAW: &str = "0 0 0 1 k q 10 0 0 10 4 4 cm /I Do Q";
    const IMAGE: &str = "/XObject << /I 5 0 R >>";
    const DARK: &str = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8";
    let gray = |dot: u8, rest: u8| lone("/DeviceGray", &[dot], &[rest], "");
    let under = |half: &str, mask: &str| {
        (
            format!("/G gs {half} 0 0 48 48 re f"),
            format!("/ExtGState << /G << /SMask << /Type /Mask {mask} /G 6 0 R >> >> >>"),
        )
    };
    let falling = "/TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>";
    let (light, light_page) = under("0 0 0 1 k", "/S /Luminosity");
    let (dark, dark_page) = under("0 0 0 1 k", &format!("/S /Luminosity {falling}"));
    let (alpha, alpha_page) = under("0 0 0 0.5 k", &format!("/S /Alpha {falling}"));
    let black = |key: &str| stream(&format!("{DARK} /ColorSpace /DeviceGray {key} 6 0 R"), &[0]);
    let glyph = stream("", b"10 0 0 0 10 10 d1 q 10 0 0 10 0 0 cm /I Do Q");
    let show = "0 0 0 1 k BT /F 1 Tf 24 24 Td (a) Tj ET BT /F 1 Tf 4 4 Td (a) Tj ET";
    let gray_group = || group_of("/CS /DeviceGray", 5);
    let rgb = lone("/DeviceRGB", &[0, 255, 255], &[255; 3], "");
    // (site, content, resources, objects, plate, percent)
    type Row<'a> = (&'a str, &'a str, &'a str, Vec<Vec<u8>>, usize, f64);
    let rows: Vec<Row<'_>> = vec![
        // One row of samples with its edges on pixel centres: gs puts it elsewhere, so by the
        // centre rule there is the record `image_centres`.
        (
            "stencil",
            "0 0 0 1 k q 10 0 0 10 4.5 3.5 cm /I Do Q",
            IMAGE,
            vec![stencil_of(1, false)],
            3,
            100.0,
        ),
        (
            "/Mask",
            DRAW,
            IMAGE,
            vec![black("/Mask"), lone_stencil(false)],
            3,
            100.0,
        ),
        (
            "/SMask",
            DRAW,
            IMAGE,
            vec![black("/SMask"), gray(255, 0)],
            3,
            100.0,
        ),
        (
            "/Matte",
            DRAW,
            IMAGE,
            vec![
                lone("/DeviceCMYK", &[0, 0, 0, 102], &[0; 4], "/SMask 6 0 R"),
                lone("/DeviceGray", &[128], &[255], "/Matte [0 0 0 0]"),
            ],
            3,
            80.0,
        ),
        (
            "luminosity",
            &light,
            &light_page,
            vec![gray(255, 0), gray_group()],
            3,
            100.0,
        ),
        (
            "luminosity, falling",
            &dark,
            &dark_page,
            vec![gray(0, 255), gray_group()],
            3,
            100.0,
        ),
        (
            "alpha, falling",
            &alpha,
            &alpha_page,
            vec![lone_stencil(true), gray_group()],
            3,
            50.0,
        ),
        // A dot without red alone: cyan by the conversion of the group.
        (
            "RGB group",
            "/F Do",
            "/XObject << /F 6 0 R >>",
            vec![rgb, group_of("/I true /CS /DeviceRGB", 5)],
            0,
            f64::NAN,
        ),
        (
            "cell",
            "/Pattern cs /P scn 0 0 48 48 re f",
            "/Pattern << /P 6 0 R >>",
            vec![gray(0, 255), tiling(48, DRAW)],
            3,
            100.0,
        ),
        (
            "pattern colour",
            "/Pattern cs /P scn q 10 0 0 10 4 4 cm /I Do Q",
            "/XObject << /I 5 0 R >> /Pattern << /P 6 0 R >>",
            vec![lone_stencil(false), tiling(6, "0 0 0 1 k 0 0 6 6 re f")],
            3,
            100.0,
        ),
        (
            "glyph",
            show,
            "/Font << /F 6 0 R >>",
            vec![lone_stencil(false), font(10, 7, IMAGE), glyph],
            3,
            100.0,
        ),
    ];
    // The image lies at (4, 4) of a page of 48 × 48, its dot 5.25 pixels right of and below its
    // top left corner.
    let dot = (9, 39);
    for (site, content, resources, objects, plane, expected) in rows {
        let pdf = page(content, resources, objects);
        let centres = |filter| {
            let rendered = render(&pdf, filter).expect("the page draws");
            let found = format!("{:?}", rendered.warnings).contains("10.7.4");
            (plate_samples(Ok(rendered)), found)
        };
        let (off, by_centres) = centres(ImageFilter::Off);
        let (greatest, by_greatest) = centres(ImageFilter::Greatest);
        assert_eq!(percent(&off, plane, dot), 0.0, "{site}: by the centres");
        let there = percent(&greatest, plane, dot);
        if expected.is_nan() {
            // The tint of the same colour in the same group, on all samples.
            let mut whole = pdf;
            whole.objects[0] = lone("/DeviceRGB", &[0, 255, 255], &[0, 255, 255], "");
            let whole = percent(&plates(&whole, ImageFilter::Off), plane, dot);
            assert!(whole > 20.0 && there == whole, "{site}: {there}, {whole}");
        } else {
            assert!(
                (there - expected).abs() < 1.0,
                "{site}: {there}, not {expected}"
            );
        }
        if site == "stencil" {
            assert!(
                by_centres && !by_greatest,
                "the record of the centre rule: {by_centres}, {by_greatest}"
            );
        }
        if site == "glyph" {
            assert_eq!(
                percent(&greatest, plane, (29, 19)),
                there,
                "the second glyph"
            );
        }
    }
}

/// T4. An ink of `below` percent under a paint of `above` in the same ink: where the paint covers
/// all of a pixel the result of its kind, where it covers half of it what lies below where that is
/// more. Catches a pixel painted in part that is replaced, each pop of a group, and a pixel of one
/// opacity that takes the paint twice since another pixel of the image has two.
#[test]
fn a_pixel_painted_in_part_keeps_what_is_below() {
    // 40 × 20 samples on 20 × 10 pixels at (4, 4); in the right half every other one is left out.
    let left_out = |i: usize| i % 40 >= 20 && i % 2 == 1;
    let keyed = |space: &str, value: u8| {
        let samples: Vec<u8> = (0..800)
            .map(|i| if left_out(i) { 7 } else { value })
            .collect();
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 40 /Height 20 /ColorSpace {space} \
                 /BitsPerComponent 8 /Mask [7 7]"
            ),
            &samples,
        )
    };
    let holes = || {
        let row = |x: usize| (0..8).fold(0, |b, k| b | (u8::from(left_out(x * 8 + k)) << (7 - k)));
        let rows: Vec<u8> = (0..20).flat_map(|_| (0..5).map(row)).collect();
        stream(
            "/Type /XObject /Subtype /Image /ImageMask true /Width 40 /Height 20 \
             /BitsPerComponent 1",
            &rows,
        )
    };
    // With `equal` one opacity in the left half and in the upper half.
    let soft = |value: u8, equal: bool| {
        let mask: Vec<u8> = (0..800)
            .map(|i| match equal && (i % 40 < 20 || i < 400) {
                true => 128,
                false => [64, 191][i % 2],
            })
            .collect();
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 /SMask 6 0 R",
                &[value],
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 40 /Height 20 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
                &mask,
            ),
        ]
    };
    const SPOT: &str = "[/Separation /Orange /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                        /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>]";
    const PUT: &str = "q 20 0 0 10 4 4 cm /I Do Q";
    let half = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 48 48] /Group << /S /Transparency \
         /CS /DeviceGray >>",
        b"0.5 g 0 0 48 48 re f",
    );
    let resources = format!(
        "/XObject << /I 5 0 R >> /ColorSpace << /S {SPOT} >> /ExtGState << /Screen << /BM /Screen \
         /OP true /op true /OPM 1 >> /Half << /ca 0.5 >> /Soft << /SMask << /Type /Mask \
         /S /Luminosity /G 6 0 R >> >> >>"
    );
    let plain = "/XObject << /I 5 0 R >>".to_string();
    let process = format!("0 0 0 0.6 k 0 0 48 48 re f {PUT}");
    let spot = "/S cs 0.6 scn 0 0 48 48 re f";
    // (path, content, resources, objects, plate, whole, in part)
    type Row = (
        &'static str,
        String,
        String,
        Vec<Vec<u8>>,
        usize,
        f64,
        Option<f64>,
    );
    let rows: Vec<Row> = vec![
        (
            "colour key",
            process.clone(),
            plain,
            vec![keyed("/DeviceGray", 204)],
            3,
            20.0,
            Some(60.0),
        ),
        (
            "colour key, compositor",
            process.clone(),
            resources.clone(),
            vec![keyed("/DeviceGray", 204), half.clone()],
            3,
            20.0,
            Some(60.0),
        ),
        (
            "colour key, overprint, Screen",
            format!("{spot} /Screen gs {PUT}"),
            resources.clone(),
            vec![keyed(SPOT, 51), half.clone()],
            4,
            12.0,
            Some(60.0),
        ),
        (
            "stencil, soft mask",
            format!("0 0 0 0.6 k 0 0 48 48 re f /Soft gs 0 0 0 0.2 k {PUT}"),
            resources.clone(),
            vec![holes(), half.clone()],
            3,
            40.0,
            Some(60.0),
        ),
        (
            "stencil, soft mask, overprint, Screen",
            format!("{spot} /Soft gs /Screen gs 0.2 scn {PUT}"),
            resources.clone(),
            vec![holes(), half],
            4,
            36.0,
            Some(60.0),
        ),
        (
            "/SMask",
            process.clone(),
            resources.clone(),
            soft(204, false),
            3,
            50.0,
            None,
        ),
        (
            "/SMask, equal in part",
            process.clone(),
            resources.clone(),
            soft(204, true),
            3,
            40.0,
            Some(50.0),
        ),
        (
            "/SMask, more ink",
            format!("0 0 0 0.2 k 0 0 48 48 re f {PUT}"),
            resources,
            soft(102, false),
            3,
            50.0,
            None,
        ),
    ];
    for (path, content, resources, objects, plane, whole, part) in rows {
        let plates = plates(&page(&content, &resources, objects), ImageFilter::Greatest);
        let near = |at, expected: f64| {
            let there = percent(&plates, plane, at);
            assert!(
                (there - expected).abs() < 1.0,
                "{path} {at:?}: {there}, not {expected}"
            );
        };
        near((8, 40), whole);
        near((18, 40), part.unwrap_or(whole));
        let above = part.filter(|_| !path.contains("equal"));
        near((18, 36), above.unwrap_or(whole));
        near((30, 40), if path.contains("more") { 20.0 } else { 60.0 });
    }
}

/// The opacity channel of a JPX image (`/SMaskInData 1`, ISO 32000-2, Table 87), 2 × 2 samples a
/// pixel, draws as the same image with the same opacity in an `/SMask`. Catches a least mask of
/// the channel that is missing or of other samples: it has a reading of its own.
#[test]
fn an_opacity_channel_is_reduced_as_a_soft_mask() {
    // Lossless, 8 × 6, the opacity min(40x + 5y, 255) (`tests/image_kinds.rs`, `jpx_opacity`).
    const CMYK: &[u8] = include_bytes!("fixtures/jpx_cmyk_alpha.jp2");
    let opacity: Vec<u8> = (0..48)
        .map(|i| (40 * (i % 8) + 5 * (i / 8)).min(255) as u8)
        .collect();
    let drawn = |key: &str| {
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ColorSpace /DeviceCMYK \
                 /BitsPerComponent 8 /Filter /JPXDecode {key}"
            ),
            CMYK,
        );
        let mask = stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 6 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &opacity,
        );
        let content = "0.6 0.6 0.6 0.6 k 0 0 48 48 re f q 4 0 0 3 4 4 cm /I Do Q";
        let page = page(content, "/XObject << /I 5 0 R >>", vec![image, mask]);
        plates(&page, ImageFilter::Greatest)
    };
    assert_eq!(drawn("/SMaskInData 1"), drawn("/SMask 6 0 R"));
}

/// T4. On a 1-bit device, as in gs, `/Interpolate` filters an image from 4 pixels a sample on and
/// no stencil mask, also on a page composed for transparency, which is rendered with a copy of the
/// options that has no `screen`. Catches the bound left out, the depth taken from the copy, and a
/// mask filtered or smoothed by the key.
#[test]
fn a_one_bit_device_filters_from_four_pixels_a_sample() {
    let draw = |object: Vec<u8>, side: f64, sign: &str, filter: ImageFilter| {
        let pdf = page(
            &format!("{sign} 0.3 g q {side} 0 0 {side} 2 2 cm /I Do Q"),
            "/XObject << /I 5 0 R >> /ExtGState << /H << /ca 0.5 >> >>",
            vec![object],
        );
        let mut pdf = pdf;
        if sign.is_empty() {
            pdf.resources = "/XObject << /I 5 0 R >>".into();
        }
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("the page").expect("the page reads");
        let mut options = Options::new(144);
        options.process = ifpdf_render::Process::Gray;
        let [gray, rgb, cmyk] = [
            &include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc")[..],
            include_bytes!("../../ifpdf-color/profiles/sRGB.icc"),
            include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC"),
        ]
        .map(Arc::<[u8]>::from);
        options.profiles = Profiles::new(gray.clone(), rgb, cmyk, gray);
        options.screen = true;
        options.bits = ifpdf_render::Bits::Sixteen;
        options.image_filter = filter;
        let rendered = ifpdf_render::render(&doc, &page, &options).expect("the page draws");
        format!("{:?}", rendered.plates)
    };
    for sign in ["", "/H gs"] {
        for (side, filtered) in [(39.5, false), (40.0, true)] {
            let [with, without] =
                [true, false].map(|on| draw(gray(20, on, ""), side, sign, ImageFilter::Document));
            assert_eq!(with != without, filtered, "{side} pt, {sign:?}");
        }
        let [document, off] = [ImageFilter::Document, ImageFilter::OffMasksSmoothed]
            .map(|filter| draw(stencil(8, true), 40.0, sign, filter));
        assert!(document == off, "the stencil mask, {sign:?}");
    }
}

/// T5, the page: an image 20 million px wide with the key is painted, by its samples, with the
/// note of the departure from gs. Catches a filter asked for by the size gs cuts the image to,
/// whose rectangle ends before the page.
#[test]
fn an_image_past_int32_is_painted_with_the_note() {
    let pdf = page(
        "q 20000000 0 0 48 -9999976 0 cm /I Do Q",
        "/XObject << /I 5 0 R >>",
        vec![stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 0x66, 0x66, 0],
        )],
    );
    let rendered = render(&pdf, ImageFilter::Document).expect("the page draws");
    let notes = format!("{:?}", rendered.warnings);
    assert!(notes.contains("pdf.by_standard"), "{notes}");
    let black = plate_samples(Ok(rendered))
        .pop()
        .expect("the plate of black");
    for (i, &value) in black.iter().enumerate() {
        let first = (i % 48 < 24) == (i / 48 < 24);
        assert_eq!(value, if first { 255 } else { 153 }, "pixel {i}");
    }
}

/// T7. Tiles of a step of 10.3 px drawn 10 px wide: the pixel that a tile loses at its right or
/// lower end is painted with its neighbour's colour in the tile by an image that `/Interpolate`
/// draws too, and by a window that holds no pixel of that neighbour. Catches the other end
/// repeated where the image is mirrored, and the column a window does not make.
#[test]
fn a_joint_of_tiles_repeats_the_last_filtered_pixel() {
    // Lines of pixels from `at` on as tiles of the ten lines `at..at + 10`, some with their last one
    // once more: the places of those.
    let joints = |lines: &[Vec<u8>], at: usize| {
        let (tile, mut v, mut found) = (&lines[at..at + 10], at, Vec::new());
        while v < lines.len() {
            if lines[v..].iter().zip(tile).all(|(a, b)| a == b) {
                v += 10;
            } else {
                assert_eq!(lines[v], tile[9], "line {v}");
                found.push(v);
                v += 1;
            }
        }
        found
    };
    for (name, put) in [
        ("upright", "10.3 0 0 10.3 0 0"),
        ("mirrored", "-10.3 0 0 -10.3 10.3 10.3"),
        ("turned", "0 10.3 10.3 0 0 0"),
    ] {
        let cell = stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 10.3 10.3] \
             /XStep 10.3 /YStep 10.3 /Resources << /XObject << /I 5 0 R >> /ExtGState << /G << \
             /ca 0.5 >> >> >>",
            format!("q {put} cm /I Do Q").as_bytes(),
        );
        let image = stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0x33, 0x99, 0xCC, 0x33],
        );
        let mut pdf = Pdf::new("0 0 100 100", "/Pattern cs /P scn 0 0 100 100 re f");
        pdf.resources = "/Pattern << /P 6 0 R >>".into();
        pdf.objects = vec![image, cell];
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("the page").expect("the page reads");
        let draw = |window: Option<ifpdf_render::Window>| {
            let mut options = Options::new(72);
            options.window = window;
            plate_samples(ifpdf_render::render(&doc, &page, &options))
                .pop()
                .expect("the plate of black")
        };
        let whole = draw(None);
        let bare = whole.iter().filter(|&&v| v == 0).count();
        assert_eq!(bare, 0, "{name}: bare pixels");
        let rows: Vec<Vec<u8>> = whole.chunks(100).map(<[u8]>::to_vec).collect();
        let columns: Vec<Vec<u8>> = (0..100)
            .map(|x| rows.iter().map(|row| row[x]).collect())
            .collect();
        // The first whole tile: at the left side, and 9 × 10.3 below the top at 7.3.
        let x = *joints(&columns, 0).first().expect("a joint in x");
        let y = *joints(&rows, 7).first().expect("a joint in y");
        let part = draw(Some(ifpdf_render::Window {
            x: x as i32,
            y: y as i32,
            width: 3,
            height: 3,
        }));
        let same: Vec<u8> = (0..9)
            .map(|i| whole[(y + i / 3) * 100 + x + i % 3])
            .collect();
        assert_eq!(part, same, "{name}: the window at the joint {x}, {y}");
    }
}
