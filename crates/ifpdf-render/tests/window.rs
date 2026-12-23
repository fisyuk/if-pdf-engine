//! Brief S1-177 P1, T1: a window of a page (W1). Every window is compared with the crop of the
//! whole-page render of the same options; both are computed here, and a pixel outside the page
//! raster is compared with the unpainted value of the same render.

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

mod common;

#[path = "text/bombfonts.rs"]
mod bombfonts;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{
    Bits, ColorKind, KeptDocument, KeptStats, Media, Options, Plane, Plates, Process, Profiles,
    Samples, Window,
};

/// W1: the refusals of a window — out of range, and with `page_space`, a fixed or fitted canvas,
/// `smooth_mask` or `screen` — are `render.options`; the same options without the window render.
#[test]
fn window_options() {
    let doc = open(&Pdf::new("0 0 20 10", "0 0 0 1 k 0 0 10 10 re f").bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let max = ifpdf_raster::MAX_SIDE;
    let window = |x: i32, y: i32, width: u32, height: u32| Window {
        x,
        y,
        width,
        height,
    };
    let refused = |options: &Options, why: &str| {
        let error = ifpdf_render::render(&doc, &page, options).expect_err(why);
        assert_eq!(error.code(), "render.options", "{why}: {error}");
    };
    let side = max as i32;
    for bad in [
        window(0, 0, 0, 5),
        window(0, 0, 5, 0),
        window(0, 0, max + 1, 5),
        window(0, 0, 5, max + 1),
        window(-side - 1, 0, 5, 5),
        window(0, -side - 1, 5, 5),
        window(side + 1, 0, 5, 5),
        window(0, side + 1, 5, 5),
    ] {
        let mut options = Options::new(72);
        options.window = Some(bad);
        refused(&options, &format!("{bad:?}"));
    }
    let good = window(-side, side, 5, 5);
    let mut options = Options::new(72);
    options.window = Some(good);
    ifpdf_render::render(&doc, &page, &options).expect("a window at the range edge");
    type Set = fn(&mut Options);
    let with: [(&str, Set); 5] = [
        ("page_space", |o| o.page_space = true),
        ("Media::Fixed", |o| {
            o.media = Media::Fixed {
                width: 20.0,
                height: 10.0,
            }
        }),
        ("Media::Fit", |o| {
            o.media = Media::Fit {
                width: 20.0,
                height: 10.0,
            }
        }),
        ("smooth_mask", |o| o.smooth_mask = true),
        ("screen", |o| {
            o.screen = true;
            o.bits = ifpdf_render::Bits::Sixteen;
        }),
    ];
    for (name, set) in with {
        let mut options = Options::new(72);
        set(&mut options);
        ifpdf_render::render(&doc, &page, &options)
            .unwrap_or_else(|e| panic!("{name} without a window: {e}"));
        options.window = Some(window(2, 2, 5, 5));
        refused(&options, name);
    }
}

/// The page of the families: 144 × 108 pt, at 100 ppi 200 × 150 pixels.
const MEDIA: &str = "0 0 144 108";
const PPI: u32 = 100;

/// Family 1: nonzero and even-odd curves, zero-width lines, a wide stroke with round joins,
/// dashes, a `W n` clip.
const FILLS: &str = "q 72 50 m 112 50 112 104 72 104 c 32 104 32 50 72 50 c W n \
    0 0.8 0.3 0 k 0 0 144 108 re f Q \
    0.1 0.6 0.2 0 k 10.3 8.7 m 60.2 95.1 l 120.5 12.4 l 30 70 140 40 30 20.6 c h f \
    0 0.5 0.9 0.1 k 20.4 20.2 m 130.7 90.3 l 130.2 20.9 l 20.1 89.6 l h f* \
    0 w 0 0 0 1 K 5.2 100.4 m 139.3 60.7 l S 0.5 0.1 37.8 106.5 m 38.1 0.3 l S \
    12 w 1 j 0.7 0 0 0.2 K 30.2 30.6 m 70.4 80.1 l 110.9 30.3 l S \
    2.3 w [7 3 2 3] 1.5 d 0.3 0.3 0 0 K 10.6 50.2 m 134.1 58.8 l 100.3 100.7 l S";

/// Family 3: the image draws (objects 5 to 10 of [`images_objects`]).
const IMAGES: &str = "q 21.02 2.2 -4.7 15.77 14.6 29.3 cm /Im1 Do Q \
    q 14.4 0 0 10.8 100.3 5.1 cm /Im2 Do Q \
    q 30.2 0 0 20.1 60.7 60.3 cm /Im3 Do Q \
    q 0.2 0.9 0 0 k 25.3 0 0 25.1 110.2 70.6 cm /Im4 Do Q \
    q 40.4 0 0 30.2 5.3 70.1 cm /Im5 Do Q";

const IMAGES_RESOURCES: &str =
    "/XObject << /Im1 5 0 R /Im2 6 0 R /Im3 7 0 R /Im4 8 0 R /Im5 9 0 R >>";

/// Objects 5 to 10: an RGB image 4 × 3 (scaled up by 7.3 and skewed), a gray image 60 × 45 drawn
/// into 20 × 15 pixels (scaled down by 3), an interpolated image, a stencil mask, an image with
/// `/SMask` (object 10).
fn images_objects() -> Vec<Vec<u8>> {
    let rgb: Vec<u8> = (0..36u32).map(|k| (k * 71 % 256) as u8).collect();
    let gray: Vec<u8> = (0..60 * 45u32)
        .map(|k| ((k % 60) * 4 + (k / 60) * 3) as u8)
        .collect();
    let mask: Vec<u8> = vec![0x3c, 0x7e, 0xe7, 0xc3, 0xc3, 0xe7, 0x7e, 0x3c];
    let smask: Vec<u8> = (0..16u32).map(|k| (k * 17) as u8).collect();
    vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 60 /Height 45 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &gray,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 255, 128, 0],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
             /BitsPerComponent 1",
            &mask,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /SMask 10 0 R",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &smask,
        ),
    ]
}

/// The font of the text tests (`f1-nobytecode.ttf`, a Liberation Sans subset) as `/F1`.
fn font_objects(first: usize) -> (String, Vec<Vec<u8>>) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/f1-nobytecode.ttf");
    let font = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    program_objects(first, &font)
}

/// [`font_objects`] of the TrueType program `font`.
fn program_objects(first: usize, font: &[u8]) -> (String, Vec<Vec<u8>>) {
    (
        format!(
            "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
             /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >> >>",
            first + 1
        ),
        vec![
            stream(&format!("/Length1 {}", font.len()), font),
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
                 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile2 {first} 0 R >>"
            )
            .into_bytes(),
        ],
    )
}

/// The families of T1: a name and the page.
fn family(name: &str) -> Pdf {
    match name {
        "fills" => Pdf::new(MEDIA, FILLS),
        "text" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "BT /F1 24 Tf 0 Tr 0.9 0.1 0 0 k 10.37 70.61 Td (Window) Tj ET \
                 BT /F1 30 Tf 1 Tr 1.3 w 0 0 0 1 K 8.53 35.29 Td (Tiles) Tj ET \
                 q BT /F1 40 Tf 7 Tr 60.41 10.77 Td (Cut) Tj ET \
                 0 0.8 0.4 0 k 0 0 144 108 re f Q",
            );
            let (resources, objects) = font_objects(5);
            pdf.resources = resources;
            pdf.objects = objects;
            pdf
        }
        // S1-233 P3: `fills`' page with text between its paths, a closed page.
        "text-closed" => {
            let show = |font: &str, at: &str| format!("BT /F1 24 Tf {font} {at} Td (Window) Tj ET");
            let content = format!(
                "{} {FILLS} {} 0.2 0.4 0 0 k 20.4 60.2 30.5 25.3 re f {} \
                 0 0.5 0.5 0 k 90.1 20.4 33.3 12.6 re f {}",
                show("0 0.9 0.3 0 k", "8.2 80.4"),
                show("0.7 0 0 0.2 k", "12.6 44.7"),
                show("1 Tr 0.8 w 0 0.2 1 0 K", "6.3 25.1"),
                show("0 Tr 0 0 0 0.8 k", "14.9 7.5"),
            );
            let mut pdf = Pdf::new(MEDIA, &content);
            (pdf.resources, pdf.objects) = font_objects(5);
            pdf
        }
        // S1-233 P3 (T1): text under the compositor: an opaque show over a transparent fill, one
        // `BT … ET` with a transparent and an opaque show, a show under a soft mask. The zigzag's
        // walk sets the peak of `Spent::memory` in every window: the compositor's end adds the
        // decisions on clips (`Device::bounds`) twice in a fresh render and once in a page hit.
        "text-composed" => {
            let zigzag: String = (0..3000)
                .map(|i| format!("{:.2} {} l ", 2.0 + f64::from(i) * 0.002, 2 + (i % 2) * 5))
                .collect();
            let mut pdf = Pdf::new(
                MEDIA,
                &format!(
                    "0 0 0 0.3 k 2 2 m {zigzag}h f q /A gs 0 0.6 0.9 0 k 5.5 5.5 133.3 97.4 re f Q \
                 0.9 0.1 0 0 k BT /F1 24 Tf 10.4 80.6 Td (Window) Tj ET \
                 q 0 0 0 1 k BT /F1 24 Tf /A gs 8.5 45.3 Td (Win) Tj \
                 /B gs 60.2 0 Td (Tile) Tj ET Q \
                 q /S gs 0 0.8 0.4 0 k BT /F1 24 Tf 20.3 10.2 Td (Mask) Tj ET Q"
                ),
            );
            let (fonts, objects) = font_objects(6);
            pdf.resources = format!(
                "/ExtGState << /A << /ca 0.5 >> /B << /ca 1 >> \
                 /S << /SMask << /S /Luminosity /G 5 0 R /BC [0.4] >> >> >> {fonts}"
            );
            pdf.objects = vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                b"0.9 g 15.2 5.5 40.3 50.4 re f",
            )];
            pdf.objects.extend(objects);
            pdf
        }
        "images" => {
            let mut pdf = Pdf::new(MEDIA, IMAGES);
            pdf.resources = IMAGES_RESOURCES.into();
            pdf.objects = images_objects();
            pdf
        }
        "shadings" => shadings(),
        "tiling" => tiling(),
        "tiling-groups" => tiling_groups(),
        "transparency" => transparency(),
        // S1-245: every sign is behind three references (`/ca`, `/SMaskInData`), beside the other
        // values with a note: a `/BM` array of a reference, a null key before `/OP`, a shading
        // pattern with a null ExtGState.
        "references" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "0 0.6 0.9 0 k 5.5 5.5 90.3 60.4 re f q /G gs 0.8 0 0.1 0 k 60.3 40.2 70.4 50.6 re f Q \
                 q /B gs 0.4 0 0 0 k 12.6 30.3 40.5 50.7 re f Q q /N gs 0 0 0 0.5 k 30 8 60 20 re f Q \
                 q 30 0 0 25 100.4 8.3 cm /X Do Q /Pattern cs /P scn 8.2 70.4 50.3 30.6 re f",
            );
            pdf.resources = "/ExtGState << /G << /ca 5 0 R >> /B << /BM [8 0 R] >> \
                /N << /LW null /OP true /op true >> >> /XObject << /X 9 0 R >> \
                /Pattern << /P << /PatternType 2 /ExtGState null /Shading << /ShadingType 2 \
                /ColorSpace /DeviceCMYK /Coords [0 0 60 0] /Extend [true true] /Function << \
                /FunctionType 2 /Domain [0 1] /C0 [0 1 0 0] /C1 [1 0 0 0] /N 1 >> >> >> >>"
                .into();
            pdf.objects = [&b"6 0 R"[..], b"7 0 R", b"0.5", b"/Multiply"]
                .map(<[u8]>::to_vec)
                .to_vec();
            pdf.objects.push(stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray /SMaskInData 5 0 R",
                &[0, 90, 140, 40],
            ));
            pdf
        }
        "spot" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "0 0 1 0 k 10.2 10.6 90.3 60.1 re f /CS0 cs 0.7 scn 40.4 30.3 90.2 60.7 re f \
                 /GS gs 0.6 0 0 0 k 60.6 20.2 70.1 70.4 re f /CS0 cs 0.4 scn \
                 5.5 50.5 60.3 50.2 re f",
            );
            pdf.resources = "/ColorSpace << /CS0 [/Separation /Spot1 /DeviceCMYK \
                 << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.5 1 0] /N 1 >>] >> \
                 /ExtGState << /GS << /OP true /op true /OPM 1 >> >>"
                .into();
            pdf
        }
        "rotate" => {
            let content = format!("q 0 1 -1 0 121 7 cm {FILLS} {IMAGES} Q");
            let mut pdf = Pdf::new("13 7 121 151", &content);
            pdf.page.push_str(" /CropBox [15 9 119 149] /Rotate 90");
            pdf.resources = IMAGES_RESOURCES.into();
            pdf.objects = images_objects();
            pdf
        }
        _ => unreachable!("{name}"),
    }
}

/// Family 4: shading types 1–7, each by `sh` in one cell of a 4 × 4 grid of 36 × 27 pt and as a
/// shading pattern in another; axial and radial with `/Extend`.
fn shadings() -> Pdf {
    let function = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >>";
    let tri: Vec<u8> = vec![0, 10, 10, 0, 0, 240, 30, 128, 0, 120, 240, 255];
    let lattice: Vec<u8> = vec![10, 10, 0, 240, 20, 90, 0, 230, 170, 250, 240, 255];
    let mut coons = vec![0u8];
    for (x, y) in [
        (0, 0),
        (0, 85),
        (30, 170),
        (0, 255),
        (85, 225),
        (170, 255),
        (255, 255),
        (225, 170),
        (255, 85),
        (255, 0),
        (170, 30),
        (85, 0),
    ] {
        coons.extend([x, y]);
    }
    let mut tensor = coons.clone();
    for (x, y) in [(85, 85), (85, 170), (170, 170), (170, 85)] {
        tensor.extend([x, y]);
    }
    coons.extend([0u8, 80, 160, 255]);
    tensor.extend([255u8, 160, 80, 0]);
    let mesh = "/ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8";
    let decode = "/Decode [0 36 0 27 0 1]";
    let objects = vec![
        // 5: function-based.
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
           /Matrix [36 0 0 27 0 0] /Function 12 0 R >>"
            .to_vec(),
        // 6: axial, extended both ways.
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [10.3 5.1 25.7 20.2] \
             /Extend [true true] /Function {function} >>"
        )
        .into_bytes(),
        // 7: radial, extended at the start.
        format!(
            "<< /ShadingType 3 /ColorSpace /DeviceCMYK /Coords [12.1 10.3 2.2 20.4 14.6 11.7] \
             /Extend [true false] /Function {function} >>"
        )
        .into_bytes(),
        // 8: free-form triangles.
        stream(
            &format!("/ShadingType 4 {mesh} /BitsPerFlag 8 {decode}"),
            &tri,
        ),
        // 9: lattice.
        stream(
            &format!("/ShadingType 5 {mesh} /VerticesPerRow 2 {decode}"),
            &lattice,
        ),
        // 10: Coons.
        stream(
            &format!("/ShadingType 6 {mesh} /BitsPerFlag 8 {decode}"),
            &coons,
        ),
        // 11: tensor.
        stream(
            &format!("/ShadingType 7 {mesh} /BitsPerFlag 8 {decode}"),
            &tensor,
        ),
        // 12: the function of shading 5.
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch pop dup 1 exch sub 0 0 }",
        ),
    ];
    let mut content = String::new();
    let mut shading = String::new();
    let mut patterns = String::new();
    for k in 0..7 {
        let (sx, sy) = ((k % 4) as f64 * 36.0, (k / 4) as f64 * 27.0);
        let (px, py) = (((k + 8) % 4) as f64 * 36.0, ((k + 8) / 4) as f64 * 27.0);
        shading.push_str(&format!("/Sh{k} {} 0 R ", k + 5));
        patterns.push_str(&format!(
            "/P{k} << /PatternType 2 /Shading {} 0 R /Matrix [1 0 0 1 {px} {py}] >> ",
            k + 5
        ));
        content.push_str(&format!(
            "q {sx} {sy} 36 27 re W n 1 0 0 1 {sx} {sy} cm /Sh{k} sh Q \
             q /Pattern cs /P{k} scn {} {} 34.3 25.6 re f Q ",
            px + 0.6,
            py + 0.7
        ));
    }
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = format!("/Shading << {shading}>> /Pattern << {patterns}>>");
    pdf.objects = objects;
    pdf
}

/// Family 5: tiling patterns — coloured, uncoloured, a shading cell, a skewed lattice.
fn tiling() -> Pdf {
    let mut pdf = Pdf::new(
        MEDIA,
        "/Pattern cs /T1 scn 3.3 4.1 66.2 48.7 re f \
         /Cs cs 0.2 0.7 0 0 /T2 scn 74.6 4.4 66.1 48.3 re f \
         /Pattern cs /T3 scn 3.7 56.2 66.4 48.9 re f \
         /Pattern cs /T4 scn 74.2 56.6 66.3 48.1 re f",
    );
    pdf.resources = "/ColorSpace << /Cs [/Pattern /DeviceCMYK] >> \
        /Pattern << /T1 5 0 R /T2 6 0 R /T3 7 0 R /T4 8 0 R >>"
        .into();
    pdf.objects = vec![
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 7] /XStep 9.3 /YStep 7.6 \
             /Resources << >>",
            b"0 0.9 0.2 0 k 1 1 5 4 re f 0 0 0 1 K 0.7 w 0 0 m 9 7 l S",
        ),
        stream(
            "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 8 8] /XStep 8.4 /YStep 6.9 \
             /Resources << >>",
            b"4 1 m 7 7 l 1 7 l h f",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 12 10] /XStep 12 /YStep 10 \
             /Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceCMYK \
             /Coords [0 0 12 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0.9 0.4 0 0] /N 1 >> >> >> >>",
            b"0 0 12 10 re W n /S sh",
        ),
        stream(
            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 \
             /Matrix [1.3 0.5 -0.6 1.1 2.2 1.7] /Resources << >>",
            b"0.5 0 0.8 0 k 0.5 0.5 3 2 re f",
        ),
    ];
    pdf
}

/// S1-242: tiling patterns whose cells open groups of their own: a group form, a soft mask set in
/// the cell, `B` at `ca` 0.5 with an image with `/SMask`, the group form on a turned lattice in a
/// cell of another cell.
fn tiling_groups() -> Pdf {
    let mut pdf = Pdf::new(
        MEDIA,
        "/Pattern cs /T1 scn 3.3 4.1 66.2 48.7 re f /T2 scn 74.6 4.4 66.1 48.3 re f \
         /T3 scn 3.7 56.2 66.4 48.9 re f /T4 scn 74.2 56.6 35.3 30.1 re f",
    );
    pdf.resources = "/Pattern << /T1 5 0 R /T2 6 0 R /T3 7 0 R /T4 8 0 R >> ".into();
    let cell = |size: &str, rest: &str, content: &str| {
        stream(
            &format!(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {size} {size}] \
                 /XStep {size} /YStep {size} {rest}"
            ),
            content.as_bytes(),
        )
    };
    pdf.objects = vec![
        cell("9", "/Resources << /XObject << /F 9 0 R >> >>", "/F Do"),
        cell(
            "11",
            "/Resources << /ExtGState << /M << /SMask << /S /Luminosity /G 10 0 R >> >> >> >>",
            "/M gs 0 0 0 1 k 1 1 9 9 re f",
        ),
        cell(
            "13",
            "/Resources << /ExtGState << /H << /ca 0.5 /CA 0.5 >> >> /XObject << /I 11 0 R >> >>",
            "q 5 0 0 5 1 7 cm /I Do Q /H gs 0 0.9 0.2 0 k 0 0 0 1 K 2 w 3 3 7 7 re B",
        ),
        cell(
            "17",
            "/Resources << /Pattern << /Q 13 0 R >> >>",
            "/Pattern cs /Q scn 0 0 15 15 re f",
        ),
        // 9: the group form.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Group << /S /Transparency /I true >>",
            b"0.9 0.2 0 0 k 1 1 5 6 re f 0 0.8 0.3 0 k 3 4 5 4 re f",
        ),
        // 10: the luminosity mask.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 11 11] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"1 g 1 1 5 9 re f 0.4 g 6 1 4 9 re f",
        ),
        // 11, 12: the image and its mask.
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray /SMask 12 0 R",
            &[0, 90, 140, 40],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray",
            &[255, 90, 140, 255],
        ),
        // 13: the pattern of the cell of `/T4`.
        cell(
            "9",
            "/Matrix [0.9 0.3 -0.3 0.9 1 0] /Resources << /XObject << /F 9 0 R >> >>",
            "/F Do",
        ),
    ];
    pdf
}

/// Family 6: a page group, `/BM /Multiply`, a knockout group, a luminosity soft mask with `/BC`,
/// an isolated group, `ca 0.5`.
fn transparency() -> Pdf {
    let mut pdf = Pdf::new(
        MEDIA,
        "0 0.6 0.9 0 k 5.5 5.5 133.3 97.4 re f \
         /M gs 0.8 0 0.1 0 k 20.3 10.2 60.4 50.6 re f \
         /A gs 0 0 0 0.7 k 60.1 40.3 70.6 50.2 re f \
         q /S gs /Fk Do Q q 1 0 0 1 70.3 5.6 cm /Fi Do Q",
    );
    pdf.page
        .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
    pdf.resources = "/ExtGState << /M << /BM /Multiply >> /A << /ca 0.5 >> \
        /S << /SMask << /S /Luminosity /G 7 0 R /BC [0.4] >> >> >> \
        /XObject << /Fk 5 0 R /Fi 6 0 R >>"
        .into();
    pdf.objects = vec![
        // 5: a knockout group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /K true >> /Resources << /ExtGState << \
             /H << /ca 0.6 >> >> >>",
            b"/H gs 0.9 0 0 0 k 10.2 50.3 50.6 40.1 re f 0 0.9 0 0 k 30.7 60.6 50.2 40.3 re f",
        ),
        // 6: an isolated group with a Multiply fill.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 60 60] \
             /Group << /S /Transparency /I true >> /Resources << /ExtGState << \
             /B << /BM /Multiply /ca 0.8 >> >> >>",
            b"0 0.4 0 0.2 k 2.3 2.4 40.1 30.6 re f /B gs 0.5 0 0.6 0 k 15.6 12.2 40.3 40.4 re f",
        ),
        // 7: the luminosity mask: a gray ramp in a part of the page.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /CS /DeviceGray >>",
            b"0.9 g 15.2 45.5 40.3 50.4 re f 0.2 g 35.6 55.3 30.7 30.2 re f",
        ),
    ];
    pdf
}

/// A configuration of T1: its name, the options and whether it renders by `render_rows`.
struct Config {
    name: &'static str,
    options: Options,
    rows: bool,
}

/// C0–C4 of T1; C5 streams a pass's bands to the receiver band by band, in one pass (brief
/// S1-234 P1, D1 (b)).
fn configs() -> Vec<Config> {
    let base = Options::new(PPI);
    let mut c1 = base.clone();
    c1.bits = Bits::Sixteen;
    let mut c2 = base.clone();
    c2.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(SRGB),
    );
    c2.process = Process::Rgb;
    c2.alpha = true;
    let mut c3 = base.clone();
    c3.threads = 4;
    c3.band_rows = 7;
    let mut c4 = base.clone();
    c4.pass_rows = 5;
    let mut c5 = base.clone();
    c5.threads = 4;
    c5.band_rows = 2;
    c5.stream_bands = true;
    vec![
        Config {
            name: "C0",
            options: base,
            rows: false,
        },
        Config {
            name: "C1",
            options: c1,
            rows: false,
        },
        Config {
            name: "C2",
            options: c2,
            rows: false,
        },
        Config {
            name: "C3",
            options: c3,
            rows: false,
        },
        Config {
            name: "C4",
            options: c4,
            rows: true,
        },
        Config {
            name: "C5",
            options: c5,
            rows: true,
        },
    ]
}

/// The plates of a render: [`ifpdf_render::render`], or the rows of
/// [`ifpdf_render::render_rows`] joined in the order the receiver gets them.
fn plates(doc: &ifpdf_model::Document, options: &Options, rows: bool) -> Plates {
    outcome(doc, options, rows).1
}

/// A render's whole `Rendered` as text (with `Spent::memory`; for `rows`, the last pass's) and its
/// plates as [`plates`] gives them.
fn outcome(doc: &ifpdf_model::Document, options: &Options, rows: bool) -> (String, Plates) {
    let page = doc.page(1).expect("page 1").expect("page");
    if !rows {
        let rendered =
            ifpdf_render::render(doc, &page, options).unwrap_or_else(|e| panic!("render: {e}"));
        return (format!("{rendered:?}"), rendered.plates);
    }
    let mut joined: Option<Plates> = None;
    let mut next = 0u32;
    let mut calls = 0u32;
    let rendered = ifpdf_render::render_rows(doc, &page, options, &mut |y0, part| {
        assert_eq!(y0, next, "the receiver's rows follow on");
        next += part.height;
        calls += 1;
        let append = |a: &mut Samples, b: Samples| match (a, b) {
            (Samples::U8(a), Samples::U8(b)) => a.extend(b),
            (Samples::U16(a), Samples::U16(b)) => a.extend(b),
            _ => panic!("bit depths of the passes differ"),
        };
        match joined.as_mut() {
            None => joined = Some(part),
            Some(all) => {
                all.height += part.height;
                for (plane, more) in all.planes.iter_mut().zip(part.planes) {
                    assert_eq!(plane.name, more.name);
                    append(&mut plane.samples, more.samples);
                }
                match (&mut all.shared, part.shared) {
                    (Some(a), Some(b)) => append(a, b),
                    (None, None) => {}
                    _ => panic!("the shared buffer of the passes differs"),
                }
            }
        }
        Ok(())
    })
    .unwrap_or_else(|e| panic!("render_rows: {e}"));
    let mut joined = joined.expect("rows");
    assert_eq!(
        next, rendered.plates.height,
        "all rows reached the receiver"
    );
    // C5 (brief S1-234 P1): a fresh window of more than two rows comes in more calls than its
    // passes, band by band.
    if options.stream_bands
        && options.kept.is_none()
        && let Some(window) = options.window
        && window.height > 2
    {
        let passes = match options.pass_rows {
            0 => 1,
            rows => window.height.div_ceil(rows),
        };
        assert!(
            calls > passes,
            "{window:?}: {calls} calls for {passes} passes"
        );
    }
    joined.height = next;
    (format!("{rendered:?}"), joined)
}

/// The crop of `whole` by `window`: a pixel past the page raster is the plate's `unpainted`
/// value by plate name (0 for a plate the blank page lacks).
fn crop(whole: &Plates, window: &Window, unpainted: &[(Vec<u8>, u16)]) -> Plates {
    let (w, h) = (whole.width as i64, whole.height as i64);
    let pick = |samples: &Samples, fill: u16| -> Samples {
        let at = |i: u32, j: u32| -> Option<usize> {
            let (x, y) = (
                i64::from(window.x) + i64::from(i),
                i64::from(window.y) + i64::from(j),
            );
            (x >= 0 && y >= 0 && x < w && y < h).then(|| (y * w + x) as usize)
        };
        let cells = (0..window.height).flat_map(|j| (0..window.width).map(move |i| (i, j)));
        match samples {
            Samples::U8(v) => Samples::U8(
                cells
                    .map(|(i, j)| at(i, j).map_or(fill as u8, |k| v[k]))
                    .collect(),
            ),
            Samples::U16(v) => Samples::U16(
                cells
                    .map(|(i, j)| at(i, j).map_or(fill, |k| v[k]))
                    .collect(),
            ),
        }
    };
    Plates {
        width: window.width,
        height: window.height,
        bits: whole.bits,
        planes: whole
            .planes
            .iter()
            .map(|plane| Plane {
                name: plane.name.clone(),
                samples: pick(
                    &plane.samples,
                    unpainted
                        .iter()
                        .find(|(name, _)| name.as_slice() == plane.name.as_bytes())
                        .map_or(0, |(_, v)| *v),
                ),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: whole.capacity,
        free: whole.free,
        shared: whole.shared.as_ref().map(|s| pick(s, 0)),
    }
}

/// The first difference of two plate sets, for a short message.
fn first_difference(got: &Plates, want: &Plates) -> Option<String> {
    if (got.width, got.height, got.bits) != (want.width, want.height, want.bits) {
        return Some(format!(
            "size {}×{} {:?}, want {}×{} {:?}",
            got.width, got.height, got.bits, want.width, want.height, want.bits
        ));
    }
    let names = |p: &Plates| -> Vec<_> {
        p.planes
            .iter()
            .map(|plane| (plane.name.clone(), plane.equivalent))
            .collect()
    };
    if names(got) != names(want) {
        return Some(format!("plates {:?}, want {:?}", names(got), names(want)));
    }
    let samples = |s: &Samples| -> Vec<u16> {
        match s {
            Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
            Samples::U16(v) => v.clone(),
        }
    };
    let mut pairs: Vec<(String, Samples, Samples)> = got
        .planes
        .iter()
        .zip(&want.planes)
        .map(|(a, b)| {
            (
                format!("{:?}", a.name),
                a.samples.clone(),
                b.samples.clone(),
            )
        })
        .collect();
    match (&got.shared, &want.shared) {
        (Some(a), Some(b)) => pairs.push(("shared".into(), a.clone(), b.clone())),
        (None, None) => {}
        _ => return Some("the shared buffer differs".into()),
    }
    for (name, a, b) in pairs {
        let (a, b) = (samples(&a), samples(&b));
        if a.len() != b.len() {
            return Some(format!("{name}: {} samples, want {}", a.len(), b.len()));
        }
        if let Some(k) = (0..a.len()).find(|&k| a[k] != b[k]) {
            let n = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            return Some(format!(
                "{name}: pixel ({}, {}) {} want {}, {n} samples differ",
                k % got.width as usize,
                k / got.width as usize,
                a[k],
                b[k]
            ));
        }
    }
    None
}

/// The windows of T1 on a W × H raster: the 4 × 4 partition cut at columns 0, 37, 38, 101, W and
/// rows 0, 23, 24, 90, H (16 tiles, row by row), then the three that cross the page edges.
fn windows(width: u32, height: u32) -> Vec<Window> {
    let cols = [0, 37, 38, 101, width];
    let rows = [0, 23, 24, 90, height];
    let mut out = Vec::new();
    for j in 0..4 {
        for i in 0..4 {
            out.push(Window {
                x: cols[i] as i32,
                y: rows[j] as i32,
                width: cols[i + 1] - cols[i],
                height: rows[j + 1] - rows[j],
            });
        }
    }
    let (w, h) = (width as i32, height as i32);
    out.push(Window {
        x: -7,
        y: -5,
        width: 40,
        height: 30,
    });
    out.push(Window {
        x: w - 20,
        y: h - 10,
        width: 50,
        height: 40,
    });
    out.push(Window {
        x: w + 3,
        y: 2,
        width: 5,
        height: 5,
    });
    out
}

/// T1 for one family: every configuration, each window equal to the crop of its whole page.
fn check_family(name: &str) {
    check_family_in(name, &["C0", "C1", "C2", "C3", "C4", "C5"]);
}

/// [`check_family`] in the configurations `names` of [`configs`].
fn check_family_in(name: &str, names: &[&str]) {
    let pdf = family(name);
    let doc = Arc::new(open(&pdf.bytes()));
    let blank = open(
        &Pdf {
            content: Vec::new(),
            ..pdf.clone()
        }
        .bytes(),
    );
    for config in configs().into_iter().filter(|c| names.contains(&c.name)) {
        let whole = plates(&doc, &config.options, config.rows);
        let empty = plates(&blank, &config.options, config.rows);
        let unpainted: Vec<(Vec<u8>, u16)> = empty
            .planes
            .iter()
            .map(|plane| {
                let v = match &plane.samples {
                    Samples::U8(v) => u16::from(v[0]),
                    Samples::U16(v) => v[0],
                };
                (plane.name.as_bytes().to_vec(), v)
            })
            .collect();
        let all = windows(whole.width, whole.height);
        let chosen: Vec<&Window> = if config.name == "C0" {
            all.iter().collect()
        } else {
            // The three crossing windows and the tiles (1, 1) and (2, 2).
            [16, 17, 18, 5, 10].iter().map(|&k| &all[k]).collect()
        };
        // L1 (brief S1-178 P2): every window again through one store, the first one cold, equals
        // its fresh render field by field; then the whole page.
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let through = |options: &Options| {
            let mut options = options.clone();
            options.kept = Some(kept.clone());
            options
        };
        let first = chosen.first().copied().copied();
        let mut rough = 0;
        for (k, window) in chosen.into_iter().enumerate() {
            let mut options = config.options.clone();
            options.window = Some(*window);
            let (fresh, got) = outcome(&doc, &options, config.rows);
            let want = crop(&whole, window, &unpainted);
            if let Some(diff) = first_difference(&got, &want) {
                panic!("{name} {} {window:?}: {diff}", config.name);
            }
            rough += rough_differs(&doc, &options, config.rows, &want);
            let before = kept.stats();
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            assert_eq!(served, fresh, "{name} {} {window:?}: kept", config.name);
            // S1-291 (the T1 change of brief S1-215 P4 (C) again): after the first window of the
            // level, each window through the store is served by exactly one of the page record
            // (S1-276 D4: put by an earlier window that culled and cut nothing, with a held area
            // inside its own) and the prepared page. C4 is outside: its windows of more than five
            // rows take several passes, and `run` puts only from a render in one pass.
            let after = kept.stats();
            if config.name != "C4" && k > 0 {
                let gained = (after.page_hits - before.page_hits)
                    + (after.prepared_hits - before.prepared_hits);
                assert_eq!(gained, 1, "{name} {} {window:?}: {after:?}", config.name);
            }
            assert!(
                after.page_hits - before.page_hits <= 1,
                "{name} {} {window:?}: {after:?}",
                config.name
            );
        }
        check_rough(&format!("{name} {}", config.name), rough);
        // No window is rendered again.
        let stats = kept.stats();
        assert_eq!(stats.redone, 0, "{name} {}: {stats:?}", config.name);
        // A window at another level is not served by the prepared page of this one.
        if config.name != "C4"
            && let Some(window) = first
        {
            let mut options = config.options.clone();
            options.ppi = 2 * PPI;
            options.window = Some(window);
            let before = kept.stats().prepared_hits;
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            let (fresh, _) = outcome(&doc, &options, config.rows);
            assert_eq!(
                served, fresh,
                "{name} {} {window:?}: other level",
                config.name
            );
            let stats = kept.stats();
            assert_eq!(
                stats.prepared_hits, before,
                "{name} {}: {stats:?}",
                config.name
            );
        }
        let (fresh, _) = outcome(&doc, &config.options, config.rows);
        let (served, _) = outcome(&doc, &through(&config.options), config.rows);
        assert_eq!(served, fresh, "{name} {}: the whole page kept", config.name);
        // C4's windows of one to five rows take one pass, the others several (L3): no record.
        // A window that culls or cuts keeps a record for its own held area only, and one that
        // does neither a record serving windows that hold its own (S1-276 D4; the uncut key is
        // shared, so a later window's put replaces it): the first chosen window rendered twice
        // more through the store is a page hit the second time.
        if config.name != "C4"
            && let Some(window) = first
        {
            let mut options = config.options.clone();
            options.window = Some(window);
            outcome(&doc, &through(&options), config.rows);
            let before = kept.stats().page_hits;
            let (served, _) = outcome(&doc, &through(&options), config.rows);
            let (fresh, _) = outcome(&doc, &options, config.rows);
            assert_eq!(
                served, fresh,
                "{name} {} {window:?}: kept again",
                config.name
            );
            let stats = kept.stats();
            assert_eq!(
                stats.page_hits,
                before + 1,
                "{name} {}: {stats:?}",
                config.name
            );
        }
    }
}

#[test]
fn window_fills() {
    check_family("fills");
}

#[test]
fn window_text() {
    check_family("text");
}

/// S1-233 P3 (J): text on a closed page (no compositor: C0 alone).
#[test]
fn window_text_closed() {
    check_family_in("text-closed", &["C0"]);
}

/// S1-233 P3 (T1): text under the compositor, outlines (C0, the 16-bit stack C1) and bitmaps (C2).
#[test]
fn window_text_composed() {
    check_family_in("text-composed", &["C0", "C1", "C2"]);
}

#[test]
fn window_images() {
    check_family("images");
}

#[test]
fn window_shadings() {
    check_family("shadings");
}

#[test]
fn window_tiling() {
    check_family("tiling");
}

#[test]
fn window_tiling_groups() {
    check_family("tiling-groups");
}

#[test]
fn window_transparency() {
    check_family("transparency");
}

/// S1-245: the plates, the notes and `Spent` of a page of values by references are the fresh
/// render's in a served window, by the page record and by the prepared page.
#[test]
fn window_references() {
    check_family_in("references", &["C0", "C3"]);
}

#[test]
fn window_spot() {
    check_family("spot");
}

#[test]
fn window_rotate() {
    check_family("rotate");
}

/// W1: a `MAX_SIDE` × `MAX_SIDE` window at the default limits is refused by a limit before any
/// window-sized buffer (a window-sized allocation before the check would be a bomb), by the
/// render and by the streaming render.
#[test]
fn huge_window_refused() {
    let doc = open(&Pdf::new("0 0 20 10", "0 0 0 1 k 0 0 10 10 re f").bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let max = ifpdf_raster::MAX_SIDE;
    let mut options = Options::new(72);
    options.window = Some(Window {
        x: 0,
        y: 0,
        width: max,
        height: max,
    });
    let error = ifpdf_render::render(&doc, &page, &options).expect_err("a huge window");
    assert_eq!(error.code(), "render.limit", "{error}");
    let mut rows = 0u64;
    let error = ifpdf_render::render_rows(&doc, &page, &options, &mut |_, part| {
        rows += u64::from(part.height);
        Ok(())
    })
    .expect_err("a huge window by rows");
    assert_eq!(error.code(), "render.limit", "{error}");
    assert_eq!(rows, 0, "no rows before the refusal");
    // A 1000 × 1000 window crossing the page's top edge at `limits.memory` = 1 MiB (diff review
    // P1, finding 1): its padding past the page is memory too. The render holds the window's
    // plates (4 MB of CMYK) and is refused by `memory`; the streaming render sends every part,
    // the padding included, within the limit.
    options.limits.memory = 1 << 20;
    options.window = Some(Window {
        x: -490,
        y: -500,
        width: 1000,
        height: 1000,
    });
    let error = ifpdf_render::render(&doc, &page, &options).expect_err("a window over memory");
    assert!(
        matches!(error, ifpdf_render::Error::Limit { what: "memory", .. }),
        "{error}"
    );
    let memory = options.limits.memory;
    let mut rows = 0u32;
    ifpdf_render::render_rows(&doc, &page, &options, &mut |_, part| {
        let bytes: u64 = part
            .planes
            .iter()
            .map(|plane| match &plane.samples {
                Samples::U8(v) => v.len() as u64,
                Samples::U16(v) => 2 * v.len() as u64,
            })
            .sum();
        assert!(bytes <= memory, "a part of {} rows: {bytes} B", part.height);
        rows += part.height;
        Ok(())
    })
    .unwrap_or_else(|e| panic!("render_rows: {e}"));
    assert_eq!(rows, 1000, "every window row reached the receiver");
}

/// The samples of an unpainted pixel per plate: those of a page without content.
fn unpainted_of(pdf: &Pdf, options: &Options) -> Vec<(Vec<u8>, u16)> {
    let blank = open(
        &Pdf {
            content: Vec::new(),
            ..pdf.clone()
        }
        .bytes(),
    );
    plates(&blank, options, false)
        .planes
        .iter()
        .map(|plane| {
            let v = match &plane.samples {
                Samples::U8(v) => u16::from(v[0]),
                Samples::U16(v) => v[0],
            };
            (plane.name.as_bytes().to_vec(), v)
        })
        .collect()
}

/// T1 of brief S1-207 P1: on C0 and C2 the window's warnings, repairs and skipped kinds equal the
/// page's, and its plates the page's crop. `want`: a text the page's notes hold on C0.
fn check_notes(name: &str, pdf: &Pdf, window: Window, want: &str) {
    check_notes_in(name, pdf, window, want, false);
}

/// [`check_notes`] with the 'draft' `draft` on C0 and C2 (T3 (b) of brief S1-230 P1: outside the
/// draft a shading's function fault refuses the render).
fn check_notes_in(name: &str, pdf: &Pdf, window: Window, want: &str, draft: bool) {
    check_notes_ref(name, (pdf, pdf), window, want, (draft, &["C0", "C2"]));
}

/// T-r0 of S1-276: [`check_notes_in`] against the reference page `reference`, the page less what
/// the window does not process (D0), on the configurations `names`: the window's records over the
/// page equal the same window's records over the reference; the page holds `want` on C0, and the
/// window's plates equal the crop of the page's.
fn check_notes_ref(
    name: &str,
    (pdf, reference): (&Pdf, &Pdf),
    window: Window,
    want: &str,
    (draft, names): (bool, &[&str]),
) {
    let doc = open(&pdf.bytes());
    let referred = open(&reference.bytes());
    let notes = |doc: &ifpdf_model::Document, options: &Options, rows: bool| {
        let page = doc.page(1).expect("page 1").expect("page");
        let r = if rows {
            ifpdf_render::render_rows(doc, &page, options, &mut |_, _| Ok(()))
        } else {
            ifpdf_render::render(doc, &page, options)
        }
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        format!(
            "{:?}\n{:?}\n{:?}\n{:?}",
            r.warnings, r.repairs, r.skipped, r.omitted
        )
    };
    for mut config in configs().into_iter().filter(|c| names.contains(&c.name)) {
        config.options.draft = draft;
        if config.name == "C0" {
            let whole = notes(&doc, &config.options, false);
            assert!(
                whole.contains(want),
                "{name}: the page holds no {want:?}: {whole}"
            );
        }
        let whole = plates(&doc, &config.options, config.rows);
        let mut options = config.options.clone();
        options.window = Some(window);
        assert_eq!(
            notes(&doc, &options, config.rows),
            notes(&referred, &options, config.rows),
            "{name} {}: notes",
            config.name
        );
        let got = plates(&doc, &options, config.rows);
        let want = crop(&whole, &window, &unpainted_of(pdf, &config.options));
        if let Some(diff) = first_difference(&got, &want) {
            panic!("{name} {} {window:?}: {diff}", config.name);
        }
        let rough = rough_differs(&doc, &options, config.rows, &want);
        check_rough(&format!("{name} {}", config.name), rough);
    }
}

/// T-c1 of S1-276: an object in its own `ICCBased` space with an unreadable profile (a record of
/// its own), first wholly outside [`NOTES_WINDOW`] (`outside`: the window holds the bare page's
/// records), then with only its margin inside the window (`margin`: the page's records), on C0
/// and C4.
fn check_cull(name: &str, (outside, margin): (&str, &str), resources: &str, objects: &[Vec<u8>]) {
    let bare = notes_page("", resources, objects.to_vec());
    let whole = |pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let r = ifpdf_render::render(&doc, &page, &Options::new(PPI))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.omitted)
    };
    for (place, content) in [("outside", outside), ("margin", margin)] {
        let pdf = notes_page(content, resources, objects.to_vec());
        let label = format!("{name}, {place}");
        assert_ne!(
            whole(&pdf),
            whole(&bare),
            "{label}: the object adds no record"
        );
        let reference = if place == "outside" { &bare } else { &pdf };
        check_notes_ref(
            &label,
            (&pdf, reference),
            NOTES_WINDOW,
            "",
            (false, &["C0", "C4"]),
        );
    }
}

/// The objects of a T-c1 case: the unreadable profile (object 5) of the space `/CS0`, then
/// `more` from object 6.
fn cull_objects(more: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![stream("/N 3 /Alternate /DeviceRGB", b"not a profile")];
    objects.extend(more);
    objects
}

/// The resources of a T-c1 case besides `more`.
fn cull_resources(more: &str) -> String {
    format!("/ColorSpace << /CS0 [/ICCBased 5 0 R] >> {more}")
}

/// T-s1 of S1-276, the store with culls (D4): a fill in its own `ICCBased` space with an
/// unreadable profile at page pixels 175–194 × 62–88 and the split image (28–167 × 53–122) of
/// [`image_notes_gray`], nothing else. Window A (20–198 × 10–139) holds both whole; window B
/// (26–169 × 20–129) lies inside A, holds the image whole and misses the fill's box (from column
/// 173) by its columns alone, the fill's rows inside its own, which are at least half the page's
/// (no path is cut). Through one store per sequence, each render against its fresh render, and
/// the store's page hits, on the options of S1-207's store cases: (i) A, then B; (ii) B, then A; (iii) the whole page, then B; (iv) A,
/// then the whole page.
#[test]
fn cull_store() {
    let content = format!("/CS0 cs 0.2 0.5 0.7 scn 126 45 14 18 re f {SPLIT_DRAW}");
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = cull_resources("/XObject << /Im 6 0 R >>");
    pdf.objects = cull_objects(vec![split_image("/DeviceGray", "", &[255], &[128])]);
    let doc = Arc::new(open(&pdf.bytes()));
    let a = Window {
        x: 20,
        y: 10,
        width: 179,
        height: 130,
    };
    let b = Window {
        x: 26,
        y: 20,
        width: 144,
        height: 110,
    };
    // S1-207's store cases' options (`kept.rs`, `banded`): bands on the fill list, so that a
    // render without a window puts a record too.
    let mut whole = Options::new(PPI);
    whole.threads = 4;
    whole.band_rows = 16;
    let at = |window: Option<Window>| {
        let mut options = whole.clone();
        options.window = window;
        options
    };
    let sequences = [
        ("(i)", at(Some(a)), at(Some(b)), 0),
        ("(ii)", at(Some(b)), at(Some(a)), 0),
        ("(iii)", at(None), at(Some(b)), 0),
        ("(iv)", at(Some(a)), at(None), 1),
    ];
    for (name, first, second, hits) in sequences {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for options in [first, second] {
            let fresh = outcome(&doc, &options, false);
            let mut through = options.clone();
            through.kept = Some(kept.clone());
            let served = outcome(&doc, &through, false);
            assert_eq!(served.0, fresh.0, "{name} {:?}: served", options.window);
            assert!(
                first_difference(&served.1, &fresh.1).is_none(),
                "{name} {:?}: plates",
                options.window
            );
        }
        let stats = kept.stats();
        assert_eq!(stats.page_hits, hits, "{name}: {stats:?}");
    }
}

/// T-c1, a fill: outside, at columns 11 to 56; margin, its right edge 1 pixel left of the window
/// (page pixel 109, the window's first column 110), inside the cull's margin of 2 pixels.
#[test]
fn cull_fill() {
    check_cull(
        "fill",
        (
            "/CS0 cs 0.2 0.5 0.7 scn 8 40 32 20 re f",
            "/CS0 cs 0.2 0.5 0.7 scn 38.48 40 40 20 re f",
        ),
        &cull_resources(""),
        &cull_objects(Vec::new()),
    );
}

/// T-c1, an image with its own `/SMask`: outside, upright at columns 11 to 67; margin, sheared
/// (`b` = 0, `c` = 20) so that its scale and translation alone reach column 107 while its upper
/// right samples paint inside the window from column 110.
#[test]
fn cull_image() {
    let rgb: Vec<u8> = (0..12u32).map(|k| (k * 53 % 256) as u8).collect();
    check_cull(
        "image",
        (
            "q 40 0 0 40 8 30 cm /Im Do Q",
            "q 30 0 20 30 45 40 cm /Im Do Q",
        ),
        &cull_resources("/XObject << /Im 6 0 R >>"),
        &cull_objects(vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace [/ICCBased 5 0 R] \
                 /BitsPerComponent 8 /SMask 7 0 R",
                &rgb,
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
                &[255, 128, 200, 60],
            ),
        ]),
    );
}

/// T-c1, a stroke (10 pt wide, round joins, so its reach is 9.8 pixels): outside, its centre
/// line at column 21; margin, its centre line at column 105, outside the window and its margin,
/// its half-width (6.9 pixels) painting columns 110 and 111 inside.
#[test]
fn cull_stroke() {
    check_cull(
        "stroke",
        (
            "/CS0 CS 0.2 0.5 0.7 SCN 10 w 1 j 15 50 m 15 70 l S",
            "/CS0 CS 0.2 0.5 0.7 SCN 10 w 1 j 75.6 50 m 75.6 70 l S",
        ),
        &cull_resources(""),
        &cull_objects(Vec::new()),
    );
}

/// T-c1, `sh` with a `/BBox`: outside, the box at columns 11 to 56; margin, its right edge 1
/// pixel left of the window, inside the cull's margin of 2 pixels.
#[test]
fn cull_shading() {
    let shading = |bbox: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace [/ICCBased 5 0 R] /Coords [0 0 144 0] /Function << /FunctionType 2 \
             /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> /BBox [{bbox}] >>"
        )
    };
    let resources = cull_resources(&format!(
        "/Shading << /Sh0 {} /Sh1 {} >>",
        shading("8 40 40 60"),
        shading("38.48 40 78.48 60")
    ));
    check_cull(
        "sh",
        ("/Sh0 sh", "/Sh1 sh"),
        &resources,
        &cull_objects(Vec::new()),
    );
}

/// The resources and objects of T-c1's glyph runs: `/F1`, [`bombfonts::tiny_truetype`] (code 65
/// a square from (100, 0) to (900, 800) in 1000 units, advance 1000) under a descriptor whose
/// `/FontBBox` is `[0 0 1 1]`, so that a box by the font's box misses what the glyph paints.
fn cull_font() -> (String, Vec<Vec<u8>>) {
    let program = bombfonts::tiny_truetype();
    let resources = cull_resources(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSquare \
         /Encoding /WinAnsiEncoding /FontDescriptor 7 0 R >> >>",
    );
    let objects = cull_objects(vec![
        stream(&format!("/Length1 {}", program.len()), &program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSquare /Flags 32 /FontBBox [0 0 1 1] \
           /ItalicAngle 0 /Ascent 800 /Descent 0 /CapHeight 800 /StemV 80 /FontFile2 6 0 R >>"
            .to_vec(),
    ]);
    (resources, objects)
}

/// T-c1, a glyph run at `Tr` 0 (20 pt, the square 16 pt wide from 2 pt right of the origin):
/// outside, the square at columns 17 to 39; margin, the origin at column 97, outside the window
/// and its margin, the square painting from column 100 to 122, inside from column 110.
#[test]
fn cull_glyphs_fill() {
    let (resources, objects) = cull_font();
    check_cull(
        "glyphs, Tr 0",
        (
            "BT /F1 20 Tf /CS0 cs 0.2 0.5 0.7 scn 10 50 Td (A) Tj ET",
            "BT /F1 20 Tf /CS0 cs 0.2 0.5 0.7 scn 70 50 Td (A) Tj ET",
        ),
        &resources,
        &objects,
    );
}

/// T-c1, a glyph run at `Tr` 1 (20 pt, an 8 pt line, so a half-width of 5.6 pixels): outside,
/// the square at columns 17 to 39; margin, the square's right edge at column 105.8, outside the
/// window by 4.2 pixels and outside its own box's margin, its stroke painting columns 110 and 111.
#[test]
fn cull_glyphs_stroke() {
    let (resources, objects) = cull_font();
    check_cull(
        "glyphs, Tr 1",
        (
            "BT /F1 20 Tf 1 Tr 8 w /CS0 CS 0.2 0.5 0.7 SCN 10 50 Td (A) Tj ET",
            "BT /F1 20 Tf 1 Tr 8 w /CS0 CS 0.2 0.5 0.7 SCN 58.2 50 Td (A) Tj ET",
        ),
        &resources,
        &objects,
    );
}

/// T-c1, a fill across the window under a clip: outside, the clip's box at columns 11 to 56
/// misses the window while the fill's own box meets it; margin, the clip's right edge at column
/// 110.4, inside the window.
#[test]
fn cull_clip() {
    check_cull(
        "clip",
        (
            "q 8 40 32 20 re W n /CS0 cs 0.2 0.5 0.7 scn 8 40 130 20 re f Q",
            "q 38.48 40 41 20 re W n /CS0 cs 0.2 0.5 0.7 scn 8 40 130 20 re f Q",
        ),
        &cull_resources(""),
        &cull_objects(Vec::new()),
    );
}

/// The two touching vertical `0 J` strokes of `research/22` §5.4's recogniser row (72 ppi,
/// `2.4 w`): X at columns 9 to 12, Z at 11 to 14 after X's memory and 11 to 13 without it; `/A`
/// sets stroke adjustment, which the recogniser needs (an unset `/SA` is `false` outside the gs
/// mode).
const STROKE_X: &str = "/A gs 0 G 2.4 w 0 J 10.95 25 m 10.95 5 l S";
const STROKE_Z: &str = "12.95 25 m 12.95 5 l S";

/// The window of T-c2 (a), (b) on the 30 × 30 pt page at 72 ppi: columns 8 to 16, rows 4 to 25.
const MEMORY_WINDOW: Window = Window {
    x: 8,
    y: 4,
    width: 9,
    height: 22,
};

/// T-c2 of S1-276, the §5.4 memory across a culled object: the window's plates equal the crop of
/// the page's. (a) A `1 J` stroke between X and Z, outside the window, is culled and erases X's
/// memory as its drawn walk does (`0 J` strokes, which can write the memory, are not culled).
/// (b) On a page with transparency (`/T` is never set: a sign counts unused), a fill between X
/// and Z, outside, is culled and erases the memory as a drawn fill does there. First the shape:
/// on each page Z's pixels after X differ from Z's alone, so the memory decides them.
#[test]
fn cull_stroke_memory() {
    let page = |content: &str, transparent: bool| {
        let mut pdf = Pdf::new("0 0 30 30", content);
        pdf.resources = if transparent {
            "/ExtGState << /A << /SA true >> /T << /ca 0.5 >> >>".into()
        } else {
            "/ExtGState << /A << /SA true >> >>".into()
        };
        pdf
    };
    let options = Options::new(72);
    for (name, between, transparent) in [
        ("(a)", "q 1 J 1 j 25 25 m 25 5 l S Q", false),
        ("(b)", "25 10 3 3 re f", true),
    ] {
        let plates_of = |content: &str| {
            let doc = open(&page(content, transparent).bytes());
            plates(&doc, &options, false)
        };
        let alone = plates_of(&format!("/A gs 0 G 2.4 w 0 J {STROKE_Z}"));
        let after = plates_of(&format!("{STROKE_X} {STROKE_Z}"));
        assert!(
            first_difference(&after, &alone).is_some(),
            "{name}: Z takes the same pixels without the memory"
        );
        let pdf = page(&format!("{STROKE_X} {between} {STROKE_Z}"), transparent);
        check_crop(name, &pdf, MEMORY_WINDOW, &options);
    }
}

/// T-c2 (c) of S1-276: T-op's page with its stroke replaced by an image under `/op true`, wholly
/// outside [`ROWS_WINDOW`] (page rows 4 to 31): the culled image sets `op_seen` as its draw
/// does, so the `CompatibleOverprint` fill inside the window paints as on the page.
#[test]
fn cull_overprint_image() {
    let resources = "/ExtGState << /O << /op true >> /C << /BM /CompatibleOverprint >> >> \
                     /XObject << /Im 6 0 R >>";
    let group = format!("q /O gs 40 0 0 20 10 85 cm /Im Do Q {CO_FILL}");
    let mut pdf = group_page(MEDIA, "/G Do", &group, resources);
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0],
    ));
    check_crop("image", &pdf, ROWS_WINDOW, &Options::new(PPI));
    // S1-304 P1: the served window passes the image in a run, which sets `op_seen` too.
    let windows = (SERVED_WINDOW, ROWS_WINDOW);
    let stats = check_served_pair("image", &pdf, &Options::new(PPI), windows);
    assert_eq!(stats.units_skipped, 1, "{stats:?}");
}

/// S1-304 P1 (D3): `op_seen` in the served window need not be that of the put. The put culls the
/// image by its box, which sets `op_seen`; the served window meets the box, and the image's clip,
/// two paths that do not meet, is empty there, so it sets nothing. `path`: the first overprinted
/// fill outside is not passed on the word of the put, it is drawn as in the fresh render and sets
/// `op_seen`; the second is passed. `image`: an image recorded after the put had `op_seen` sets it
/// where it is passed too. Both times the `CompatibleOverprint` fill inside is painted.
#[test]
fn op_seen_of_the_served_window() {
    let resources = "/ExtGState << /O << /op true >> /F << /op false >> \
                     /C << /BM /CompatibleOverprint >> >> /XObject << /Im 6 0 R >>";
    let empty = "q 108 57 12 12 re W n 10 0 m 140 4 l 70 108 l h W n 5 0 0 8 110 59 cm /Im Do Q";
    let put = Window {
        x: 150,
        y: 100,
        width: 50,
        height: 50,
    };
    for (name, far) in [
        ("path", "80 83 9 5 re f 60 83 9 5 re f"),
        ("image", "q 40 0 0 20 10 85 cm /Im Do Q"),
    ] {
        let group = format!("/O gs 0 1 0 0 k {empty} {far} /F gs {CO_FILL}");
        let mut pdf = group_page(MEDIA, "/G Do", &group, resources);
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[0],
        ));
        let stats = check_served_pair(name, &pdf, &Options::new(PPI), (put, ROWS_WINDOW));
        assert_eq!(stats.units_skipped, 1, "{name}: {stats:?}");
    }
}

/// The page of T1 (S1-207 P1): `content` over a fill inside the window, `objects` from 5.
fn notes_page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let content = format!("0 0.6 0.2 0 k 80 10 60 60 re f {content}");
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

/// The window of T1: page pixels 110–170 × 40–100 (the page is 200 × 150).
const NOTES_WINDOW: Window = Window {
    x: 110,
    y: 40,
    width: 60,
    height: 60,
};

/// T1 (a): an image with its own `/SMask` and a `/Mask` stream wholly outside the window, clipped
/// to its own square. S1-276 T-r0: the window culls it, so its note that the `/SMask` cancels the
/// `/Mask` does not arise there; the window's records are those of the page without it.
#[test]
fn image_notes_smask_over_mask() {
    let rgb: Vec<u8> = (0..48u32).map(|k| (k * 53 % 256) as u8).collect();
    let smask: Vec<u8> = (0..16u32).map(|k| (k * 15) as u8).collect();
    let objects = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /SMask 6 0 R /Mask 7 0 R",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8",
            &smask,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ImageMask true \
                 /BitsPerComponent 1",
            &[0x50, 0xa0, 0x50, 0xa0],
        ),
    ];
    let resources = "/XObject << /Im 5 0 R >>";
    let pdf = notes_page(
        "q 8 30 40 40 re W n 40 0 0 40 8 30 cm /Im Do Q",
        resources,
        objects.clone(),
    );
    let bare = notes_page("", resources, objects);
    check_notes_ref(
        "smask over mask",
        (&pdf, &bare),
        NOTES_WINDOW,
        "cancels the /Mask",
        (false, &["C0", "C2"]),
    );
}

/// T1 (b), the Ts1 count: a DeviceGray image whose mid gray (K = 1 − g against the gs curve)
/// lies outside the window after its first row, its white elsewhere.
#[test]
fn image_notes_gray() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "/DeviceGray",
            "/Intent /Perceptual",
            &[255],
            &[128],
        )],
    );
    let split = (
        "/DeviceGray",
        "/Intent /Perceptual",
        &[255u8][..],
        &[128u8][..],
    );
    check_split("gray", split, Vec::new(), |_| {}, "1 − g");
    check_cut("gray", &pdf, NOTES_WINDOW);
}

/// T1-cut of brief S1-215 P1: on C0 the window samples fewer pixels than the page. Its page does
/// not compose and its fill is not cut, so only the image's sampling differs: the valued draw is
/// cut.
fn check_cut(name: &str, pdf: &Pdf, window: Window) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let pixels = |options: &Options| {
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent.pixels
    };
    let options = Options::new(PPI);
    let whole = pixels(&options);
    let mut windowed = options.clone();
    windowed.window = Some(window);
    let got = pixels(&windowed);
    assert!(
        got < whole,
        "{name}: the window's pixels {got}, the page's {whole}"
    );
}

/// T1 (b), the first evaluation: an `ICCBased` image whose profile is not read; its note comes
/// from the space's preparation. S1-276 T-r0: upright and missing the window, it is culled (the
/// page without it is the reference); turned by 45 degrees with its box meeting the window at
/// columns 61 to 117 and rows 93 to 148 while no sample paints there (its nearest edge 10 pixels
/// off), and upright with its right edge at column 109, 1 pixel outside the window (inside the
/// cull's margin), it is drawn cut and evaluates no sample (D5 (a): no warm evaluation), so its
/// note does not arise either (the page without it is the reference).
#[test]
fn image_notes_first_evaluation() {
    let objects = vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
             /ColorSpace [/ICCBased 6 0 R] /BitsPerComponent 8",
            &[10, 200, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120],
        ),
        stream("/N 3 /Alternate /DeviceRGB", b"not a profile"),
    ];
    let resources = "/XObject << /Im 5 0 R >>";
    let bare = notes_page("", resources, objects.clone());
    for matrix in ["40 0 0 40 8 30", "20 20 -20 20 64 1", "40 0 0 40 38.48 40"] {
        let pdf = notes_page(
            &format!("q {matrix} cm /Im Do Q"),
            resources,
            objects.clone(),
        );
        let name = format!("first evaluation, {matrix}");
        check_notes_ref(
            &name,
            (&pdf, &bare),
            NOTES_WINDOW,
            "pdf.",
            (false, &["C0", "C2"]),
        );
    }
}

/// T1 (c): an image inside a tiling cell, an image mask alone inside another cell, and an image
/// mask inside a cached Type 3 glyph, all cut by the window: they paint outside page coordinates
/// and are not cut. The lone mask's cell is first executed once in its own frame (the cell sample
/// of S1-49, part 3, rule 7), away from the window: cut there, it would leave the sample empty.
#[test]
fn image_notes_cell_and_glyph() {
    let rgb: Vec<u8> = (0..48u32).map(|k| (k * 29 % 256) as u8).collect();
    let mut glyph = b"1000 0 0 0 1000 1000 d1 q 1000 0 0 1000 0 0 cm \
        BI /W 8 /H 8 /IM true /BPC 1 ID "
        .to_vec();
    glyph.extend_from_slice(&[0x0f, 0x3c, 0xf0, 0xc3, 0x0f, 0x3c, 0xf0, 0xc3]);
    glyph.extend_from_slice(b" EI Q");
    let mut cell = b"0.2 0.7 0 0 k q 13 0 0 11 0 0 cm BI /W 8 /H 8 /IM true /BPC 1 ID ".to_vec();
    cell.extend_from_slice(&[0x0f, 0x3c, 0xf0, 0xc3, 0x0f, 0x3c, 0xf0, 0xc3]);
    cell.extend_from_slice(b" EI Q");
    let pdf = notes_page(
        "q /Pattern cs /P scn 60 30 70 50 re f Q \
         q /Pattern cs /P2 scn 90 40 50 40 re f Q \
         BT /T3 18 Tf 0.9 0 0.1 0 k 4 52 Td (aaaaaaa) Tj ET",
        "/Pattern << /P 6 0 R /P2 9 0 R >> /Font << /T3 7 0 R >>",
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8",
                &rgb,
            ),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 13 11] /XStep 13 \
                 /YStep 11 /Resources << /XObject << /Im 5 0 R >> >>",
                b"q 13 0 0 11 0 0 cm /Im Do Q",
            ),
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
               /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 8 0 R >> \
               /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 \
               /LastChar 97 /Widths [1100] >>"
                .to_vec(),
            stream("", &glyph),
            stream(
                "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 13 11] /XStep 13 \
                 /YStep 11 /Resources << >>",
                &cell,
            ),
        ],
    );
    check_notes("cell and glyph", &pdf, NOTES_WINDOW, "");
}

/// A 2 × 2 image of `components` per sample: its first row and its right column `a`, the sample
/// of its second row and left column `n`. Drawn by [`SPLIT_DRAW`], the left column lies outside
/// [`NOTES_WINDOW`] and the right column crosses it, so a window cut through the image never
/// samples `n` after the first row (T1 (b) of S1-207 P1).
fn split_samples(a: &[u8], n: &[u8]) -> Vec<u8> {
    [a, a, n, a].concat()
}

/// The placement of the split image: page pixels 28–167 × 53–122.
const SPLIT_DRAW: &str = "q 100 0 0 50 20 20 cm /Im Do Q";

/// S1-276 T-r0 for a split case the window cuts: the page of `split_image(space, extra, a, n)`
/// (object 5, `more` from 6) against the same page with `n` replaced by `a`, the samples the
/// window processes (D5).
fn check_split(
    name: &str,
    (space, extra, a, n): (&str, &str, &[u8], &[u8]),
    more: Vec<Vec<u8>>,
    edit: impl Fn(&mut Pdf),
    want: &str,
) {
    let page = |n: &[u8]| {
        let mut objects = vec![split_image(space, extra, a, n)];
        objects.extend(more.iter().cloned());
        let mut pdf = notes_page(SPLIT_DRAW, "/XObject << /Im 5 0 R >>", objects);
        edit(&mut pdf);
        pdf
    };
    check_notes_ref(
        name,
        (&page(n), &page(a)),
        NOTES_WINDOW,
        want,
        (false, &["C0", "C2"]),
    );
}

/// The split image's dictionary over `space`.
fn split_image(space: &str, extra: &str, a: &[u8], n: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace {space} \
             /BitsPerComponent 8 {extra}"
        ),
        &split_samples(a, n),
    )
}

/// T1 (b), `INDEX_NOTE`: an Indexed image whose index after `/Decode` (1.506) rounds otherwise
/// than gs truncates it, only in the sample outside the window.
#[test]
fn image_notes_indexed() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![split_image(
            "[/Indexed /DeviceRGB 3 <ff0000 00ff00 0000ff 808080>]",
            "/Decode [0 3]",
            &[0],
            &[128],
        )],
    );
    let split = (
        "[/Indexed /DeviceRGB 3 <ff0000 00ff00 0000ff 808080>]",
        "/Decode [0 3]",
        &[0u8][..],
        &[128u8][..],
    );
    let want = "Indexed index after /Decode";
    check_split("indexed", split, Vec::new(), |_| {}, want);
    check_cut("indexed", &pdf, NOTES_WINDOW);
}

/// The gray image of T2 (S1-215 P1), object 5: 4 × 3, white except 128 in its first and last
/// columns on image rows 1 and 2 (under `/Perceptual` every tone but white raises the K = 1 − g
/// mark).
fn steps_gray() -> Vec<u8> {
    steps_image(&[255, 255, 255, 255, 128, 255, 255, 128, 128, 255, 255, 128])
}

/// [`steps_gray`]'s dictionary over `samples`; S1-276 T-r0: white in every sample, the reference
/// of a window that processes only white ones.
fn steps_image(samples: &[u8]) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Intent /Perceptual",
        samples,
    )
}

/// T2 of S1-215 P1 on one page and its windows, on C0: the plates equal the page's crop and the
/// notes the page's, which hold every text of `wants`; with `fewer`, each window samples fewer
/// pixels. S1-276 T-r0: each window comes with its reference page (the page less the objects it
/// culls), whose notes in the window its notes equal.
fn check_steps(name: &str, pdf: &Pdf, windows: &[(Window, Pdf)], wants: &[&str], fewer: bool) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let render = |options: &Options| {
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        (
            result.unwrap_or_else(|e| panic!("{name}: {e}")),
            spent.pixels,
        )
    };
    let options = Options::new(PPI);
    let (whole, whole_pixels) = render(&options);
    for want in wants {
        assert!(
            notes(&whole).contains(want),
            "{name}: the page holds no {want}: {}",
            notes(&whole)
        );
    }
    let unpainted = unpainted_of(pdf, &options);
    for (k, (window, reference)) in windows.iter().enumerate() {
        let mut windowed = options.clone();
        windowed.window = Some(*window);
        let (got, pixels) = render(&windowed);
        let referred = open(&reference.bytes());
        let referred_page = referred.page(1).expect("page 1").expect("page");
        let want = ifpdf_render::render(&referred, &referred_page, &windowed)
            .unwrap_or_else(|e| panic!("{name} w{} reference: {e}", k + 1));
        assert_eq!(notes(&got), notes(&want), "{name} w{}: notes", k + 1);
        let want = crop(&whole.plates, window, &unpainted);
        if let Some(diff) = first_difference(&got.plates, &want) {
            panic!("{name} w{} {window:?}: {diff}", k + 1);
        }
        if fewer {
            assert!(
                pixels < whole_pixels,
                "{name} w{}: the window's pixels {pixels}, the page's {whole_pixels}",
                k + 1
            );
        }
    }
}

/// T2 of brief S1-215 P1. Page 1, the page `deep` in miniature: two copies of a form whose
/// transparency group draws the gray image (composed onto the plates: the `1 − g` mark) and over
/// it an Indexed image with its own `/SMask`, each under a luminosity soft mask whose `/G` group
/// (`/CS /DeviceCMYK`) draws an Indexed image with `/Decode [0 3]` (its note only in its outer
/// columns) and over it the gray image, both converted to the mask's gray; beside them a
/// DeviceCMYK image and a DeviceCMYK image with a `/SMask`. Page 2, without transparency: the gray image turned by 90°
/// (`Landscape`, painted by the phase B `Rows`) and by 30° (a skew, cut since S1-276 D5). The windows: w1
/// through the first copy or the 90° image, w2 missing every image, w3 through the second copy or
/// the 30° image, each holding only samples of the middle two columns of the images it crosses.
#[test]
fn image_steps() {
    let window = |x: i32, y: i32, width: u32, height: u32| Window {
        x,
        y,
        width,
        height,
    };
    let copies = "q 1 0 0 1 10 60 cm /M gs /Fm Do Q q 1 0 0 1 60 60 cm /M gs /Fm Do Q";
    let mut first = Pdf::new(
        MEDIA,
        &format!("{copies} q 40 0 0 30 10 10 cm /C Do Q q 40 0 0 30 60 10 cm /Cs Do Q"),
    );
    first.resources = "/ExtGState << /M << /SMask << /S /Luminosity /G 9 0 R >> >> >> \
        /XObject << /Fm 6 0 R /C 10 0 R /Cs 11 0 R >>"
        .into();
    let cmyk: Vec<u8> = (0..48u32).map(|k| (k * 37 % 256) as u8).collect();
    let soft = [255u8, 200, 150, 100, 220, 180, 140, 90, 250, 170, 130, 60];
    first.objects = vec![
        steps_gray(),
        // 6: the form with a transparency group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 30] /Group << /S /Transparency >> \
             /Resources << /XObject << /Gi 5 0 R /Ix 7 0 R >> >>",
            b"q 40 0 0 30 0 0 cm /Gi Do Q q 40 0 0 30 0 0 cm /Ix Do Q",
        ),
        // 7: the Indexed image with its own `/SMask`, the identity `/Decode`.
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 \
             /ColorSpace [/Indexed /DeviceCMYK 1 <00000000c0408020>] /BitsPerComponent 8 \
             /Decode [0 255] /SMask 8 0 R",
            &[0, 1, 0, 1, 1, 0, 1, 0, 0, 1, 1, 0],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &soft,
        ),
        // 9: the luminosity mask's group.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 40 30] \
             /Group << /S /Transparency /CS /DeviceCMYK >> \
             /Resources << /XObject << /Gi 5 0 R /Id 13 0 R >> >>",
            b"q 40 0 0 30 0 0 cm /Id Do Q q 40 0 0 30 0 0 cm /Gi Do Q",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8",
            &cmyk,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceCMYK \
             /BitsPerComponent 8 /SMask 12 0 R",
            &cmyk,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &soft,
        ),
        // 13: the mask's Indexed image; 128 (index 1.506 after `/Decode`, `image_notes_indexed`)
        // only in its outer columns, on image rows 1 and 2; 0, 85, 170 and 255 give whole indexes.
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 \
             /ColorSpace [/Indexed /DeviceCMYK 3 <00000000c0408020208040c0000000ff>] \
             /BitsPerComponent 8 /Decode [0 3]",
            &[0, 85, 170, 255, 128, 170, 85, 128, 128, 0, 255, 128],
        ),
    ];
    // The copies' middle two columns: page pixels 27.8–55.6 and 97.2–125, rows 25–66.7. S1-276
    // T-r0: each window culls the two DeviceCMYK images (page rows 94 to 125); the copies' objects
    // draw under the soft mask, which reads them whole, so none is culled, but each image draw is
    // cut (D5): the reference's gray image is white and its mask's Indexed image holds 0 in place
    // of 128, the samples no window processes.
    let mut copies_only = Pdf::new(MEDIA, copies);
    copies_only.resources = first.resources.clone();
    copies_only.objects = first.objects.clone();
    copies_only.objects[0] = steps_image(&[255; 12]);
    copies_only.objects[8] = stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 \
         /ColorSpace [/Indexed /DeviceCMYK 3 <00000000c0408020208040c0000000ff>] \
         /BitsPerComponent 8 /Decode [0 3]",
        &[0, 85, 170, 255, 0, 170, 85, 0, 0, 0, 255, 0],
    );
    check_steps(
        "page 1",
        &first,
        &[
            (window(29, 20, 25, 52), copies_only.clone()),
            (window(150, 5, 40, 30), copies_only.clone()),
            (window(99, 20, 25, 52), copies_only),
        ],
        &["1 − g", "Indexed index after /Decode"],
        false,
    );
    let (turned, skewed) = (
        "q 0 40 -30 0 50 10 cm /G Do Q",
        "q 34.64 20 -15 25.98 100 20 cm /G Do Q",
    );
    let page_two = |content: &str, image: Vec<u8>| {
        let mut pdf = Pdf::new(MEDIA, content);
        pdf.resources = "/XObject << /G 5 0 R >>".into();
        pdf.objects = vec![image];
        pdf
    };
    let second = page_two(&format!("{turned} {skewed}"), steps_gray());
    // The 90° image's middle two columns: page pixel rows 94.4–122.2, its rows 27.8–69.4; the
    // 30° image's centre (152.5, 90.3) in its row 1 and columns 1 and 2.
    // S1-276 T-r0: w1 culls the 30° image (page columns 118 to 187), w2 both, w3 the 90° one; w1
    // and w3 cut the other (D5, the skew too), so they process only white samples.
    let white = || steps_image(&[255; 12]);
    check_steps(
        "page 2",
        &second,
        &[
            (window(20, 96, 60, 25), page_two(turned, white())),
            (window(5, 5, 20, 20), page_two("", steps_gray())),
            (window(150, 88, 6, 6), page_two(skewed, white())),
        ],
        &["1 − g"],
        true,
    );
}

/// T1 (b), Ts2: a Lab image with a D65 white point; its black is the same relative to either
/// white, its saturated sample (outside the window) is not. S1-276 T-r0: the window cuts it
/// (D5 (c)), so its note does not arise there.
#[test]
fn image_notes_lab() {
    let split = (
        "[/Lab << /WhitePoint [0.9505 1 1.089] >>]",
        "/Decode [0 100 0 100 0 0]",
        &[0u8, 0, 0][..],
        &[128u8, 255, 0][..],
    );
    check_split(
        "lab",
        split,
        Vec::new(),
        |_| {},
        "Lab relative to /WhitePoint",
    );
}

/// T1 (b), Ts3: a CalRGB image; its black is the same by either gamma, its colour (outside the
/// window) is not. S1-276 T-r0: the window cuts it (D5 (c)).
#[test]
fn image_notes_cal() {
    let split = (
        "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]",
        "",
        &[0u8, 0, 0][..],
        &[200u8, 60, 120][..],
    );
    let want = "CalRGB and CalGray use the exact gamma";
    check_split("cal", split, Vec::new(), |_| {}, want);
}

/// T1 (b), C10: a DeviceRGB image on a page whose group space is an ICCBased RGB other than the
/// page's RGB (gamma 1.8, ISO 32000-2 §11.7.2): each of its colours is counted, the one outside
/// the window too. S1-276 T-r0: the window cuts it (D5 (c)), so the colour outside it is not
/// counted there.
#[test]
fn image_notes_group_cie() {
    let profile = ifpdf_color::transform_api::cal_profile_bytes(
        [0.9642, 1.0, 0.8249],
        [0.0; 3],
        &[1.8, 1.8, 1.8],
        Some([
            0.4361, 0.2225, 0.0139, 0.3851, 0.7169, 0.0971, 0.1431, 0.0606, 0.7141,
        ]),
    );
    check_split(
        "group cie",
        ("/DeviceRGB", "", &[0, 0, 0], &[200, 60, 120]),
        vec![stream("/N 3", &profile)],
        |pdf| {
            pdf.page
                .push_str(" /Group << /S /Transparency /CS [/ICCBased 6 0 R] >>");
        },
        "11.7.2: in a group",
    );
}

/// T1 (b), the C10 rule's boundary (the coordinator's ruling of 2026-12-14): a DeviceCMYK image
/// under a page group `/CS /DeviceCMYK` (a Device group space does not block the cut), and the
/// same page with a `/DefaultCMYK` other than the output profile, which remaps the group space
/// (ISO 32000-2 §8.6.5.6): each with the window equal to the page and with a window inside it.
/// S1-276 T-r0: the window inside the page cuts the image, its reference the page with the
/// sample outside it replaced by the inside one.
#[test]
fn image_notes_group_device() {
    let page = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 150,
    };
    for (label, defaults, want) in [
        ("group device", "", ""),
        (
            "group device default",
            " /ColorSpace << /DefaultCMYK [/ICCBased 6 0 R] >>",
            "/DefaultCMYK is applied",
        ),
    ] {
        let pdf = |n: &[u8]| {
            let mut pdf = notes_page(
                SPLIT_DRAW,
                &format!("/XObject << /Im 5 0 R >>{defaults}"),
                vec![
                    split_image("/DeviceCMYK", "", &[0, 0, 0, 0], n),
                    stream("/N 4", PSO),
                ],
            );
            pdf.page
                .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
            pdf
        };
        let (whole, inside) = (pdf(&[200, 60, 120, 30]), pdf(&[0, 0, 0, 0]));
        for (window, reference) in [(page, &whole), (NOTES_WINDOW, &inside)] {
            let names: &[&str] = &["C0", "C2"];
            check_notes_ref(label, (&whole, reference), window, want, (false, names));
        }
    }
}

/// T1 (b), a Separation through its alternate: in a luminosity soft mask the spot takes its Lab
/// alternate (D65 white), whose saturated sample lies outside the window.
#[test]
fn image_notes_separation() {
    let pdf = |outside: &[u8]| {
        notes_page(
            "q /M gs 0 0 0 1 k 0 0 144 108 re f Q",
            "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
            vec![
                split_image(
                    "[/Separation /Spot [/Lab << /WhitePoint [0.9505 1 1.089] >>] 7 0 R]",
                    "",
                    &[0],
                    outside,
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
                     /Group << /S /Transparency /CS /DeviceGray >> \
                     /Resources << /XObject << /Im 5 0 R >> >>",
                    SPLIT_DRAW.as_bytes(),
                ),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [50 100 0] /N 1 >>".to_vec(),
            ],
        )
    };
    let (whole, inside) = (pdf(&[255]), pdf(&[0]));
    check_notes_ref(
        "separation",
        (&whole, &inside),
        NOTES_WINDOW,
        "Lab relative to /WhitePoint",
        (false, &["C0", "C2"]),
    );
}

/// T-f1 of S1-276, the tint refusal (D5 (c)): a 2 × 2 image drawn by [`SPLIT_DRAW`] through its
/// tint function in a luminosity soft mask (as [`image_notes_separation`] draws it), whose first
/// sample in the draw's order (row 0, left column, outside [`NOTES_WINDOW`]) faults: a type 2
/// function with `/N -1` at tint 0. Every sample inside the window is finite. The fault leaves
/// the image out from that sample on (S1-263 P4-6), so the window must not cut the draw: its
/// plates are the crop of the page's (the page itself is the reference). Two spaces: the
/// Separation, and an Indexed space over it.
#[test]
fn image_notes_tint_fault() {
    let separation = "[/Separation /Spot /DeviceGray 7 0 R]";
    let indexed = format!("[/Indexed {separation} 3 <00c864ff>]");
    for (name, space, samples) in [
        (
            "tint fault, separation",
            separation.to_string(),
            [0u8, 200, 100, 200],
        ),
        ("tint fault, indexed", indexed, [0, 1, 2, 1]),
    ] {
        let pdf = notes_page(
            "q /M gs 0 0 0 1 k 0 0 144 108 re f Q",
            "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
            vec![
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                         /ColorSpace {space} /BitsPerComponent 8"
                    ),
                    &samples,
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
                     /Group << /S /Transparency /CS /DeviceGray >> \
                     /Resources << /XObject << /Im 5 0 R >> >>",
                    SPLIT_DRAW.as_bytes(),
                ),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N -1 >>".to_vec(),
            ],
        );
        check_notes_in(
            name,
            &pdf,
            NOTES_WINDOW,
            "error evaluating the tint function",
            false,
        );
    }
}

/// T1 (b), a colour key: an image whose profile is not read, its first row and right column
/// hidden by the key, its one shown sample outside the window: the space is prepared (and
/// noted) only when that sample is evaluated.
#[test]
fn image_notes_color_key() {
    let pdf = notes_page(
        SPLIT_DRAW,
        "/XObject << /Im 5 0 R >>",
        vec![
            split_image(
                "[/ICCBased 6 0 R]",
                "/Mask [0 10 0 10 0 10]",
                &[0, 0, 0],
                &[200, 60, 120],
            ),
            stream("/N 3 /Alternate /DeviceRGB", b"not a profile"),
        ],
    );
    check_notes("color key", &pdf, NOTES_WINDOW, "pdf.");
}

/// The row window of brief S1-215 P2's tests: page rows 50 to 100 of 150, under half of them,
/// so variant (B) cuts as (A).
const ROWS_WINDOW: Window = Window {
    x: 0,
    y: 50,
    width: 200,
    height: 50,
};

/// A page of `media` drawing the transparency group form 5 whose content is `group`.
fn group_page(media: &str, content: &str, group: &str, resources: &str) -> Pdf {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = "/XObject << /G 5 0 R >>".into();
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [{media}] /Group << /S /Transparency >> \
             /Resources << {resources} >>"
        ),
        group.as_bytes(),
    )];
    pdf
}

/// The tall page of T-sites: 144 × 432 pt, 200 × 600 pixels at [`PPI`].
const TALL: &str = "0 0 144 432";

/// The window of T-sites: page rows 250 to 300 of 600, so a closure round of 64 rows stays under
/// half of the bar's range.
const SITES_WINDOW: Window = Window {
    x: 0,
    y: 250,
    width: 200,
    height: 50,
};

/// T-sites of brief S1-215 P2: each path site builds only the window's rows. On C0 and C2 the
/// window's notes equal the page's and its plates the page's crop; on C0 the opaque sites (1)
/// to (4) spend less `work` than the page. (5) is a stroke painted by a shading pattern whose
/// `/ExtGState` raises a warning, wholly outside the window's rows: it is not cut, so the window
/// keeps the warning.
#[test]
fn path_sites_cut() {
    // (1) A tall slanted bar (`Chains`, rows 17 to 586) with a second subpath beside it at rows
    // 220 to 240 and 310 to 330, so the closure stops inside the page's rows.
    let bar = "0 0.6 0.2 0 k 60 10 m 90 10 l 110 420 l 80 420 l h \
               20 260 m 40 260 l 40 273 l 20 273 l h 120 195 m 140 195 l 140 208 l 120 208 l h f";
    // (2) A zigzag of segments 7 pt (about 10 rows) tall.
    let zigzag: String = (0..60)
        .map(|i| {
            let (x, y) = (if i % 2 == 0 { 20 } else { 40 }, 10 + 7 * i);
            format!("{x} {y} {} ", if i == 0 { "m" } else { "l" })
        })
        .collect::<String>()
        + "S";
    let zigzag = format!("3 w 0 0 0 1 K {zigzag}");
    let tall = |content: &str| Pdf::new(TALL, content);
    let group = |content: &str| group_page(TALL, "/G Do", content, "");
    let pages = [
        ("fill", tall(bar)),
        ("stroke", tall(&zigzag)),
        ("group fill", group(bar)),
        ("group stroke", group(&zigzag)),
    ];
    for (name, pdf) in &pages {
        check_notes(name, pdf, SITES_WINDOW, "");
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let work = |options: &Options| {
            let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
            result.unwrap_or_else(|e| panic!("{name}: {e}"));
            spent.work
        };
        let options = Options::new(PPI);
        let mut windowed = options.clone();
        windowed.window = Some(SITES_WINDOW);
        let (whole, got) = (work(&options), work(&windowed));
        assert!(
            got < whole,
            "{name}: the window's work {got}, the page's {whole}"
        );
    }
    let mut pdf = tall("/Pattern CS /P SCN 4 w 20 10 m 120 15 l S");
    pdf.resources = "/Pattern << /P 5 0 R >>".into();
    pdf.objects = vec![
        b"<< /PatternType 2 /ExtGState << /TR /Default >> /Shading << /ShadingType 2 \
           /ColorSpace /DeviceGray /Coords [0 0 144 0] /Function << /FunctionType 2 \
           /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>"
            .to_vec(),
    ];
    check_notes("pattern stroke", &pdf, SITES_WINDOW, "/TR /Default");
}

/// T-double of brief S1-215 P2: a fill at `/ca 0.5` in a transparency group whose path has a
/// notch narrower than a pixel only in rows 11 to 32, outside the window: the compositor's repeat
/// reads the whole path, so the window is not cut and keeps the page's `DOUBLE_PAINT` note.
#[test]
fn double_paint_not_cut() {
    let pdf = group_page(
        MEDIA,
        "/G Do",
        "/H gs 0.9 0 0 0 k 20 5 m 100 5 l 100 100 l 60.3 100 l 60.1 85 l 59.9 100 l 20 100 l h f",
        "/ExtGState << /H << /ca 0.5 >> >>",
    );
    check_notes("double", &pdf, ROWS_WINDOW, "a narrow notch");
}

/// T5 of brief S1-300: a fill in the space kept by a skipped `cs`, wholly outside the window. The
/// interpreter's records are of the whole page, so the window's set is the page's: a birth tied to
/// the cull of the paint loses it.
#[test]
fn repair_outside_the_window() {
    let doc = open(&Pdf::new(MEDIA, "/Nope cs 20 5 40 20 re f").bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let repaired = |window: Option<Window>| {
        let mut options = Options::new(PPI);
        options.window = window;
        let rendered = ifpdf_render::render(&doc, &page, &options);
        rendered
            .unwrap_or_else(|e| panic!("{window:?}: {e}"))
            .repaired
    };
    let whole = repaired(None);
    assert!(!whole.is_empty());
    assert_eq!(repaired(Some(ROWS_WINDOW)), whole);
}

/// T8 of brief S1-300: a prepared page tells the repairs of its walk again. A fill under a skipped `cs` and one
/// painted inside a text object, each across the rows of both windows; the page record of the put
/// does not hold the rows served, so the prepared page serves them.
#[test]
fn repairs_of_a_prepared_page() {
    let pdf = Pdf::new(
        MEDIA,
        "q /Nope cs 20 40 40 60 re f Q BT 80 40 40 60 re f ET",
    );
    let windows = (PUT_ROWS, ROWS_WINDOW);
    let stats = check_served_pair("repairs", &pdf, &Options::new(PPI), windows);
    assert_eq!(stats.prepared_hits, 1, "{stats:?}");
}

/// T-serve of brief S1-215 P2, one store: a small opaque fill (page rows 73 to 95); window H1
/// holds its rows whole (an uncut record), H2 cuts them. H2 through the store equals H2 fresh
/// field by field, and H1 again is a page hit. Step 7 (variant (B)): H3, rows 0 to 80 of 150 (over
/// half) and cutting the fill's rows, after H1 equals H3 fresh field by field. S1-276 D4: H1's
/// record (nothing culled or cut) serves windows whose held area holds H1's; H3's does not, so H3
/// is no page hit.
#[test]
fn row_extent_serves() {
    let doc = Arc::new(open(
        &Pdf::new(MEDIA, "0 0.6 0.2 0 k 60 40 20 15 re f").bytes(),
    ));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let at = |y: i32, store: bool| {
        let mut options = Options::new(PPI);
        options.window = Some(Window { y, ..ROWS_WINDOW });
        if store {
            options.kept = Some(kept.clone());
        }
        outcome(&doc, &options, false).0
    };
    let (h1, h2) = (60, 80);
    assert_eq!(at(h1, true), at(h1, false), "H1");
    assert_eq!(at(h2, true), at(h2, false), "H2");
    assert_eq!(kept.stats().page_hits, 0, "{:?}", kept.stats());
    assert_eq!(at(h1, true), at(h1, false), "H1 again");
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
    let mut h3 = Options::new(PPI);
    h3.window = Some(Window {
        y: 0,
        height: 80,
        ..ROWS_WINDOW
    });
    let fresh = outcome(&doc, &h3, false).0;
    h3.kept = Some(kept.clone());
    assert_eq!(outcome(&doc, &h3, false).0, fresh, "H3");
    assert_eq!(kept.stats().page_hits, 1, "{:?}", kept.stats());
    // A store per case; each window (x, y, width, height) through it equals its fresh render.
    let serve = |name: &str, pdf: &Pdf, windows: &[(i32, i32, u32, u32)]| {
        let doc = Arc::new(open(&pdf.bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        for &(x, y, width, height) in windows {
            let mut options = Options::new(PPI);
            options.window = Some(Window {
                x,
                y,
                width,
                height,
            });
            let fresh = outcome(&doc, &options, false).0;
            options.kept = Some(kept.clone());
            let served = outcome(&doc, &options, false).0;
            assert_eq!(served, fresh, "{name}: rows {y}, columns {x}");
        }
        kept.stats()
    };
    // S1-233 P3 (T1), (T2): a page of one show of `size` pt (bitmaps; at 24 pt page rows about 63 to
    // 87).
    let case = |name: &str, size: u32, windows: &[(i32, i32, u32, u32)]| {
        let content = format!("BT /F1 {size} Tf 0 0 0 1 k 10.37 45 Td (Window) Tj ET");
        let mut pdf = Pdf::new(MEDIA, &content);
        (pdf.resources, pdf.objects) = font_objects(5);
        serve(name, &pdf, windows)
    };
    // (1) The left columns' record holds no glyph of the columns right of them.
    let stats = case("columns", 24, &[(0, 55, 50, 50), (50, 55, 50, 50)]);
    assert_eq!(stats.page_hits, 0, "{stats:?}");
    // (2) A half window paints the show whole, yet its rows are on record: no hit across them.
    let stats = case("half", 24, &[(0, 0, 200, 80), (0, 80, 200, 50)]);
    assert_eq!(stats.page_hits, 0, "{stats:?}");
    // (3) The put's record, uncut, stays beside the one of a window that culls the show; the third
    // window's held area does not hold the first's, so no hit.
    let stats = case(
        "culled",
        24,
        &[(0, 50, 200, 50), (0, 100, 200, 50), (0, 55, 200, 50)],
    );
    assert_eq!(stats.page_hits, 0, "{stats:?}");
    // (4) The em rule: a show under 32 rows is painted whole and cuts no record. S1-276 D4: the
    // window right of one that crosses it (page rows about 76 to 88) does not hold its held area,
    // so it is no page hit.
    let stats = case("small", 12, &[(0, 80, 50, 50), (50, 80, 50, 50)]);
    assert_eq!(stats.page_hits, 0, "{stats:?}");
    // S1-238 (S): a page of one stroke. (5) A vertical hairline, page rows 59 to 95: the first window
    // cuts its list of pixels, the second holds it whole. (6) The first holds it whole, the second
    // does not. (7) Two segments, page rows about 79 to 83: the first window holds both, the second,
    // of the same rows, misses the right one.
    let line = "0 0 0 1 K 0 w 72 40 m 72 65 l S";
    let bent = "0 0 0 1 K 2 w 10 50 m 60 50 l 130 50 l S";
    for (name, content, windows) in [
        ("cut hairline", line, [(0, 80, 200, 50), (0, 50, 200, 50)]),
        ("whole hairline", line, [(0, 50, 200, 50), (0, 80, 200, 50)]),
        ("two segments", bent, [(0, 60, 200, 50), (0, 60, 50, 50)]),
    ] {
        let stats = serve(name, &Pdf::new(MEDIA, content), &windows);
        assert_eq!(stats.page_hits, 0, "{name}: {stats:?}");
    }
}

/// S1-233 P3 (T1): in the gs mode a `TK` group opened with `op` closes with the drawn set of its
/// last painted show ([`check_crop`]): here that show lies above the window, and is not cut.
#[test]
fn text_co_cut() {
    let mut pdf = Pdf::new(
        MEDIA,
        "0 0 0.3 0 k 0 0 144 108 re f BT /F1 24 Tf /A gs 1 0 0 0 k 10 45 Td (Window) Tj \
         /B gs 0 0 0 1 k 0 40 Td (Window) Tj ET",
    );
    let (fonts, objects) = font_objects(5);
    pdf.resources = format!(
        "/ExtGState << /A << /ca 0.5 /OP true /op true /OPM 1 >> \
         /B << /ca 1 /OP true /op true /OPM 1 >> >> {fonts}"
    );
    pdf.objects = objects;
    let mut options = Options::new(PPI);
    options.gs_mode = true;
    check_crop("co", &pdf, ROWS_WINDOW, &options);
}

/// S1-233 P3 (T1): two overlapping shows under a soft mask, wholly above the window, then a fill
/// inside it under the same mask ([`check_crop`]): a masked show is not cut.
#[test]
fn text_mask_cut() {
    let mut pdf = Pdf::new(
        MEDIA,
        "/S gs 0 0 0 1 k BT /F1 24 Tf 1 0 0 1 10 82 Tm (Window) Tj 1 0 0 1 14 84 Tm (Window) Tj ET \
         0 1 0 0 k 10 30 60 20 re f",
    );
    let (fonts, objects) = font_objects(6);
    pdf.resources =
        format!("/ExtGState << /S << /SMask << /S /Luminosity /G 5 0 R /BC [0.4] >> >> >> {fonts}");
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
         /Group << /S /Transparency /CS /DeviceGray >>",
        b"0.9 g 15.2 5.5 40.3 50.4 re f",
    )];
    pdf.objects.extend(objects);
    check_crop("mask", &pdf, ROWS_WINDOW, &Options::new(PPI));
}

/// S1-233 P3 (T2): a CID of a font that is not embedded keeps the glyph of the first code that
/// shows it (`first_code_holds_cid` of `ifpdf-font`): two codes of CID 34 with another
/// `/ToUnicode` each, the first shown in the put's rows alone, the second in the served window.
#[test]
fn first_code_served() {
    let mut pdf = Pdf::new(
        MEDIA,
        "BT /F1 24 Tf 0 0 0 1 k 10 87 Td <0001> Tj 0 -45 Td <0002> Tj ET",
    );
    pdf.resources = "/Font << /F1 5 0 R >>".into();
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n";
    pdf.objects = vec![
        b"<< /Type /Font /Subtype /Type0 /BaseFont /KozMinPr6N-Regular /Encoding 8 0 R \
          /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>"
            .to_vec(),
        b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /KozMinPr6N-Regular \
          /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 0 >> \
          /FontDescriptor 7 0 R /DW 1000 >>"
            .to_vec(),
        b"<< /Type /FontDescriptor /FontName /KozMinPr6N-Regular /Flags 4 \
          /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 \
          /StemV 80 >>"
            .to_vec(),
        stream(
            "",
            format!("{cmap}2 begincidchar\n<0001> 34\n<0002> 34\nendcidchar\nendcmap\n").as_bytes(),
        ),
        stream(
            "",
            format!("{cmap}2 beginbfchar\n<0001> <0042>\n<0002> <0043>\nendbfchar\nendcmap\n")
                .as_bytes(),
        ),
    ];
    check_served_pair(
        "first code",
        &pdf,
        &Options::new(PPI),
        (PUT_ROWS, ROWS_WINDOW),
    );
}

/// S1-233 P3 (T2): what TrueType bytecode leaves for a later load (`Library::remembered` of
/// `ifpdf-freetype`). Glyph A is shown in the put's rows alone, B in the served window. In each case
/// but `the zone read` and `over the cap` B's drawing depends on A having been loaded: without that
/// load the plates differ.
#[test]
fn bytecode_remembered() {
    // Glyph programs, along y: the four points of the wide bar up by the twilight point 1 (`READ`)
    // or by 4 px (`SHIFT`); the twilight point 1 up by 4 px (`MOVE`).
    const READ: &[u8] = &[
        0x00, 0xB3, 0, 1, 2, 3, // SVTCA[y], the points
        0xB0, 0, 0x15, 0xB0, 1, 0x46, // SZP2 twilight, GC[0] of its point 1
        0xB0, 1, 0x15, 0xB0, 4, 0x17, 0x38, // SZP2 glyph, SLOOP 4, SHPIX
    ];
    const SHIFT: &[u8] = &[0x00, 0xB4, 0, 1, 2, 3, 255, 0xB0, 4, 0x17, 0x38];
    const MOVE: &[u8] = &[0x00, 0xB1, 1, 255, 0xB0, 0, 0x15, 0x38];
    // As `MOVE`, then a POP of the empty stack: an error.
    const MOVE_FAIL: &[u8] = &[0x00, 0xB1, 1, 255, 0xB0, 0, 0x15, 0x38, 0x21];
    const PLAIN: &[u8] = &[0xB0, 0, 0x21]; // PUSHB 0, POP
    // SCANCTRL always on: a glyph without a program after it keeps the bars under a pixel.
    const SCAN: &[u8] = &[0xB8, 1, 255, 0x85];
    // INSTCTRL: no glyph programs (selector 1), the default graphics state for them (selector 2).
    const CONTROL: &[u8] = &[0xB1, 1, 1, 0x8E, 0xB1, 2, 2, 0x8E];
    // Function 0 is `SHIFT`, defined under 38 ppem alone: A's size (33), not B's (41).
    let define: Vec<u8> = [
        &[0x4B, 0xB0, 38, 0x50, 0x58, 0xB0, 0, 0x2C],
        SHIFT,
        &[0x2D, 0x59],
    ]
    .concat();
    const CALL: &[u8] = &[0xB0, 0, 0x2B];
    let programs = bombfonts::Programs {
        twilight: 16,
        ..Default::default()
    };
    let glyphs = |a, b| bombfonts::Programs {
        glyphs: [a, b],
        ..programs
    };
    let cases = [
        ("the zone read", 24, glyphs(READ, READ)),
        ("the zone moved", 24, glyphs(MOVE, READ)),
        ("the zone moved, then an error", 24, glyphs(MOVE_FAIL, READ)),
        // FreeType cuts the zone to twice the points and the CVT entries.
        (
            "over the cap",
            24,
            bombfonts::Programs {
                entries: 200,
                twilight: 300,
                ..glyphs(READ, READ)
            },
        ),
        ("the scan mode", 24, glyphs(SCAN, &[])),
        (
            "the graphics state",
            24,
            bombfonts::Programs {
                cvt: CONTROL,
                ..glyphs(PLAIN, SHIFT)
            },
        ),
        (
            "a function of the CVT program",
            30,
            bombfonts::Programs {
                cvt: &define,
                ..glyphs(PLAIN, CALL)
            },
        ),
        (
            "a function of the font program",
            30,
            bombfonts::Programs {
                font: &define,
                ..glyphs(PLAIN, CALL)
            },
        ),
    ];
    for (name, size, programs) in cases {
        let mut pdf = Pdf::new(
            MEDIA,
            &format!(
                "0 0 0 1 k BT /F1 24 Tf 10 87 Td (A) Tj ET BT /F1 {size} Tf 10 42 Td (B) Tj ET"
            ),
        );
        (pdf.resources, pdf.objects) = program_objects(5, &bombfonts::programmed(programs));
        check_served_pair(name, &pdf, &Options::new(PPI), (PUT_ROWS, ROWS_WINDOW));
    }
}

/// A page's font `/F1`: the strings that show its two glyphs, its dictionary and the objects from 5.
type ShownFont = ([&'static str; 2], &'static str, Vec<Vec<u8>>);

/// The descriptor (object 6) of a font whose program, under the key `program`, is object 5.
fn descriptor(name: &str, program: &str) -> Vec<u8> {
    format!(
        "<< /Type /FontDescriptor /FontName {name} /Flags 32 /FontBBox [0 0 1000 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 {program} 5 0 R >>"
    )
    .into_bytes()
}

/// [`bombfonts::random_cff`] as a Type 0 font.
fn cff_font(random: bool) -> ShownFont {
    let font = "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTestCid /Encoding /Identity-H \
                /DescendantFonts [7 0 R] >>";
    let objects = vec![
        stream("/Subtype /CIDFontType0C", &bombfonts::random_cff(random)),
        descriptor("/PdfeTestCid", "/FontFile3"),
        b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
           /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
           /FontDescriptor 6 0 R /DW 1000 >>"
            .to_vec(),
    ];
    (["<0001>", "<0002>"], font, objects)
}

/// A Type 1 program of [`bombfonts`] with its Length1 to Length3 as a simple font.
fn type1_font((program, [a, b, c]): (Vec<u8>, [usize; 3])) -> ShownFont {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /PdfeTestArray \
                /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>";
    let objects = vec![
        stream(&format!("/Length1 {a} /Length2 {b} /Length3 {c}"), &program),
        descriptor("/PdfeTestArray", "/FontFile"),
    ];
    (["(A)", "(B)"], font, objects)
}

/// [`bytecode_remembered`] for what charstrings leave with a face: the generator of the CFF operator
/// `random`, and the `BuildCharArray` of a Multiple Master Type 1 font. In `the array set` B's
/// height depends on A having been loaded. In `random` it no longer does (brief S1-239).
#[test]
fn charstrings_remembered() {
    let array = |elements, sets| type1_font(bombfonts::array_type1(elements, sets));
    let cases = [
        ("no random", cff_font(false)),
        ("random", cff_font(true)),
        ("the array read", array(4, false)),
        ("the array set", array(4, true)),
        ("the array over the cap", array(300, false)),
    ];
    for (name, ([a, b], font, objects)) in cases {
        let mut pdf = Pdf::new(
            MEDIA,
            &format!("0 0 0 1 k BT /F1 24 Tf 10 87 Td {a} Tj ET BT /F1 24 Tf 10 42 Td {b} Tj ET"),
        );
        pdf.resources = format!("/Font << /F1 {font} >>");
        pdf.objects = objects;
        check_served_pair(name, &pdf, &Options::new(PPI), (PUT_ROWS, ROWS_WINDOW));
    }
}

/// Brief S1-239: two processes draw a glyph whose height follows the charstring operator `random`
/// the same (engine principle 5), in a CFF and in a Type 1 font. A second render in this process
/// would not do: FreeType's own seeds are made of memory addresses, which a repeated call often
/// meets again, and only another process has others. A CID-keyed Type 1 program is in no page (the
/// engine's reader of `/FontFile` refuses one, it has no `eexec`): its test is in `ifpdf-freetype`.
#[test]
fn random_two_processes() {
    const CHILD: &str = "S1239_RANDOM_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let fonts = [
            ("CFF", cff_font(true)),
            ("Type 1", type1_font(bombfonts::random_type1())),
        ];
        for (name, ([a, b], font, objects)) in fonts {
            let content = format!("0 0 0 1 k BT /F1 90 Tf 5 5 Td {a} Tj 45 0 Td {b} Tj ET");
            let mut pdf = Pdf::new(MEDIA, &content);
            pdf.resources = format!("/Font << /F1 {font} >>");
            pdf.objects = objects;
            let drawn = plates(&open(&pdf.bytes()), &Options::new(600), false);
            println!("\nrandom: {name} {}", plates_hash(&to_gsref(&drawn)));
        }
        return;
    }
    let hashes = || -> Vec<String> {
        let out = std::process::Command::new(std::env::current_exe().expect("test"))
            .args(["--exact", "random_two_processes", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("process");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{text}");
        let lines = text.lines().filter(|line| line.starts_with("random: "));
        lines.map(str::to_owned).collect()
    };
    let first = hashes();
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(hashes(), first);
}

/// T-op of brief S1-215 P4: on `options` (a CMYK device) the window's notes equal the page's and
/// its plates the page's crop.
fn check_crop(name: &str, pdf: &Pdf, window: Window, options: &Options) {
    check_crop_in(name, (pdf, pdf), window, options);
}

/// [`check_crop`] with a reference page (S1-276 T-r0): the window's notes over `pdf` equal its
/// notes over `reference` (the page less the objects the window culls), its plates the crop of
/// the page's.
fn check_crop_in(name: &str, (pdf, reference): (&Pdf, &Pdf), window: Window, options: &Options) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let whole =
        ifpdf_render::render(&doc, &page, options).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut windowed = options.clone();
    windowed.window = Some(window);
    let got = ifpdf_render::render(&doc, &page, &windowed)
        .unwrap_or_else(|e| panic!("{name} window: {e}"));
    let referred = open(&reference.bytes());
    let referred_page = referred.page(1).expect("page 1").expect("page");
    let want = ifpdf_render::render(&referred, &referred_page, &windowed)
        .unwrap_or_else(|e| panic!("{name} reference: {e}"));
    assert_eq!(notes(&got), notes(&want), "{name}: notes");
    let want = crop(&whole.plates, &window, &unpainted_of(pdf, options));
    if let Some(diff) = first_difference(&got.plates, &want) {
        panic!("{name} {window:?}: {diff}");
    }
    check_rough(name, rough_differs(&doc, &windowed, false, &want));
}

/// The put window of T-op's and T-clip's served pair (brief S1-215 P4 (C)): rows 40 to 99, under
/// half of the page's rows, missing the drawings outside [`ROWS_WINDOW`]. It holds more rows than
/// the served [`ROWS_WINDOW`]: a culled drawing takes the shortcut only where the limits leave it
/// no less room than in the put (its walker's checks pass where they passed), and a window's
/// planes take room.
const SERVED_WINDOW: Window = Window {
    x: 0,
    y: 40,
    width: 200,
    height: 60,
};

/// After (C) (brief S1-215 P4): [`SERVED_WINDOW`] through a store puts the prepared page; then
/// [`ROWS_WINDOW`] through the store is served by it and equals its fresh render field by field.
fn check_served(name: &str, pdf: &Pdf, options: &Options) {
    check_served_pair(name, pdf, options, (SERVED_WINDOW, ROWS_WINDOW));
}

/// The window `put` through a store, then `served` through the store: it equals its fresh render
/// field by field and the crop of the page's plates. S1-291: it is served by exactly one of the
/// put's page record (S1-276 D4) and its prepared page (brief S1-215 P4 (C)). Returns the store's
/// counts.
fn check_served_pair(
    name: &str,
    pdf: &Pdf,
    options: &Options,
    (put, served): (Window, Window),
) -> KeptStats {
    let doc = Arc::new(open(&pdf.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut first = options.clone();
    first.window = Some(put);
    first.kept = Some(kept.clone());
    outcome(&doc, &first, false);
    let before = kept.stats();
    let mut second = options.clone();
    second.window = Some(served);
    let (fresh, _) = outcome(&doc, &second, false);
    second.kept = Some(kept.clone());
    let window = served;
    let (served, plates) = outcome(&doc, &second, false);
    assert_eq!(served, fresh, "{name}: served");
    let (_, whole) = outcome(&doc, options, false);
    let want = crop(&whole, &window, &unpainted_of(pdf, options));
    if let Some(diff) = first_difference(&plates, &want) {
        panic!("{name} {window:?}: {diff}");
    }
    let stats = kept.stats();
    let gained =
        (stats.page_hits - before.page_hits) + (stats.prepared_hits - before.prepared_hits);
    assert_eq!(gained, 1, "{name}: {stats:?}");
    assert_eq!(before.prepared_hits, 0, "{name}: {stats:?}");
    stats
}

/// The overprinted stroke of T-op, page rows 15 to 21, wholly outside [`ROWS_WINDOW`].
/// Bevel joins: the prepared page's box of a stroke (brief S1-215 P4 (C)) widens a miter join's by
/// its limit, so with the default limit of 10 the box would reach the windows' rows.
const OP_STROKE: &str = "/O gs 1 0 0 0 K 4 w 2 j 10 95 m 130 95 l S";

/// The fill of T-op inside [`ROWS_WINDOW`], in `/BM /CompatibleOverprint` without `op`: painted
/// only once an object with `op` was drawn (measurement S1-20, rule 4).
const CO_FILL: &str = "/C gs 0 1 0 0 k 20 45 40 20 re f";

/// T-op of brief S1-215 P4 (A), C0: in a transparency group an overprinted stroke wholly outside
/// the window's rows (cut by (A)), then the fill inside it that only `op_seen` paints. (1) The
/// stroke is visible: the window paints the fill as the page does. (2) The stroke is clipped away
/// by a triangle whose box holds the stroke's rows and whose area misses it: the uncut runs are
/// empty, so neither paints the fill. (3) S1-238 (S): the stroke's two pieces lie in a window's
/// rows, one on each side of its columns: it builds neither and paints the fill as the page does.
#[test]
fn overprint_cut() {
    let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> \
                     /C << /BM /CompatibleOverprint >> >>";
    let pages = [
        ("visible", format!("q {OP_STROKE} Q {CO_FILL}")),
        (
            "clipped",
            format!("q 100 60 m 144 60 l 144 100 l h W n {OP_STROKE} Q {CO_FILL}"),
        ),
    ];
    for (name, group) in &pages {
        let pdf = group_page(MEDIA, "/G Do", group, resources);
        check_crop(name, &pdf, ROWS_WINDOW, &Options::new(PPI));
        check_served(name, &pdf, &Options::new(PPI));
    }
    let beside = "q /O gs 1 0 0 0 K 4 w 10 50 m 20 50 l 120 50 m 130 50 l S Q \
                  /C gs 0 1 0 0 k 50 45 20 20 re f";
    let window = Window {
        x: 60,
        y: 50,
        width: 60,
        height: 50,
    };
    let pdf = group_page(MEDIA, "/G Do", beside, resources);
    check_crop("beside", &pdf, window, &Options::new(PPI));
    // S1-233 P3 (T1): an overprinted show (page rows 13 to 36) in place of the stroke.
    let show = "/O gs 1 0 0 0 k BT /F1 24 Tf 10 82 Td (Window) Tj ET";
    let (fonts, objects) = font_objects(6);
    let resources = format!("{resources} {fonts}");
    let mut pdf = group_page(MEDIA, "/G Do", &format!("q {show} Q {CO_FILL}"), &resources);
    pdf.objects.extend(objects);
    // Outlines, then bitmaps.
    for bitmaps in [false, true] {
        let mut options = Options::new(PPI);
        options.glyph_bitmap_in_compositor = bitmaps;
        let name = format!("text, bitmaps {bitmaps}");
        check_crop(&name, &pdf, ROWS_WINDOW, &options);
        check_served(&name, &pdf, &options);
    }
}

/// The page of T-mem (brief S1-221 P1), 144 pt (200 pixels) wide and `height` pt tall: under
/// `/G` (overprint on, `ca` 1, Normal) one stroke of 36 vertical lines of the page's height, then
/// one fill of 36 rectangles 1 pt wide of the page's height. `/U` is never set: it makes the page
/// composed (`research/27` §1: a sign counts whether used or not).
fn overprint_page(height: u32) -> Pdf {
    let lines: String = (0..36)
        .map(|i| {
            let x = 1.5 + 4.0 * f64::from(i);
            format!("{x} 0 m {x} {height} l ")
        })
        .collect();
    let rects: String = (0..36)
        .map(|i| format!("{} 0 1 {height} re ", 3 + 4 * i))
        .collect();
    let content = format!("/G gs 0 0 0 1 K 1 w {lines}S 1 0 0 0 k {rects}f");
    let mut pdf = Pdf::new(&format!("0 0 144 {height}"), &content);
    pdf.resources = "/ExtGState << /G << /OP true /op true /OPM 1 >> /U << /ca 0.5 >> >>".into();
    pdf
}

/// T-mem of brief S1-221 P1: S1-215 P4 (A) cuts an overprinted composed stroke and fill to the
/// window's rows, so a window of the same 16 rows spends no more on a page of 2000 rows than on a
/// page of 200 (at most 2 ×); built over the page's clip, their row records grow with the page's
/// height. The tall page is composed (else `path_cut` cuts before reading overprint), and its
/// window's plates and notes equal the page's crop (a window that drops the paths spends less).
#[test]
fn overprint_window_memory() {
    let window = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 16,
    };
    let (short, tall) = (overprint_page(144), overprint_page(1440));
    let memory = |name: &str, pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        if name == "tall" {
            let composed = ifpdf_render::compositor_enabled(
                &doc,
                &page,
                true,
                &std::collections::BTreeSet::new(),
            );
            assert!(composed.expect("compositor"), "{name}: not composed");
        }
        let mut options = Options::new(PPI);
        options.window = Some(window);
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent.memory
    };
    let (low, high) = (memory("short", &short), memory("tall", &tall));
    assert!(
        high <= 2 * low,
        "the tall page's window spends {high} bytes, the short page's {low}"
    );
    check_crop("overprint memory", &tall, window, &Options::new(PPI));
}

/// The page of T-clip (brief S1-215 P4 (B)) in a transparency group: a star clip over the window
/// with a fill inside the window's rows, a fill and an overprinted stroke outside them; a second
/// clip of 23 points, with a vertex beyond the fixed range where `far`, whose two fills lie
/// outside [`ROWS_WINDOW`] and outside both windows of the half pair.
fn clip_page(far: bool) -> Pdf {
    let star = "72 104 m 42.61 13.55 l 119.55 69.45 l 24.45 69.45 l 101.39 13.55 l h W n";
    let zigzag: Vec<String> = (0..20)
        .map(|i| format!("{} {:.1} l", 5 + (i % 2) * 5, 3.0 + f64::from(i) * 5.1))
        .collect();
    let spike = if far { "10000000 54 l" } else { "100 54 l" };
    let second = format!("5 3 m {} 60 105 l {spike} 60 3 l h W n", zigzag.join(" "));
    let group = format!(
        "q {star} 0 0 1 0 k 50 45 40 20 re f 0 1 0 0 k 50 80 40 15 re f \
         /O gs 1 0 0 0 K 4 w 50 15 m 100 15 l S Q \
         q {second} 0 0 0 1 k 20 85 30 10 re f 20 5 30 10 re f Q"
    );
    group_page(
        MEDIA,
        "/G Do",
        &group,
        "/ExtGState << /O << /OP true /op true /OPM 1 >> >>",
    )
}

/// T-clip of brief S1-215 P4 (B), C0: paths outside the window leave their clips unbuilt where
/// no output reads them. The window equals the page's crop, the far vertex's `pdf.gs_limit`
/// warning included; under an `edges` limit between the second clip's points and every other
/// path's, the window is refused as the page is; a window of half the rows cuts nothing, so the
/// second of a half pair is a page hit. S1-276 D0, D4: the window culls the fills under the second
/// clip, so neither the far vertex's warning nor the refusal arises there, and the half window
/// culls a fill, so its record serves no other window.
#[test]
fn clip_unbuilt() {
    let options = Options::new(PPI);
    // S1-276 T-r0: the window culls the fills under the far clip, so the clip is never built and
    // its `pdf.gs_limit` note does not arise: the reference is the page without the far vertex.
    check_crop_in(
        "clip",
        (&clip_page(true), &clip_page(false)),
        ROWS_WINDOW,
        &options,
    );
    check_served("clip", &clip_page(true), &options);
    // Without the vertex beyond the fixed range the second clip stays unbuilt: its fills take the
    // shortcut under its box, and the served window builds it no more than its fresh render.
    check_served("clip near", &clip_page(false), &options);
    let doc = open(&clip_page(false).bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut limited = Options::new(PPI);
    limited.limits.edges = 16;
    let whole = ifpdf_render::render(&doc, &page, &limited).map(|_| ());
    assert!(whole.is_err(), "the page under the edges limit");
    limited.window = Some(ROWS_WINDOW);
    let windowed = ifpdf_render::render(&doc, &page, &limited).map(|_| ());
    // S1-276 D0: the window culls the fills under the second clip, so it never builds the clip
    // and its refusal does not arise.
    assert!(windowed.is_ok(), "edges: {windowed:?}");
    let doc = Arc::new(open(&clip_page(true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let half = |y: i32, height: u32| {
        let mut options = Options::new(PPI);
        options.window = Some(Window {
            y,
            height,
            ..ROWS_WINDOW
        });
        options.kept = Some(kept.clone());
        outcome(&doc, &options, false).0
    };
    half(40, 80);
    let hits = kept.stats().page_hits;
    half(35, 90);
    // S1-276 D4: the first half window culls the fill above it (page rows 18 to 39), so its record
    // serves only its own held area.
    assert_eq!(kept.stats().page_hits, hits, "{:?}", kept.stats());
}

/// Diff review P1 of S1-233, finding 1 (decision 7 (d) of S1-215 P4): an image under a triangle
/// clip, whose draw reads the clip through `Device::clip_of` (S1-233 (K)). The page record put by
/// a window of half the rows, which builds the clip whole, serves a window under half of the rows,
/// whose fresh render reads it lazily, only if their results are equal field by field: here they
/// are not (the fresh render holds the lazy decision), so the window is served by the prepared
/// page and equals its fresh render.
#[test]
fn clip_of_unbuilt() {
    let mut pdf = Pdf::new(
        MEDIA,
        "q 20 20 m 124 20 l 72 90 l h W n q 30 0 0 20 57 30 cm /Im Do Q Q",
    );
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0, 90, 180, 255],
    )];
    let doc = Arc::new(open(&pdf.bytes()));
    let half = Window {
        y: 40,
        height: 80,
        ..ROWS_WINDOW
    };
    let under = Window {
        y: 70,
        ..ROWS_WINDOW
    };
    let (fresh, served, before, after) = put_then_serve(&doc, half, under, |_| {});
    assert_eq!(served, fresh);
    // S1-276 D4: the half window's record serves no window whose held area does not hold its
    // own; S1-291: its prepared page serves.
    assert_eq!(
        (after.page_hits, after.prepared_hits),
        (before.page_hits, before.prepared_hits + 1),
        "{after:?}"
    );
}

/// The exactness of (B) for strokes (coordinator's ruling 3, S1-215 P4), C0 at 72 ppi: under a
/// triangle clip whose widest row ends at x = 60.5 (its area's box ends at column 61, the box of
/// [`ifpdf_raster::clip::clip_bound`] too), two thin strokes outside the window's rows, both
/// outside the clip's area: one whose box (half the width and half a pixel past its line) ends
/// at 61.25, past the clip's box, is not drawn at all; one whose box reaches 60.75 is drawn, so
/// it counts in the note of strokes by the standard (ISO 32000-2 10.7.4: a thin width marks
/// every pixel it touches), as on the page.
#[test]
fn clip_box_reach() {
    let content =
        "q 10 98 m 60.5 98 l 10 68 l h W n 0.5 w 62 96 m 62 78 l S 61.5 96 m 61.5 78 l S Q";
    let pdf = Pdf::new(MEDIA, content);
    let options = Options::new(72);
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let whole = ifpdf_render::render(&doc, &page, &options).expect("page");
    assert!(!whole.warnings.is_empty(), "the thin stroke's note");
    let window = Window {
        x: 0,
        y: 50,
        width: 144,
        height: 50,
    };
    // S1-276 T-r0: the window culls both strokes (their rows miss it), so the thin one's note does
    // not arise there: the reference is the page without them.
    let reference = Pdf::new(MEDIA, "q 10 98 m 60.5 98 l 10 68 l h W n Q");
    check_crop_in("reach", (&pdf, &reference), window, &options);
}

/// T-box of brief S1-215 P4 (C), C0, on the tall page (600 rows at [`PPI`]): a horizontal stroke
/// 10 device pixels wide with butt caps whose path lies on row 296, 4 pixels above window B's
/// first row 300, paints that row (its box without the stroke's reach, the path ± 2, misses B by
/// 2 rows); a fill on rows 120 to 179 lies inside window A's rows and outside B's. A through a
/// store puts the prepared page with the stroke's outside work; B through the store is served by
/// it and equals B fresh, and B fresh is the page's crop. The diff review of P4: a second page has
/// a V stroke 40 pixels wide with the triangular join (`4 j`) whose vertex lies on row 265, 35
/// rows above B's first row: its join reaches B within 2 × the half-width (the raster stroker's
/// factor at `4 j`), but its box at √2 × the half-width and the pad misses B.
#[test]
fn stroke_box_reach() {
    let strokes = [
        ("box", "q 0 0 0 1 K 7.2 w 0 J 10 218.88 m 130 218.88 l S Q"),
        (
            "triangle",
            "q 0 0 0 1 K 28.8 w 0 J 4 j 10 244.8 m 70 241.2 l 130 244.8 l S Q",
        ),
    ];
    let options = Options::new(PPI);
    let a = Window {
        x: 0,
        y: 100,
        width: 200,
        height: 100,
    };
    let b = Window {
        x: 0,
        y: 300,
        width: 200,
        height: 100,
    };
    for (label, stroke) in strokes {
        let pdf = Pdf::new(TALL, &format!("{stroke} 0 1 0 0 k 20 302.4 100 43.2 re f"));
        check_crop(label, &pdf, b, &options);
        check_served_pair(label, &pdf, &options, (a, b));
    }
    // T-box columns (brief S1-232, step 2): a V stroke 4 pt wide with a miter join whose points
    // end at column 46, left of [`COLS_WINDOW`]'s first column 50: its miter tip (about 4.7 × the
    // half-width past the vertex) reaches columns 50 to 58; its box without the reach misses them.
    let pdf = Pdf::new(MEDIA, "q 0 0 0 1 K 4 w 0 j 10 60 m 33 65 l 10 70 l S Q");
    check_crop("columns", &pdf, COLS_WINDOW, &options);
}

/// The window of T-cols and T-box columns (brief S1-232, step 2): columns 50 to 109, rows 50 to
/// 99 of [`MEDIA`]'s 200 × 150 pixels.
const COLS_WINDOW: Window = Window {
    x: 50,
    y: 50,
    width: 60,
    height: 50,
};

/// T-cols (brief S1-232, step 2): a fill and a stroke at rows 62 to 88, inside
/// [`COLS_WINDOW`]'s rows, and at columns 152 to 190, outside its columns, build no row: the
/// window's plates equal the page's crop, and its `Spent::pixels` (samples written, the spans of a
/// row cut across the page's width included) equals that of the window without them.
#[test]
fn column_miss_cut() {
    let inside = "0 0 1 0 k 40 40 20 20 re f";
    let outside = "0 1 0 0 k 115 45 20 18 re f 0 0 0 1 K 3 w 1 j 112 50 m 135 60 l S";
    let options = Options::new(PPI);
    let pixels = |content: &str| {
        let pdf = Pdf::new(MEDIA, content);
        check_crop(content, &pdf, COLS_WINDOW, &options);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut windowed = options.clone();
        windowed.window = Some(COLS_WINDOW);
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &windowed);
        result.unwrap_or_else(|e| panic!("{content}: {e}"));
        spent.pixels
    };
    assert_eq!(pixels(&format!("{inside} {outside}")), pixels(inside));
}

/// T-cols served (brief S1-232, step 2), on the tall page (600 rows at [`PPI`]): the put `P`
/// (rows 100 to 199, columns 0 to 59), the served `S` (the same rows, columns 70 to 129) and `S2`
/// (rows 300 to 399, columns 0 to 59). Drawings, each a fill and a stroke: `A` in `P`, `B` in `S`,
/// `C` at columns 150 to 190 of `P`'s rows; on a second page also `D` at `C`'s columns and rows
/// 350 to 440, meeting `S2`'s rows and reaching past their end, away from `P`'s. Page one: `P`
/// then `S` through one store, `S` takes the shortcut at `C`'s two sites (columns in both) and at
/// `A`'s two, which `P` painted and keeps the outside record of by its second walk (brief S1-233
/// P2 (O)); page two: `P` then `S2`, which takes it at eight (`B`, `C`: columns in `P`, rows in
/// `S2`; `D`: rows in `P`, columns in `S2`; `A`: painted by `P`, rows in `S2`). Each served window equals its fresh render field by field. `D`'s reach
/// past `S2`'s rows makes a walk cut to them shorter than `P`'s record of a row miss.
#[test]
fn column_miss_served() {
    let window = |x: i32, y: i32| Window {
        x,
        y,
        width: 60,
        height: 100,
    };
    let (put, served, below) = (window(0, 100), window(70, 100), window(0, 300));
    let drawing = |x: f64| format!("{x} 316.8 28.8 21.6 re f {x} 306 m {} 302.4 l S ", x + 28.8);
    let abc = format!(
        "0 1 0 0 k 0 0 0 1 K 2 w 1 j {}{}{}",
        drawing(7.2),
        drawing(57.6),
        drawing(108.0)
    );
    let d = "108 115.2 28.8 64.8 re f 110 172.8 m 135 115.2 l S";
    for (pdf, second) in [
        (Pdf::new(TALL, &abc), served),
        (Pdf::new(TALL, &format!("{abc}{d}")), below),
    ] {
        let doc = Arc::new(open(&pdf.bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        // Every call replayed, as S1-232's shortcut tests ran (brief S1-233 P1, step 2).
        kept.replay_whole(true);
        let memory = Options::new(PPI).limits.memory;
        measured(&doc, &strip_options(put, memory, Some(&kept)));
        let before = kept.stats();
        let fresh = measured(&doc, &strip_options(second, memory, None));
        let got = measured(&doc, &strip_options(second, memory, Some(&kept)));
        assert_eq!(got, fresh, "{second:?}");
        let after = kept.stats();
        // S1-291: the prepared page serves this one; it keeps no outside answer, so no shortcut.
        assert_eq!(
            (after.prepared_hits, after.shortcuts),
            (before.prepared_hits + 1, before.shortcuts),
            "{second:?}: {after:?}"
        );
    }
}

/// The security review of S1-215 P4 step 3, C0: under a chain of `depth` equal triangle clips,
/// `fills` fills outside [`ROWS_WINDOW`]'s rows leave the chain unbuilt; the window's work.
fn chain_work(depth: usize, fills: usize) -> u64 {
    let clips = "0 0 m 144 0 l 72 108 l h W n ".repeat(depth);
    let drawn = "0 0 0 1 k 20 5 30 10 re f ".repeat(fills);
    let pdf = Pdf::new(MEDIA, &format!("q {clips}{drawn}Q"));
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(PPI);
    options.window = Some(ROWS_WINDOW);
    let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    result.unwrap_or_else(|e| panic!("{depth} clips, {fills} fills: {e}"));
    spent.work
}

/// The security review of S1-215 P4 step 3: the boxes of an unbuilt clip chain are computed once
/// per node, not per drawing, and charged to the page's work. More drawings cost as much under 40
/// clips as under one. S1-276 D1: the fills are culled by their own boxes, which miss the window,
/// so they make no clip call and the chain is never walked: the same drawings cost as much under
/// 40 clips as under one.
#[test]
fn clip_chain_linear() {
    let more = |depth| chain_work(depth, 60) - chain_work(depth, 30);
    assert_eq!(
        more(40),
        more(1),
        "30 more drawings under 40 clips and under one"
    );
    assert_eq!(
        chain_work(40, 30),
        chain_work(1, 30),
        "the chain's boxes not walked"
    );
}

/// The screen of the coordinator's decision 7 (brief S1-215 P4): page rows 20 to 109, a window
/// of a fill list that leaves page rows out.
const SCREEN: Window = Window {
    x: 0,
    y: 20,
    width: 200,
    height: 90,
};

/// The strip of the coordinator's decision 7 (brief S1-215 P4): page rows 50 to 69.
const STRIP: Window = Window {
    x: 0,
    y: 50,
    width: 200,
    height: 20,
};

/// A fill of 1000 edges (its working memory above the strip's plates) inside [`STRIP`]'s rows
/// (page rows 53 to 69); with `clip`, under a triangle clip that no other drawing reads; with
/// `outside`, also a fill inside [`SCREEN`] and outside the strip (rows 82 to 98).
fn strip_page(clip: bool, outside: bool) -> Pdf {
    let zigzag: String = (0..1000)
        .map(|i| format!("{:.1} {} l ", 20.0 + f64::from(i) * 0.1, 58 + (i % 2) * 12))
        .collect();
    let clip = if clip {
        "30 58 m 72 70 l 114 58 l h W n "
    } else {
        ""
    };
    let mut content = format!("q {clip}0 1 0 0 k 20 58 m {zigzag}h f Q");
    if outside {
        content.push_str(" 0 0 1 0 k 10 37 60 12 re f");
    }
    Pdf::new(MEDIA, &content)
}

/// `options` with the window `window`, the memory limit `memory` and the store `kept`.
fn strip_options(window: Window, memory: u64, kept: Option<&KeptDocument>) -> Options {
    let mut options = Options::new(PPI);
    options.window = Some(window);
    options.limits.memory = memory;
    options.kept = kept.cloned();
    options
}

/// A render's result, `Spent` and content counters as text.
fn measured(doc: &ifpdf_model::Document, options: &Options) -> String {
    let page = doc.page(1).expect("page 1").expect("page");
    format!("{:?}", ifpdf_render::render_measured(doc, &page, options))
}

/// The coordinator's decision 7 (brief S1-215 P4), (c): the page key holds no memory limit. After
/// the screen through a store, the strip at the same level with a smaller `limits.memory` is
/// served by the prepared page, and equals its fresh render field by field.
#[test]
fn smaller_memory_served() {
    let doc = Arc::new(open(&strip_page(true, true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let memory = Options::new(PPI).limits.memory;
    measured(&doc, &strip_options(SCREEN, memory, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(&doc, &strip_options(STRIP, memory / 2, None));
    let served = measured(&doc, &strip_options(STRIP, memory / 2, Some(&kept)));
    assert_eq!(served, fresh, "the strip through the store");
    let after = kept.stats();
    // S1-276 D4: the screen's record serves windows whose held area holds the screen's, which
    // the strip's does not; S1-291: the prepared page serves it.
    assert_eq!(
        after.page_hits + after.prepared_hits,
        before.page_hits + before.prepared_hits + 1,
        "{after:?}"
    );
}

/// The coordinator's decision 7 (brief S1-215 P4), (d): a strip that a store would serve charges
/// its own need to its own limit. `least` is the smallest memory limit at which the strip's fresh
/// render succeeds (found by halving); after the screen through a store, the strip through it
/// equals the fresh render at the screen's limit (first: a strip put through the store replaces
/// the screen's page record), is refused below `least` exactly as the fresh call, and at `least`
/// equals the fresh render. Three pages: the strip that the screen's page record serves under the
/// screen's limit (its drawing inside the strip's rows); with the clip, that the record does not
/// serve (a screen of half the page's rows or more leaves the clip's box uncounted, the strip
/// counts it); with the fill outside the strip, that the prepared page serves.
#[test]
fn smaller_memory_refused() {
    for (clip, outside) in [(false, false), (true, false), (true, true)] {
        let doc = Arc::new(open(&strip_page(clip, outside).bytes()));
        let page = doc.page(1).expect("page 1").expect("page");
        let memory = Options::new(PPI).limits.memory;
        let fits =
            |limit| ifpdf_render::render(&doc, &page, &strip_options(STRIP, limit, None)).is_ok();
        let (mut low, mut least) = (0u64, memory);
        assert!(fits(least) && !fits(low), "{clip} {outside}: the bounds");
        while least - low > 1 {
            let mid = low + (least - low) / 2;
            match fits(mid) {
                true => least = mid,
                false => low = mid,
            }
        }
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &strip_options(SCREEN, memory, Some(&kept)));
        for limit in [memory, least - 1, least] {
            let fresh = measured(&doc, &strip_options(STRIP, limit, None));
            let served = measured(&doc, &strip_options(STRIP, limit, Some(&kept)));
            assert_eq!(
                served, fresh,
                "{clip} {outside}: the strip at {limit} (least {least})"
            );
        }
    }
}

/// The put window of T-room and T-need (brief S1-232, step 1): page rows 0 to 39, apart from
/// [`ROWS_WINDOW`]'s.
const PUT_ROWS: Window = Window {
    x: 0,
    y: 0,
    width: 200,
    height: 40,
};

/// The smallest memory limit at which `window`'s fresh render of `doc` succeeds, by halving (as
/// `smaller_memory_refused`).
fn least_memory(doc: &ifpdf_model::Document, window: Window) -> u64 {
    least_limit(doc, window, |options, memory| {
        options.limits.memory = memory
    })
}

/// The smallest value of the limit `set` gives at which `window`'s fresh render of `doc` succeeds,
/// by halving from the default memory limit.
fn least_limit(
    doc: &ifpdf_model::Document,
    window: Window,
    set: impl Fn(&mut Options, u64),
) -> u64 {
    let page = doc.page(1).expect("page 1").expect("page");
    least_fit(|limit| {
        let mut options = Options::new(PPI);
        options.window = Some(window);
        set(&mut options, limit);
        ifpdf_render::render(doc, &page, &options).is_ok()
    })
}

/// The least limit that `fits`, up to the default memory limit.
fn least_fit(fits: impl Fn(u64) -> bool) -> u64 {
    let (mut low, mut least) = (0u64, Options::new(PPI).limits.memory);
    assert!(fits(least) && !fits(low), "the bounds");
    while least - low > 1 {
        let mid = low + (least - low) / 2;
        match fits(mid) {
            true => least = mid,
            false => low = mid,
        }
    }
    least
}

/// T-room (brief S1-232, step 1): the shortcut serves on a culled site's need, not on the room the
/// put had. [`PUT_ROWS`] paints one fill; [`ROWS_WINDOW`] paints a fill of 1000 edges (rows 53 to
/// 69) the put culled, so it has spent more work than the put before a run of three fills and two
/// strokes at rows 110 to 145 that both windows cull. After the put through a store, the served
/// window takes the shortcut at each of the five sites, and at the fill the put painted and kept
/// the outside record of by its second walk (brief S1-233 P2 (O)), and equals its fresh render
/// field by field.
#[test]
fn shortcut_on_need() {
    let zigzag: String = (0..1000)
        .map(|i| format!("{:.1} {} l ", 20.0 + f64::from(i) * 0.1, 58 + (i % 2) * 12))
        .collect();
    let content = format!(
        "0 1 0 0 k 20 58 m {zigzag}h f 0 0 1 0 k 10 90 60 10 re f \
         1 0 0 0 k 20 5 30 10 re f 60 5 30 10 re f 100 5 30 10 re f \
         0 0 0 1 K 3 w 1 j 10 20 m 130 22 l S 10 15 m 130 13 l S"
    );
    let doc = Arc::new(open(&Pdf::new(MEDIA, &content).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    // Every call replayed, as S1-232's shortcut tests ran (brief S1-233 P1, step 2).
    kept.replay_whole(true);
    let memory = Options::new(PPI).limits.memory;
    measured(&doc, &strip_options(PUT_ROWS, memory, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(&doc, &strip_options(ROWS_WINDOW, memory, None));
    let served = measured(&doc, &strip_options(ROWS_WINDOW, memory, Some(&kept)));
    assert_eq!(served, fresh, "the served window");
    let after = kept.stats();
    // S1-291: the prepared page serves this one; it keeps no outside answer, so no shortcut.
    assert_eq!(
        (after.prepared_hits, after.shortcuts),
        (before.prepared_hits + 1, before.shortcuts),
        "{after:?}"
    );
}

/// T-need (brief S1-232, step 1), the memory side: a fill of one path of 20,000 segments in a
/// transparency group, outside [`PUT_ROWS`] and [`ROWS_WINDOW`] (rows 113 to 145). S1-276: the
/// window culls it (D1), so it leaves the served window's least memory limit `L` that of the page
/// without it. After the put through a store at the default limit (memory is not in the page
/// key), the served window at `L − 1` is refused as its fresh render is, and at `L` equals its
/// fresh render, with no shortcut (D4: no prepared page).
#[test]
fn shortcut_memory_need() {
    let zigzag: String = (0..20_000)
        .map(|i| {
            let x = if i % 2 == 0 { 130 } else { 10 };
            format!("{x} {} l ", 6 + i % 20)
        })
        .collect();
    let fill = format!("0 0 0 1 k 10 5 m {zigzag}f");
    let page = |fill: &str| {
        let group = format!("/O gs 0 1 0 0 k 20 50 40 10 re f {fill}");
        let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> >>";
        Arc::new(open(&group_page(MEDIA, "/G Do", &group, resources).bytes()))
    };
    let least = least_memory(&page(&fill), ROWS_WINDOW);
    let without = least_memory(&page(""), ROWS_WINDOW);
    // S1-276 D1: the window culls the fill, so it sets none of the window's need.
    assert_eq!(without, least, "the fill sets the least");
    let doc = page(&fill);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    // Every call replayed, as S1-232's shortcut tests ran (brief S1-233 P1, step 2).
    kept.replay_whole(true);
    let memory = Options::new(PPI).limits.memory;
    measured(&doc, &strip_options(PUT_ROWS, memory, Some(&kept)));
    for limit in [least - 1, least] {
        let before = kept.stats();
        let fresh = measured(&doc, &strip_options(ROWS_WINDOW, limit, None));
        let served = measured(&doc, &strip_options(ROWS_WINDOW, limit, Some(&kept)));
        assert_eq!(
            served, fresh,
            "the served window at {limit} (least {least})"
        );
        let after = kept.stats();
        assert_eq!(fresh.contains("what: \"memory\""), limit < least, "{fresh}");
        // S1-276 D4: no prepared page is put, so no shortcut serves.
        assert_eq!(after.shortcuts, before.shortcuts, "{after:?}");
    }
}

/// [`strip_options`] at the default memory limit with `threads` threads.
fn threaded(window: Window, threads: usize, kept: Option<&KeptDocument>) -> Options {
    let mut options = strip_options(window, Options::new(PPI).limits.memory, kept);
    options.threads = threads;
    options
}

/// The coordinator's decision 8 (brief S1-215 P4), (b): the page key holds no thread count. The
/// page's 150 rows are within one default band (`Options::band_rows` 0: about 4 MiB of band
/// buffers), so one thread and 4 threads paint [`SCREEN`] in one band of the fill list. After the
/// screen through a store with one thread, the screen with 4 threads is served by its page record,
/// and [`STRIP`] at the same level with 2 threads by its prepared page (the record does not serve
/// the strip: `smaller_memory_refused`'s third page); each equals its fresh render field by field.
#[test]
fn threads_served() {
    let doc = Arc::new(open(&strip_page(true, true).bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
    for (window, threads, record) in [(SCREEN, 4, true), (STRIP, 2, false)] {
        let before = kept.stats();
        let fresh = measured(&doc, &threaded(window, threads, None));
        let served = measured(&doc, &threaded(window, threads, Some(&kept)));
        assert_eq!(served, fresh, "{window:?} at {threads} threads");
        let after = kept.stats();
        // S1-276 D4: the screen's record serves the screen, not the strip (its held area does
        // not hold the screen's); S1-291: the prepared page serves the strip.
        assert_eq!(
            (after.page_hits, after.prepared_hits),
            (
                before.page_hits + u64::from(record),
                before.prepared_hits + u64::from(!record)
            ),
            "{window:?} at {threads} threads: {after:?}"
        );
    }
}

/// The coordinator's decision 8 (brief S1-215 P4), (A): the tile sample raster of a tiling
/// pattern is charged once per thread (`device/tiles.rs`), so a page record whose phase A charged
/// it serves only a render of its own thread count. After [`tiling`]'s [`SCREEN`] through a store
/// with one thread, the screen with 4 threads takes no page record (the prepared page replays its
/// calls on the render's own device, which charges its own threads); the record it puts serves the
/// next screen with 4 threads. Each equals the fresh 4-thread render field by field,
/// `Spent::memory` included.
#[test]
fn tiling_threads() {
    let doc = Arc::new(open(&tiling().bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
    let fresh = measured(&doc, &threaded(SCREEN, 4, None));
    for hits in [0, 1] {
        let before = kept.stats();
        let served = measured(&doc, &threaded(SCREEN, 4, Some(&kept)));
        assert_eq!(served, fresh, "the screen at 4 threads, page hits +{hits}");
        let after = kept.stats();
        assert_eq!(after.page_hits, before.page_hits + hits, "{after:?}");
    }
}

/// A page of one fill inside [`SCREEN`] after a path of 1000 line segments: with `clip`, the path
/// ends in `W n` and clips the fill; without, in `n`. The operators and operands are the same.
fn clip_copy_page(clip: bool) -> Pdf {
    let zigzag: String = (0..1000)
        .map(|i| format!("{:.1} {} l ", 20.0 + f64::from(i) * 0.1, 30 + (i % 2) * 60))
        .collect();
    let end = if clip { "W n" } else { "n" };
    let content = format!("q 10 60 m {zigzag}h {end} 0 1 0 0 k 20 40 100 40 re f Q");
    Pdf::new(MEDIA, &content)
}

/// The previous diff review of brief S1-215 P4, finding 2 (the coordinator's decision 5: the
/// prepared page is charged to the store's limit): a clip copy in the prepared page charges its
/// path's segments. [`SCREEN`] of the clipped and the unclipped [`clip_copy_page`], each through
/// its own store: the same calls but for the clip, so the prepared pages' held bytes differ by at
/// least the clip path's 1000 segments (S1-291: a window render puts a prepared page again).
#[test]
fn clip_copy_charged() {
    let held = |clip: bool| {
        let doc = Arc::new(open(&clip_copy_page(clip).bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
        kept.stats()
    };
    let (clipped, plain) = (held(true), held(false));
    let segments = 1000 * std::mem::size_of::<ifpdf_content::Segment>() as u64;
    assert!(
        clipped.prepared_held >= plain.prepared_held + segments,
        "{segments}: {clipped:?} {plain:?}"
    );
}

/// The axial of T3 and T4 of brief S1-230 P1: along the page's width, extended both ways.
const AXIAL: &str = "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 144 0] \
    /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] \
    /C1 [0 0.3 1 0] /N 2.2 >> >>";

/// A page holding only `content`, its resources `resources`, objects from 5.
fn shading_page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new(MEDIA, content);
    pdf.resources = resources.into();
    pdf.objects = objects;
    pdf
}

/// T3 (a) of brief S1-230 P1: an axial pattern fill under `/ca 0.5` covering the window, whose
/// left edge (device x 20.7) puts its any-part column 20 outside its rounded point frame (from
/// x 21); every other edge lies on a pixel boundary. The window keeps the page's note that gs trims
/// that edge, which only spans outside the window give (D2 (iii)). T2 of brief S1-231 P1: the draw
/// is cut, the note is its probe's (D1), and the probe charges the page's colour work nothing.
#[test]
fn shading_notes_edge() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![AXIAL.as_bytes().to_vec()],
    );
    check_notes("edge", &pdf, NOTES_WINDOW, "the coverage is as for a fill");
    check_shading_work("edge", &pdf);
}

/// T2 of brief S1-231 P1, on C0: the window's `Spent::color` and `Spent::shade_pieces` are the
/// page's, so a cut draw's probe (D1) neither charges the converter nor counts its pieces.
fn check_shading_work(name: &str, pdf: &Pdf) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let spent = |window: Option<Window>| {
        let mut options = Options::new(PPI);
        options.window = window;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent
    };
    let (got, whole) = (spent(Some(NOTES_WINDOW)), spent(None));
    assert_eq!(
        (got.color, got.shade_pieces),
        (whole.color, whole.shade_pieces),
        "{name}: the window's colour work and pieces, the page's"
    );
}

/// T3 of brief S1-231 P1: the page of [`shading_notes_edge`] with a pattern whose axial starts at
/// user x 60, unextended, and whose `/Background` paints the rest of the fill: only the background
/// paints the edge column 20 outside the frame. The window keeps the page's note, which the probe
/// gives from the background rows (D1).
#[test]
fn shading_notes_background() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [60 0 144 0] \
               /Extend [false false] /Background [0 0.2 0.6 0] /Function << /FunctionType 2 \
               /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 2.2 >> >>"
                .to_vec(),
        ],
    );
    check_notes(
        "background",
        &pdf,
        NOTES_WINDOW,
        "the coverage is as for a fill",
    );
    // T2's assertion, as the brief's T3 names it. It guards nothing T2 does not: the probe stops
    // at its first background row, before any piece or function call, and the background colour
    // hits the device cache (R6 leaves it green).
    check_shading_work("background", &pdf);
}

/// The diff review of brief S1-231 P1, finding 1 (D1, D3): the page of
/// [`shading_notes_background`] with a `Separation` whose tint transform is valid at 0 (the first
/// colour) and faults at the `/Background` tint 0.5; `Spot` is unavailable, so the conversion runs
/// the tint transform and refuses the background (a draft draw stops there, painting nothing). The
/// window's probe must stop at the same place: its notes are the page's, which hold no edge note.
#[test]
fn shading_notes_refused() {
    let pdf = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceCMYK 6 0 R] \
               /Coords [60 0 144 0] /Extend [false false] /Background [0.5] /Function \
               << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.4] /N 1 >> >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup 0.4 gt { pop pop } { dup dup dup } ifelse }",
            ),
        ],
    );
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let notes =
        |r: &ifpdf_render::Rendered| format!("{:?}\n{:?}\n{:?}", r.warnings, r.repairs, r.skipped);
    let mut options = configs()
        .into_iter()
        .find(|c| c.name == "C0")
        .expect("C0")
        .options;
    options.draft = true;
    options.unavailable = vec![b"Spot".to_vec()];
    let whole = ifpdf_render::render(&doc, &page, &options).expect("the page");
    options.window = Some(NOTES_WINDOW);
    let got = ifpdf_render::render(&doc, &page, &options).expect("the window");
    assert_eq!(notes(&got), notes(&whole), "the window's notes, the page's");
}

/// T3 (b) of brief S1-230 P1: a type 1 shading over the page whose type 4 function takes the
/// square root of 0.8 − y: it faults for the parameters of the page's rows above device row 30
/// (above the window) and paints elsewhere. The page stops at its first pixel; the window keeps
/// its repair and paints nothing either (D2 (i)). In the draft: outside it the fault refuses.
#[test]
fn shading_notes_type1() {
    let pdf = shading_page(
        "/Sh0 sh",
        "/Shading << /Sh0 5 0 R >>",
        vec![
            b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
               /Matrix [144 0 0 108 0 0] /Function 6 0 R >>"
                .to_vec(),
            stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.8 exch sub sqrt pop dup 1 exch sub 0 0 }",
            ),
        ],
    );
    check_notes_in(
        "type 1",
        &pdf,
        NOTES_WINDOW,
        "function evaluation error",
        true,
    );
}

/// A Coons patch of T3 (c) in the 255 × 255 grid: its sides bent by `a`, its corner order turned by
/// `turn` quarters, its corner grays `grays` (in the order of the unturned corners).
fn coons_patch(a: i32, turn: usize, grays: [u8; 4]) -> Vec<u8> {
    let points = [
        (0, 0),
        (-a / 2, 85),
        (a, 170),
        (0, 255),
        (85, 255 - a / 2),
        (170, 255 + a / 3),
        (255, 255),
        (255 - a, 170),
        (255 + a / 2, 85),
        (255, 0),
        (170, a / 2),
        (85, -a / 3),
    ]
    .map(|(x, y)| (20 + x * 215 / 255, 20 + y * 215 / 255));
    let byte = |v: i32| v.clamp(0, 255) as u8;
    let mut data = vec![0u8];
    for k in 0..12 {
        let (x, y) = points[(k + 3 * turn) % 12];
        data.extend([byte(x), byte(y)]);
    }
    data.extend((0..4).map(|k| grays[(k + turn) % 4]));
    data
}

/// T3 (c) of brief S1-230 P1: an `sh` of one Coons patch with curved sides and four distinct
/// corner grays under a clip wholly left of the window. On the first page only the closing of a
/// top-level piece's side u0 draws a wedge whose gs colour differs, on the second only a closing
/// of a cut by v (`measurements.md`, 'T3 (c)'). The window keeps the page's note, which those
/// closings' pixels outside the window give (D1, uncut operations).
#[test]
fn shading_notes_list() {
    for (name, a, turn, grays) in [
        ("u0", 20, 1, [0, 80, 160, 255]),
        ("cut by v", 20, 0, [200, 40, 250, 90]),
    ] {
        let pdf = shading_page(
            "q 5 5 70 95 re W n 1 0 0 1 5 5 cm /Sh0 sh Q",
            "/Shading << /Sh0 5 0 R >>",
            vec![stream(
                "/ShadingType 6 /ColorSpace /DeviceGray /BitsPerCoordinate 8 \
                 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 70 0 95 0 1]",
                &coons_patch(a, turn, grays),
            )],
        );
        check_notes(name, &pdf, NOTES_WINDOW, "wedges at the joints");
    }
}

/// T3 (d) of brief S1-230 P1: the axial of `shading_rules.rs`'s
/// `huge_terms_under_clip_by_standard` (a CTM of 10⁶, its corners outside fixed) under a clip
/// wholly left of the window whose box does not start at 0. The window keeps the page's note,
/// which the fallback path's pixels outside the window give (D1, uncut operations).
#[test]
fn shading_notes_far() {
    let pdf = shading_page(
        "q 20 30 50 60 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh Q",
        "/Shading << /Sh0 5 0 R >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 50 0 150] \
               /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] \
               /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >> >>"
                .to_vec(),
        ],
    );
    check_notes("far", &pdf, NOTES_WINDOW, "corners outside fixed");
}

/// T4 of brief S1-230 P1, on C0: `page` with the rectangle `50 10 90 90` (holding [`NOTES_WINDOW`],
/// 4.3 times its area) and its reference with the window's own rectangle `79.2 36 43.2 43.2`.
/// (a) At the window their `Spent::pixels` differ by less than one window area: an uncut draw
/// counts its pixels outside the window, which the reference lacks. (b) The window's
/// `Spent::shade_pieces` is the whole page's: no piece is culled by the window.
fn check_shading_cut(name: &str, page: impl Fn(&str) -> Pdf) {
    let spent = |pdf: &Pdf, window: Option<Window>| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(PPI);
        options.window = window;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        spent
    };
    let pdf = page("50 10 90 90");
    let got = spent(&pdf, Some(NOTES_WINDOW));
    let reference = spent(&page("79.2 36 43.2 43.2"), Some(NOTES_WINDOW));
    let area = u64::from(NOTES_WINDOW.width) * u64::from(NOTES_WINDOW.height);
    assert!(
        got.pixels.abs_diff(reference.pixels) < area,
        "{name}: the window's pixels {}, the reference's {}",
        got.pixels,
        reference.pixels
    );
    let whole = spent(&pdf, None);
    assert_eq!(
        got.shade_pieces, whole.shade_pieces,
        "{name}: the window's pieces, the page's"
    );
}

/// T4 of brief S1-230 P1: an axial `sh` under the rectangle as a clip.
#[test]
fn shading_cut_sh() {
    check_shading_cut("sh", |rect| {
        shading_page(
            &format!("q {rect} re W n /Sh0 sh Q"),
            "/Shading << /Sh0 5 0 R >>",
            vec![AXIAL.as_bytes().to_vec()],
        )
    });
}

/// The pattern fill page of T4: an axial pattern fill of `rect`.
fn shading_fill_page(rect: &str) -> Pdf {
    shading_page(
        &format!("/Pattern cs /P0 scn {rect} re f"),
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![AXIAL.as_bytes().to_vec()],
    )
}

/// T4 of brief S1-230 P1: an axial pattern fill of the rectangle.
#[test]
fn shading_cut_fill() {
    check_shading_cut("fill", shading_fill_page);
}

/// T4 of brief S1-230 P1: the pattern fill on a page with a CMYK transparency group at `ca` 1:
/// composed on CMYK plates.
#[test]
fn shading_cut_group() {
    check_shading_cut("group", |rect| {
        let mut pdf = shading_fill_page(rect);
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        pdf
    });
}

/// T1 of brief S1-231 P1: the pattern fill under `/ca 0.5`, in a shading group whose note reads
/// spans leaving its frame: the draw is cut all the same (D1).
#[test]
fn shading_cut_edge() {
    check_shading_cut("edge", |rect| {
        let mut pdf = shading_fill_page(rect);
        let mut content = b"/G gs ".to_vec();
        content.extend_from_slice(&pdf.content);
        pdf.content = content;
        pdf.resources.push_str(" /ExtGState << /G << /ca 0.5 >> >>");
        pdf
    });
}

/// Brief S1-233 P1, step 2: `doc` put through a store by the window of `put` at the default
/// limits, then `served`'s window rendered fresh and through the store under `limits`: the two
/// results as text (`render_measured`) and the store's counters before and after the served
/// render.
fn put_then_serve(
    doc: &Arc<ifpdf_model::Document>,
    put: Window,
    served: Window,
    limits: impl Fn(&mut Options),
) -> (String, String, KeptStats, KeptStats) {
    put_under_then_serve(doc, (put, |_: &mut Options| {}), served, limits)
}

/// [`put_then_serve`] with the put under limits of its own: a limit of the page key (the work)
/// must be the served call's.
fn put_under_then_serve(
    doc: &Arc<ifpdf_model::Document>,
    (put, put_limits): (Window, impl Fn(&mut Options)),
    served: Window,
    limits: impl Fn(&mut Options),
) -> (String, String, KeptStats, KeptStats) {
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let mut options = Options::new(PPI);
    options.window = Some(put);
    put_limits(&mut options);
    options.kept = Some(kept.clone());
    measured(doc, &options);
    let mut options = Options::new(PPI);
    options.window = Some(served);
    limits(&mut options);
    let fresh = measured(doc, &options);
    options.kept = Some(kept.clone());
    let before = kept.stats();
    let got = measured(doc, &options);
    let after = kept.stats();
    // S1-276 D4: the served window's plates (those of its fresh render, which it equals) equal
    // the crop of the page's too, where it renders (a limit may refuse it).
    options.kept = None;
    let page = doc.page(1).expect("page 1").expect("page");
    if let Ok(rendered) = ifpdf_render::render(doc, &page, &options) {
        let whole = plates(doc, &Options::new(PPI), false);
        let want = crop(&whole, &served, &[]);
        if let Some(diff) = first_difference(&rendered.plates, &want) {
            panic!("{served:?}: {diff}");
        }
        check_rough("served", rough_differs(doc, &options, false, &want));
    }
    (fresh, got, before, after)
}

/// The put window of the T-need pages: page rows 0 to 39, columns 150 to 199.
const NEED_PUT: Window = Window {
    x: 150,
    y: 0,
    width: 50,
    height: 40,
};

/// T-need-skip (brief S1-233 P1, D1′ (N1)): a fill of 8000 edges on a page without the
/// compositor (as [`strip_page`]'s), outside both windows (page rows 117 to 144). S1-276: the
/// window culls it (D1), so it leaves the served window's least memory limit `L` that of the page
/// without it; after the put at the default limit (memory is not in the page key), the served
/// window at `L − 1` is refused as its fresh render is, before the replay, and at `L` both pass,
/// equal, the fill passed without a visit (S1-304 P1).
#[test]
fn need_skip() {
    let zigzag: String = (0..8000)
        .map(|i| {
            format!(
                "{:.3} {} l ",
                20.0 + f64::from(i) * 0.0125,
                4 + (i % 2) * 20
            )
        })
        .collect();
    let fill = format!("0 0 0 1 k 20 4 m {zigzag}h f");
    let page = |fill: &str| {
        let content = format!("0 1 0 0 k 20 50 40 10 re f {fill}");
        Arc::new(open(&Pdf::new(MEDIA, &content).bytes()))
    };
    let least = least_memory(&page(&fill), ROWS_WINDOW);
    let without = least_memory(&page(""), ROWS_WINDOW);
    // S1-276 D1: the window culls the fill, so it sets none of the window's need.
    assert_eq!(without, least, "the fill sets the least");
    let doc = page(&fill);
    for limit in [least - 1, least] {
        let (fresh, served, before, after) = put_then_serve(&doc, PUT_ROWS, ROWS_WINDOW, |o| {
            o.limits.memory = limit;
        });
        assert_eq!(served, fresh, "at {limit} (least {least})");
        assert_eq!(fresh.contains("what: \"memory\""), limit < least, "{fresh}");
        // S1-291: the prepared page serves the window that is not refused; no redo.
        let counts = |k: &KeptStats| (k.prepared_hits, k.units_skipped, k.redone);
        let (hits, skipped, redone) = counts(&before);
        let passed = u64::from(limit >= least);
        assert_eq!(
            counts(&after),
            (hits + passed, skipped + passed, redone),
            "{after:?}"
        );
    }
}

/// S1-233 P3 (T2), (J): as [`need_skip`], a show of outlines (`Keys::no_glyph_cache`) outside both
/// windows (page rows 121 to 145) whose first glyph needs the most memory and whose last the least:
/// the paint's need on record is the first one's. The served window is small: its planes take less
/// room than a glyph's walk. At `L − 1` the served window is refused as its
/// fresh render is, and at `L` they are equal. S1-276 D0: the window culls the show, so `L` is the
/// page's without it, and nothing is redone.
#[test]
fn text_need_skip() {
    let served_at = Window {
        x: 30,
        y: 60,
        width: 10,
        height: 20,
    };
    let page = |show: &str| {
        let content = format!("0 1 0 0 k 20 52 40 1 re f {show}");
        let mut pdf = Pdf::new(MEDIA, &content);
        (pdf.resources, pdf.objects) = font_objects(5);
        Arc::new(open(&pdf.bytes()))
    };
    let options = |window: Window, memory: Option<u64>| {
        let mut options = Options::new(PPI);
        options.keys.no_glyph_cache = true;
        options.window = Some(window);
        options.limits.memory = memory.unwrap_or(options.limits.memory);
        options
    };
    let least = |doc: &Arc<ifpdf_model::Document>| {
        least_fit(|limit| {
            let page = doc.page(1).expect("page 1").expect("page");
            ifpdf_render::render(doc, &page, &options(served_at, Some(limit))).is_ok()
        })
    };
    let shown = |text: &str| page(&format!("BT /F1 24 Tf 0 0 0 1 k 10 4 Td ({text}) Tj ET"));
    let doc = shown("@i");
    let (limit, last, without) = (least(&doc), least(&shown("i")), least(&page("")));
    // S1-276 D0: the window culls the show, so it needs no glyph's room: the least is the page's
    // without it.
    assert_eq!(
        (limit, last),
        (without, without),
        "{without} {last} {limit}"
    );
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let through = |mut options: Options| {
        options.kept = Some(kept.clone());
        measured(&doc, &options)
    };
    through(options(NEED_PUT, None));
    for memory in [limit - 1, limit] {
        let fresh = measured(&doc, &options(served_at, Some(memory)));
        let before = kept.stats();
        let served = through(options(served_at, Some(memory)));
        let after = kept.stats();
        assert_eq!(served, fresh, "at {memory} (least {limit})");
        assert_eq!(
            fresh.contains("what: \"memory\""),
            memory < limit,
            "{fresh}"
        );
        // No redo: the cull decides before the memory.
        assert_eq!(after.redone, before.redone, "{after:?}");
    }
}

/// A page of [`MEDIA`] whose ExtGState `/M` sets a luminosity soft mask of the group form 5 with
/// content `mask` and backdrop `bc`.
fn mask_page(content: &str, mask: &str, bc: &str) -> Pdf {
    let mut pdf = Pdf::new(MEDIA, content);
    pdf.resources = format!(
        "/ExtGState << /M << /SMask << /Type /Mask /S /Luminosity /G 5 0 R /BC [{bc}] >> >> >>"
    );
    pdf.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [{MEDIA}] \
             /Group << /S /Transparency /CS /DeviceGray >>"
        ),
        mask.as_bytes(),
    )];
    pdf
}

/// T-lost (brief S1-233 P1, step 2): a soft mask set by `gs`; `q`, a fill outside the served
/// window under it, `Q`; a fill inside the window under the same state. Put by a window holding
/// both fills; the served window equals its fresh render. Composed units are replayed in this part
/// (`design.md`, the coordinator's ruling 1): an equality test.
#[test]
fn mask_lost() {
    let pdf = mask_page(
        "/M gs q 0 0 1 0 k 10 80 40 20 re f Q 0.5 0.5 0 0 k 20 30 60 20 re f",
        "0.4 g 0 0 144 108 re f",
        "0",
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let put = Window {
        x: 0,
        y: 0,
        width: 120,
        height: 120,
    };
    let (fresh, served, before, after) = put_then_serve(&doc, put, ROWS_WINDOW, |_| {});
    assert_eq!(served, fresh);
    // S1-291: the put's prepared page serves this one.
    assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
}

/// T-mask (brief S1-233 P1, step 2): a luminosity soft mask with `/BC` whose content lies outside
/// the served window, set on a fill inside it: the served render equals the fresh one (an
/// equality test, as T-lost).
#[test]
fn mask_outside() {
    let pdf = mask_page(
        "/M gs 0 0.6 0.2 0 k 15 25 80 25 re f",
        "0.2 g 110 95 30 10 re f",
        "0.7",
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let (fresh, served, before, after) = put_then_serve(&doc, NEED_PUT, ROWS_WINDOW, |_| {});
    assert_eq!(served, fresh);
    // S1-291: the put's prepared page serves this one.
    assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
}

/// S1-247: two images, each under a soft mask in its own `q … Q`: one outside the served window,
/// the other inside on whole pixels, which has no note of the placement by the pixel centres. The
/// one outside has it where its pixels by the centres are not those of the fit of gs, where only the
/// pixels of its `/Mask` stream are not (the image of one sample in a group under the mask), and
/// where only the `/Interpolate` filter sees the wider box (it runs past the page's edge); not where
/// nothing differs. The served window equals its fresh render, the note included.
#[test]
fn images_under_a_mask_beside_the_window() {
    let images = |outside: &str, group: &str| {
        let content = format!("{outside} q /M gs 36 0 0 18 36 36 cm /Im Do Q");
        let mut pdf = mask_page(&content, "0.4 g 0 0 144 108 re f", "0");
        let names = "/XObject << /Im 6 0 R /Up 7 0 R /One 8 0 R /Cut 9 0 R /Z 11 0 R >>";
        pdf.resources.push_str(names);
        let image = |side: usize, keys: &str, data: &[u8]| {
            let dict = "/Type /XObject /Subtype /Image";
            stream(&format!("{dict} /Width {side} /Height {side} {keys}"), data)
        };
        let gray = "/ColorSpace /DeviceGray /BitsPerComponent 8";
        let samples = [0, 90, 180, 210];
        pdf.objects.extend([
            image(2, gray, &samples),
            image(2, &format!("{gray} /Interpolate true"), &samples),
            image(1, gray, &[90]),
            image(1, &format!("{gray} /Mask 10 0 R"), &[90]),
            image(
                7,
                "/ImageMask true /BitsPerComponent 1",
                &[0xaa, 0x54, 0xaa, 0x54, 0xaa, 0x54, 0xaa],
            ),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [{MEDIA}] /Group << /S /Transparency >> \
                     /Resources << {names} >>"
                ),
                group.as_bytes(),
            ),
        ]);
        Arc::new(open(&pdf.bytes()))
    };
    // In pixels of the page: 20.3 to 59.8 by 10.3 to 29.8, and 20.4 to 211.1 by 10.2 to 29.9.
    let small = "28.44 0 0 14.04 14.616 86.544 cm";
    let wide = "q /M gs 137.304 0 0 14.184 14.688 86.472 cm";
    let form = "q /M gs /Z Do Q";
    for (what, outside, group, noted) in [
        (
            "the image",
            "q /M gs 40 0 0 20 10.3 80.4 cm /Im Do Q",
            "",
            true,
        ),
        // S1-276 D0: the image in the group (its own state holds no soft mask) is culled, so its
        // note does not arise in the window.
        ("its /Mask", form, &*format!("{small} /Cut Do"), false),
        ("no /Mask", form, &*format!("{small} /One Do"), false),
        ("the filter", &*format!("{wide} /Up Do Q"), "", true),
        ("no filter", &*format!("{wide} /Im Do Q"), "", false),
    ] {
        let doc = images(outside, group);
        let (fresh, served, before, after) = put_then_serve(&doc, PUT_ROWS, ROWS_WINDOW, |_| {});
        assert_eq!(served, fresh, "{what}");
        // S1-291: the put's prepared page serves this one.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        // S1-276 D4: the image records are a prepared page's answer, not reached; the image outside
        // is drawn (under a soft mask, not culled) and keeps its note.
        assert_eq!(after.images, before.images, "{what}: {after:?}");
        const NOTE: &str = "pixels whose centres lie inside it";
        assert_eq!(fresh.contains(NOTE), noted, "{what}: the note");
    }
}

/// T-restore (brief S1-233 P2, step 4): a unit outside the served window sets `/Perceptual ri`,
/// `1 j`, `10 w` and strokes a horizontal line under `/SA true`; a fill outside the window; then
/// a stroke without its own `w`, `j`, whose first segment touches the first line along its length,
/// and a fill follow inside the window. The stroke recognizer's memory of the first line, marked
/// by the fill, moves that segment (`Spent::gradient_after`). The served window equals its fresh
/// render: the state after the fill, passed without a visit (S1-304 P1), is the fresh one.
#[test]
fn jumped_state_restore() {
    let mut pdf = Pdf::new(
        MEDIA,
        "/G gs /Perceptual ri 1 j 10 w 0 0 1 0 K 20 81.432 m 100 81.432 l S \
         0 0.5 0 0 k 20 96 60 8 re f \
         0.5 0 0 0 K 20 71.532 m 100 71.532 l 60 45 l S 0 0.5 0.5 0 k 30 40 60 15 re f",
    );
    pdf.resources = "/ExtGState << /G << /SA true >> >>".into();
    let doc = Arc::new(open(&pdf.bytes()));
    let (fresh, served, before, after) = put_then_serve(&doc, NEED_PUT, ROWS_WINDOW, |_| {});
    assert_eq!(served, fresh);
    assert!(after.units_skipped > before.units_skipped, "{after:?}");
}

/// The squares of T-cells: the top-left corners in pixels at 1000 ppi. The first four are 4 pt
/// (56 pixels) wide: the first and fourth cross a 256 line into the only cell of the second
/// and fourth served windows they meet; the others are 3 to 5 pt, on and across the lines.
const SQUARES: [(f64, f64); 20] = [
    (236.0, 236.0),
    (620.0, 870.0),
    (1300.0, 700.0),
    (1010.0, 500.0),
    (490.0, 1010.0),
    (760.0, 240.0),
    (1530.0, 1270.0),
    (1780.0, 490.0),
    (240.0, 1260.0),
    (1270.0, 1010.0),
    (1530.0, 250.0),
    (750.0, 760.0),
    (1010.0, 1250.0),
    (1780.0, 1010.0),
    (490.0, 490.0),
    (100.0, 760.0),
    (1270.0, 100.0),
    (1900.0, 1270.0),
    (760.0, 1400.0),
    (1540.0, 760.0),
];

/// T-cells (brief S1-233 P2, step 4): `fills`' page at 1000 ppi (2000 × 1500 pixels: 8 × 6 cells
/// of 256) with [`SQUARES`] at its end; its 12 w stroke (pixels 336 to 1624 × 304 to 1163) and
/// its other path units go to coarser levels. Put by a window of 256 at (0, 0); served and
/// compared with fresh: a 256 on the grid (it meets the first square only outside the square's
/// top-left cell), a 256 across 2 × 2 cells, a 512, and a 256 that meets the 12 w stroke and the
/// fourth square only outside their top-left cells.
#[test]
fn cells_serve() {
    let squares: String = (SQUARES.iter().enumerate())
        .map(|(i, &(x, y))| {
            let size = if i < 4 { 4.0 } else { 3.0 + (i % 3) as f64 };
            // 72 / 1000 pt per pixel.
            let (x, y) = (x * 0.072, 108.0 - y * 0.072 - size);
            format!(
                "0.{} 0.3 0 0.1 k {x:.3} {y:.3} {size} {size} re f ",
                i % 9 + 1
            )
        })
        .collect();
    let pdf = Pdf::new(MEDIA, &format!("{FILLS} {squares}"));
    let doc = Arc::new(open(&pdf.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let square = |x, y, side| Window {
        x,
        y,
        width: side,
        height: side,
    };
    let mut options = Options::new(1000);
    options.window = Some(square(0, 0, 256));
    options.kept = Some(kept.clone());
    measured(&doc, &options);
    for window in [
        square(256, 256, 256),
        square(384, 640, 256),
        square(900, 300, 512),
        square(1024, 512, 256),
    ] {
        let mut options = Options::new(1000);
        options.window = Some(window);
        let fresh = measured(&doc, &options);
        options.kept = Some(kept.clone());
        let before = kept.stats();
        let served = measured(&doc, &options);
        let after = kept.stats();
        assert_eq!(served, fresh, "{window:?}");
        // S1-291: the put's prepared page serves this one; S1-304 P1: without a visit of every
        // unit outside.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        assert!(after.units_skipped > before.units_skipped, "{after:?}");
        assert_eq!(after.redone, 0, "{after:?}");
    }
}

/// The diff review of S1-233 P2, finding 2: a long run of units outside (fills, strokes of 2 and
/// 4 pt and `B`) between two units of a served window of 8 × 8 pixels, units 1 to 250 of the page,
/// passed without a visit where the record holds their facts (S1-304 P1). The last stroke outside
/// (unit 200) touches the next stroke of the window along its length under `/SA true` and only
/// fills follow it, so the recognizer's memory after the run is that stroke's (as T-restore). The
/// served window equals its fresh render field by field; so it does at its least work limit `L`
/// and at `L − 1`, the put under the same limit (the work is in the page key).
#[test]
fn jumped_blocks() {
    let grid: String = (1..=250)
        .map(|i| {
            let (x, y) = (4.0 + 5.4 * f64::from(i % 25), 4.0 + 5.4 * f64::from(i / 25));
            let shape = match i % 3 {
                _ if i == 200 => "1 j 10 w 20 81.432 m 100 81.432 l S".into(),
                1 if i < 200 => format!(
                    "{} w {x:.2} {y:.2} m {:.2} {:.2} l S",
                    2 + i % 2 * 2,
                    x + 4.0,
                    y + 2.0
                ),
                2 if i < 200 => format!(
                    "2 w {x:.2} {y:.2} m {:.2} {y:.2} l {x:.2} {:.2} l h B",
                    x + 3.0,
                    y + 3.0
                ),
                _ => format!("{x:.2} {y:.2} {} 3 re f", 2 + i % 4),
            };
            let (c, m) = (i % 9 + 1, i % 7 + 1);
            format!("0.{c} 0 0.{m} 0 k 0 0.{m} 0 0.{c} K {shape} ")
        })
        .collect();
    let mut pdf = Pdf::new(
        MEDIA,
        &format!(
            "/G gs 0 0 0.5 0 k 66 70 12 3 re f {grid}\
             0.5 0 0 0 K 10 w 20 71.532 m 100 71.532 l 60 60 l S \
             0 0.5 0 0 k 10 4 8 3 re f 30 4 8 3 re f"
        ),
    );
    pdf.resources = "/ExtGState << /G << /SA true >> >>".into();
    let doc = Arc::new(open(&pdf.bytes()));
    let window = Window {
        x: 96,
        y: 49,
        width: 8,
        height: 8,
    };
    let (fresh, served, before, after) = put_then_serve(&doc, NEED_PUT, window, |_| {});
    assert_eq!(served, fresh);
    assert!(after.units_skipped > before.units_skipped, "{after:?}");
    assert_eq!(after.redone, before.redone, "{after:?}");
    let least = least_limit(&doc, window, |options, work| options.limits.work = work);
    for limit in [least - 1, least] {
        let work = |options: &mut Options| options.limits.work = limit;
        let (fresh, served, before, after) =
            put_under_then_serve(&doc, (NEED_PUT, work), window, work);
        assert_eq!(served, fresh, "at {limit} (least {least})");
        // S1-291: the put's prepared page serves this one.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        assert!(after.units_skipped > before.units_skipped, "{after:?}");
        assert_eq!(after.redone, before.redone, "at {limit}: {after:?}");
    }
}

/// The diff review of S1-233 P2, finding 1: a closed page with a fill of 5 × 5 pt 1,000,000 pt left
/// of and above the page, at 576 ppi. A window at the page's top-left corner is unbounded to the
/// left and above and reaches the far fill's box over 31,250 × 31,250 cells of 256 pixels. It
/// equals its fresh render, and the served call does not walk those cells: the least CPU time of
/// its samples, each from a store of its own (a served window leaves a page record), is under
/// 100 ms (measured: 1.9 ms, with that walk 1.42 s).
#[test]
fn far_unit_served() {
    let pdf = Pdf::new(
        MEDIA,
        "0.5 0 0 0 k 2 90 10 10 re f 0 0 0.5 0 k -1000000 1000000 5 5 re f \
         0 0.5 0 0 k 100 60 10 10 re f",
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let options = |at: i32, kept: Option<&KeptDocument>| {
        let mut options = Options::new(576);
        options.window = Some(Window {
            x: at,
            y: at,
            width: 256,
            height: 256,
        });
        options.kept = kept.cloned();
        options
    };
    let fresh = measured(&doc, &options(0, None));
    let [least] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &options(512, Some(&kept)));
        let (spent, served) = cpu_time::spent(|| measured(&doc, &options(0, Some(&kept))));
        assert_eq!(served, fresh);
        spent
    });
    assert!(least.as_secs_f64() < 0.1, "{least:?}");
}

/// R-I4's test (brief S1-233 P1, step 2): an image drawn by `Do` outside the served window
/// (its operator sets the device's intent at `Do`, class (1) of S), then a fill outside the window
/// whose span opens with the `Q` that clears it, then a fill inside. S1-304 P1: the image and the
/// fill outside are passed without a visit, and the served window equals its fresh render.
#[test]
fn skipped_operators_restore() {
    let mut pdf = Pdf::new(
        MEDIA,
        "q 30 0 0 20 10 80 cm /Im Do Q 0 0 1 0 k 50 80 m 100 100 l 70 75 l h f \
         0.5 0 0 0 k 20 30 60 20 re f",
    );
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0, 90, 180, 255],
    )];
    let doc = Arc::new(open(&pdf.bytes()));
    let (fresh, served, before, after) = put_then_serve(&doc, NEED_PUT, ROWS_WINDOW, |_| {});
    assert_eq!(served, fresh);
    assert_eq!(after.units_skipped, before.units_skipped + 2, "{after:?}");
}

/// The put window of the tests of S1-304 P1's runs: page rows 0 to 119, columns 0 to 119.
const RUNS_PUT: Window = Window {
    x: 0,
    y: 0,
    width: 120,
    height: 120,
};

/// S1-304 P1 (D2, D3): what a run passed without a visit leaves for the paint inside
/// [`ROWS_WINDOW`] after it; each served window equals its fresh render. The fill outside is `FAR`,
/// the one inside `NEAR`.
///
/// - `erases`: a stroke with square caps between the two strokes of [`jumped_state_restore`]: the
///   recognizer forgets the first one at it, passed or drawn;
/// - `depth`: the run goes one `Q` under the level where the mask was used and two `q` up again:
///   the mask is lost at the least depth, not at the one after the run (the note of the standard);
/// - `registered`: the first `cs` of a Separation registers its colourant and makes the page's
///   gray a link, also where the put has registered it by an image the served window culls;
/// - `index`: the exact number of `sc` in an Indexed space, which a later paint reads.
#[test]
fn runs_keep_state() {
    const FAR: &str = "20 84 60 15 re f";
    const NEAR: &str = "20 45 60 15 re f";
    let mut erases = Pdf::new(
        MEDIA,
        "/G gs /Perceptual ri 1 j 10 w 0 0 1 0 K 20 81.432 m 100 81.432 l S \
         1 J 20 98 m 100 98 l S 0 J 0 0.5 0 0 k 20 96 60 8 re f \
         0.5 0 0 0 K 20 71.532 m 100 71.532 l 60 45 l S 0 0.5 0.5 0 k 30 40 60 15 re f",
    );
    erases.resources = "/ExtGState << /G << /SA true >> >>".into();
    let mut depth = mask_page(
        &format!("0 0.6 0.2 0 k /M gs q {NEAR} Q q q /N gs {FAR} Q 0.5 0 0 0 k {NEAR} Q"),
        "0.4 g 0 0 144 108 re f",
        "0",
    );
    depth.resources =
        (depth.resources).replacen("/ExtGState <<", "/ExtGState << /N << /SMask /None >>", 1);
    let mut registered = Pdf::new(
        MEDIA,
        &format!("/Perceptual ri q 40 0 0 20 10 82 cm /Im Do Q /S cs 0.5 scn {FAR} 0.5 g {NEAR}"),
    );
    let separation = "[/Separation /Spot /DeviceGray \
                      << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.2] /N 1 >>]";
    registered.resources = format!("/ColorSpace << /S {separation} >> /XObject << /Im 5 0 R >>");
    registered.objects = vec![stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {separation} \
             /BitsPerComponent 8"
        ),
        &[90],
    )];
    let mut index = Pdf::new(MEDIA, &format!("/IC cs 2.4999999 sc {FAR} {NEAR}"));
    index.resources = "/ColorSpace << /IC [/Indexed /DeviceCMYK 3 \
                       <00000000 00FF0000 FF000000 0000FF00>] >>"
        .into();
    let mut gray = Options::new(PPI);
    gray.color_gs = gray.color_gs.with(ColorKind::Gray);
    for (name, pdf, options) in [
        ("erases", erases, Options::new(PPI)),
        ("depth", depth, Options::new(PPI)),
        ("registered", registered, gray),
        ("index", index, Options::new(PPI)),
    ] {
        let stats = check_served_pair(name, &pdf, &options, (RUNS_PUT, ROWS_WINDOW));
        assert!(stats.units_skipped > 0, "{name}: {stats:?}");
    }
}

/// Brief S1-233 P3A: a page of `media`, its content `content` with the image `/Im` drawn over the
/// page at each `Do`.
fn clipped_images(media: &str, content: &str) -> Arc<ifpdf_model::Document> {
    Arc::new(open(&clipped_images_pdf(media, content).bytes()))
}

/// The file of [`clipped_images`], the image object 5.
fn clipped_images_pdf(media: &str, content: &str) -> Pdf {
    let height = media.rsplit(' ').next().expect("a media box");
    let draw = format!("q 144 0 0 {height} 0 0 cm /Im Do Q");
    let mut pdf = Pdf::new(media, &content.replace("Do", &draw));
    pdf.resources = "/XObject << /Im 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        &[0, 90, 180, 255],
    )];
    pdf
}

/// [`put_then_serve`] of [`PUT_ROWS`] and [`ROWS_WINDOW`] with `limits` in the put too, through a
/// store of `store` bytes.
fn put_then_serve_in(
    doc: &Arc<ifpdf_model::Document>,
    store: u64,
    limits: impl Fn(&mut Options),
) -> (String, String, KeptStats, KeptStats) {
    let kept = KeptDocument::new(doc.clone(), store);
    let options = |window, kept: Option<&KeptDocument>| {
        let mut options = Options::new(PPI);
        options.window = Some(window);
        options.kept = kept.cloned();
        limits(&mut options);
        options
    };
    measured(doc, &options(PUT_ROWS, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(doc, &options(ROWS_WINDOW, None));
    let served = measured(doc, &options(ROWS_WINDOW, Some(&kept)));
    (fresh, served, before, kept.stats())
}

/// T-area-need (brief S1-233 P3A (A)): an image over the page under a clip of 8000 edges, a set of
/// runs (its top edge rises), whose box crosses both windows, so each builds it whole. (1) The served window takes the put's area and
/// equals its fresh render, the work fields included. (2) The clip sets the served window's least
/// memory limit `L` (the page without it has a lower one): at `L` the area still comes from the
/// record, at `L − 1` the window is refused as its fresh render is. (3) Two such clips nested
/// under a clip cache of one entry: the inner one evicts the living outer one, which the third
/// draw builds again, so four builds of three nodes come from the record. (4) The put's window holds
/// the inner of two nested clips, so it builds the outer one over the window's rows first: the
/// record holds only the whole area, which the served window takes (S1-291: a window render puts
/// a prepared page with its clip areas again).
#[test]
fn clip_area_need() {
    let clip = |x: f64| {
        let zigzag: String = (0..8000)
            .map(|i| {
                let (dx, y) = (f64::from(i) * 0.0125, 56.0 + f64::from(i) * 0.0035);
                format!("{:.3} {:.3} l ", x + dx, y + f64::from(i % 2) * 4.0)
            })
            .collect();
        format!("{x} 6 m {zigzag}{:.3} 6 l h W n", x + 100.0)
    };
    let doc = clipped_images(MEDIA, &format!("q {} Do Q", clip(20.0)));
    let least = least_memory(&doc, ROWS_WINDOW);
    let without = least_memory(&clipped_images(MEDIA, "Do"), ROWS_WINDOW);
    assert!(
        without < least,
        "the clip sets the least: {without} {least}"
    );
    let default = Options::new(PPI).limits.memory;
    for limit in [default, least, least - 1] {
        let (fresh, served, before, after) = put_then_serve(&doc, PUT_ROWS, ROWS_WINDOW, |o| {
            o.limits.memory = limit;
        });
        assert_eq!(served, fresh, "at {limit} (least {least})");
        // S1-291: the put's prepared page serves this one.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        let refused = limit < least;
        assert_eq!(fresh.contains("what: \"memory\""), refused, "{fresh}");
        assert_eq!(
            after.clip_areas,
            before.clip_areas + u64::from(!refused),
            "{after:?}"
        );
    }
    let (a, b) = (clip(20.0), clip(30.0));
    let doc = clipped_images(MEDIA, &format!("q {a} Do q {b} Do Q Do q {b} Do Q Q"));
    let (fresh, served, before, after) =
        put_then_serve_in(&doc, u64::MAX, |o| o.limits.clip_cache = 1);
    assert_eq!(served, fresh, "a cache of one entry");
    assert_eq!(after.clip_areas, before.clip_areas + 4, "{after:?}");
    let (outer, inner) = ("10 6 m 72 107 l 134 6 l h", "50 88 m 72 100 l 94 88 l h");
    let content = format!("q {outer} W n q {inner} W n Do Q Do Q");
    let doc = clipped_images(MEDIA, &content);
    let (fresh, served, before, after) = put_then_serve_in(&doc, u64::MAX, |_| {});
    assert_eq!(served, fresh, "the outer clip cut in the put");
    assert_eq!(after.clip_areas, before.clip_areas + 1, "{after:?}");
}

/// T-area-store (brief S1-233 P3A (A)): an image on a page of [`TALL`] under a clip of bars of its
/// height, a short path with a large area (S1-291: a window render puts a prepared page with its
/// areas and records again). A store that cannot hold the area still serves the calls, and the
/// window builds its clip: (1) 12 bars, under the budget of an eighth of 1 MiB, but the calls'
/// first chunk takes the store whole; (2) 50 bars, over the budget of an eighth of 1.5 MiB, in
/// which their charge would fit. A store without a limit gives both areas. S1-238 (G): a fill by a
/// shading below both windows shares the budget, first come, first served: its record is kept
/// beside the area, or alone where the area is over the budget; (3) at the least store that holds
/// the area of 33 bars the record is not kept, one byte below it the record alone is. S1-238 P2
/// (M): a small image below both windows, drawn last, takes no record: both windows cull it (S1-276
/// D1).
#[test]
fn clip_areas_small_store() {
    let page = |bars: i32| {
        let path: String = (0..bars)
            .map(|i| {
                let step = 144.0 / f64::from(bars);
                format!("{:.2} 0 {:.2} 432 re ", f64::from(i) * step, step / 2.0)
            })
            .collect();
        let content = format!("q {path}W n Do Q /Pattern cs /P0 scn 20 20 60 60 re f");
        let mut pdf = clipped_images_pdf(TALL, &content);
        pdf.content.extend(b" q 20 0 0 20 100 20 cm /Im Do Q");
        pdf.resources
            .push_str(" /Pattern << /P0 << /PatternType 2 /Shading 6 0 R >> >>");
        pdf.objects.push(AXIAL.as_bytes().to_vec());
        Arc::new(open(&pdf.bytes()))
    };
    for (bars, store) in [(12, 1 << 20), (50, 3 << 19)] {
        let doc = page(bars);
        let small = (0, u64::from(bars == 50));
        for (store, (areas, records)) in [(store, small), (u64::MAX, (1, 1))] {
            let (fresh, served, before, after) = put_then_serve_in(&doc, store, |_| {});
            assert_eq!(served, fresh, "{bars} bars in {store}");
            assert_eq!(
                after.prepared_hits,
                before.prepared_hits + 1,
                "{bars} bars in {store}: {after:?}"
            );
            assert_eq!(
                (after.clip_areas, after.shadings, after.images),
                (
                    before.clip_areas + areas,
                    before.shadings + records,
                    before.images
                ),
                "{bars} bars in {store}: {after:?}"
            );
        }
    }
    let doc = page(33);
    let kept = |store: u64| {
        let (fresh, served, _, after) = put_then_serve_in(&doc, store, |_| {});
        assert_eq!(served, fresh, "33 bars in {store}");
        (after.clip_areas, after.shadings, after.images)
    };
    let least = least_fit(|store| kept(store).0 == 1);
    let (below, at) = (kept(least - 1), kept(least));
    assert_eq!((below, at), ((0, 1, 0), (1, 0, 0)), "{least}");
}

/// A sampled function of one input and `outputs` outputs, five samples rising and falling, so that
/// its monotonicity is decided by its table's marks.
fn sampled(outputs: usize) -> Vec<u8> {
    let samples: Vec<u8> = (0..5)
        .flat_map(|i| (0..outputs).map(move |k| [10u8, 200, 90, 250, 40][(i + k) % 5]))
        .collect();
    stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{}] /Size [5] /BitsPerSample 8",
            "0 1 ".repeat(outputs)
        ),
        &samples,
    )
}

/// Page (1) of T-shade: ten draws by a shading at the page's top, in cells of 22 x 20 pt, and at its
/// bottom a solid fill in their DeviceN space and a shading fill by their bare sampled function.
/// `before` is drawn first.
fn shades_page(before: &str) -> Pdf {
    let dn = "/ColorSpace [/DeviceN [/A /B] /DeviceCMYK 5 0 R]";
    let axial = |extra: &str, function: &str| {
        format!(
            "<< /ShadingType 2 {dn} /Coords [0 0 144 0] /Extend [true true] {extra} \
             /Function {function} >>"
        )
        .into_bytes()
    };
    let wide = include_bytes!("../../ifpdf-color/src/group/WideGamutCompat-v4.icc");
    let objects = vec![
        // 5: the tint transform; 6: the bare sampled function.
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ 0 0 }",
        ),
        sampled(2),
        // 7: axial; 8: free-form triangles over the second cell.
        axial("", "6 0 R"),
        stream(
            &format!(
                "/ShadingType 4 {dn} /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 \
                 /Decode [32 54 82 102 0 1] /Function 6 0 R"
            ),
            &[0, 0, 0, 0, 0, 255, 0, 120, 0, 120, 255, 255],
        ),
        // 9: cut by its `/BBox`.
        axial("/BBox [90 84 104 97]", "6 0 R"),
        // 10: a type 4 function whose first output leaves its `/Range`.
        axial("", "11 0 R"),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1]",
            b"{ dup 4 mul exch }",
        ),
        // 12: two sampled parts.
        axial(
            "",
            "<< /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
             /Functions [13 0 R 14 0 R] >>",
        ),
        sampled(2),
        sampled(2),
        // 15, 16: the soft mask's group and its shading.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /CS /DeviceGray >> \
             /Resources << /Shading << /Sh 16 0 R >> >>",
            b"q 116 82 22 20 re W n /Sh sh Q",
        ),
        b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [116 0 138 0] \
           /Function << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [1] /N 1 >> >>"
            .to_vec(),
        // 17 to 19: a group in its own ICC space, a shading of that space whose function leaves
        // [0, 1] within the space's `/Range`.
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 144 108] \
             /Group << /S /Transparency /I true /CS [/ICCBased 18 0 R] >> \
             /Resources << /Pattern << /P << /PatternType 2 /Shading 19 0 R >> >> >>",
            b"/Pattern cs /P scn 88 58 22 20 re f",
        ),
        stream("/N 3 /Range [-1 2 -1 2 -1 2]", wide),
        b"<< /ShadingType 2 /ColorSpace [/ICCBased 18 0 R] /Coords [0 0 144 0] \
           /Function << /FunctionType 2 /Domain [0 1] /C0 [0.1 0.2 0.3] /C1 [1.8 0.5 0.4] \
           /N 1 >> >>"
            .to_vec(),
        // 20: an axis left of its cell, which its `/Background` paints: a CalGray other than black is
        // a count of the page (`cal`), which the draw's question of black does not give.
        b"<< /ShadingType 2 /Coords [0 0 10 0] /Background [0.43] \
           /ColorSpace [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>] \
           /Function << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.43] /N 1 >> >>"
            .to_vec(),
    ];
    let content = format!(
        "{before} /Pattern cs /P7 scn 4 82 22 20 re f /P8 scn 32 82 22 20 re f \
         q 0 0 1 1 re W n /P7 scn 60 82 22 20 re f Q /P9 scn 88 82 22 20 re f \
         q /M gs 0 1 0 0 k 116 82 22 20 re f Q \
         /PW scn 4 58 22 20 re f /P10 scn 32 58 22 20 re f /P12 scn 60 58 22 20 re f \
         /P20 scn 116 58 22 20 re f /Fm Do \
         /DN cs 0.3 0.6 scn 4 4 40 20 re f /Pattern cs /P7 scn 60 4 40 20 re f"
    );
    let patterns: String = [7, 8, 9, 10, 12, 20]
        .map(|k| format!("/P{k} << /PatternType 2 /Shading {k} 0 R >> "))
        .concat();
    let resources = format!(
        "/ColorSpace << /DN [/DeviceN [/A /B] /DeviceCMYK 5 0 R] >> /XObject << /Fm 17 0 R >> \
         /Pattern << {patterns}/PW << /PatternType 2 /Shading 7 0 R \
         /ExtGState << /TR /Default >> >> >> \
         /ExtGState << /M << /SMask << /S /Luminosity /G 15 0 R >> >> >>"
    );
    shading_page(&content, &resources, objects)
}

/// The bottom of the page of T-shade: page rows 105 to 149.
const SHADES_BOTTOM: Window = Window {
    x: 0,
    y: 105,
    width: 200,
    height: 45,
};

/// T-shade (brief S1-238 P1, (G)): after the put at the page's top, a window at its bottom that
/// misses every shading there, then one that meets the first alone, through one store: each equals
/// its fresh render in every `Spent` field, and [`KeptStats::shadings`] counts the draws it missed
/// and does not cull (S1-276 D1: an `sh` whose clip's box misses the window is culled, and takes
/// no record).
/// Page (1): [`shades_page`]. Page (2): a radial `sh` without transparency, alone, so that the record
/// of the window that misses it would serve the one that meets it, were its extent forgotten. Page
/// (3), in the draft: a fill by a cubic table keeps no record, since the table's first evaluation
/// alone is charged the scan of its nodes.
#[test]
fn shadings_served() {
    let window = |x, y, width, height| Window {
        x,
        y,
        width,
        height,
    };
    let top = window(0, 0, 200, 72);
    let radial = shading_page(
        "q 10 60 60 40 re W n /Sh0 sh Q",
        "/Shading << /Sh0 5 0 R >>",
        vec![
            b"<< /ShadingType 3 /ColorSpace /DeviceCMYK /Coords [30 80 3 45 85 12] \
               /Extend [true true] /Function 6 0 R >>"
                .to_vec(),
            sampled(4),
        ],
    );
    let cubic = shading_page(
        "0 1 0 0 k 4 4 20 10 re f /Pattern cs /P0 scn 10 60 60 40 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 144 0] /Function 6 0 R >>"
                .to_vec(),
            stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [5] /Order 3 \
                 /Decode [-0.5 1.5 0 1 0 1 0 1] /BitsPerSample 8",
                &[
                    [10, 200, 90, 250],
                    [200, 90, 250, 40],
                    [90, 250, 40, 10],
                    [250, 40, 10, 200],
                    [40, 10, 200, 90],
                ]
                .concat(),
            ),
        ],
    );
    for (name, pdf, served) in [
        (
            "shadings",
            shades_page(""),
            // Each window misses ten draws, the mask's `sh` among them, which it culls.
            &[(SHADES_BOTTOM, 9), (window(0, 5, 38, 33), 9)][..],
        ),
        (
            "sh",
            radial,
            &[(SHADES_BOTTOM, 0), (window(0, 5, 100, 40), 0)][..],
        ),
        ("draft", cubic, &[(SHADES_BOTTOM, 0)][..]),
    ] {
        let doc = Arc::new(open(&pdf.bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let render = |window: Window, kept: Option<&KeptDocument>| {
            let mut options = strip_options(window, Options::new(PPI).limits.memory, kept);
            options.draft = name == "draft";
            measured(&doc, &options)
        };
        let put = render(top, Some(&kept));
        assert_eq!(put, render(top, None), "{name}: the put");
        for &(window, missed) in served {
            let before = kept.stats();
            let fresh = render(window, None);
            // The page draws what its notes tell: a value out of the space's reach, the pattern's
            // `/TR`, a type 4 function beyond its `/Range`.
            for note in ["pdf.gs_limit", "/TR /Default", "outside its /Range"] {
                assert_eq!(
                    fresh.contains(note),
                    name == "shadings",
                    "{name}: {note}: {fresh}"
                );
            }
            assert_eq!(render(window, Some(&kept)), fresh, "{name}: {window:?}");
            let after = kept.stats();
            assert_eq!(
                (after.shadings, after.redone),
                (before.shadings + missed, 0),
                "{name}: {window:?}: {after:?}"
            );
        }
    }
}

/// T4 of brief S1-309 P1: a pattern fill by a mesh whose `/Indexed` table is short, inside the put
/// window and outside the served one: that window's draw is answered from the kept record of the
/// shading and still tells the fill's repair, as its fresh render does.
#[test]
fn short_table_repair_served() {
    let pdf = shading_page(
        "0 1 0 0 k 4 4 20 10 re f /Pattern cs /P0 scn 10 60 60 40 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![stream(
            "/ShadingType 4 /ColorSpace [/Indexed /DeviceCMYK 2 <FF00000000FF>] \
             /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [10 70 60 100 0 255]",
            &[0, 0, 0, 0, 0, 255, 0, 1, 0, 120, 255, 2],
        )],
    );
    let top = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 72,
    };
    let stats = check_served_pair(
        "short table",
        &pdf,
        &Options::new(PPI),
        (top, SHADES_BOTTOM),
    );
    assert_eq!(stats.shadings, 1, "{stats:?}");
    // The served call equals this one in every field.
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(PPI);
    options.window = Some(SHADES_BOTTOM);
    let fresh = ifpdf_render::render(&doc, &page, &options).expect("the window");
    let told: Vec<_> = fresh
        .repaired
        .list
        .iter()
        .map(|r| (r.reason, r.code))
        .collect();
    assert_eq!(told, [("shading", "pdf.gs_repair")]);
}

/// An image XObject of `w` x `h` samples of `bits` bits in `space`, with the keys `extra`.
fn image_object(w: u32, h: u32, space: &str, bits: u32, extra: &str, data: &[u8]) -> Vec<u8> {
    stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {space} \
             /BitsPerComponent {bits} {extra}"
        ),
        data,
    )
}

/// A page of [`TALL`] with the objects `objects` and a solid fill at its bottom.
fn images_page(content: &str, resources: &str, objects: Vec<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new(TALL, &format!("{content} 0 1 1 0 k 10 10 100 60 re f"));
    pdf.resources = format!("/XObject << {resources} >>");
    pdf.objects = objects;
    pdf
}

/// Page (1) of T-image: at the page's top, /A, an Indexed image of 4 bits whose samples 0, 5, 10 and
/// 15 give whole indexes and whose last one, 8, alone gives the note of the index, twice: cut by the
/// columns of the put and whole inside it; /G, a gray image under `/Perceptual`, marked by its last
/// sample alone; /C, a DeviceCMYK image and its `/SMask`, both short, by different rows; /I, an image
/// in an ICCBased space of its own, whose first sample builds the link; /S, a DeviceCMYK image turned
/// by 30 degrees.
fn images_page_one() -> Pdf {
    let cmyk: Vec<u8> = (1..=24).map(|v| v * 10).collect();
    images_page(
        "q 60 0 0 30 80 390 cm /A Do Q q 60 0 0 30 5 390 cm /A Do Q \
         q 60 0 0 30 5 350 cm /G Do Q q 40 0 0 30 80 350 cm /C Do Q \
         q 40 0 0 20 5 320 cm /I Do Q q 34.64 20 -20 34.64 100 300 cm /S Do Q",
        "/A 5 0 R /G 6 0 R /C 7 0 R /I 9 0 R /S 11 0 R",
        vec![
            image_object(
                5,
                1,
                "[/Indexed /DeviceRGB 3 <000000FF000000FF00FFFFFF>]",
                4,
                "/Decode [0 3]",
                &[0x05, 0xAF, 0x80],
            ),
            image_object(
                4,
                1,
                "/DeviceGray",
                8,
                "/Intent /Perceptual",
                &[255, 255, 255, 128],
            ),
            image_object(2, 3, "/DeviceCMYK", 8, "/SMask 8 0 R", &cmyk[..20]),
            image_object(2, 4, "/DeviceGray", 8, "", &[255, 128, 64]),
            image_object(
                2,
                1,
                "[/ICCBased 10 0 R]",
                8,
                "",
                &[10, 200, 30, 40, 50, 60],
            ),
            stream(
                "/N 3",
                include_bytes!("../../ifpdf-color/profiles/sRGB.icc"),
            ),
            image_object(2, 2, "/DeviceCMYK", 8, "", &cmyk[..16]),
        ],
    )
}

/// T-image (brief S1-238 P2, (M)): after the put at the page's top, a window at its bottom that
/// misses every image there, through one store, then on page (1) one that meets the second /A: each
/// equals its fresh render in its plates, notes and every `Spent` field, [`KeptStats::images`]
/// counts the readings it missed, and the work that ran (the second value) has no `image_work`.
/// S1-276 D1, D4: a window that misses an image culls it (no note, no work), and no record serves
/// a window, so the store counts no reading.
/// Page (1): [`images_page_one`], six readings that can be kept; /S, whose rows charge work, is
/// none. Page (2): a gray image of 16 bits, all white, under `/Perceptual`, alone, since any gray
/// value would hide a false mark. Page (3): a JPEG image of 2.25 MiB that its store has no room
/// for, while it holds the prepared page (a chunk of 1 MiB) and its records: the decode reads the
/// memory limit, so it runs.
#[test]
fn images_served() {
    let window = |x, y, width, height| Window {
        x,
        y,
        width,
        height,
    };
    let (w, h) = (1024u32, 768u32);
    let rgb: Vec<u8> = (0..w * h)
        .flat_map(|k| [(k % w / 4) as u8, (k / w / 3) as u8, (k % 251) as u8])
        .collect();
    let jpeg = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w,
            height: h,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &rgb,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .expect("the JPEG");
    let alone =
        |object: Vec<u8>| images_page("q 120 0 0 90 10 330 cm /Im Do Q", "/Im 5 0 R", vec![object]);
    let white = image_object(2, 2, "/DeviceGray", 16, "/Intent /Perceptual", &[255; 8]);
    let dct = image_object(w, h, "/DeviceRGB", 8, "/Filter /DCTDecode", &jpeg);
    let bottom = window(0, 480, 200, 100);
    for (name, pdf, store, served) in [
        (
            "images",
            images_page_one(),
            u64::MAX,
            &[(bottom, false), (window(0, 0, 70, 70), true)][..],
        ),
        ("white", alone(white), u64::MAX, &[(bottom, false)][..]),
        ("jpeg", alone(dct), 2 << 20, &[(bottom, false)][..]),
    ] {
        let doc = Arc::new(open(&pdf.bytes()));
        let page = doc.page(1).expect("page 1").expect("page");
        let kept = KeptDocument::new(doc.clone(), store);
        let render = |window: Window, kept: Option<&KeptDocument>| {
            let options = strip_options(window, Options::new(PPI).limits.memory, kept);
            let mut plates: Vec<(u32, Plates)> = Vec::new();
            let (result, ran, content) =
                ifpdf_render::render_rows_measured(&doc, &page, &options, &mut |y, rows| {
                    plates.push((y, rows));
                    Ok(())
                });
            (plates, format!("{result:?} {content:?}"), ran)
        };
        render(window(0, 0, 150, 200), Some(&kept));
        // S1-276 D1, D4: `meets`, whether an image meets the window; one that misses it is culled
        // (no note, no work), and no record serves a window (no prepared page).
        for &(window, meets) in served {
            let before = kept.stats();
            let (plates, told, mut ran) = render(window, None);
            if !meets {
                for note in ["K = 1", "Indexed index"] {
                    assert!(!told.contains(note), "{name}: {note}: {told}");
                }
            }
            let got = render(window, Some(&kept));
            let after = kept.stats();
            assert_eq!(got.1, told, "{name}: {window:?}");
            assert!(got.0 == plates, "{name}: {window:?}: the plates");
            assert_eq!(ran.image_work != 0, meets, "{name}: {window:?}");
            // The image that meets the window is painted from the store's rows.
            ran.image_work = 0;
            assert_eq!(got.2, ran, "{name}: {window:?}: the work that ran");
            assert_eq!(
                (after.prepared_hits, after.images, after.redone),
                (before.prepared_hits + 1, before.images, 0),
                "{name}: {window:?}: {after:?}"
            );
        }
    }
}

/// An ICC v2 profile with Lab data and PCS (class `spac`): `wtpt` D50 and an identity lut16
/// `A2B0` of grid 2, as `lab_profile` of `tests/standard/colour.rs` (ICC.1:2001-04). Its Lab range
/// is L* 0…100, a* and b* −128…127.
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
    let tags: [(&[u8; 4], &Vec<u8>); 2] = [(b"wtpt", &wtpt), (b"A2B0", &lut)];
    let offset = 128 + 4 + 12 * tags.len();
    let mut table = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    for (sig, data) in tags {
        table.extend(sig);
        table.extend(((offset + body.len()) as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data.iter());
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    let size = offset + body.len();
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend([0u8; 4]);
    out.extend(0x0210_0000u32.to_be_bytes());
    out.extend(b"spacLab Lab ");
    out.extend([0u8; 12]);
    out.extend(b"acsp");
    out.extend([0u8; 28]);
    out.extend(&d50);
    out.extend([0u8; 48]);
    out.extend((tags.len() as u32).to_be_bytes());
    out.extend(table);
    out.extend(body);
    out
}

/// Brief S1-252, I1 (the coordinator's ruling 2): an ICCBased `/N 3` image without `/Decode`
/// whose Lab profile has a narrower `/Range` (its default `/Decode` is the profile's Lab range,
/// from the profile header) at the page's top. After the put, a window that misses it (the draw
/// served from its S1-238 record) and one that meets it (painted from the store's rows) each
/// equal their fresh render in plates, notes and every `Spent` field; the fresh draw reads the
/// header, and the work the served one ran has no `image_work`: it takes the header's answer from
/// the record. S1-276 D1: the window that misses the image culls it, so its fresh render reads no
/// header either.
#[test]
fn icc_lab_served_reads_no_header() {
    let window = |x, y, width, height| Window {
        x,
        y,
        width,
        height,
    };
    let samples = [200u8, 100, 40, 50, 180, 220, 128, 128, 128, 30, 60, 90];
    let pdf = images_page(
        "q 120 0 0 90 10 330 cm /Im Do Q",
        "/Im 5 0 R",
        vec![
            image_object(2, 2, "[/ICCBased 6 0 R]", 8, "", &samples),
            stream("/N 3 /Range [0 50 -20 20 -20 20]", &lab_profile()),
        ],
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let render = |window: Window, kept: Option<&KeptDocument>| {
        let options = strip_options(window, Options::new(PPI).limits.memory, kept);
        let mut plates: Vec<(u32, Plates)> = Vec::new();
        let (result, ran, content) =
            ifpdf_render::render_rows_measured(&doc, &page, &options, &mut |y, rows| {
                plates.push((y, rows));
                Ok(())
            });
        (plates, format!("{result:?} {content:?}"), ran)
    };
    render(window(0, 0, 150, 200), Some(&kept));
    for (window, meets) in [
        (window(0, 480, 200, 100), false),
        (window(0, 40, 200, 60), true),
    ] {
        let (plates, told, ran) = render(window, None);
        // S1-276 D1: a window that misses the image culls it before its header is read.
        assert_eq!(
            ran.image_work != 0,
            meets,
            "{window:?}: the fresh draw reads the header"
        );
        // The window that meets the image holds its marks only (the page's fill is below it).
        let inked = plates.iter().any(|(_, rows)| {
            rows.planes.iter().any(|plane| match &plane.samples {
                Samples::U8(v) => v.iter().any(|&x| x != 0),
                Samples::U16(v) => v.iter().any(|&x| x != 0),
            })
        });
        assert!(inked || !meets, "{window:?}: the image's marks");
        let got = render(window, Some(&kept));
        assert_eq!(got.1, told, "{window:?}");
        assert!(got.0 == plates, "{window:?}: the plates");
        assert_eq!(got.2.image_work, 0, "{window:?}: the work that ran");
    }
}

/// T-shade-need (brief S1-238 P1, (G)): the served window of T-shade under a limit one below its
/// least, then at it: refused as its fresh render is, then served from the records. The function
/// calls and the pieces are the same in every window and their limits are in the page key, so one
/// below them the put is refused too and nothing is kept. The memory is not in the key: a shading
/// fill of 500 edges at the page's top sets the least.
#[test]
fn shading_need() {
    let zigzag: String = (0..500)
        .map(|i| format!("{:.3} {} l ", 4.0 + f64::from(i) * 0.01, 84 + (i % 2) * 18))
        .collect();
    let doc = |before: &str| Arc::new(open(&shades_page(before).bytes()));
    let (plain, edges) = (
        doc(""),
        doc(&format!("/Pattern cs /P7 scn 4 84 m {zigzag}h f")),
    );
    let page = plain.page(1).expect("page 1").expect("page");
    let bottom = strip_options(SHADES_BOTTOM, Options::new(PPI).limits.memory, None);
    let count = ifpdf_render::render_measured(&plain, &page, &bottom).1;
    let least = least_memory(&edges, SHADES_BOTTOM);
    let under = strip_options(SHADES_BOTTOM, least - 1, None);
    let without = ifpdf_render::render(&plain, &page, &under);
    assert!(without.is_ok(), "the edges set the least");
    type Set = fn(&mut Options, u64);
    let ops: Set = |o, limit| o.color.function_ops = limit;
    let pieces: Set = |o, limit| o.limits.shade_pieces = limit;
    let memory: Set = |o, limit| o.limits.memory = limit;
    for (what, doc, least, set, put_set) in [
        ("function_ops", &plain, count.color.function_ops, ops, ops),
        ("shade_pieces", &plain, count.shade_pieces, pieces, pieces),
        ("memory", &edges, least, memory, |_, _| {}),
    ] {
        for limit in [least - 1, least] {
            let (fresh, served, before, after) = put_under_then_serve(
                doc,
                (PUT_ROWS, |o: &mut Options| put_set(o, limit)),
                SHADES_BOTTOM,
                |o| set(o, limit),
            );
            assert_eq!(served, fresh, "{what}: {limit} of {least}");
            let refused = fresh.contains(&format!("what: \"{what}\""));
            assert_eq!(refused, limit < least, "{what}: {limit} of {least}");
            // S1-291: the put's prepared page serves the window where the put kept one: under
            // `memory` (not in the key, the put under none), at both limits; under the function
            // calls and the pieces (in the key) the put is refused at both, its window drawing
            // more than the served one's least (S1-276 D1). A window not refused takes the put's
            // shading records.
            let put = u64::from(what == "memory");
            assert_eq!(
                after.prepared_hits,
                before.prepared_hits + put,
                "{what}: {after:?}"
            );
            assert_eq!(
                after.shadings > before.shadings,
                put == 1 && !refused,
                "{what}: {after:?}"
            );
        }
    }
}

/// R4 of S1-293, the listed differences of a rough render: by the name of a page (of the families
/// with the configuration) the count of its samples that differ from the exact window's, summed
/// over the windows of the test. A page not listed has none.
const ROUGH: &[(&str, u64)] = &[
    // Paths and clips are built over the held area alone: a fill's pixel on the window's edge
    // (row 3 of the map in S1-278's triage), and the layout rectangle of a shading, a fact of the
    // whole area, so its values by a step or two (rows 5 and 8).
    ("group fill C0", 2),
    ("group fill C2", 4),
    ("background C2", 582),
    ("edge C0", 58),
    ("edge C2", 7),
    ("references C0", 44),
    ("references C3", 7),
    // An object left out leaves no state to a later one (row 7): the drawn set a text knockout
    // group closes with, the overprint a `/CompatibleOverprint` fill waits for.
    ("co", 868),
    ("visible", 1653),
    ("beside", 841),
    ("text, bitmaps false", 1653),
    ("text, bitmaps true", 1653),
    // The tint image is cut to the window (D2) and its clip built over the window (row 5): either
    // one alone does not meet a tint fault above the window, which leaves the image out from there
    // on.
    ("tint fault, separation C0", 7943),
    ("tint fault, separation C2", 8084),
    ("tint fault, indexed C0", 7943),
    ("tint fault, indexed C2", 8084),
];

/// The samples of the rough render of `options` (a window) that differ from the exact plates `want`.
fn rough_differs(doc: &ifpdf_model::Document, options: &Options, rows: bool, want: &Plates) -> u64 {
    let mut options = options.clone();
    options.rough_window = true;
    let got = plates(doc, &options, rows);
    let size = |p: &Plates| {
        (
            p.width,
            p.height,
            p.bits,
            p.planes.len(),
            p.shared.is_some(),
        )
    };
    assert_eq!(size(&got), size(want), "{:?}", options.window);
    let differs = |a: &Samples, b: &Samples| match (a, b) {
        (Samples::U8(a), Samples::U8(b)) => a.iter().zip(b).filter(|(a, b)| a != b).count(),
        (Samples::U16(a), Samples::U16(b)) => a.iter().zip(b).filter(|(a, b)| a != b).count(),
        _ => panic!("bit depths differ"),
    };
    let planes = got.planes.iter().zip(&want.planes);
    let planes = planes.map(|(a, b)| differs(&a.samples, &b.samples));
    let shared = got
        .shared
        .iter()
        .zip(&want.shared)
        .map(|(a, b)| differs(a, b));
    planes.chain(shared).sum::<usize>() as u64
}

/// R4 of S1-293: `got` differing samples of the page `name` are those of [`ROUGH`].
fn check_rough(name: &str, got: u64) {
    let want = ROUGH
        .iter()
        .find(|(page, _)| *page == name)
        .map_or(0, |(_, n)| *n);
    assert_eq!(
        got, want,
        "{name}: the differing samples of the rough render"
    );
}

/// The windows of R2 and R6 of S1-293: a tile of the families' page and the strip of a pan to the
/// right, 20 columns of it in the tile.
const ROUGH_TILE: Window = Window {
    x: 20,
    y: 24,
    width: 100,
    height: 70,
};
const ROUGH_STRIP: Window = Window {
    x: 100,
    y: 24,
    width: 60,
    height: 70,
};

/// The options of `window` at [`PPI`], with S1-293's option as `rough`, through the store `kept`.
fn rough_options(window: Window, rough: bool, kept: Option<&KeptDocument>) -> Options {
    let mut options = Options::new(PPI);
    options.window = Some(window);
    options.rough_window = rough;
    options.kept = kept.cloned();
    options
}

/// The pages of R2 and R6 of S1-293: families whose rough windows meet every kind it leaves out.
const ROUGH_PAGES: [&str; 5] = [
    "text-composed",
    "images",
    "shadings",
    "transparency",
    "references",
];

/// What a render of `options` gives a viewer, as text: its plates, warnings, repairs, skipped kinds
/// and omissions, or its error (`Spent::memory` of a page hit differs from its put's where the
/// compositor's end sets the peak).
fn seen(doc: &ifpdf_model::Document, options: &Options) -> String {
    let page = doc.page(1).expect("page 1").expect("page");
    match ifpdf_render::render(doc, &page, options) {
        Ok(r) => format!(
            "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
            r.plates, r.warnings, r.repairs, r.skipped, r.omitted
        ),
        Err(error) => error.to_string(),
    }
}

/// R2 of S1-293, D3: a rough render puts no page record and no prepared page, so every exact render
/// after it on the same store, of the same window at k 1 (the last picture of a viewer without
/// smoothing), of a panned one and at k 2, equals the fresh one, plates and notes; and a rough render after them takes none of their pages: it equals a
/// fresh rough one.
#[test]
fn exact_after_rough() {
    for name in ROUGH_PAGES {
        let doc = Arc::new(open(&family(name).bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let rough = seen(&doc, &rough_options(ROUGH_TILE, true, None));
        let served = seen(&doc, &rough_options(ROUGH_TILE, true, Some(&kept)));
        assert_eq!(served, rough, "{name}: rough through a store");
        let stats = kept.stats();
        assert_eq!((stats.pages, stats.prepared), (0, 0), "{name}: {stats:?}");
        let double = |options: &mut Options| {
            options.ppi = 2 * PPI;
            options.window = Some(Window {
                x: 2 * ROUGH_TILE.x,
                y: 2 * ROUGH_TILE.y,
                width: 2 * ROUGH_TILE.width,
                height: 2 * ROUGH_TILE.height,
            });
        };
        type Set<'a> = &'a dyn Fn(&mut Options);
        let exact: [(&str, Window, Set); 3] = [
            ("k 1", ROUGH_TILE, &|_| {}),
            ("panned", ROUGH_STRIP, &|_| {}),
            ("k 2", ROUGH_TILE, &double),
        ];
        for (what, window, set) in exact {
            let of = |kept: Option<&KeptDocument>| {
                let mut options = rough_options(window, false, kept);
                set(&mut options);
                seen(&doc, &options)
            };
            assert_eq!(of(Some(&kept)), of(None), "{name}: exact, {what}");
        }
        let before = kept.stats();
        let served = seen(&doc, &rough_options(ROUGH_TILE, true, Some(&kept)));
        assert_eq!(served, rough, "{name}: rough after exact");
        let after = kept.stats();
        assert_eq!(
            (after.page_hits, after.prepared_hits),
            (before.page_hits, before.prepared_hits),
            "{name}: {after:?}"
        );
    }
}

/// R6 of S1-293: a tile and the strip of a pan rendered rough then exact, again and again, from two
/// threads on one store in opposite orders, while one of them also cancels exact renders halfway,
/// each of a window the store has no page record of: every exact render that finishes, the one after
/// a cancelled render included, equals the fresh one, notes, omissions and warnings included.
#[test]
fn rough_and_exact_interleave() {
    // The flag is polled once per 1024 operators or replayed calls: a tail of them, then a bar
    // across both windows that a page cut short does not have.
    let tail = "0 0 1 1 re f ".repeat(TAIL);
    let mut stopped = 0;
    for name in ROUGH_PAGES {
        let mut pdf = family(name);
        let content = std::mem::take(&mut pdf.content);
        pdf.content = [
            b"q ",
            &*content,
            b" Q ",
            tail.as_bytes(),
            b"40 50 80 2 re f",
        ]
        .concat();
        let doc = Arc::new(open(&pdf.bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let fresh = |window| seen(&doc, &rough_options(window, false, None));
        let start = Instant::now();
        let tile = fresh(ROUGH_TILE);
        let whole = start.elapsed();
        let strip = fresh(ROUGH_STRIP);
        let turn = std::sync::Barrier::new(2);
        // The exact results of three rounds, `None` for a cancelled one; none is judged before both
        // threads end.
        let rounds = |order: [Window; 2], cancels: bool| {
            let mut got = Vec::new();
            for round in 0..3 {
                for window in order {
                    turn.wait();
                    seen(&doc, &rough_options(window, true, Some(&kept)));
                    let exact = rough_options(window, false, Some(&kept));
                    if cancels {
                        let y = window.y + 1 + round;
                        let mut panned = exact.clone();
                        panned.window = Some(Window { y, ..window });
                        let cut = cancelled(&doc, &panned, whole / (2 << (2 * round)));
                        got.push((panned.window, cut));
                        got.push((panned.window, Some(seen(&doc, &panned))));
                    }
                    got.push((exact.window, Some(seen(&doc, &exact))));
                }
            }
            got
        };
        let (a, b) = std::thread::scope(|scope| {
            let other = scope.spawn(|| rounds([ROUGH_STRIP, ROUGH_TILE], false));
            let a = rounds([ROUGH_TILE, ROUGH_STRIP], true);
            (a, other.join().expect("the second thread"))
        });
        for (window, got) in a.into_iter().chain(b) {
            let window = window.expect("a window");
            let Some(got) = got else {
                stopped += 1;
                continue;
            };
            let want = match window {
                ROUGH_TILE => tile.clone(),
                ROUGH_STRIP => strip.clone(),
                panned => fresh(panned),
            };
            assert!(got == want, "{name} {window:?}: an exact render differs");
        }
    }
    assert!(stopped > 0, "no render was cancelled");
}

/// The fills of the page tail of [`rough_and_exact_interleave`].
const TAIL: usize = 4 * 1024;

/// The render of `options`, cancelled at the time `after` its start: `None`, or what it gives
/// where it ends before the flag.
fn cancelled(doc: &ifpdf_model::Document, options: &Options, after: Duration) -> Option<String> {
    let mut options = options.clone();
    options.cancel = ifpdf_host::Cancel::new();
    let cancel = options.cancel.clone();
    let got = std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(after);
            cancel.cancel();
        });
        seen(doc, &options)
    });
    (!got.starts_with("render.cancelled")).then_some(got)
}

/// R5 of S1-293, D4: the limits hold in a rough render. The window sizes of [`huge_window_refused`]
/// are refused by the same limit; under each limit a rough render has a least value of its own, no
/// larger than the exact render's, and one below it is refused by that limit.
#[test]
fn rough_limits() {
    let doc = open(&Pdf::new("0 0 20 10", "0 0 0 1 k 0 0 10 10 re f").bytes());
    let max = ifpdf_raster::MAX_SIDE;
    for (x, y, side, memory) in [(0, 0, max, None), (-490, -500, 1000, Some(1 << 20))] {
        let window = Window {
            x,
            y,
            width: side,
            height: side,
        };
        let refusal = |rough| {
            let mut options = rough_options(window, rough, None);
            options.ppi = 72;
            options.limits.memory = memory.unwrap_or(options.limits.memory);
            refused(&doc, &options).expect("a refusal")
        };
        assert_eq!(refusal(true), refusal(false), "{side} x {side}");
    }
    type Set = fn(&mut Options, u64);
    let memory: Set = |o, limit| o.limits.memory = limit;
    let work: Set = |o, limit| o.limits.work = limit;
    let pixels: Set = |o, limit| o.limits.pixels = limit;
    let image_work: Set = |o, limit| o.limits.image_work = limit;
    let pieces: Set = |o, limit| o.limits.shade_pieces = limit;
    let ops: Set = |o, limit| o.color.function_ops = limit;
    let strip = strip_page(true, true);
    let (images, shades) = (family("images"), shades_page(""));
    for (pdf, window, what, set) in [
        (&strip, STRIP, "memory", memory),
        (&strip, STRIP, "work", work),
        (&strip, STRIP, "pixels", pixels),
        (&images, ROUGH_TILE, "image_work", image_work),
        (&shades, SHADES_BOTTOM, "shade_pieces", pieces),
        (&shades, SHADES_BOTTOM, "function_ops", ops),
    ] {
        let doc = open(&pdf.bytes());
        let at = |rough, limit| {
            let mut options = rough_options(window, rough, None);
            set(&mut options, limit);
            refused(&doc, &options)
        };
        let least = |rough| least_fit(|limit| at(rough, limit).is_none());
        let (exact, rough) = (least(false), least(true));
        assert!(rough <= exact, "{what}: rough {rough}, exact {exact}");
        assert_eq!(
            at(true, rough - 1).as_deref(),
            Some(what),
            "{what}: {rough}"
        );
    }
}

/// The limit that refuses the render of `options`, `None` where it finishes.
fn refused(doc: &ifpdf_model::Document, options: &Options) -> Option<String> {
    let page = doc.page(1).expect("page 1").expect("page");
    match ifpdf_render::render(doc, &page, options) {
        Ok(_) => None,
        Err(ifpdf_render::Error::Limit { what, .. }) => Some(what.into()),
        Err(error) => Some(error.to_string()),
    }
}

/// D2 of S1-293: what a rough render leaves out whole. Each page holds one object above the window
/// whose own note (an unknown operator in a form's content, a pattern's `/TR /Default`) or counter
/// tells whether it was run: the exact render of the window has it, the rough one does not, and
/// both give the same picture. Of a clip or a tint image that crosses the window, the part outside.
#[test]
fn rough_leaves_out() {
    let form = |keys: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 20 10] {keys}"),
            b"0 0 0 1 k 0 0 20 10 re f zz",
        )
    };
    let group = "/Group << /S /Transparency /I true >>";
    let pattern = b"<< /PatternType 2 /ExtGState << /TR /Default >> /Shading << /ShadingType 2 \
        /ColorSpace /DeviceGray /Coords [0 0 60 0] /Function << /FunctionType 2 /Domain [0 1] \
        /C0 [0] /C1 [1] /N 1 >> >> >>"
        .to_vec();
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Filter /RunLengthDecode",
        &[3, 0, 90, 180, 250, 128],
    );
    let tint = stream(
        "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
         /ColorSpace [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N -1 >>]",
        &[10, 90, 180, 250],
    );
    // Work inside the window.
    const PLAIN: &str = " 0 1 0 0 k 5 5 40 10 re f";
    const BLEND: &str = " /H gs 0 1 0 0 k 5 5 40 10 re f";
    type Count = fn(&ifpdf_render::Rendered) -> u64;
    let note: Count = |r| {
        let notes = r.warnings.iter().chain(&r.repairs);
        let ran = |text: &str| text.contains("unknown operator") || text.contains("/TR /Default");
        notes.filter(|w| ran(&w.text)).count() as u64
    };
    let image_work: Count = |r| r.spent.image_work;
    let zigzag: String = (0..200)
        .map(|i| format!("{} {} l ", 5 + (i % 2) * 40, 5 + i / 4))
        .collect();
    let mut wrong = Vec::new();
    for (what, object, outside, inside, count) in [
        (
            "form",
            form(""),
            "q 1 0 0 1 10 45 cm /X Do Q".into(),
            PLAIN,
            note,
        ),
        (
            "form, composed",
            form(""),
            "q 1 0 0 1 10 45 cm /X Do Q".into(),
            BLEND,
            note,
        ),
        (
            "group",
            form(group),
            "q 1 0 0 1 10 45 cm /H gs /X Do Q".into(),
            PLAIN,
            note,
        ),
        (
            "pattern fill",
            pattern,
            "/Pattern cs /P scn 10 45 20 10 re f".into(),
            PLAIN,
            note,
        ),
        (
            "image under a clip",
            image,
            "q 10 45 20 10 re 10 5 m 10 6 l h W n 50 0 0 50 5 5 cm /X Do Q".to_string(),
            PLAIN,
            image_work,
        ),
        (
            "clip across the window",
            b"null".to_vec(),
            format!("q 5 5 m {zigzag}h W n 0 0 1 0 k 5 5 40 10 re f Q"),
            PLAIN,
            |r| r.spent.records,
        ),
        (
            "image of a tint space",
            tint,
            "q 50 0 0 50 5 5 cm /X Do Q".into(),
            PLAIN,
            |r| r.spent.work,
        ),
    ] {
        let mut pdf = Pdf::new("0 0 60 60", &format!("{outside}{inside}"));
        pdf.resources = "/XObject << /X 5 0 R >> /Pattern << /P 5 0 R >>".into();
        // The state takes the page through the compositor.
        if pdf.content.windows(3).any(|w| w == b"/H ") {
            pdf.resources.push_str(" /ExtGState << /H << /ca 0.5 >> >>");
        }
        pdf.objects = vec![object];
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let window = Window {
            x: 0,
            y: 40,
            width: 60,
            height: 20,
        };
        let of = |rough| {
            let mut options = rough_options(window, rough, None);
            options.ppi = 72;
            if what == "image of a tint space" {
                options.profiles = Profiles::new(
                    Arc::from(GREY),
                    Arc::from(SRGB),
                    Arc::from(ISOCOATED),
                    Arc::from(SRGB),
                );
                options.process = Process::Rgb;
            }
            ifpdf_render::render(&doc, &page, &options).expect("a render")
        };
        let (exact, rough) = (of(false), of(true));
        assert_eq!(rough.plates, exact.plates, "{what}");
        let (e, r) = (count(&exact), count(&rough));
        // The last two cross the window: a part is left out.
        let part = matches!(what, "clip across the window" | "image of a tint space");
        let left_out = if part { r < e } else { r == 0 && e > 0 };
        if !left_out {
            wrong.push(format!("{what}: exact {e}, rough {r}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T4 of S1-298: in exact mode (`rough_window = false`), fault-free tint images (Types 0, 2, 3,
/// 4, Indexed over safe Separation, ICCBased with safe `/Alternate`, and Direct spot ignoring a
/// faulting tint function) are cut to the window (byte-equal plates and strictly lower
/// `Spent::work`), while tint images whose function can fault outside the window (Types 0, 3, 4)
/// stay uncut (preserving whole-page plates and notes).
#[test]
fn exact_tint_image_cut() {
    let window = Window {
        x: 0,
        y: 16,
        width: 64,
        height: 16,
    };
    let options_for = |process: Process| {
        let mut options = Options::new(72);
        options.process = process;
        if process == Process::Rgb {
            options.profiles = Profiles::new(
                Arc::from(GREY),
                Arc::from(SRGB),
                Arc::from(ISOCOATED),
                Arc::from(SRGB),
            );
        }
        options
    };

    let varied_samples: Vec<u8> = (0..4 * 64).map(|k| ((k * 37) % 256) as u8).collect();
    let indexed_samples: Vec<u8> = (0..4 * 64).map(|k| (k % 4) as u8).collect();

    struct SafeCase<'a> {
        label: &'a str,
        process: Process,
        space: &'a str,
        samples: Vec<u8>,
        extra: Vec<Vec<u8>>,
    }

    let safe_cases = vec![
        SafeCase {
            label: "safe_type0",
            process: Process::Rgb,
            space: "[/Separation /Spot /DeviceCMYK 6 0 R]",
            samples: varied_samples.clone(),
            extra: vec![stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] /Size [2] /BitsPerSample 8",
                &[0, 0, 0, 0, 255, 128, 64, 0],
            )],
        },
        SafeCase {
            label: "safe_type2",
            process: Process::Rgb,
            space: "[/Separation /Spot /DeviceCMYK 6 0 R]",
            samples: varied_samples.clone(),
            extra: vec![
                b"<< /FunctionType 2 /Domain [0 1] /N 2 /C0 [0 0 0 0] /C1 [1 0.5 0.2 0] >>"
                    .to_vec(),
            ],
        },
        SafeCase {
            label: "safe_type3",
            process: Process::Rgb,
            space: "[/Separation /Spot /DeviceCMYK 6 0 R]",
            samples: varied_samples.clone(),
            extra: vec![
                b"<< /FunctionType 3 /Domain [0 1] /Functions [7 0 R 8 0 R] /Bounds [0.5] /Encode [0 1 0 1] >>".to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0 0 0 0] /C1 [0.5 0 0 0] >>".to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /N 2 /C0 [0.5 0 0 0] /C1 [1 0.5 0 0] >>".to_vec(),
            ],
        },
        SafeCase {
            label: "safe_type4",
            process: Process::Rgb,
            space: "[/Separation /Spot /DeviceCMYK 6 0 R]",
            samples: varied_samples.clone(),
            extra: vec![stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup 0.5 mul 0 0 }",
            )],
        },
        SafeCase {
            label: "safe_indexed",
            process: Process::Rgb,
            space: "[/Indexed [/Separation /Spot /DeviceCMYK 6 0 R] 3 <0040a0ff>]",
            samples: indexed_samples,
            extra: vec![
                b"<< /FunctionType 2 /Domain [0 1] /N 2 /C0 [0 0 0 0] /C1 [1 0.5 0 0] >>".to_vec(),
            ],
        },
        SafeCase {
            label: "safe_icc_alternate",
            process: Process::Rgb,
            space: "[/ICCBased 6 0 R]",
            samples: varied_samples.clone(),
            extra: vec![
                stream(
                    "/N 1 /Alternate [/Separation /Spot /DeviceCMYK 7 0 R]",
                    b"not an icc profile",
                ),
                b"<< /FunctionType 2 /Domain [0 1] /N 2 /C0 [0 0 0 0] /C1 [1 0.5 0 0] >>".to_vec(),
            ],
        },
        SafeCase {
            label: "safe_direct_spot_unused_fault",
            process: Process::Cmyk,
            space: "[/Separation /Spot /DeviceCMYK 6 0 R]",
            samples: varied_samples,
            extra: vec![
                b"<< /FunctionType 2 /Domain [0 1] /N -1 /C0 [0 0 0 0] /C1 [1 0 0 0] >>".to_vec(),
            ],
        },
    ];

    for SafeCase {
        label,
        process,
        space,
        samples,
        extra,
    } in safe_cases
    {
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im Do Q");
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = vec![stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 4 /Height 64 \
                 /ColorSpace {space} /BitsPerComponent 8"
            ),
            &samples,
        )];
        pdf.objects.extend(extra);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let whole_opts = options_for(process);
        let mut win_opts = whole_opts.clone();
        win_opts.window = Some(window);

        let whole = ifpdf_render::render(&doc, &page, &whole_opts).expect("whole");
        let win = ifpdf_render::render(&doc, &page, &win_opts).expect("window");
        let want = crop(&whole.plates, &window, &unpainted_of(&pdf, &whole_opts));
        if let Some(diff) = first_difference(&win.plates, &want) {
            panic!("{label}: plates differ: {diff}");
        }
        assert!(
            win.spent.work < whole.spent.work,
            "{label}: expected cut work {} < whole work {}",
            win.spent.work,
            whole.spent.work
        );
    }

    let mut unsafe_samples_type0 = vec![255u8; 4 * 64];
    unsafe_samples_type0[..4].fill(0);
    let mut unsafe_samples_other = vec![200u8; 4 * 64];
    unsafe_samples_other[..4].fill(0);

    struct UnsafeCase<'a> {
        label: &'a str,
        samples: Vec<u8>,
        extra: Vec<Vec<u8>>,
    }

    let unsafe_cases = vec![
        UnsafeCase {
            label: "unsafe_type0",
            samples: unsafe_samples_type0,
            extra: vec![stream(
                "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8 \
                 /Decode [-300000000000000000000000000000000000000.0 300000000000000000000000000000000000000.0]",
                &[0, 255],
            )],
        },
        UnsafeCase {
            label: "unsafe_type3",
            samples: unsafe_samples_other.clone(),
            extra: vec![
                b"<< /FunctionType 3 /Domain [0 1] /Functions [7 0 R 8 0 R] /Bounds [0.5] /Encode [0 1 0 1] >>".to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /N -1 /C0 [0] /C1 [1] >>".to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /N 1 /C0 [0.5] /C1 [1] >>".to_vec(),
            ],
        },
        UnsafeCase {
            label: "unsafe_type4",
            samples: unsafe_samples_other,
            extra: vec![stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1]",
                b"{ dup 0 eq { 0 div } if }",
            )],
        },
    ];

    for UnsafeCase {
        label,
        samples,
        extra,
    } in unsafe_cases
    {
        let mut pdf = Pdf::new("0 0 64 64", "q 64 0 0 64 0 0 cm /Im Do Q");
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = vec![stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 64 \
             /ColorSpace [/Separation /Spot /DeviceGray 6 0 R] /BitsPerComponent 8",
            &samples,
        )];
        pdf.objects.extend(extra);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let whole_opts = options_for(Process::Rgb);
        let mut win_opts = whole_opts.clone();
        win_opts.window = Some(window);

        let whole = ifpdf_render::render(&doc, &page, &whole_opts).expect("whole");
        let win = ifpdf_render::render(&doc, &page, &win_opts).expect("window");
        let notes = |r: &ifpdf_render::Rendered| {
            format!(
                "{:?}\n{:?}\n{:?}\n{:?}",
                r.warnings, r.repairs, r.skipped, r.omitted
            )
        };
        let whole_notes = notes(&whole);
        assert!(
            whole_notes.contains("error evaluating the tint function"),
            "{label}: expected tint fault note in whole render: {whole_notes}"
        );
        assert_eq!(notes(&win), whole_notes, "{label}: notes differ");
        let want = crop(&whole.plates, &window, &unpainted_of(&pdf, &whole_opts));
        if let Some(diff) = first_difference(&win.plates, &want) {
            panic!("{label}: plates differ: {diff}");
        }
    }
}

/// S1-304 P1 (D5): the records of what is left out are those of the served window. Broken images
/// far from [`ROWS_WINDOW`] and in it, put by a window that meets both and by one that meets only
/// the far one; an image and a form of the content left out by the walk itself, before a run, after
/// the last paint and on a page of no paint; a broken image in a cell no tile of which lies in the
/// fill, which only the put's walk runs. The served page tells what a fresh render of the window
/// tells.
#[test]
fn omitted_of_a_prepared_page() {
    let options = Options::new(PPI);
    let image = || {
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        )
    };
    let far = "q 20 0 0 10 10 90 cm /Far Do Q";
    let near = "q 20 0 0 10 10 45 cm /Near Do Q";
    let fills = "0 0 1 0 k 60 90 10 10 re f 60 45 10 10 re f";
    let page = |content: &str| {
        let mut pdf = Pdf::new(MEDIA, content);
        pdf.resources = "/XObject << /Far 5 0 R /Near 6 0 R /None 9 0 R >> \
                         /Pattern << /P 7 0 R >>"
            .into();
        pdf.objects = vec![
            image(),
            image(),
            stream(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] \
                 /XStep 200 /YStep 200 /Resources << /XObject << /Near 6 0 R >> >>",
                b"q 5 0 0 5 0 0 cm /Near Do Q",
            ),
        ];
        pdf
    };
    let top = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 40,
    };
    let objects = |doc: &ifpdf_model::Document, window: Window| {
        let mut cut = options.clone();
        cut.window = Some(window);
        let (told, _) = outcome(doc, &cut, false);
        [5, 6].map(|num| told.contains(&format!("num: {num},")))
    };
    let both = page(&format!("{far} {near} {fills}"));
    let doc = Arc::new(open(&both.bytes()));
    // The windows meet what the rows say they meet.
    assert_eq!(objects(&doc, RUNS_PUT), [true, true]);
    assert_eq!(objects(&doc, top), [true, false]);
    assert_eq!(objects(&doc, ROWS_WINDOW), [false, true]);
    for (name, content, put) in [
        ("both", format!("{far} {near} {fills}"), RUNS_PUT),
        ("far put", format!("{far} {near} {fills}"), top),
        (
            "walk",
            format!("{fills} /None Do {far} {fills} /None Do"),
            RUNS_PUT,
        ),
        ("no paint", "/None Do /None Do".into(), RUNS_PUT),
    ] {
        check_served_pair(name, &page(&content), &options, (put, ROWS_WINDOW));
    }
    // The cell's image is read for its records alone. Only they are compared: the note and the
    // image work of such a run stay the put's.
    let cell = page(&format!("{fills} /Pattern cs /P scn 60 45 20 20 re f"));
    let doc = Arc::new(open(&cell.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let told = |window: Window, kept: Option<&KeptDocument>| {
        let mut cut = options.clone();
        cut.window = Some(window);
        cut.kept = kept.cloned();
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered = ifpdf_render::render(&doc, &page, &cut).expect("render");
        format!("{:?}", rendered.omitted)
    };
    let fresh = told(ROWS_WINDOW, None);
    assert!(fresh.contains("Omitted {"), "{fresh}");
    told(RUNS_PUT, Some(&kept));
    assert_eq!(told(ROWS_WINDOW, Some(&kept)), fresh, "cell");
    assert_eq!(kept.stats().prepared_hits, 1);
}

/// S1-304 P1 (D5): the place of a soft mask left out is that of the operator before its scope,
/// also one the recorder passes to the device without its state: the put, a render of a prepared
/// page and a render without a store say the same.
#[test]
fn mask_left_after_a_quiet_operator() {
    let mut pdf = mask_page(
        "0 0 1 0 k 10 80 40 20 re f /M gs 2 w 1 J 20 40 60 20 re f",
        "0.4 g 0 0 144 108 re f",
        "0",
    );
    pdf.objects = vec![stream(
        &format!("/Type /XObject /Subtype /Form /BBox [{MEDIA}]"),
        b"0.4 g 0 0 144 108 re f",
    )];
    let doc = Arc::new(open(&pdf.bytes()));
    let options = Options::new(PPI);
    let mut put = options.clone();
    put.window = Some(RUNS_PUT);
    let (fresh, _) = outcome(&doc, &put, false);
    put.kept = Some(KeptDocument::new(doc.clone(), u64::MAX));
    let (stored, _) = outcome(&doc, &put, false);
    assert_eq!(stored, fresh, "the put");
    check_served_pair("mask", &pdf, &options, (RUNS_PUT, ROWS_WINDOW));
}

/// T4 of brief S1-304 P2: four strips of one level at once through one store, none of them made
/// before, then the strips moved by 37 rows, which no page record of the first round holds: each
/// output equals its fresh render, and each strip of the second round is a replay of the level's
/// one prepared page.
#[test]
fn strips_of_one_new_level_at_once() {
    let mut pdf = Pdf::new(
        "0 0 72 72",
        "/P cs 0.2 0.4 0.6 0.1 scn 0 0 36 36 re f q 36 0 0 36 36 36 cm /Im Do Q \
         /S cs 0.7 scn 40 4 20 20 re f",
    );
    pdf.resources = "/ColorSpace << /P [/ICCBased 5 0 R] /S [/Separation /Varnish /DeviceCMYK \
                     << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] >> \
                     /XObject << /Im 6 0 R >>"
        .into();
    let samples: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37)).collect();
    pdf.objects = vec![
        stream("/N 4", PSO),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace [/ICCBased 5 0 R] \
             /BitsPerComponent 8",
            &samples,
        ),
    ];
    let doc = Arc::new(open(&pdf.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let (side, strip) = (300u32, 75u32);
    let mut hits = Vec::new();
    for moved in [0, 37] {
        let options: Vec<Options> = (0..4)
            .map(|k| {
                let y = k * strip + moved;
                let mut options = Options::new(300);
                options.window = Some(Window {
                    x: 0,
                    y: y as i32,
                    width: side,
                    height: strip.min(side - y),
                });
                options
            })
            .collect();
        let fresh: Vec<_> = (options.iter())
            .map(|options| outcome(&doc, options, false))
            .collect();
        let gate = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for (options, fresh) in options.iter().zip(&fresh) {
                let (doc, kept, gate) = (&doc, &kept, &gate);
                scope.spawn(move || {
                    let mut options = options.clone();
                    options.kept = Some(kept.clone());
                    gate.wait();
                    let (told, plates) = outcome(doc, &options, false);
                    let window = options.window;
                    assert_eq!(told, fresh.0, "{window:?}");
                    if let Some(diff) = first_difference(&plates, &fresh.1) {
                        panic!("{window:?}: {diff}");
                    }
                });
            }
        });
        hits.push(kept.stats().prepared_hits);
    }
    assert_eq!(hits[1] - hits[0], 4, "{:?}", kept.stats());
}
