//! [`Options::image_filter`], own relations, without gs: `Off` draws a file with `/Interpolate
//! true` as the file without the key; under it a reduction in a tiling pattern cell keeps the
//! sample values, which the gs mode averages without the key too and the default only with it; and
//! the sites where a stencil mask is not filtered by default. Pages of 48 × 48 pt at 72 ppi.
//!

mod common;

use std::collections::BTreeSet;

use common::{Pdf, open, stream};
use ifpdf_render::{Error, ImageFilter, Options, Rendered, Samples};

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
