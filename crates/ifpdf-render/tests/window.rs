//! A window of a page (W1). Every window is compared with the crop of the whole-page render of
//! the same options; both are computed here, and a pixel outside the page raster is compared
//! with the unpainted value of the same render.

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

mod common;

#[path = "text/bombfonts.rs"]
mod bombfonts;

#[path = "window/pages.rs"]
mod pages;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{
    Bits, ColorKind, KeptDocument, KeptStats, Media, Options, Plane, Plates, Process, Profiles,
    Samples, Window,
};
use pages::{IMAGES_RESOURCES, font_objects, images_objects, program_objects};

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

/// Family 3: the image draws (objects 5 to 11 of [`images_objects`]).
const IMAGES: &str = "q 21.02 2.2 -4.7 15.77 14.6 29.3 cm /Im1 Do Q \
    q 14.4 0 0 10.8 100.3 5.1 cm /Im2 Do Q \
    q 30.2 0 0 20.1 60.7 60.3 cm /Im3 Do Q \
    q 0.2 0.9 0 0 k 25.3 0 0 25.1 110.2 70.6 cm /Im4 Do Q \
    q 40.4 0 0 30.2 5.3 70.1 cm /Im5 Do Q \
    q 28.6 0 0 17.3 40.2 33.4 cm /Im6 Do Q";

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
        // `fills`' page with text between its paths, a closed page.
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
        // Text under the compositor: an opaque show over a transparent fill, one `BT … ET` with a
        // transparent and an opaque show, a show under a soft mask. The zigzag's walk sets the
        // peak of `Spent::memory` in every window: the compositor's end adds the decisions on
        // clips (`Device::bounds`) twice in a fresh render and once in a page hit.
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
        // A type 1 shading defined in a disc in each half of the page, by `sh` under a clip with
        // slanted sides and as a pattern fill turned by its `/Matrix`: every window has pixels
        // where the function faults above it, beside it or in it. Over them a type 4 mesh whose
        // function faults at one end.
        "shadings-fault" => {
            let mut pdf = Pdf::new(
                MEDIA,
                "q 5.2 8.4 m 70.3 3.1 l 66.7 101.6 l 2.3 92.8 l h W n /Sh0 sh Q \
                 /Pattern cs /P0 scn 72.6 3.3 68.5 100.2 re f /Sh1 sh",
            );
            pdf.resources = "/Shading << /Sh0 5 0 R /Sh1 8 0 R >> \
                /Pattern << /P0 << /PatternType 2 /Shading 6 0 R /Matrix [50 30 -30 50 98 14] >> >>"
                .into();
            pdf.objects = ["72 0 0 108 0 0", "1 0 0 1 0 0"]
                .map(|matrix| {
                    format!(
                        "<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
                         /Matrix [{matrix}] /Function 7 0 R >>"
                    )
                    .into_bytes()
                })
                .to_vec();
            pdf.objects.push(stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.5 sub dup mul exch 0.5 sub dup mul add 0.1 exch sub sqrt \
                  3 mul dup 1 exch sub 0.1 0 }",
            ));
            pdf.objects.push(stream(
                "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /BitsPerFlag 8 /Decode [20 130 5 105 0 1] /Function 9 0 R",
                &[
                    0, 10, 0, 0, 0, 250, 60, 255, 0, 90, 240, 120, 1, 255, 255, 10,
                ],
            ));
            pdf.objects.push(stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ 0.3 sub sqrt dup 1 exch sub 0.1 0 }",
            ));
            pdf
        }
        "tiling" => tiling(),
        "tiling-groups" => tiling_groups(),
        "transparency" => transparency(),
        // Every sign is behind three references (`/ca`, `/SMaskInData`), beside the other values
        // with a note: a `/BM` array of a reference, a null key before `/OP`, a shading pattern
        // with a null ExtGState.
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

/// Tiling patterns whose cells open groups of their own: a group form, a soft mask set in the
/// cell, `B` at `ca` 0.5 with an image with `/SMask`, the group form on a turned lattice in a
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

/// C0–C4 of T1; C5 streams a pass's bands to the receiver band by band, in one pass.
///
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
    // A fresh window of more than two rows comes in more calls than its passes, band by band.
    //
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
        // Every window again through one store, the first one cold, equals its fresh render
        // field by field; then the whole page.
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
            // After the first window of the level, each window through the store is served by
            // exactly one of the page record (put by an earlier window that culled and cut
            // nothing, with a held area inside its own) and the prepared page. C4 is outside: its
            // windows of more than five rows take several passes, and `run` puts only from a
            // render in one pass.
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
        // does neither a record serving windows that hold its own (the uncut key is shared, so
        // a later window's put replaces it): the first chosen window rendered twice more
        // through the store is a page hit the second time.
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

/// Text on a closed page (no compositor: C0 alone).
#[test]
fn window_text_closed() {
    check_family_in("text-closed", &["C0"]);
}

/// Text under the compositor, outlines (C0, the 16-bit stack C1) and bitmaps (C2).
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

//
#[test]
fn window_shadings_fault() {
    check_family("shadings-fault");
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

/// The plates, the notes and `Spent` of a page of values by references are the fresh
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

/// Without the clip of the CropBox the plates are those of the page without its `/CropBox`, groups
/// and the soft mask included, with the rotation and the unit in place.
#[test]
fn crop_clip_off_is_the_page_without_its_crop_box() {
    let drawn = |crop_box: &str, crop_clip: bool| {
        let mut pdf = transparency();
        pdf.page.push_str(" /Rotate 90 /UserUnit 1.5");
        pdf.page.push_str(crop_box);
        let mut options = Options::new(PPI);
        options.resolution = Some([100.4, 100.4]);
        options.crop_clip = crop_clip;
        plates(&open(&pdf.bytes()), &options, false)
    };
    let crop_box = " /CropBox [15 9 80 70]";
    let want = drawn("", true);
    assert_eq!(first_difference(&drawn(crop_box, false), &want), None);
    assert!(first_difference(&drawn(crop_box, true), &want).is_some());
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
    // A 1000 × 1000 window crossing the page's top edge at `limits.memory` = 1 MiB: its padding
    // past the page is memory too. The render holds the window's plates (4 MB of CMYK) and is
    // refused by `memory`; the streaming render sends every part, the padding included, within
    // the limit.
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

/// On C0 and C2 the window's warnings, repairs and skipped kinds equal the page's, and its plates
/// the page's crop. `want`: a text the page's notes hold on C0.
fn check_notes(name: &str, pdf: &Pdf, window: Window, want: &str) {
    check_notes_ref(name, (pdf, pdf), window, want, (false, &["C0", "C2"]));
}

/// [`check_notes`] against the reference page `reference`, the page less what the window does not
/// process (D0), on the configurations `names`: the window's records over the page equal those of
/// the whole reference page without their numbers (a window of the reference would hide what
/// every window loses or adds); the page holds `want` on C0, and the window's plates equal the
/// crop of the page's.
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
        (served_notes(&r), loose_notes(&r))
    };
    for mut config in configs().into_iter().filter(|c| names.contains(&c.name)) {
        config.options.draft = draft;
        if config.name == "C0" {
            let (whole, _) = notes(&doc, &config.options, false);
            assert!(
                whole.contains(want),
                "{name}: the page holds no {want:?}: {whole}"
            );
        }
        let whole = plates(&doc, &config.options, config.rows);
        let mut options = config.options.clone();
        options.window = Some(window);
        assert_eq!(
            notes(&doc, &options, config.rows).1,
            notes(&referred, &config.options, config.rows).1,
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

/// An object in its own `ICCBased` space with an unreadable profile (a record of its own), first
/// wholly outside [`NOTES_WINDOW`] (`outside`: the window holds the bare page's records), then
/// with only its margin inside the window (`margin`: the page's records), on C0 and C4.
///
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

/// A fill in its own `ICCBased` space with an unreadable profile at page pixels 175–194 × 62–88 and
/// the split image (28–167 × 53–122) of [`image_notes_gray`], nothing else. Window A (20–198 ×
/// 10–139) holds both whole; window B (26–169 × 20–129) lies inside A, holds the image whole and
/// misses the fill's box (from column 173) by its columns alone, the fill's rows inside its own,
/// which are at least half the page's (no path is cut).
///
///
///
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
    // Bands on the fill list, so that a render without a window puts a record too.
    //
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

//
//
//
//
const STROKE_X: &str = "/A gs 0 G 2.4 w 0 J 10.95 25 m 10.95 5 l S";
const STROKE_Z: &str = "12.95 25 m 12.95 5 l S";

/// The window of T-c2 (a), (b) on the 30 × 30 pt page at 72 ppi: columns 8 to 16, rows 4 to 25.
const MEMORY_WINDOW: Window = Window {
    x: 8,
    y: 4,
    width: 9,
    height: 22,
};

/// (b) On a page with transparency (`/T` is never set: a sign counts unused), a fill between X
/// and Z, outside, is culled and erases the memory as a drawn fill does there. First the shape:
/// on each page Z's pixels after X differ from Z's alone, so the memory decides them.
///
///
///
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

/// T-op's page with its stroke replaced by an image under `/op true`, wholly outside
/// [`ROWS_WINDOW`] (page rows 4 to 31): it sets `op_seen` as on the page, so the
/// `CompatibleOverprint` fill inside the window paints. An image whose draw ends before it sets
/// `op_seen` (an empty clip, a forbidden DCT image, a refused `/SMask`) leaves that fill
/// unpainted.
#[test]
fn cull_overprint_image() {
    let resources = "/ExtGState << /O << /op true >> /C << /BM /CompatibleOverprint >> >> \
                     /XObject << /Im 6 0 R /Stencil 7 0 R /Dct 8 0 R /Masked 9 0 R >>";
    let image = |keys: &str, data: &[u8]| {
        stream(
            &format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 {keys}"),
            data,
        )
    };
    let objects = [
        image("/ColorSpace /DeviceGray /BitsPerComponent 8", &[0]),
        image("/ImageMask true /BitsPerComponent 1", &[0]),
        image(
            "/ColorSpace /DeviceGray /BitsPerComponent 4 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        ),
        image(
            "/ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 10 0 R",
            &[0],
        ),
        image("/ColorSpace /DeviceRGB /BitsPerComponent 8", &[0, 0, 0]),
    ];
    // Two paths that do not meet, the box of each over the image.
    let empty = "10 84 m 40 84 l 10 100 l h W n 20 106 m 52 106 l 52 90 l h W n";
    for (name, clip, image) in [
        ("image", "", "/Im"),
        ("image, empty clip", empty, "/Im"),
        ("stencil, empty clip", empty, "/Stencil"),
        ("forbidden image", "", "/Dct"),
        ("refused soft mask", "", "/Masked"),
    ] {
        let group = format!("q /O gs {clip} 40 0 0 20 10 85 cm {image} Do Q {CO_FILL}");
        let mut pdf = group_page(MEDIA, "/G Do", &group, resources);
        pdf.objects.extend(objects.clone());
        if name == "image" {
            check_crop(name, &pdf, ROWS_WINDOW, &Options::new(PPI));
        }
        // The image is drawn: nothing has set `op_seen` before it.
        let windows = (SERVED_WINDOW, ROWS_WINDOW);
        let stats = check_served_pair(name, &pdf, &Options::new(PPI), windows);
        assert_eq!(stats.units_skipped, 0, "{name}: {stats:?}");
    }
}

/// An overprinted object is passed only once an object drawn before it has set `op_seen`. The
/// first image sets nothing in either window: its clip, two paths that do not meet, is empty.
/// `path`: the first overprinted fill outside is drawn and sets `op_seen`, the second is passed.
/// `image`: the one image outside is drawn. Both times the `CompatibleOverprint` fill inside is
/// painted.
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
    for (name, far, passed) in [
        ("path", "80 83 9 5 re f 60 83 9 5 re f", 1),
        ("image", "q 40 0 0 20 10 85 cm /Im Do Q", 0),
    ] {
        let group = format!("/O gs 0 1 0 0 k {empty} {far} /F gs {CO_FILL}");
        let mut pdf = group_page(MEDIA, "/G Do", &group, resources);
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[0],
        ));
        let stats = check_served_pair(name, &pdf, &Options::new(PPI), (put, ROWS_WINDOW));
        assert_eq!(stats.units_skipped, passed, "{name}: {stats:?}");
    }
}

/// By the gs gray rule the first gray event of an intent and the first registration of a spot
/// colourant decide the gray link of the page, so a window leaves nothing out under it. The spot
/// image before the fill lies past the window, then under a clip its box misses, where a window
/// that holds the page would cull it too. The rule from the options, and from the rollback kinds.
#[test]
fn gray_rule_cuts_nothing() {
    let whole = Window {
        x: 0,
        y: 0,
        width: 200,
        height: 150,
    };
    let separation = "[/Separation /Spot /DeviceGray \
                      << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.2] /N 1 >>]";
    let mut by_option = Options::new(PPI);
    by_option.color_gs = by_option.color_gs.with(ColorKind::Gray);
    let mut by_rollback = Options::new(PPI);
    by_rollback.rollback.color_gs = by_rollback.rollback.color_gs.with(ColorKind::Gray);
    for (name, clip, window) in [
        ("past the window", "", ROWS_WINDOW),
        ("hidden by its clip", "20 45 9 9 re W n", whole),
    ] {
        let mut pdf = Pdf::new(
            MEDIA,
            &format!("/Perceptual ri q {clip} 40 0 0 20 10 82 cm /Im Do Q 0.5 g 20 45 60 15 re f"),
        );
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = vec![stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {separation} \
                 /BitsPerComponent 8"
            ),
            &[90],
        )];
        for options in [&by_option, &by_rollback] {
            check_served_pair(name, &pdf, options, (SERVED_WINDOW, window));
        }
    }
}

/// The page of T1: `content` over a fill inside the window, `objects` from 5.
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
/// to its own square. The window culls it, so its note that the `/SMask` cancels the `/Mask` does
/// not arise there; the window's records are those of the page without it.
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

/// On C0 the window samples fewer pixels than the page. Its page does not compose and its fill
/// is not cut, so only the image's sampling differs: the valued draw is cut.
///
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
/// from the space's preparation. Upright and missing the window, it is culled (the page without
/// it is the reference); turned by 45 degrees with its box meeting the window at columns 61 to
/// 117 and rows 93 to 148 while no sample paints there (its nearest edge 10 pixels off), and
/// upright with its right edge at column 109, 1 pixel outside the window (inside the cull's
/// margin), it is drawn cut and evaluates no sample (D5 (a): no warm evaluation), so its note
/// does not arise either (the page without it is the reference).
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
/// and are not cut. The lone mask's cell is first executed once in its own frame, away from the
/// window: cut there, it would leave the sample empty.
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
/// samples `n` after the first row.
fn split_samples(a: &[u8], n: &[u8]) -> Vec<u8> {
    [a, a, n, a].concat()
}

/// The placement of the split image: page pixels 28–167 × 53–122.
const SPLIT_DRAW: &str = "q 100 0 0 50 20 20 cm /Im Do Q";

//
//
//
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

/// The gray image of T2, object 5: 4 × 3, white except 128 in its first and last columns on
/// image rows 1 and 2 (under `/Perceptual` every tone but white raises the K = 1 − g mark).
///
fn steps_gray() -> Vec<u8> {
    steps_image(&[255, 255, 255, 255, 128, 255, 255, 128, 128, 255, 255, 128])
}

/// White in every sample, the reference of a window that processes only white ones.
///
fn steps_image(samples: &[u8]) -> Vec<u8> {
    stream(
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceGray \
         /BitsPerComponent 8 /Intent /Perceptual",
        samples,
    )
}

/// Each window comes with its reference page (the page less the objects it culls), whose notes
/// in the window its notes equal.
///
///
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

/// Page 1, the page `deep` in miniature: two copies of a form whose transparency group draws the
/// gray image (composed onto the plates: the `1 − g` mark) and over it an Indexed image with its
/// own `/SMask`, each under a luminosity soft mask whose `/G` group (`/CS /DeviceCMYK`) draws an
/// Indexed image with `/Decode [0 3]` (its note only in its outer columns) and over it the gray
/// image, both converted to the mask's gray; beside them a DeviceCMYK image and a DeviceCMYK image
/// with a `/SMask`. Page 2, without transparency: the gray image turned by 90° (`Landscape`,
/// painted by the phase B `Rows`) and by 30° (a skew). The windows: w1 through the first copy or
/// the 90° image, w2 missing every image, w3 through the second copy or the 30° image, each holding
/// only samples of the middle two columns of the images it crosses.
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
    // The copies' middle two columns: page pixels 27.8–55.6 and 97.2–125, rows 25–66.7. Each
    // window culls the two DeviceCMYK images (page rows 94 to 125); the copies' objects draw under
    // the soft mask, which reads them whole, so none is culled, but each image draw is cut (D5):
    // the reference's gray image is white and its mask's Indexed image holds 0 in place of 128,
    // the samples no window processes.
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
    // w1 culls the 30° image (page columns 118 to 187), w2 both, w3 the 90° one; w1 and w3 cut
    // the other (D5, the skew too), so they process only white samples.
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
/// white, its saturated sample (outside the window) is not. The window cuts it (D5 (c)), so
/// its note does not arise there.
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
/// window) is not. The window cuts it (D5 (c)).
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
/// the window too. The window cuts it (D5 (c)), so the colour outside it is not counted there.
///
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

/// T1 (b), the C10 rule's boundary: a DeviceCMYK image under a page group `/CS /DeviceCMYK` (a
/// Device group space does not block the cut), and the same page with a `/DefaultCMYK` other
/// than the output profile, which remaps the group space (ISO 32000-2 §8.6.5.6): each with the
/// window equal to the page and with a window inside it. The window inside the page cuts the
/// image, its reference the page with the sample outside it replaced by the inside one.
///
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

/// A 2 × 2 image drawn by [`SPLIT_DRAW`] through its tint function in a luminosity soft mask (as
/// [`image_notes_separation`] draws it), whose first sample in the draw's order (row 0, left
/// column, outside [`NOTES_WINDOW`]) faults: a type 2 function with `/N -1` at tint 0. Every
/// sample inside the window is finite. The fault leaves the image out from that sample on, so
/// the window must not cut the draw: its plates are the crop of the page's (the page itself is
/// the reference). Two spaces: the Separation, and an Indexed space over it.
///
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
        check_notes(
            name,
            &pdf,
            NOTES_WINDOW,
            "error evaluating the tint function",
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

/// Page rows 50 to 100 of 150, under half of them, so variant (B) cuts as (A).
///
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

/// Each path site builds only the window's rows. On C0 and C2 the window's notes equal the page's
/// and its plates the page's crop; on C0 the opaque sites (1) to (4) spend less `work` than the
/// page. (5) is a stroke painted by a shading pattern whose `/ExtGState` raises a warning, wholly
/// outside the window's rows: the box of the cut stroke tells that the pattern paints, so the
/// window keeps the warning.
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

/// A fill in the space kept by a skipped `cs`, wholly outside the window. The interpreter's
/// records are of the whole page, so the window's set is the page's: a birth tied to the cull of
/// the paint loses it.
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

/// A prepared page tells the repairs of its walk again. A fill under a skipped `cs` and one painted
/// inside a text object, each across the rows of both windows; the page record of the put does not
/// hold the rows served, so the prepared page serves them. The notes too, a fill in the colour of
/// an `sc` in a Separation space.
#[test]
fn repairs_of_a_prepared_page() {
    let mut pdf = Pdf::new(
        MEDIA,
        "q /Nope cs 20 40 40 60 re f Q BT 80 40 40 60 re f ET q /Sep cs .5 sc 124 40 16 60 re f Q",
    );
    pdf.resources = "/ColorSpace << /Sep [/Separation /Black /DeviceGray \
         << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
        .into();
    let windows = (PUT_ROWS, ROWS_WINDOW);
    let stats = check_served_pair("repairs", &pdf, &Options::new(PPI), windows);
    assert_eq!(stats.prepared_hits, 1, "{stats:?}");
}

/// A small opaque fill (page rows 73 to 95); window H1 holds its rows whole (an uncut record), H2
/// cuts them. H2 through the store equals H2 fresh field by field, and H1 again is a page hit.
/// Step 7 (variant (B)): H3, rows 0 to 80 of 150 (over half) and cutting the fill's rows, after H1
/// equals H3 fresh field by field. H1's record (nothing culled or cut) serves windows whose held
/// area holds H1's; H3's does not, so H3 is no page hit.
///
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
    // A page of one show of `size` pt (bitmaps; at 24 pt page rows about 63 to 87).
    //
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
    // (4) The em rule: a show under 32 rows is painted whole and cuts no record. The window right
    // of one that crosses it (page rows about 76 to 88) does not hold its held area, so it is no
    // page hit.
    let stats = case("small", 12, &[(0, 80, 50, 50), (50, 80, 50, 50)]);
    assert_eq!(stats.page_hits, 0, "{stats:?}");
    // A page of one stroke. (5) A vertical hairline, page rows 59 to 95: the first window cuts its
    // list of pixels, the second holds it whole. (6) The first holds it whole, the second does not.
    // (7) Two segments, page rows about 79 to 83: the first window holds both, the second, of the
    // same rows, misses the right one.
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

/// In the gs mode a `TK` group opened with `op` closes with the drawn set of its last painted
/// show ([`check_crop`]): here that show lies above the window, and is not cut.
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

/// Two overlapping shows under a soft mask, wholly above the window, then a fill inside it under
/// the same mask: the shows are cut, so the window's notes are those of the page without them
/// ([`check_crop_in`]).
#[test]
fn text_mask_cut() {
    let seen = "0 1 0 0 k 10 30 60 20 re f";
    let mut pdf = Pdf::new(
        MEDIA,
        &format!(
            "/S gs 0 0 0 1 k BT /F1 24 Tf 1 0 0 1 10 82 Tm (Window) Tj 1 0 0 1 14 84 Tm (Window) Tj \
             ET {seen}"
        ),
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
    let mut reference = Pdf::new(MEDIA, &format!("/S gs {seen}"));
    reference.resources = pdf.resources.clone();
    reference.objects = pdf.objects.clone();
    check_crop_in("mask", (&pdf, &reference), ROWS_WINDOW, &Options::new(PPI));
}

/// A CID of a font that is not embedded keeps the glyph of the first code that shows it
/// (`first_code_holds_cid` of `ifpdf-font`): two codes of CID 34 with another `/ToUnicode`
/// each, the first shown in the put's rows alone, the second in the served window.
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

/// What TrueType bytecode leaves for a later load (`Library::remembered` of `ifpdf-freetype`).
/// Glyph A is shown in the put's rows alone, B in the served window. In each case but `the zone
/// read` and `over the cap` B's drawing depends on A having been loaded: without that load the
/// plates differ.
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
/// height depends on A having been loaded. In `random` it no longer does.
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

/// Two processes draw a glyph whose height follows the charstring operator `random` the same
/// (engine principle 5), in a CFF and in a Type 1 font. A second render in this process would not
/// do: FreeType's own seeds are made of memory addresses, which a repeated call often meets again,
/// and only another process has others. A CID-keyed Type 1 program is in no page (the engine's
/// reader of `/FontFile` refuses one, it has no `eexec`): its test is in `ifpdf-freetype`.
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

/// On `options` (a CMYK device) the window's notes equal the page's and its plates the page's
/// crop.
fn check_crop(name: &str, pdf: &Pdf, window: Window, options: &Options) {
    check_crop_in(name, (pdf, pdf), window, options);
}

/// [`check_crop`] with a reference page: the window's notes over `pdf` equal those of the whole
/// `reference` (the page less the objects the window culls) without their numbers
/// ([`loose_notes`]), its plates the crop of the page's.
fn check_crop_in(name: &str, (pdf, reference): (&Pdf, &Pdf), window: Window, options: &Options) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let whole =
        ifpdf_render::render(&doc, &page, options).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut windowed = options.clone();
    windowed.window = Some(window);
    let got = ifpdf_render::render(&doc, &page, &windowed)
        .unwrap_or_else(|e| panic!("{name} window: {e}"));
    let referred = open(&reference.bytes());
    let referred_page = referred.page(1).expect("page 1").expect("page");
    let want = ifpdf_render::render(&referred, &referred_page, options)
        .unwrap_or_else(|e| panic!("{name} reference: {e}"));
    assert_eq!(loose_notes(&got), loose_notes(&want), "{name}: notes");
    let want = crop(&whole.plates, &window, &unpainted_of(pdf, options));
    if let Some(diff) = first_difference(&got.plates, &want) {
        panic!("{name} {window:?}: {diff}");
    }
    check_rough(name, rough_differs(&doc, &windowed, false, &want));
}

/// The put window of T-op's and T-clip's served pair: rows 40 to 99, under half of the page's
/// rows, missing the drawings outside [`ROWS_WINDOW`]. It holds more rows than the served
/// [`ROWS_WINDOW`]: a culled drawing takes the shortcut only where the limits leave it no less
/// room than in the put (its walker's checks pass where they passed), and a window's planes take
/// room.
const SERVED_WINDOW: Window = Window {
    x: 0,
    y: 40,
    width: 200,
    height: 60,
};

/// After (C): [`SERVED_WINDOW`] through a store puts the prepared page; then [`ROWS_WINDOW`]
/// through the store is served by it and equals its fresh render field by field.
fn check_served(name: &str, pdf: &Pdf, options: &Options) {
    check_served_pair(name, pdf, options, (SERVED_WINDOW, ROWS_WINDOW));
}

/// The window `put` through a store, then `served` through the store: it equals its fresh render
/// field by field and the crop of the page's plates. It is served by exactly one of the put's
/// page record and its prepared page. Returns the store's counts.
///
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
    // First, as a window rendered again counts no hit.
    assert_eq!(stats.redone, 0, "{name}: {stats:?}");
    let gained =
        (stats.page_hits - before.page_hits) + (stats.prepared_hits - before.prepared_hits);
    assert_eq!(gained, 1, "{name}: {stats:?}");
    assert_eq!(before.prepared_hits, 0, "{name}: {stats:?}");
    stats
}

/// The overprinted stroke of T-op, page rows 15 to 21, wholly outside [`ROWS_WINDOW`].
/// Bevel joins: the prepared page's box of a stroke widens a miter join's by its limit, so with
/// the default limit of 10 the box would reach the windows' rows.
const OP_STROKE: &str = "/O gs 1 0 0 0 K 4 w 2 j 10 95 m 130 95 l S";

/// The fill of T-op inside [`ROWS_WINDOW`], in `/BM /CompatibleOverprint` without `op`: painted
/// only once an object with `op` was drawn.
const CO_FILL: &str = "/C gs 0 1 0 0 k 20 45 40 20 re f";

/// In a transparency group an overprinted stroke wholly outside the window's rows (cut by (A)),
/// then the fill inside it that only `op_seen` paints. (1) The stroke is visible: the window
/// paints the fill as the page does. (2) The stroke is clipped away by a triangle whose box holds
/// the stroke's rows and whose area misses it: the uncut runs are empty, so neither paints the
/// fill. The stroke's two pieces lie in a window's rows, one on each side of its columns: it
/// builds neither and paints the fill as the page does.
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
    // An overprinted show (page rows 13 to 36) in place of the stroke.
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

/// The windows of T-facts: the one compared, and the larger one of a put.
const FACTS_WINDOW: Window = Window {
    x: 0,
    y: 200,
    width: 144,
    height: 64,
};
const FACTS_PUT: Window = Window {
    x: 0,
    y: 190,
    width: 144,
    height: 84,
};

/// T-facts: what a clip, a path or a region cut to the window tells of its rows past it. A page
/// of 72 x 576 pt at 144 ppi, 1152 rows; what each case is about is taller than a block of 256
/// rows. A pt is two rows, counted from the page's top: `y = 576 - row / 2`.
#[test]
fn cut_facts() {
    const PAGE: &str = "0 0 72 576";
    let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> \
                     /C << /BM /CompatibleOverprint >> \
                     /H << /ca 0.5 /CA 0.5 >> \
                     /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    // Rows 100 to 280 and 620 to 700.
    let parts = "10 436 50 90 re 20 226 30 40 re";
    // Sides that lean by 1.25 pixels over the page's height and pass to the next column near row
    // 230: where a chain ends moves that row.
    let lean: String = (0..5)
        .map(|i| 14.0 + 8.0 * f64::from(i))
        .map(|x| {
            let (a, b) = (x + 0.125, x + 3.875);
            format!("{} 0 m {} 0 l {b} 576 l {a} 576 l h ", x - 0.5, x + 4.5)
        })
        .collect();
    // Rows 620 to 1100; `seen`: rows 212 to 252.
    let past = "20 26 30 240 re";
    let seen = "20 450 20 20 re";
    let mask = format!("0.4 g 0 0 72 576 re f 0.9 g {lean} f");
    let lean = format!("1 0 0 0 k {lean} f");
    // In rows 212 to 252, painted only once an object with overprint was.
    let needs = "/C gs 0 1 0 0 k 20 450 20 20 re f";
    let plain = |content: String| Pdf::new(PAGE, &content);
    let group = |content: String| {
        let mut pdf = group_page(PAGE, "/G Do", &content, resources);
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{PAGE}] \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            mask.as_bytes(),
        ));
        pdf
    };
    let shaded = |axis: &str, content: String| {
        let mut pdf = Pdf::new(
            PAGE,
            &format!("/Pattern cs /P2 scn /Pattern CS /P2 SCN {content}"),
        );
        pdf.resources = format!(
            "/Pattern << /P2 << /PatternType 2 /Shading << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /Coords [{axis}] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> \
             >> >> >>"
        );
        pdf
    };
    // A shading with a `/BBox`, for `sh`.
    let boxed = |content: String| {
        let mut pdf = Pdf::new(PAGE, &content);
        pdf.resources = "/Shading << /B << /ShadingType 2 /ColorSpace /DeviceCMYK \
             /BBox [6 40 60 540] /Coords [0 0 72 576] /Extend [true true] /Function << \
             /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >>"
            .into();
        pdf
    };
    // The same for a pattern: its resources.
    let box_pattern = |bbox: &str, matrix: &str| {
        format!(
            "/Pattern << /P2 << /PatternType 2 /Matrix [{matrix}] /Shading << /ShadingType 2 \
             /ColorSpace /DeviceCMYK /BBox [{bbox}] /Coords [0 0 72 576] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> \
             >> >> >>"
        )
    };
    let by_box = |bbox: &str, matrix: &str, content: String| {
        let content = format!("/Pattern cs /P2 scn /Pattern CS /P2 SCN {content}");
        let mut pdf = Pdf::new(PAGE, &content);
        pdf.resources = box_pattern(bbox, matrix);
        pdf
    };
    // Rows 72 to 1072 and columns 24 to 100: past the window it cuts what a region ends with.
    let (within, upright) = ("12 40 50 540", "1 0 0 1 0 0");
    // Axes along which the rows, or the columns, of the box tell.
    let (along, across) = ("0 0 72 576", "0 288 72 288");
    // A tiling of cells as wide as the page and `height` pt tall, over a page or a group.
    let cell = |height: u32, content: &str| {
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                 /BBox [0 0 72 {height}] /XStep 72 /YStep {height} /Resources << \
                 /ExtGState << /O << /OP true /op true /OPM 1 >> >> /Pattern << /P2 << \
                 /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
                 /Coords [{across}] /Extend [true true] /Function << /FunctionType 2 \
                 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> >> >>"
            ),
            content.as_bytes(),
        )
    };
    let tiled = |height: u32, content: &str, painted: &str| {
        let mut pdf = Pdf::new(
            PAGE,
            &format!("/Pattern cs /T scn /Pattern CS /T SCN {painted}"),
        );
        pdf.resources = "/Pattern << /T 5 0 R >>".into();
        pdf.objects = vec![cell(height, content)];
        pdf
    };
    // Under the compositor no cell runs into a sample.
    let tiled_group = |height: u32, content: &str, painted: &str| {
        let painted = format!("q /Pattern cs /T scn /Pattern CS /T SCN {painted}");
        let (fonts, objects) = font_objects(8);
        let patterns = format!("{resources} /Pattern << /T 7 0 R >> {fonts}");
        let mut pdf = group_page(PAGE, "/G Do", &painted, &patterns);
        pdf.objects.push(stream("", b""));
        pdf.objects.push(cell(height, content));
        pdf.objects.extend(objects);
        pdf
    };
    // The cell of `tiled_group` with `new` in place of `old`.
    let in_cell = |mut pdf: Pdf, old: &str, new: &str| {
        let cell = String::from_utf8(std::mem::take(&mut pdf.objects[2])).expect("ASCII");
        assert!(cell.contains(old), "{old}");
        pdf.objects[2] = cell.replacen(old, new, 1).into_bytes();
        pdf
    };
    // A soft mask for the cell of `tiled_group` and for the page around it.
    let masked = |mut pdf: Pdf| {
        pdf.objects[1] = stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{PAGE}] \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            mask.as_bytes(),
        );
        let own = "/ExtGState << /M << /SMask << /S /Luminosity /G 6 0 R >> >> ";
        in_cell(pdf, "/ExtGState << ", own)
    };
    // The font of a show in a page of its own objects alone.
    let texted = |mut pdf: Pdf| {
        let (fonts, objects) = font_objects(5 + pdf.objects.len());
        pdf.resources += &fonts;
        pdf.objects.extend(objects);
        pdf
    };
    // A Type 3 glyph over the page.
    let glyph = |metrics: &str, content: &str| {
        let mut pdf = Pdf::new(PAGE, "BT /T3 1 Tf (a) Tj ET");
        pdf.resources = "/Font << /T3 5 0 R >>".into();
        pdf.objects = vec![
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 72 576] /FontMatrix [1 0 0 1 0 0] \
              /CharProcs << /a 6 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
              /LastChar 97 /Widths [72] /Resources << >> >>"
                .to_vec(),
            stream("", format!("{metrics} {content}").as_bytes()),
        ];
        pdf
    };
    // A glyph upside down, rows 160 to 1000 or so, wider down the page: an em of 1120 rows.
    let show = "BT /F1 560 Tf 0.1 0 0 -1 6 496 Tm (W) Tj ET";
    // Rows 100 to 1000 in five bands of 180 rows: the first starts further right.
    let placed = |matrix: &str| {
        format!(
            "q {matrix} cm BI /W 4 /H 5 /IM true /BPC 1 /F /AHx ID \
             90 60 90 F0 70> EI Q"
        )
    };
    let stencil = &placed("60 0 0 450 6 76");
    let shading = "/Pattern cs /P2 scn 0 0 72 60 re f";
    let inner =
        format!("q {parts} W n {lean} Q /Pattern cs /P2 scn 20 450 20 20 re 1 26 30 240 re f");
    // The same in a cell of 300 pt whose tile begins 300 pt up the page.
    let up = |content: &str| format!("q 1 0 0 1 0 -300 cm {content} Q");
    // Once an overprint is seen, no tile past the window decides a pixel in it.
    let first = "q /O gs 1 0 0 0 k 0 0 1 1 re f Q";
    // A page in a group with the Type 3 glyph `a`: `metrics` with its `d1`, then `proc`.
    let uncoloured = |metrics: &str, proc: &str, content: String| {
        let pattern = box_pattern("0 0 72 576", upright);
        let resources = format!("{resources} {pattern} /Font << /T3 7 0 R >>");
        let mut pdf = group_page(PAGE, "/G Do", &content, &resources);
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{PAGE}] \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            mask.as_bytes(),
        ));
        pdf.objects.push(
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 72 576] /FontMatrix [1 0 0 1 0 0] \
              /CharProcs << /a 8 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
              /LastChar 97 /Widths [72] /Resources << >> >>"
                .to_vec(),
        );
        pdf.objects
            .push(stream("", format!("{metrics} {proc}").as_bytes()));
        pdf
    };
    let past_show = format!("q {parts} W n /O gs 1 0 0 0 k BT /T3 1 Tf (a) Tj ET Q {needs}");
    // Frames past the window: rows 600 to 720, which the glyph cache takes, and 552 to 1152, which it does not.
    let (low, high) = ("72 0 0 216 72 276 d1", "72 0 0 0 72 300 d1");
    let bit = "BI /W 1 /H 1 /IM true /D [0 1] /F /AHx ID 00> EI";
    let clipped = format!("q {parts} W n {lean} Q");
    // Two columns in the window: rows of one rectangle have the area built whole.
    let columns = "10 436 22 90 re 34 436 26 90 re 20 310 30 40 re 20 26 30 200 re";
    let cases = [
        // A shading is laid out by the box of the area it paints.
        (
            "a shading's fill ends past the window",
            shaded(along, format!("{seen} 5 26 60 240 re f")),
            true,
        ),
        (
            "a shading's stroke ends past the window",
            shaded(along, "4 w 30 470 m 30 440 l 5 100 m 65 100 l S".into()),
            true,
        ),
        // The spike to the left lies in row 291, the last one of the second round (rows 100 to 163,
        // 164 to 291).
        (
            "a shading's fill ends in one row",
            shaded(
                across,
                "30 525.8 m 70 525.8 l 70 100 l 30 100 l 30 430.1 l 1 430.25 l 30 430.4 l h f"
                    .into(),
            ),
            true,
        ),
        // A tile lies in rows 192 to 312: the shading in it is laid out by its part of the area,
        // which ends to the left in rows 296 to 304.
        (
            "a tiling's fill ends past the window",
            tiled(
                60,
                shading,
                &format!("{seen} 1 424 10 4 re 5 26 60 240 re f"),
            ),
            true,
        ),
        (
            "a tiling's stroke ends past the window",
            tiled(
                60,
                shading,
                "4 w 30 470 m 30 440 l 3 428 m 8 424 l 5 100 m 65 100 l S",
            ),
            true,
        ),
        // The same regions as a glyph and as a stencil.
        (
            "a shading's glyph ends past the window",
            texted(shaded(along, show.into())),
            true,
        ),
        (
            "a shading's stencil ends past the window",
            shaded(along, stencil.clone()),
            true,
        ),
        (
            "a tiling's glyph ends past the window",
            texted(tiled(60, shading, show)),
            true,
        ),
        (
            "a tiling's stencil ends past the window",
            tiled(60, shading, stencil),
            true,
        ),
        // The parts of an outline: alone, both, and both in the implicit group.
        (
            "a shading's outline ends past the window",
            texted(shaded(along, format!("1 Tr 20 w {show}"))),
            true,
        ),
        (
            "a shading's fill and outline end past the window",
            texted(shaded(along, format!("2 Tr 20 w {show}"))),
            true,
        ),
        (
            "a tiling's outline ends past the window",
            texted(tiled(60, shading, &format!("2 Tr 20 w {show}"))),
            true,
        ),
        (
            "a tiling's parts end past the window",
            tiled_group(
                60,
                shading,
                &format!("/H gs 2 Tr 20 w {show} {columns} B Q"),
            ),
            true,
        ),
        (
            "a tall cell over a glyph",
            tiled_group(300, &up(&lean), &format!("{first} {show} Q")),
            true,
        ),
        (
            "a tall cell over a stencil",
            tiled_group(300, &up(&lean), &format!("{first} {stencil} Q")),
            true,
        ),
        // Its rows come upwards; a row comes once for each column of samples; no two rows are equal.
        (
            "a tall cell over a flipped stencil",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} {} Q", placed("60 0 0 -450 6 526")),
            ),
            true,
        ),
        (
            "a tall cell over a turned stencil",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} {} Q", placed("0 450 -60 0 66 76")),
            ),
            true,
        ),
        (
            "a tall cell over a skewed stencil",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} {} Q", placed("40 30 20 420 6 76")),
            ),
            true,
        ),
        // A cell over the page: a path, a clip and a shading in it.
        ("a tall cell", tiled(576, &inner, "0 0 72 576 re f"), true),
        // The window lies in the tile of rows 0 to 552: the box of its part of the area ends where
        // the chain of the path's side does, and the clip and the shading read rows of it past H.
        (
            "a tall cell over parts",
            tiled_group(300, &up(&lean), &format!("{first} {columns} f Q")),
            true,
        ),
        (
            "a tall cell over a stroke",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} 22 w 21 526 m 21 436 l 47 526 m 47 436 l 35 350 m 35 100 l S Q"),
            ),
            true,
        ),
        (
            "a cached glyph past the window",
            uncoloured(low, "0 216 72 60 re f", past_show.clone()),
            true,
        ),
        (
            "a glyph past the window",
            uncoloured(high, "0 0 72 300 re f", past_show.clone()),
            true,
        ),
        (
            "a stroke in a glyph past the window",
            uncoloured(high, "10 w 0 246 m 72 246 l S", past_show.clone()),
            true,
        ),
        (
            "a stencil in a glyph past the window",
            uncoloured(
                high,
                &format!("q 72 0 0 300 0 0 cm {bit} Q"),
                past_show.clone(),
            ),
            true,
        ),
        // The path meets the clip's first part, rows 100 to 180, outside the glyph's frame alone.
        (
            "a glyph beside its frame",
            uncoloured(high, "10 486 50 40 re f", past_show.clone()),
            true,
        ),
        (
            "a glyph under a tall clip",
            uncoloured(
                "72 0 0 0 72 576 d1",
                "4 30 60 500 re f",
                format!("q {parts} W n 1 0 0 0 k BT /T3 1 Tf (a) Tj ET Q"),
            ),
            true,
        ),
        (
            "an image in a tall cell over parts",
            tiled_group(
                300,
                &up("72 0 0 576 0 0 cm BI /W 3 /H 7 /CS /G /BPC 8 /F /AHx ID \
                     10 80 F0 60 20 A0 C0 40 00 30 90 E0 B0 50 70 00 FF 80 20 D0 40> EI"),
                &format!("{first} {columns} f Q"),
            ),
            true,
        ),
        (
            "text in a tall cell over parts",
            in_cell(
                tiled_group(
                    300,
                    &up(&format!("1 0 0 0 k {show}")),
                    &format!("{first} {columns} f Q"),
                ),
                "/Resources << ",
                &format!("/Resources << {} ", font_objects(8).0),
            ),
            true,
        ),
        (
            "overprinted text in a tall cell past the window",
            in_cell(
                tiled_group(
                    300,
                    "/O gs 1 0 0 0 k BT /F1 40 Tf 10 20 Td (W) Tj ET",
                    &format!("{columns} f Q {needs}"),
                ),
                "/Resources << ",
                &format!("/Resources << {} ", font_objects(8).0),
            ),
            true,
        ),
        (
            "a boxed shading in a tall cell over parts",
            in_cell(
                tiled_group(300, &up("/B sh"), &format!("{first} {columns} f Q")),
                "/Resources << ",
                "/Resources << /Shading << /B << /ShadingType 2 /ColorSpace /DeviceCMYK \
                 /BBox [12 40 50 540] /Coords [0 0 72 576] /Extend [true true] /Function << \
                 /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> ",
            ),
            true,
        ),
        (
            "a clip in a tall cell over a stroke",
            tiled_group(
                300,
                &up(&clipped),
                &format!("{first} 22 w 21 526 m 21 436 l 47 526 m 47 436 l 35 350 m 35 100 l S Q"),
            ),
            true,
        ),
        (
            "a clip in a tall cell over a glyph",
            tiled_group(300, &up(&clipped), &format!("{first} {show} Q")),
            true,
        ),
        (
            "a clip in a tall cell over a stencil",
            tiled_group(300, &up(&clipped), &format!("{first} {stencil} Q")),
            true,
        ),
        (
            "a stencil under a tall clip by a shading",
            shaded(along, format!("{parts} W n {stencil}")),
            true,
        ),
        (
            "a flipped stencil under a tall clip by a boxed shading",
            by_box(
                within,
                upright,
                format!("{parts} W n {}", placed("60 0 0 -450 6 526")),
            ),
            true,
        ),
        (
            "a flipped stencil under a tall clip by a tall cell",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} q {parts} W n {} Q Q", placed("60 0 0 -450 6 526")),
            ),
            true,
        ),
        (
            "a turned stencil under a tall clip by a tall cell",
            tiled_group(
                300,
                &up(&lean),
                &format!("{first} q {parts} W n {} Q Q", placed("0 450 -60 0 66 76")),
            ),
            true,
        ),
        (
            "a turned tall cell over parts",
            in_cell(
                tiled_group(300, &clipped, &format!("{first} {columns} f Q")),
                "/XStep",
                "/Matrix [0.995 0.0998 -0.0998 0.995 20 10] /XStep",
            ),
            true,
        ),
        (
            "a tall cell over a masked outline",
            masked(tiled_group(
                300,
                &up(&clipped),
                &format!("{first} /M gs 0.2 w 0 0 1 0 k /Pattern CS /T SCN {columns} B Q"),
            )),
            true,
        ),
        (
            "a clip and a shading in a tall cell over parts",
            tiled(300, &up(&inner), &format!("{columns} f")),
            true,
        ),
        (
            "an overprint in a tile past the window",
            tiled_group(
                60,
                "/O gs 1 0 0 0 k 10 10 30 20 re f",
                &format!("0 26 72 200 re 0 0 36 26 re f Q {needs}"),
            ),
            true,
        ),
        (
            "a boxed shading under a clip",
            boxed(format!("{parts} W n /B sh")),
            true,
        ),
        (
            "a turned boxed shading under a clip",
            boxed("36 570 m 66 10 l 6 10 l h W n 0.95 0.3 -0.3 0.95 110 20 cm /B sh".into()),
            true,
        ),
        // The region and the box end past the window at other columns.
        (
            "a boxed shading's fill ends past the window",
            by_box(within, upright, format!("{seen} 5 26 60 240 re f")),
            true,
        ),
        // A side of the box leaves the bar at its last row, the end of a block, at the pixel that ends
        // the layout; a third bar is far below, and the last one crosses the window.
        (
            "a turned boxed shading's fill",
            {
                let mut pdf = by_box(
                    "6 0 41 540",
                    "0.9967 0.0818 -0.0818 0.9967 38 7",
                    "0 356 72 55 re 23 24 3 3 re 42 440 8 60 re f".into(),
                );
                pdf.resources = pdf.resources.replace("[0 0 72 576]", "[0 0 60 0]");
                pdf
            },
            true,
        ),
        (
            "a boxed shading's stroke ends past the window",
            by_box(
                within,
                upright,
                "4 w 30 470 m 30 440 l 5 100 m 65 100 l S".into(),
            ),
            true,
        ),
        // Its fill alone, then its fill and its outline.
        (
            "a boxed shading's glyph ends past the window",
            texted(by_box(within, upright, format!("{show} 2 Tr 20 w {show}"))),
            true,
        ),
        (
            "a boxed shading's stencil ends past the window",
            by_box(within, upright, stencil.clone()),
            true,
        ),
        (
            "a boxed shading's parts end past the window",
            group_page(
                PAGE,
                "/G Do",
                &format!(
                    "/H gs /Pattern cs /P2 scn /Pattern CS /P2 SCN 4 w {seen} 5 26 60 240 re B"
                ),
                &format!(
                    "/ExtGState << /H << /ca 0.5 /CA 0.5 >> >> {}",
                    box_pattern(within, upright)
                ),
            ),
            true,
        ),
        // The box leaves rows 268 to 272, which the put holds and the window does not.
        (
            "a boxed shading beside the window",
            by_box("12 440 50 442", upright, "5 26 60 460 re f".into()),
            true,
        ),
        // The end of the clip's box is where the chain of the path's side ends.
        (
            "the box of a clip",
            plain(format!("q {parts} W n {lean} Q")),
            true,
        ),
        // The same in a Type 3 glyph; the frame of `d1` ends in row 1052.
        (
            "a clip in a coloured glyph",
            glyph("72 0 d0", &format!("q {parts} W n {lean} Q")),
            true,
        ),
        (
            "a clip in an uncoloured glyph",
            glyph("72 0 0 50 72 576 d1", &format!("q {parts} W n {lean} Q")),
            true,
        ),
        // The inner clip's box ends in row 640, by the outer clip's second part.
        (
            "a clip in a clip",
            plain(format!(
                "q {parts} W n 5 256 m 65 256 l 60 540 l 10 540 l h W n {lean} Q"
            )),
            true,
        ),
        // Rows 100 to 140 and 620 to 660, the fill between row 160 and row 700.
        (
            "a clip empty in the window",
            group(format!(
                "q 10 506 50 20 re 10 246 50 20 re W n \
                 /O gs 1 0 0 0 k 10 226 40 270 re f Q {needs}"
            )),
            true,
        ),
        // The second one changes nothing; the third is cut by the first.
        (
            "a rectangle around a clip",
            plain(format!(
                "q 5 26 m 65 26 l 60 540 l 10 540 l h W n 1 1 70 574 re W n {parts} W n {lean} Q"
            )),
            true,
        ),
        (
            "two parts of one rectangle",
            plain(format!("q 10 276 50 250 re 10 176 50 100 re W n {lean} Q")),
            false,
        ),
        // The first part ends in row 355, the last one of the first block; the other has other
        // columns.
        (
            "a rectangle in each block",
            plain("q 10 398.2 20 127.6 re 40 0 20 397.8 re W n 1 0 0 0 k 0 0 72 576 re f Q".into()),
            false,
        ),
        (
            "an overprint past the window",
            group(format!("q /M gs /O gs 1 0 0 0 k {past} f Q {needs}")),
            true,
        ),
        // An em of 1120 rows from row 620 on.
        (
            "an overprinted show past the window",
            tiled_group(
                60,
                "",
                &format!(
                    "/O gs 1 0 0 0 k 0 1 0 0 K 2 Tr BT /F1 560 Tf 0.1 0 0 -1 6 266 Tm (W) Tj ET Q \
                     {needs}"
                ),
            ),
            true,
        ),
        // In the gs mode the mask is lost at the `Q` of the level that used it first.
        (
            "a mask first used past the window",
            group(format!("/M gs q 1 0 0 0 k {past} f Q 0 1 0 0 k {seen} f")),
            true,
        ),
        (
            "a mask first used by a stroke",
            group(format!(
                "/M gs q 1 0 0 0 K 4 w 30 266 m 30 26 l S Q 0 1 0 0 k {seen} f"
            )),
            true,
        ),
        (
            "a mask first used in each tile",
            masked(tiled_group(
                60,
                "q /M gs 1 0 0 0 k 10 5 30 20 re f Q 0 1 0 0 k 5 30 60 20 re f",
                &format!("{columns} f Q"),
            )),
            true,
        ),
        (
            "a mask first used by a tiling",
            masked(tiled_group(
                60,
                "1 0 0 0 k 10 5 30 50 re f",
                &format!("Q {first} /M gs q /Pattern cs /T scn {past} f Q 0 1 0 0 k {seen} f"),
            )),
            true,
        ),
        (
            "a clip around a masked object",
            group(format!("q {parts} W n /M gs 1 0 0 0 k 0 0 72 576 re f Q")),
            false,
        ),
        // Areas without a width on a whole pixel hold its column (ISO 32000-2 10.7.4): an
        // overprint seen past the window, the frames of tall tiles over a column, a clip that
        // reads the rows of such a tile past the window, a column under the box of a shading.
        (
            "an overprinted line without a width past the window",
            group(format!("q /O gs 1 0 0 0 k 20 26 0 240 re f Q {needs}")),
            true,
        ),
        (
            "a tall cell over a line without a width",
            tiled_group(
                300,
                "1 0 0 0 k 0 0 72 300 re f",
                &format!("{first} 20 26 0 500 re f Q"),
            ),
            true,
        ),
        (
            "a clip in a tall cell over lines without a width",
            tiled_group(
                300,
                &up(&clipped),
                &format!("{first} 20 26 0 500 re 40 26 0 500 re f Q"),
            ),
            true,
        ),
        (
            "a boxed shading over a line without a width",
            by_box(within, upright, "20 26 0 500 re f".into()),
            true,
        ),
    ];
    // Two glyphs of a tall font at `/TK false` whose arms overlap in rows 190 to 330 alone, each
    // over two tiles.
    let pair = |mode: &str| {
        let show = "BT /F1 560 Tf 0.1 0 0 1 3 94 Tm [(V) 131 (V)] TJ ET";
        let painted = format!("{first} /H gs /N gs {mode} Tr 2 w {show} Q");
        let mut pdf = tiled_group(300, &up(&lean), &painted);
        let page = String::from_utf8(std::mem::take(&mut pdf.objects[0])).expect("ASCII");
        let off = "/ExtGState << /N << /TK false >>";
        pdf.objects[0] = page.replacen("/ExtGState <<", off, 1).into_bytes();
        pdf
    };
    let pairs = [("fills", pair("0")), ("strokes", pair("1"))];
    let mut options = Options::new(144);
    options.threads = 2;
    for (name, pdf, served) in &cases {
        options.gs_mode = name.starts_with("a mask first used");
        // Past the window an object tells less: a glyph nothing of its overprint, a text nothing of
        // its own strokes' rules.
        let plain_show = || past_show.replace("/O gs", "");
        let reference = match *name {
            "a glyph past the window" => uncoloured(high, "0 0 72 300 re f", plain_show()),
            "a stroke in a glyph past the window" => {
                uncoloured(high, "10 w 0 246 m 72 246 l S", plain_show())
            }
            "an overprinted show past the window" => {
                tiled_group(60, "", &format!("0 1 0 0 K 6 100 m 9 100 l S Q {needs}"))
            }
            _ => pdf.clone(),
        };
        check_crop_in(name, (pdf, &reference), FACTS_WINDOW, &options);
        if *served {
            check_served_pair(name, pdf, &options, (FACTS_PUT, FACTS_WINDOW));
        }
    }
    // A `d1` glyph under a clip in two windows: what the put builds or walks for the frame in its
    // own window is not what the other one does.
    options.gs_mode = false;
    let rows = |y, height| Window {
        y,
        height,
        ..FACTS_PUT
    };
    let show = "/Pattern cs /P2 scn BT /T3 1 Tf (a) Tj ET";
    // Past their overlap and in half of the page, where the glyphs are built whole.
    for (name, pdf) in &pairs {
        for put in [rows(700, 84), rows(576, 576)] {
            check_served_pair(name, pdf, &options, (put, FACTS_WINDOW));
        }
    }
    for (name, glyph, put, served) in [
        // Rows 200 to 580: past the put, which builds the clip whole; the other knows its facts,
        // for the path too, which its own rows alone meet.
        (
            "a glyph past the put",
            uncoloured(
                "72 0 0 286 72 476 d1",
                "5 286 60 190 re f",
                format!("{parts} W n 0 1 0 0 k {seen} f {show}"),
            ),
            rows(700, 84),
            FACTS_WINDOW,
        ),
        // In both windows, with a clip of its own past the page's top over the rows of the tall one.
        (
            "a clip in a glyph",
            uncoloured(
                "30 0 0 0 66 481 d1",
                "q 41 492 m 79 455 83 244 9 443 c h W n 0 0 60 400 re f Q",
                "45 70 17 253 re 31 439 38 61 re W n /Pattern cs /P2 scn \
                 BT /T3 1 Tf 12 221 Td (a) Tj ET"
                    .into(),
            ),
            rows(620, 130),
            rows(320, 98),
        ),
        // Rows 0 to 488: meets the put, which its stroke in rows 20 to 164 misses, and is past the
        // other window, where nothing of it is left.
        (
            "a stroke in a glyph past the window",
            uncoloured(
                "72 0 0 332 72 576 d1",
                "5 w q 20 400 m 60 400 l 40 570 l h W n 10 500 m 70 560 l S Q",
                "/H gs 1 0 0 0 k BT /T3 1 Tf (a) Tj ET".into(),
            ),
            rows(270, 130),
            rows(870, 31),
        ),
    ] {
        check_served_pair(name, &glyph, &options, (put, served));
    }
}

/// The work and the memory of what a clip cut to the window is walked for. The page of
/// [`cut_facts`], its window.
#[test]
fn cut_clip_counted() {
    const PAGE: &str = "0 0 72 576";
    let mut options = Options::new(144);
    options.window = Some(FACTS_WINDOW);
    options.threads = 2;
    let spent = |pdf: &Pdf| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        result.expect("the window");
        spent
    };
    // A text clip without an outline is its parent, found once: under it each further object costs
    // what it costs under the parent.
    let (fonts, objects) = font_objects(5);
    let spaces = "BT /F1 12 Tf 7 Tr 10 400 Td (   ) Tj ET";
    for tall in ["", "5 256 m 65 256 l 60 540 l 10 540 l h W n"] {
        let more = |clip: &str| {
            let [one, nine] = [1, 9].map(|count| {
                let fills = "20 450 20 20 re f ".repeat(count);
                let mut pdf = Pdf::new(PAGE, &format!("q {tall} {clip} 1 0 0 0 k {fills} Q"));
                pdf.resources = fonts.clone();
                pdf.objects = objects.clone();
                spent(&pdf).work
            });
            nine - one
        };
        assert_eq!(more(spaces), more(""), "spaces over {tall:?}");
    }
    // A rectangle around a tall clip is that clip, and is not walked: five of them, each inside
    // the one before, cost less than one that cuts a corner off it.
    let under = |clips: &str| {
        let tall = "5 256 m 65 256 l 60 540 l 10 540 l h W n";
        spent(&Pdf::new(
            PAGE,
            &format!("q {tall} {clips} 1 0 0 0 k 20 450 20 20 re f Q"),
        ))
        .work
    };
    let around = under(&"1 200 70 370 re W n ".repeat(5)) - under("");
    let corner = under("6 200 65 370 re W n") - under("");
    assert!(5 * around < corner, "{around} beside {corner}");
    let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> \
                     /C << /BM /CompatibleOverprint >> \
                     /M << /SMask << /S /Luminosity /G 6 0 R >> >> >>";
    let masked = |content: String| {
        // The last fill is painted only once an object with overprint was: it asks for the search.
        let content = format!("q /M gs /O gs {content} Q /C gs 0 1 0 0 k 20 450 20 20 re f");
        let mut pdf = group_page(PAGE, "/G Do", &content, resources);
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [{PAGE}] \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            b"0.9 g 0 0 72 576 re f",
        ));
        spent(&pdf)
    };
    // The search for a pixel past the window counts beside its own bytes those of the clip's path:
    // 8 bytes a point at least.
    let points = 20_000;
    let side: String = (0..20_000)
        .map(|i| (f64::from(i), f64::from(i % 2)))
        .map(|(i, odd)| format!("{:.3} {:.3} l ", 1.0 + odd + 0.0002 * i, 566.0 - 0.0278 * i))
        .collect();
    let bars: String = (0..400)
        .map(|i| format!("{:.2} 26 0.05 240 re ", 10.0 + 0.1 * f64::from(i)))
        .collect();
    let fill = format!("1 0 0 0 k {bars} f");
    let free = masked(fill.clone()).memory;
    let under = masked(format!("71 10 m 71 566 l {side} h W n {fill}")).memory;
    assert!(under >= free + 8 * points, "{under} beside {free}");
    // Glyphs with a `d1` one above another past the window, in the clip's box, hidden by it: they read one part of it
    // between them, whatever a later state may ask of them.
    let glyphs = |state: &str, clip: &str, count: usize| {
        let resources = "/ExtGState << /O << /OP true /op true /OPM 1 >> \
                         /OA << /OP true /op true /OPM 1 /ca 0.5 /CA 0.5 >> >> /Font << /T3 6 0 R >>";
        let show = "(a) Tj ".repeat(count);
        let content = format!("{state} {clip} 1 0 0 0 k BT /T3 1 Tf 0 1 -1 0 4 12 Tm {show} ET");
        let mut pdf = group_page(PAGE, "/G Do", &content, resources);
        pdf.objects.push(
            b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 2 2] /FontMatrix [1 0 0 1 0 0] \
              /CharProcs << /a 7 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
              /LastChar 97 /Widths [3] /Resources << >> >>"
                .to_vec(),
        );
        pdf.objects.push(stream("", b"3 0 0 0 2 2 d1 0 0 2 2 re f"));
        spent(&pdf).work
    };
    let clip = format!("71 10 m 71 566 l {side} h W n");
    let walk = glyphs("", &clip, 1) - glyphs("", "", 1);
    for state in ["", "/O gs", "/OA gs"] {
        let more = glyphs(state, &clip, 9) - glyphs(state, &clip, 1);
        assert!(more < walk, "{state}: {more} beside {walk}");
    }
}

/// The area of a dashed stroke with a tiling pattern is built again in the rows of a tall cell
/// after the strokes of that cell, by the dash of the stroke and not by theirs, kept last. The
/// clip of the cell, no rectangle, asks for those rows.
#[test]
fn a_tiled_stroke_keeps_its_dash_beside_that_of_its_cell() {
    let dash = |pair: &str| format!("[{}] 0 d", pair.repeat(150));
    // A cell with a shading runs tile by tile.
    let each = "/Shading << /S << /ShadingType 2 >> >>";
    let cell = format!(
        "0 1 0 0 K 4 w {} 36 0 m 36 400 l S 1 0 0 0 k 0 0 m 72 0 l 0 400 l h W n 0 0 72 400 re f",
        dash("7 5 ")
    );
    let painted = format!("30 w {} 36 10 m 36 580 l S", dash("3 2 "));
    let pdf = tiling_page((72, 400), &cell, each, &painted);
    for y in [100, 900] {
        let window = Window {
            x: 0,
            y,
            width: 144,
            height: 40,
        };
        check_crop("a dash in a cell", &pdf, window, &Options::new(144));
    }
}

/// A page of 72 × 576 pt whose content `painted`, in a transparency group, has the tiling pattern
/// `/T`: cells of `width` × `height` pt with the content `cell` and the resources `resources`.
fn tiling_page((width, height): (u32, u32), cell: &str, resources: &str, painted: &str) -> Pdf {
    let (fonts, objects) = font_objects(7);
    let content = format!("/Pattern cs /T scn /Pattern CS /T SCN {painted}");
    let patterns = format!("/Pattern << /T 6 0 R >> {fonts}");
    let mut pdf = group_page("0 0 72 576", "/G Do", &content, &patterns);
    pdf.objects.push(stream(
        &format!(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {width} {height}] \
             /XStep {width} /YStep {height} /Resources << {resources} >>"
        ),
        cell.as_bytes(),
    ));
    pdf.objects.extend(objects);
    pdf
}

/// The work and the memory of what the area of a tiling pattern cut to the window is walked
/// for: the page is [`tiling_page`], the window that of [`cut_facts`].
///
#[test]
fn cut_tilings_counted() {
    let mut options = Options::new(144);
    options.window = Some(FACTS_WINDOW);
    options.threads = 2;
    let measured = |pdf: &Pdf, options: &Options| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, options);
        (result.map(|_| ()), spent)
    };
    let spent = |pdf: &Pdf| {
        let (result, spent) = measured(pdf, &options);
        result.expect("the window");
        spent
    };
    // The resources of a cell are walked once, whatever it paints, and the walk is work.
    let entries = 3000;
    let walked = |entries: usize, fills: usize| {
        let states: String = (0..entries)
            .map(|i| format!("/G{i} << /LW 1 >> "))
            .collect();
        let resources = format!("/ExtGState << {states} >>");
        let fills = "20 450 20 20 re f ".repeat(fills);
        spent(&tiling_page(
            (72, 60),
            "1 0 0 0 k 0 0 72 60 re f",
            &resources,
            &fills,
        ))
        .work
    };
    let [few, many] = [1, entries].map(|entries| [1, 9].map(|fills| walked(entries, fills)));
    assert_eq!(many[1] - many[0], few[1] - few[0], "eight fills more");
    assert!(
        many[0] >= few[0] + entries as u64,
        "{many:?} beside {few:?}"
    );
    // The boxes of an area's parts in tall tiles are found by one walk of it, the last tenth of
    // the page's work, which ends where the work does: a refusal lies a round of it past the limit.
    // The cells of 400 pt name a shading, so that they run tile by tile.
    let each = "/Shading << /S << /ShadingType 2 >> >>";
    let tall = tiling_page(
        (1, 400),
        "1 0 0 0 k 0 0 1 400 re f",
        each,
        "5 10 40 540 re 50 10 1 540 re f",
    );
    let mut options = Options::new(288);
    options.window = Some(FACTS_WINDOW);
    options.threads = 2;
    let all = measured(&tall, &options).1.work;
    for part in 59..64 {
        let limit = all * part / 64;
        options.limits.work = limit;
        let Err(ifpdf_render::Error::Limit { what, need, .. }) = measured(&tall, &options).0 else {
            panic!("the work {limit} of {all} is enough");
        };
        assert_eq!(what, "work");
        assert!(need - limit <= all / 32, "{need} for {limit} of {all}");
    }
    // The glyphs of a show under a tall tile, all at the place of the first. A bitmap of 800 rows
    // or more, a segment in each, is read when collected, cut twice for its box and searched for
    // its box in the tile: 8 a row, beside what grows with its width. Every one is held, and a
    // refusal is no more than two of them past the limit.
    let mut options = Options::new(288);
    options.window = Some(FACTS_WINDOW);
    options.threads = 2;
    options.glyph_bitmap_in_compositor = true;
    let shown = |glyphs: usize, scale: u32| {
        let show = "i".repeat(glyphs);
        let text = format!("BT /F1 300 Tf {scale} Tz -66.65 Tc 1 0 0 1 9 400 Tm ({show}) Tj ET");
        tiling_page((72, 400), "1 0 0 0 k 0 0 72 400 re f", each, &text)
    };
    let spent = |pdf: &Pdf| {
        let (result, spent) = measured(pdf, &options);
        result.expect("the window");
        spent
    };
    let work = [10, 20].map(|scale| {
        let [few, many] = [100, 200].map(|glyphs| spent(&shown(glyphs, scale)).work);
        (many - few) / 100
    });
    assert!(2 * work[0] >= work[1] + 8 * 800, "{work:?}");
    let [few, many] = [100, 200].map(|glyphs| spent(&shown(glyphs, 10)).memory);
    let mut tight = options.clone();
    tight.limits.memory = few;
    let Err(ifpdf_render::Error::Limit { what, need, .. }) = measured(&shown(200, 10), &tight).0
    else {
        panic!("the memory of 100 glyphs is enough for 200");
    };
    assert_eq!(what, "memory");
    assert!(need - few <= 2 * (many - few) / 100, "{need} for {few}");
    // The path of an area, 56 bytes a segment, is held beside the edges built from it.
    let [few, many] = [500, 1000].map(|points| {
        let points: String = (0..points)
            .map(|i| format!("{} {:.2} l ", 10 + i % 2 * 50, 20.0 + f64::from(i) / 2.0))
            .collect();
        let painted = format!("5 20 m {points} 5 520 l f");
        spent(&tiling_page(
            (72, 400),
            "1 0 0 0 k 0 0 72 400 re f",
            each,
            &painted,
        ))
        .memory
    });
    assert!(many - few > 500 * 56, "{many} beside {few}");
    // A stencil of two rows of samples, 1152 segments in each pixel row: a walk of it holds a block
    // by its bytes, not 256 rows of the segments, 8 bytes each, and asks for them.
    let mut options = Options::new(2304);
    options.window = Some(Window {
        x: 0,
        y: 3200,
        width: 144,
        height: 8,
    });
    options.threads = 2;
    let combed = |samples: usize| {
        let row = |byte: &str| byte.repeat(samples / 8);
        let painted = format!(
            "q 72 0 0 450 0 76 cm BI /W {samples} /H 2 /IM true /BPC 1 /F /AHx ID {}{}> EI Q",
            row("AA"),
            row("55")
        );
        tiling_page((72, 400), "1 0 0 0 k 0 0 72 400 re f", each, &painted)
    };
    let [few, many] = [16, 2304].map(|samples| {
        let (result, spent) = measured(&combed(samples), &options);
        result.expect("the window");
        spent.memory
    });
    let rows = 256 * 1152 * 8;
    assert!(many - few < rows / 2, "{many} beside {few}");
    // The block, up to 512 KiB, is in the page's memory: nothing else here takes half of that.
    assert!(many - few > 1 << 18, "{many} beside {few}");
    options.limits.memory = few + (many - few) / 2;
    let Err(ifpdf_render::Error::Limit { what, .. }) = measured(&combed(2304), &options).0 else {
        panic!("the memory of half a block is enough for a block");
    };
    assert_eq!(what, "memory");
}

/// A fill by a shading with a `/BBox` under a tall clip that is no rectangle spends what refuses it
/// one below, drawn in a window it meets, and served from its record in one it misses: no block of
/// its region goes uncharged, and the record keeps the work of them all.
#[test]
fn cut_box_refused() {
    // The path, 56 bytes a segment, is held beside each block of the walk that clips by the box.
    let side: String = (0..20_000)
        .map(|i| (f64::from(i), f64::from(i % 2)))
        .map(|(i, odd)| format!("{:.3} {:.3} l ", 9.0 + odd, 556.0 - 0.026 * i))
        .collect();
    let content = format!(
        "5 10 m 65 10 l 60 566 l 10 566 l h W n /Pattern cs /P0 scn 62 30 m 40 556 l {side} h f"
    );
    let mut pdf = Pdf::new("0 0 72 576", &content);
    pdf.resources = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                     /ColorSpace /DeviceCMYK /BBox [12 40 50 540] /Coords [0 0 72 576] \
                     /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
                     /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> >>"
        .into();
    let doc = Arc::new(open(&pdf.bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let miss = Window {
        y: 0,
        ..FACTS_WINDOW
    };
    for (window, kept, served) in [
        (FACTS_WINDOW, None, 0),
        (miss, None, 0),
        (FACTS_WINDOW, Some(&kept), 0),
        (miss, Some(&kept), 1),
    ] {
        let mut options = Options::new(144);
        options.window = Some(window);
        options.threads = 2;
        options.kept = kept.cloned();
        let render = |options: &Options| ifpdf_render::render_measured(&doc, &page, options);
        let (result, spent, _) = render(&options);
        result.expect("the window");
        let shadings = kept.map_or(0, |kept| kept.stats().shadings);
        assert_eq!(shadings, served, "{window:?}");
        for what in ["work", "memory"] {
            let mut tight = options.clone();
            let (limit, all) = match what {
                "work" => (&mut tight.limits.work, spent.work),
                // The colour's bytes are added to the peak at the end, and no fill is refused for them.
                _ => (&mut tight.limits.memory, spent.memory - spent.color.memory),
            };
            *limit = all - 1;
            match render(&tight).0 {
                Err(ifpdf_render::Error::Limit { what: over, .. }) => assert_eq!(over, what),
                _ => panic!("{what}: {all} less one is enough for {window:?}, {served} served"),
            }
        }
    }
}

/// A long show stroked by a shading with a `/BBox` keeps the outline of every glyph and its copy of
/// the dash until the shading is painted, and the limit of memory hears of each. The box holds the
/// whole region, so no walk by it counts them later.
#[test]
fn long_show_refused() {
    const GLYPHS: usize = 400;
    const DASH: usize = 200;
    let render = |glyphs: usize, memory: Option<u64>| {
        // Every glyph lies on the first one: the region does not grow with the show.
        let content = format!(
            "/Pattern CS /P0 SCN 1 Tr 20 w [{}] 0 d BT /F1 560 Tf 0 Tw [{}] TJ ET",
            "9000 ".repeat(DASH),
            "(W) 944 ".repeat(glyphs)
        );
        let mut pdf = Pdf::new("0 0 72 576", &content);
        pdf.resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                         /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                         /ColorSpace /DeviceCMYK /BBox [-9000 -9000 9000 9000] \
                         /Coords [0 0 72 576] /Extend [true true] /Function << /FunctionType 2 \
                         /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> >>"
            .into();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(144);
        options.window = Some(FACTS_WINDOW);
        if let Some(memory) = memory {
            options.limits.memory = memory;
        }
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
        (result.map(|_| ()), spent.memory)
    };
    let (one, spent) = render(1, None);
    one.expect("one glyph");
    // A `W` has 13 lines of 56 bytes, a number of the dash 4.
    let kept = (GLYPHS * (13 * 56 + DASH * 4)) as u64;
    match render(GLYPHS, Some(spent + kept)).0 {
        Err(ifpdf_render::Error::Limit { what, .. }) => assert_eq!(what, "memory"),
        other => panic!("{GLYPHS} glyphs in the memory of one and {kept} bytes: {other:?}"),
    }
    render(GLYPHS, None).0.expect("the whole show");
}

/// The page of T-clip in a transparency group: a star clip over the window with a fill inside
/// the window's rows, a fill and an overprinted stroke outside them; a second clip of 23 points,
/// with a vertex beyond the fixed range where `far`, whose two fills lie outside [`ROWS_WINDOW`]
/// and outside both windows of the half pair.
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

/// Paths outside the window leave their clips unbuilt where no output reads them. The window
/// equals the page's crop, the far vertex's `pdf.gs_limit` warning included; under an `edges`
/// limit between the second clip's points and every other path's, the window is refused as the
/// page is; a window of half the rows cuts nothing, so the second of a half pair is a page hit.
/// The window culls the fills under the second clip, so neither the far vertex's warning nor the
/// refusal arises there, and the half window culls a fill, so its record serves no other window.
///
#[test]
fn clip_unbuilt() {
    let options = Options::new(PPI);
    // The window culls the fills under the far clip, so the clip is never built and its
    // `pdf.gs_limit` note does not arise: the reference is the page without the far vertex.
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
    // The window culls the fills under the second clip, so it never builds the clip and its
    // refusal does not arise.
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
    // The first half window culls the fill above it (page rows 18 to 39), so its record serves
    // only its own held area.
    assert_eq!(kept.stats().page_hits, hits, "{:?}", kept.stats());
}

/// An image under a triangle clip, whose draw reads the clip through `Device::clip_of`. The page
/// record put by a window of half the rows, which builds the clip whole, serves a window under
/// half of the rows, whose fresh render reads it lazily, only if their results are equal field by
/// field: here they are not (the fresh render holds the lazy decision), so the window is served by
/// the prepared page and equals its fresh render.
///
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
    //
    //
    assert_eq!(
        (after.page_hits, after.prepared_hits),
        (before.page_hits, before.prepared_hits + 1),
        "{after:?}"
    );
}

/// The exactness of (B) for strokes, C0 at 72 ppi: under a triangle clip whose widest row ends
/// at x = 60.5 (its area's box ends at column 61, the box of [`ifpdf_raster::clip::clip_bound`]
/// too), two thin strokes outside the window's rows, both outside the clip's area: one whose box
/// (half the width and half a pixel past its line) ends at 61.25, past the clip's box, is not
/// drawn at all; one whose box reaches 60.75 is drawn, so it counts in the note of strokes by
/// the standard (ISO 32000-2 10.7.4: a thin width marks every pixel it touches), as on the page.
///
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
    // The window culls both strokes (their rows miss it), so the thin one's note does not arise
    // there: the reference is the page without them.
    let reference = Pdf::new(MEDIA, "q 10 98 m 60.5 98 l 10 68 l h W n Q");
    check_crop_in("reach", (&pdf, &reference), window, &options);
}

/// A horizontal stroke 10 device pixels wide with butt caps whose path lies on row 296, 4 pixels
/// above window B's first row 300, paints that row (its box without the stroke's reach, the path ±
/// 2, misses B by 2 rows); a fill on rows 120 to 179 lies inside window A's rows and outside B's.
/// A through a store puts the prepared page with the stroke's outside work; B through the store is
/// served by it and equals B fresh, and B fresh is the page's crop. A second page has a V stroke
/// 40 pixels wide with the triangular join (`4 j`) whose vertex lies on row 265, 35 rows above B's
/// first row: its join reaches B within 2 × the half-width (the raster stroker's factor at `4 j`),
/// but its box at √2 × the half-width and the pad misses B.
///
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
    // T-box columns: a V stroke 4 pt wide with a miter join whose points end at column 46, left of
    // [`COLS_WINDOW`]'s first column 50: its miter tip (about 4.7 × the half-width past the
    // vertex) reaches columns 50 to 58; its box without the reach misses them.
    let pdf = Pdf::new(MEDIA, "q 0 0 0 1 K 4 w 0 j 10 60 m 33 65 l 10 70 l S Q");
    check_crop("columns", &pdf, COLS_WINDOW, &options);
}

/// The window of T-cols and T-box columns: columns 50 to 109, rows 50 to 99 of [`MEDIA`]'s 200
/// × 150 pixels.
const COLS_WINDOW: Window = Window {
    x: 50,
    y: 50,
    width: 60,
    height: 50,
};

/// T-cols: a fill and a stroke at rows 62 to 88, inside [`COLS_WINDOW`]'s rows, and at columns 152
/// to 190, outside its columns, build no row: the window's plates equal the page's crop, and its
/// `Spent::pixels` (samples written, the spans of a row cut across the page's width included)
/// equals that of the window without them.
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

/// T-cols served, on the tall page (600 rows at [`PPI`]): the put `P` (rows 100 to 199, columns 0
/// to 59), the served `S` (the same rows, columns 70 to 129) and `S2` (rows 300 to 399, columns 0
/// to 59). Drawings, each a fill and a stroke: `A` in `P`, `B` in `S`, `C` at columns 150 to 190 of
/// `P`'s rows; on a second page also `D` at `C`'s columns and rows 350 to 440, meeting `S2`'s rows
/// and reaching past their end, away from `P`'s. Page one: `P` then `S` through one store, `S`
/// takes the shortcut at `C`'s two sites (columns in both) and at `A`'s two, which `P` painted and
/// keeps the outside record of by its second walk; page two: `P` then `S2`, which takes it at eight
/// (`B`, `C`: columns in `P`, rows in `S2`; `D`: rows in `P`, columns in `S2`; `A`: painted by `P`,
/// rows in `S2`). Each served window equals its fresh render field by field. `D`'s reach past
/// `S2`'s rows makes a walk cut to them shorter than `P`'s record of a row miss.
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
        //
        kept.replay_whole(true);
        let memory = Options::new(PPI).limits.memory;
        measured(&doc, &strip_options(put, memory, Some(&kept)));
        let before = kept.stats();
        let fresh = measured(&doc, &strip_options(second, memory, None));
        let got = measured(&doc, &strip_options(second, memory, Some(&kept)));
        assert_eq!(got, fresh, "{second:?}");
        let after = kept.stats();
        // The prepared page serves this one; it keeps no outside answer, so no shortcut.
        assert_eq!(
            (after.prepared_hits, after.shortcuts),
            (before.prepared_hits + 1, before.shortcuts),
            "{second:?}: {after:?}"
        );
    }
}

/// Under a chain of `depth` equal triangle clips, `fills` fills outside [`ROWS_WINDOW`]'s rows
/// leave the chain unbuilt; the window's work.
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

/// The boxes of an unbuilt clip chain are computed once per node, not per drawing, and charged to
/// the page's work. More drawings cost as much under 40 clips as under one. The fills are culled
/// by their own boxes, which miss the window, so they make no clip call and the chain is never
/// walked: the same drawings cost as much under 40 clips as under one.
///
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

/// Page rows 20 to 109, a window of a fill list that leaves page rows out.
///
const SCREEN: Window = Window {
    x: 0,
    y: 20,
    width: 200,
    height: 90,
};

/// Page rows 50 to 69.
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

/// The page key holds no memory limit. After the screen through a store, the strip at the same
/// level with a smaller `limits.memory` is served by the prepared page, and equals its fresh
/// render field by field.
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
    //
    //
    assert_eq!(
        after.page_hits + after.prepared_hits,
        before.page_hits + before.prepared_hits + 1,
        "{after:?}"
    );
}

/// A strip that a store would serve charges its own need to its own limit. `least` is the
/// smallest memory limit at which the strip's fresh render succeeds (found by halving); after the
/// screen through a store, the strip through it equals the fresh render at the screen's limit
/// (first: a strip put through the store replaces the screen's page record), is refused below
/// `least` exactly as the fresh call, and at `least` equals the fresh render. Three pages: the
/// strip that the screen's page record serves under the screen's limit (its drawing inside the
/// strip's rows); with the clip, that the record does not serve (a screen of half the page's rows
/// or more leaves the clip's box uncounted, the strip counts it); with the fill outside the
/// strip, that the prepared page serves.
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

/// The put window of T-room and T-need: page rows 0 to 39, apart from [`ROWS_WINDOW`]'s.
///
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

/// T-room: the shortcut serves on a culled site's need, not on the room the put had. [`PUT_ROWS`]
/// paints one fill; [`ROWS_WINDOW`] paints a fill of 1000 edges (rows 53 to 69) the put culled, so
/// it has spent more work than the put before a run of three fills and two strokes at rows 110 to
/// 145 that both windows cull. After the put through a store, the served window takes the shortcut
/// at each of the five sites, and at the fill the put painted and kept the outside record of by
/// its second walk, and equals its fresh render field by field.
///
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
    //
    kept.replay_whole(true);
    let memory = Options::new(PPI).limits.memory;
    measured(&doc, &strip_options(PUT_ROWS, memory, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(&doc, &strip_options(ROWS_WINDOW, memory, None));
    let served = measured(&doc, &strip_options(ROWS_WINDOW, memory, Some(&kept)));
    assert_eq!(served, fresh, "the served window");
    let after = kept.stats();
    // The prepared page serves this one; it keeps no outside answer, so no shortcut.
    assert_eq!(
        (after.prepared_hits, after.shortcuts),
        (before.prepared_hits + 1, before.shortcuts),
        "{after:?}"
    );
}

/// T-need, the memory side: a fill of one path of 20,000 segments in a transparency group,
/// outside [`PUT_ROWS`] and [`ROWS_WINDOW`] (rows 113 to 145). The window culls it (D1), so it
/// leaves the served window's least memory limit `L` that of the page without it. After the put
/// through a store at the default limit (memory is not in the page key), the served window at `L
/// − 1` is refused as its fresh render is, and at `L` equals its fresh render, with no shortcut
/// (D4: no prepared page).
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
    // The window culls the fill, so it sets none of the window's need.
    assert_eq!(without, least, "the fill sets the least");
    let doc = page(&fill);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    //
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
        // No prepared page is put, so no shortcut serves.
        assert_eq!(after.shortcuts, before.shortcuts, "{after:?}");
    }
}

/// [`strip_options`] at the default memory limit with `threads` threads.
fn threaded(window: Window, threads: usize, kept: Option<&KeptDocument>) -> Options {
    let mut options = strip_options(window, Options::new(PPI).limits.memory, kept);
    options.threads = threads;
    options
}

/// The page key holds no thread count. The page's 150 rows are within one default band
/// (`Options::band_rows` 0: about 4 MiB of band buffers), so one thread and 4 threads paint
/// [`SCREEN`] in one band of the fill list. After the screen through a store with one thread, the
/// screen with 4 threads is served by its page record, and [`STRIP`] at the same level with 2
/// threads by its prepared page (the record does not serve the strip: `smaller_memory_refused`'s
/// third page); each equals its fresh render field by field.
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
        //
        //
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

/// The sample of a tiling pattern is built and charged once, not once per thread: the page record
/// of [`tiling`]'s [`SCREEN`] put with one thread serves the screen with 4 threads, and equals its
/// fresh render field by field, `Spent::memory` included.
#[test]
fn tiling_threads() {
    let doc = Arc::new(open(&tiling().bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
    let before = kept.stats();
    let fresh = measured(&doc, &threaded(SCREEN, 4, None));
    let served = measured(&doc, &threaded(SCREEN, 4, Some(&kept)));
    assert_eq!(served, fresh, "the screen at 4 threads");
    let after = kept.stats();
    assert_eq!(after.page_hits, before.page_hits + 1, "{after:?}");
}

/// A page record keeps what a cell writes, not a raster of it, with every fill: 100 fills with
/// one cell of an inch take less than a tenth of 100 rasters of the cell.
#[test]
fn tiling_samples_held() {
    let held = |fills: usize| {
        let mut content = String::from("/Pattern cs /P scn ");
        for k in 0..fills {
            content.push_str(&format!("{} {} 12 12 re f ", 14 * (k % 10), 7 * (k / 10)));
        }
        let cell = "1 0 0 0 k 0 0 40 40 re f 0 1 0 0 k 20 20 40 40 re f";
        let mut pdf = Pdf::new(MEDIA, &content);
        pdf.resources = "/Pattern << /P 5 0 R >>".into();
        pdf.objects = vec![stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 2 /BBox [0 0 72 72] \
             /XStep 72 /YStep 72 /Resources << >>",
            cell.as_bytes(),
        )];
        let doc = Arc::new(open(&pdf.bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        measured(&doc, &threaded(SCREEN, 1, Some(&kept)));
        kept.stats().held
    };
    let (one, hundred) = (held(1), held(101));
    // The planes' values and flags and the coverage of a pixel.
    let raster = u64::from(PPI * PPI) * (3 * 4 + 1);
    assert!(
        hundred - one < 100 * raster / 10,
        "{one} {hundred}, a raster {raster}"
    );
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

/// A clip copy in the prepared page charges its path's segments. [`SCREEN`] of the clipped and
/// the unclipped [`clip_copy_page`], each through its own store: the same calls but for the clip,
/// so the prepared pages' held bytes differ by at least the clip path's 1000 segments (a window
/// render puts a prepared page again).
///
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

/// Along the page's width, extended both ways.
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

/// An axial pattern fill under `/ca 0.5` covering the window, whose left edge (device x 20.7) puts
/// its any-part column 20 outside its rounded point frame (from x 21); every other edge lies on a
/// pixel boundary. The window keeps the page's note that gs trims that edge, which only spans
/// outside the window give (D2 (iii)). The draw is cut, the note is its probe's (D1), and the probe
/// charges the page's colour work nothing.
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

/// The window's `Spent::color` and `Spent::shade_pieces` are the page's, so a cut draw's probe
/// (D1) neither charges the converter nor counts its pieces.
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

/// The page of [`shading_notes_edge`] with a pattern whose axial starts at user x 60, unextended,
/// and whose `/Background` paints the rest of the fill: only the background paints the edge column
/// 20 outside the frame. The window keeps the page's note, which the probe gives from the
/// background rows (D1).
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
    // It guards nothing T2 does not: the probe stops at its first background row, before any
    // piece or function call, and the background colour hits the device cache (R6 leaves it
    // green).
    check_shading_work("background", &pdf);
}

/// The page of [`shading_notes_background`] with a `Separation` whose tint transform is valid at 0
/// (the first colour) and faults at the `/Background` tint 0.5; `Spot` is unavailable, so the
/// conversion runs the tint transform and refuses the background (a draft draw stops there,
/// painting nothing). The window's probe must stop at the same place: its notes are the page's,
/// which hold no edge note.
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

/// A type 1 shading over the page (its parameters run 0 to 1 along the width and the height) and
/// its type 4 function `program`, objects 5 and 6.
fn type1_objects(program: &str) -> Vec<Vec<u8>> {
    vec![
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
           /Matrix [144 0 0 108 0 0] /Function 6 0 R >>"
            .to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            program.as_bytes(),
        ),
    ]
}

/// The page of [`shading_notes_edge`] with the pattern of [`type1_objects`].
fn type1_edge_page(program: &str) -> Pdf {
    shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 7.2 114.696 93.6 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /G << /ca 0.5 >> >>",
        type1_objects(program),
    )
}

/// The function of a type 1 shading that faults nowhere.
const PLAIN: &str = "{ pop dup 1 exch sub 0 0 }";

/// (a) An `sh` whose function takes the square root of 0.8 − y: it faults in the rows above device
/// row 30, above the window, which has no note of them. (b) A pattern fill whose function faults
/// left of device x 60 in every row, so nothing is painted in the edge column 20, the one outside
/// the frame of the group: the page and the window have the edge note all the same.
///
#[test]
fn shading_notes_type1() {
    let sheet = |program: &str| {
        shading_page(
            "/Sh0 sh",
            "/Shading << /Sh0 5 0 R >>",
            type1_objects(program),
        )
    };
    check_notes_ref(
        "type 1",
        (
            &sheet("{ 0.8 exch sub sqrt pop dup 1 exch sub 0 0 }"),
            &sheet(PLAIN),
        ),
        NOTES_WINDOW,
        "function evaluation error",
        (false, &["C0", "C2"]),
    );
    check_notes_ref(
        "type 1, the edge",
        (
            &type1_edge_page("{ pop dup 0.3 sub sqrt pop dup 1 exch sub 0 0 }"),
            &type1_edge_page(PLAIN),
        ),
        NOTES_WINDOW,
        "the coverage is as for a fill",
        (false, &["C0", "C2"]),
    );
}

/// Under a limit of twice the pieces the window itself walks, it has the edge note, so the probe
/// walks the parts outside the frame alone; one that walked the layout rectangle would meet the
/// limit, and its error is dropped with the note. The axes of the shading are swapped: it is
/// divided by rows from the bottom of the page, so such a walk has the parts below the window
/// before the edge column in the window's rows.
#[test]
fn shading_probe_type1() {
    let mut pdf = type1_edge_page(PLAIN);
    let turned = String::from_utf8_lossy(&pdf.objects[0])
        .replace("/Matrix [144 0 0 108 0 0]", "/Matrix [0 108 144 0 0 0]");
    assert_ne!(turned.as_bytes(), pdf.objects[0]);
    pdf.objects[0] = turned.into_bytes();
    check_probe(&pdf);
    // The same of a lattice, its rows from the bottom of the page.
    pdf.objects = lattice_objects();
    check_probe(&pdf);
    // Of patches.
    pdf.objects = patch_objects();
    check_probe(&pdf);
}

/// The page under a lattice of 24 × 18 cells with a function, its rows from the bottom.
fn lattice_objects() -> Vec<Vec<u8>> {
    let rows = (0..19u8).flat_map(|j| (0..25u8).flat_map(move |i| [i, j, i.wrapping_mul(97) ^ j]));
    vec![
        stream(
            "/ShadingType 5 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /VerticesPerRow 25 /Decode [0 1530 0 1530 0 1] /Function 6 0 R",
            &rows.collect::<Vec<u8>>(),
        ),
        stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ dup 1 exch sub 0 0 }",
        ),
    ]
}

/// [`lattice_objects`] as Coons patches, a cell each, their curves straight.
fn patch_objects() -> Vec<Vec<u8>> {
    let mut data = Vec::new();
    for (j, i) in (0..18u8).flat_map(|j| (0..24u8).map(move |i| (3 * j, 3 * i))) {
        data.push(0);
        for (x, y) in [
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 3),
            (2, 3),
            (3, 3),
            (3, 2),
            (3, 1),
            (3, 0),
            (2, 0),
            (1, 0),
        ] {
            data.extend([i + x, j + y]);
        }
        data.extend(
            [(i, j), (i, j + 3), (i + 3, j + 3), (i + 3, j)].map(|(i, j)| i.wrapping_mul(97) ^ j),
        );
    }
    let mut objects = lattice_objects();
    objects[0] = stream(
        "/ShadingType 6 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 510 0 510 0 1] /Function 6 0 R",
        &data,
    );
    objects
}

/// The window of [`shading_probe_type1`] on the page `pdf`.
fn check_probe(pdf: &Pdf) {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = Options::new(PPI);
    options.window = Some(Window {
        x: 60,
        y: 20,
        width: 40,
        height: 40,
    });
    let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
    result.unwrap_or_else(|e| panic!("{e}"));
    options.limits.shade_pieces = 2 * spent.shade_pieces;
    let r = ifpdf_render::render(&doc, &page, &options).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        served_notes(&r).contains("the coverage is as for a fill"),
        "{} pieces: {}",
        spent.shade_pieces,
        served_notes(&r)
    );
}

/// The axial of `shading_rules.rs`'s `huge_terms_under_clip_by_standard` (a CTM of 10⁶, its corners
/// outside fixed) under a clip wholly left of the window whose box does not start at 0.
///
///
#[test]
fn shading_notes_far() {
    let page = |content: &str| {
        shading_page(
            content,
            "/Shading << /Sh0 5 0 R >>",
            vec![
                b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 50 0 150] \
               /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] \
               /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >> >>"
                    .to_vec(),
            ],
        )
    };
    check_notes_ref(
        "far",
        (
            &page("q 20 30 50 60 re W n 1000000 0 -1000000 1 0 0 cm /Sh0 sh Q"),
            &page(""),
        ),
        NOTES_WINDOW,
        "corners outside fixed",
        (false, &["C0", "C2"]),
    );
}

/// `page` with the rectangle `50 10 90 90` (holding [`NOTES_WINDOW`], 4.3 times its area) and its
/// reference with the window's own rectangle `79.2 36 43.2 43.2`. (a) At the window their
/// `Spent::pixels` differ by less than the reference's own: an uncut draw counts its pixels outside
/// the window, 3.3 times those, which the reference lacks. (b) The window's `Spent::shade_pieces`
/// is the whole page's: no piece is culled by the window; with `culled` it is under half of it.
///
///
fn check_shading_cut(name: &str, culled: bool, page: impl Fn(&str) -> Pdf) {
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
    assert!(
        got.pixels.abs_diff(reference.pixels) < reference.pixels,
        "{name}: the window's pixels {}, the reference's {}",
        got.pixels,
        reference.pixels
    );
    let (pieces, whole) = (got.shade_pieces, spent(&pdf, None).shade_pieces);
    if culled {
        assert!(
            2 * pieces < whole,
            "{name}: the window's pieces {pieces}, the page's {whole}"
        );
    } else {
        assert_eq!(pieces, whole, "{name}: the window's pieces, the page's");
    }
}

/// A type 1 shading by `sh` under the rectangle as a clip and by a pattern fill of it.
///
#[test]
fn shading_cut_type1() {
    check_shading_cut("type 1, sh", true, |rect| {
        shading_page(
            &format!("q {rect} re W n /Sh0 sh Q"),
            "/Shading << /Sh0 5 0 R >>",
            type1_objects(PLAIN),
        )
    });
    check_shading_cut("type 1, fill", true, |rect| {
        let mut pdf = shading_fill_page(rect);
        pdf.objects = type1_objects(PLAIN);
        pdf
    });
}

/// As [`shading_cut_type1`] for a lattice, and T4 of P2 for patches; the function calls of the
/// window are under half of the page's too.
#[test]
fn shading_cut_mesh() {
    check_mesh_cut("type 5, sh", &lattice_objects());
    check_mesh_cut("type 6, sh", &patch_objects());
}

fn check_mesh_cut(name: &str, objects: &[Vec<u8>]) {
    let page = |rect: &str| {
        shading_page(
            &format!("q {rect} re W n /Sh0 sh Q"),
            "/Shading << /Sh0 5 0 R >>",
            objects.to_vec(),
        )
    };
    check_shading_cut(name, true, page);
    let doc = open(&page("50 10 90 90").bytes());
    let sheet = doc.page(1).expect("page 1").expect("page");
    let ops = |window| {
        let mut options = Options::new(PPI);
        options.window = window;
        let (result, spent, _) = ifpdf_render::render_measured(&doc, &sheet, &options);
        result.unwrap_or_else(|e| panic!("{e}"));
        spent.color.function_ops
    };
    let (window, whole) = (ops(Some(NOTES_WINDOW)), ops(None));
    assert!(
        0 < window && 2 * window < whole,
        "{name}: {window} of {whole}"
    );
}

/// An axial `sh` under the rectangle as a clip.
#[test]
fn shading_cut_sh() {
    check_shading_cut("sh", false, |rect| {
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

/// An axial pattern fill of the rectangle.
#[test]
fn shading_cut_fill() {
    check_shading_cut("fill", false, shading_fill_page);
}

/// The pattern fill on a page with a CMYK transparency group at `ca` 1: composed on CMYK
/// plates.
#[test]
fn shading_cut_group() {
    check_shading_cut("group", false, |rect| {
        let mut pdf = shading_fill_page(rect);
        pdf.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        pdf
    });
}

/// The pattern fill under `/ca 0.5`, in a shading group whose note reads spans leaving its
/// frame: the draw is cut all the same (D1).
#[test]
fn shading_cut_edge() {
    check_shading_cut("edge", false, |rect| {
        let mut pdf = shading_fill_page(rect);
        let mut content = b"/G gs ".to_vec();
        content.extend_from_slice(&pdf.content);
        pdf.content = content;
        pdf.resources.push_str(" /ExtGState << /G << /ca 0.5 >> >>");
        pdf
    });
}

/// `doc` put through a store by the window of `put` at the default limits, then `served`'s
/// window rendered fresh and through the store under `limits`: the two results as text
/// (`render_measured`) and the store's counters before and after the served render.
///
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
    // The served window's plates (those of its fresh render, which it equals) equal the crop
    // of the page's too, where it renders (a limit may refuse it).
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

/// T-need-skip: a fill of 8000 edges on a page without the compositor (as [`strip_page`]'s),
/// outside both windows (page rows 117 to 144). The window culls it (D1), so it leaves the served
/// window's least memory limit `L` that of the page without it; after the put at the default
/// limit (memory is not in the page key), the served window at `L − 1` is refused as its fresh
/// render is, before the replay, and at `L` both pass, equal, the fill passed without a visit.
///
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
    // The window culls the fill, so it sets none of the window's need.
    assert_eq!(without, least, "the fill sets the least");
    let doc = page(&fill);
    for limit in [least - 1, least] {
        let (fresh, served, before, after) = put_then_serve(&doc, PUT_ROWS, ROWS_WINDOW, |o| {
            o.limits.memory = limit;
        });
        assert_eq!(served, fresh, "at {limit} (least {least})");
        assert_eq!(fresh.contains("what: \"memory\""), limit < least, "{fresh}");
        // The prepared page serves the window that is not refused; no redo.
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

/// As [`need_skip`], a show of outlines (`Keys::no_glyph_cache`) outside both windows (page rows
/// 121 to 145) whose first glyph needs the most memory and whose last the least: the paint's need
/// on record is the first one's. The served window is small: its planes take less room than a
/// glyph's walk. At `L − 1` the served window is refused as its fresh render is, and at `L` they
/// are equal. The window culls the show, so `L` is the page's without it, and nothing is redone.
///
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
    // The window culls the show, so it needs no glyph's room: the least is the page's without
    // it.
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

/// T-lost: a soft mask set by `gs`; `q`, a fill outside the served window under it, `Q`; a fill
/// inside the window under the same state. Put by a window holding both fills; the served window
/// equals its fresh render. Composed units are replayed in this part: an equality test.
///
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
    // The put's prepared page serves this one.
    assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
}

/// T-mask: a luminosity soft mask with `/BC` whose content lies outside the served window, set on
/// a fill inside it: the served render equals the fresh one (an equality test, as T-lost).
///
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
    // The put's prepared page serves this one.
    assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
}

/// Two images, each under a soft mask in its own `q … Q`: one outside the served window, the other
/// inside on whole pixels, which has no note of the placement by the pixel centres. The one outside
/// has it where its pixels by the centres are not those of the fit of gs, where only the pixels of
/// its `/Mask` stream are not (the image of one sample in a group under the mask), and where only
/// the `/Interpolate` filter sees the wider box (it runs past the page's edge); not where nothing
/// differs. The served window equals its fresh render, the note included.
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
        // The image in the group (its own state holds no soft mask) is culled, so its note does
        // not arise in the window.
        ("its /Mask", form, &*format!("{small} /Cut Do"), false),
        ("no /Mask", form, &*format!("{small} /One Do"), false),
        ("the filter", &*format!("{wide} /Up Do Q"), "", true),
        ("no filter", &*format!("{wide} /Im Do Q"), "", false),
    ] {
        let doc = images(outside, group);
        let (fresh, served, before, after) = put_then_serve(&doc, PUT_ROWS, ROWS_WINDOW, |_| {});
        assert_eq!(served, fresh, "{what}");
        // The put's prepared page serves this one.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        // The image records are a prepared page's answer, not reached; the image outside is drawn
        // (under a soft mask, not culled) and keeps its note.
        assert_eq!(after.images, before.images, "{what}: {after:?}");
        const NOTE: &str = "pixels whose centres lie inside it";
        assert_eq!(fresh.contains(NOTE), noted, "{what}: the note");
    }
}

/// T-restore: a unit outside the served window sets `/Perceptual ri`, `1 j`, `10 w` and strokes a
/// horizontal line under `/SA true`; a fill outside the window; then a stroke without its own `w`,
/// `j`, whose first segment touches the first line along its length, and a fill follow inside the
/// window. The stroke recognizer's memory of the first line, marked by the fill, moves that
/// segment (`Spent::gradient_after`). The served window equals its fresh render: the state after
/// the fill, passed without a visit, is the fresh one.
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

/// T-cells: `fills`' page at 1000 ppi (2000 × 1500 pixels: 8 × 6 cells of 256) with [`SQUARES`]
/// at its end; its 12 w stroke (pixels 336 to 1624 × 304 to 1163) and its other path units go to
/// coarser levels. Put by a window of 256 at (0, 0); served and compared with fresh: a 256 on
/// the grid (it meets the first square only outside the square's top-left cell), a 256 across 2
/// × 2 cells, a 512, and a 256 that meets the 12 w stroke and the fourth square only outside
/// their top-left cells.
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
        //
        //
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        assert!(after.units_skipped > before.units_skipped, "{after:?}");
        assert_eq!(after.redone, 0, "{after:?}");
    }
}

/// A long run of units outside (fills, strokes of 2 and 4 pt and `B`) between two units of a
/// served window of 8 × 8 pixels, units 1 to 250 of the page, passed without a visit where the
/// record holds their facts. The last stroke outside (unit 200) touches the next stroke of the
/// window along its length under `/SA true` and only fills follow it, so the recognizer's memory
/// after the run is that stroke's (as T-restore). The served window equals its fresh render field
/// by field; so it does at its least work limit `L` and at `L − 1`, the put under the same limit
/// (the work is in the page key).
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
        // The put's prepared page serves this one.
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{after:?}");
        assert!(after.units_skipped > before.units_skipped, "{after:?}");
        assert_eq!(after.redone, before.redone, "at {limit}: {after:?}");
    }
}

/// A closed page with a fill of 5 × 5 pt 1,000,000 pt left of and above the page, at 576 ppi. A
/// window at the page's top-left corner is unbounded to the left and above and reaches the far
/// fill's box over 31,250 × 31,250 cells of 256 pixels. It equals its fresh render, and the served
/// call does not walk those cells: the least CPU time of its samples, each from a store of its own
/// (a served window leaves a page record), is under 100 ms (measured: 1.9 ms, with that walk 1.42
/// s).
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

/// R-I4's test: an image drawn by `Do` outside the served window (its operator sets the device's
/// intent at `Do`, class (1) of S), then a fill outside the window whose span opens with the `Q`
/// that clears it, then a fill inside. The image and the fill outside are passed without a visit,
/// and the served window equals its fresh render.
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

/// Page rows 0 to 119, columns 0 to 119.
const RUNS_PUT: Window = Window {
    x: 0,
    y: 0,
    width: 120,
    height: 120,
};

/// What a run passed without a visit leaves for the paint inside [`ROWS_WINDOW`] after it; each
/// served window equals its fresh render. The fill outside is `FAR`, the one inside `NEAR`.
///
///
/// - `erases`: a stroke with square caps between the two strokes of [`jumped_state_restore`]: the
///   recognizer forgets the first one at it, passed or drawn;
/// - `depth`: the run goes one `Q` under the level where the mask was used and two `q` up again:
///   the mask is lost at the least depth, not at the one after the run (the note of the standard);
/// - `registered`: the first `cs` of a Separation registers its colourant and makes the page's
///   gray a link, also where the put has registered it by an image past the served window; under
///   the gs gray rule nothing is passed;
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
        let passed = stats.units_skipped > 0;
        assert_eq!(passed, name != "registered", "{name}: {stats:?}");
    }
}

/// A page of `media`, its content `content` with the image `/Im` drawn over the page at each
/// `Do`.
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

/// T-area-need: an image over the page under a clip of 8000 edges, a set of runs (its top edge
/// rises), whose box crosses both windows, so each builds it whole. (1) The served window takes the
/// put's area and equals its fresh render, the work fields included. (2) The clip sets the served
/// window's least memory limit `L` (the page without it has a lower one): at `L` the area still
/// comes from the record, at `L − 1` the window is refused as its fresh render is. (3) Two such
/// clips nested under a clip cache of one entry: the inner one evicts the living outer one, which
/// the third draw builds again, so four builds of three nodes come from the record. (4) The put's
/// window holds the inner of two nested clips, so it builds the outer one over the window's rows
/// first: the record holds only the whole area, which the served window takes (a window render puts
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
        // The put's prepared page serves this one.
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

/// T-area-store: an image on a page as tall as [`TALL`] under a clip of bars of 250 rows (a taller
/// clip is kept by its facts), a short path with a large area (a window render puts a prepared page
/// with its areas and records again). A store that cannot hold the area still serves the calls, and
/// the window builds its clip: (1) 24 bars, under the budget of an eighth of 1 MiB, but the calls'
/// first chunk takes the store whole; (2) 100 bars, over the budget of an eighth of 1.5 MiB, in
/// which their charge would fit. A store without a limit gives both areas. A fill by a shading
/// below both windows shares the budget, first come, first served: its record is kept beside the
/// area, or alone where the area is over the budget (by a function with a `/Range`, which no window
/// culls); (3) at the least store that holds the area of 80 bars the record is not kept, one byte
/// below it the record alone is. A small image below both windows, drawn last, takes no record:
/// both windows cull it.
///
#[test]
fn clip_areas_small_store() {
    let page = |bars: i32| {
        let path: String = (0..bars)
            .map(|i| {
                let step = 288.0 / f64::from(bars);
                format!("{:.2} 252 {:.2} 180 re ", f64::from(i) * step, step / 2.0)
            })
            .collect();
        let content = format!("q {path}W n Do Q /Pattern cs /P0 scn 20 20 60 60 re f");
        let mut pdf = clipped_images_pdf("0 0 288 432", &content);
        pdf.content.extend(b" q 20 0 0 20 100 20 cm /Im Do Q");
        pdf.resources
            .push_str(" /Pattern << /P0 << /PatternType 2 /Shading 6 0 R >> >>");
        pdf.objects.push(
            AXIAL
                .replace("/N 2.2", "/Range [0 1 0 1 0 1 0 1] /N 2.2")
                .into_bytes(),
        );
        Arc::new(open(&pdf.bytes()))
    };
    for (bars, store) in [(24, 1 << 20), (100, 3 << 19)] {
        let doc = page(bars);
        let small = (0, u64::from(bars == 100));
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
    let doc = page(80);
    let kept = |store: u64| {
        let (fresh, served, _, after) = put_then_serve_in(&doc, store, |_| {});
        assert_eq!(served, fresh, "80 bars in {store}");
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

/// T-shade: after the put at the page's top, a window at its bottom that misses every shading
/// there, then one that meets the first alone, through one store: each equals its fresh render in
/// every `Spent` field, and [`KeptStats::shadings`] counts the draws it missed and does not cull
/// (an `sh` whose clip's box misses the window is culled, and takes no record). Page (1):
/// [`shades_page`]. Page (2): a radial `sh` without transparency, alone, so that the record of the
/// window that misses it would serve the one that meets it, were its extent forgotten. Page (3), in
/// the draft: a fill by a cubic table keeps no record, since the table's first evaluation alone is
/// charged the scan of its nodes. Page (4): a fill at `ca` 0.5 past the frame of its group, by a
/// shading whose `/BBox` leaves its rows 5 to 66: the note of the edge comes from the window's
/// rows, so the window below tells none.
///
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
    let edge = shading_page(
        "/G gs /Pattern cs /P0 scn 14.904 4 60 100 re f",
        "/ExtGState << /G << /ca 0.5 >> >> /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /BBox [0 60 144 104] /Coords [0 0 144 0] \
               /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >> >>"
                .to_vec(),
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
        ("edge", edge, &[(SHADES_BOTTOM, 1)][..]),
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

/// A pattern fill by a mesh whose `/Indexed` table is short, inside the put window and outside the
/// served one: that window's draw is answered from the kept record of the shading and still tells
/// the fill's repair, as its fresh render does.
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

/// T-image: after the put at the page's top, a window at its bottom that misses every image there,
/// through one store, then on page (1) one that meets the second /A: each equals its fresh render
/// in its plates, notes and every `Spent` field, [`KeptStats::images`] counts the readings it
/// missed, and the work that ran (the second value) has no `image_work`. A window that misses an
/// image culls it (no note, no work), and no record serves a window, so the store counts no
/// reading. Page (1): [`images_page_one`], six readings that can be kept; /S, whose rows charge
/// work, is none. Page (2): a gray image of 16 bits, all white, under `/Perceptual`, alone, since
/// any gray value would hide a false mark. Page (3): a JPEG image of 2.25 MiB that its store has no
/// room for, while it holds the prepared page (a chunk of 1 MiB) and its records: the decode reads
/// the memory limit, so it runs.
///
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
        // `meets`, whether an image meets the window; one that misses it is culled (no note, no
        // work), and no record serves a window (no prepared page).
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

/// A JPX with `/SMaskInData 2` drawn with a store, then under `force.opaque` (`-dNOTRANSPARENCY`)
/// with the same store, equals the second draw without a store. Catches the rows divided by the
/// opacity served to a draw that divides none, and back. The ground under the image: over white
/// the two pictures are one.
#[test]
fn jpx_opacity_off_is_past_the_store() {
    let jpx = || {
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 6 /Filter /JPXDecode \
             /ColorSpace /DeviceCMYK /SMaskInData 2",
            include_bytes!("fixtures/jpx_cmyk_premultiplied.jp2"),
        )
    };
    let pdf = images_page(
        "0 1 0 0 k 0 300 60 120 re f q 80 0 0 60 10 330 cm /Im Do Q",
        "/Im 5 0 R",
        vec![jpx()],
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    for first in [false, true] {
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let render = |opaque: bool, kept: Option<&KeptDocument>| {
            let mut options = Options::new(PPI);
            options.keys.force.opaque = opaque;
            options.kept = kept.cloned();
            ifpdf_render::render(&doc, &page, &options)
                .expect("the page renders")
                .plates
        };
        let before = render(first, Some(&kept));
        let after = render(!first, Some(&kept));
        assert!(before != after, "the switch changes nothing");
        assert!(after == render(!first, None), "opaque {}", !first);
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

/// An ICCBased `/N 3` image without `/Decode` whose Lab profile has a narrower `/Range` (its
/// default `/Decode` is the profile's Lab range, from the profile header) at the page's top.
/// After the put, a window that misses it and one that meets it (painted from the store's rows)
/// each equal their fresh render in plates, notes and every `Spent` field; the fresh draw reads
/// the header, and the work the served one ran has no `image_work`: it takes the header's answer
/// from the record. The window that misses the image culls it, so its fresh render reads no
/// header either.
///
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
        // A window that misses the image culls it before its header is read.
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

/// T-shade-need: the served window of T-shade under a limit one below its least, then at it:
/// refused as its fresh render is, then served from the records. The function calls and the
/// pieces are the same in every window and their limits are in the page key, so one below them
/// the put is refused too and nothing is kept. The memory is not in the key: the batch of the
/// mesh at the page's top sets the least, and without the mesh a shading fill of 500 edges there.
///
#[test]
fn shading_need() {
    let zigzag: String = (0..500)
        .map(|i| format!("{:.3} {} l ", 4.0 + f64::from(i) * 0.01, 84 + (i % 2) * 18))
        .collect();
    // The page without its mesh: the axial shading in its place.
    let axial = |before: &str| {
        let mut pdf = shades_page(before);
        pdf.objects[3] = pdf.objects[2].clone();
        Arc::new(open(&pdf.bytes()))
    };
    let plain = Arc::new(open(&shades_page("").bytes()));
    let edges = axial(&format!("/Pattern cs /P7 scn 4 84 m {zigzag}h f"));
    let page = plain.page(1).expect("page 1").expect("page");
    let bottom = strip_options(SHADES_BOTTOM, Options::new(PPI).limits.memory, None);
    let count = ifpdf_render::render_measured(&plain, &page, &bottom).1;
    let least = least_memory(&edges, SHADES_BOTTOM);
    let under = strip_options(SHADES_BOTTOM, least - 1, None);
    let bare = axial("");
    let top = bare.page(1).expect("page 1").expect("page");
    let without = ifpdf_render::render(&bare, &top, &under);
    assert!(without.is_ok(), "the edges set the least");
    let mesh = least_memory(&plain, SHADES_BOTTOM);
    assert!(mesh > least, "the batch sets the least");
    type Set = fn(&mut Options, u64);
    let ops: Set = |o, limit| o.color.function_ops = limit;
    let pieces: Set = |o, limit| o.limits.shade_pieces = limit;
    let memory: Set = |o, limit| o.limits.memory = limit;
    for (what, doc, least, set, put_set) in [
        ("function_ops", &plain, count.color.function_ops, ops, ops),
        ("shade_pieces", &plain, count.shade_pieces, pieces, pieces),
        ("memory", &edges, least, memory, |_, _| {}),
        ("memory", &plain, mesh, memory, |_, _| {}),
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
            // The put's prepared page serves the window where the put kept one: under `memory`
            // (not in the key, the put under none), at both limits; under the function calls and
            // the pieces (in the key) the put is refused at both, its window drawing more than
            // the served one's least. A window not refused takes the put's shading records.
            //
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

/// A page not listed has none.
///
///
const ROUGH: &[(&str, u64)] = &[
    // Paths and clips are built over the held area alone: a fill's pixel on the window's edge,
    // and the layout rectangle of a shading, a fact of the whole area, so its values by a step or
    // two (rows 5 and 8). `cut_facts`: the row where a chain passes to the next column.
    //
    ("the box of a clip", 20),
    ("a clip in a coloured glyph", 20),
    ("a clip in an uncoloured glyph", 20),
    ("a clip in a clip", 15),
    ("a rectangle around a clip", 20),
    ("two parts of one rectangle", 20),
    ("a shading's fill ends past the window", 14),
    ("a shading's fill ends in one row", 412),
    ("a clip around a masked object", 20),
    ("a boxed shading under a clip", 42),
    ("a turned boxed shading under a clip", 5),
    ("a boxed shading's fill ends past the window", 14),
    ("a turned boxed shading's fill", 1),
    ("a tall cell over parts", 10),
    ("a tall cell over a masked outline", 5),
    ("text in a tall cell over parts", 2),
    ("overprinted text in a tall cell past the window", 1600),
    ("a flipped stencil under a tall clip by a boxed shading", 10),
    ("a stencil under a tall clip by a shading", 27),
    ("a glyph past the window", 1600),
    ("a stroke in a glyph past the window", 1600),
    ("a tall cell over a stroke", 13),
    ("a tall cell over a stencil", 12),
    ("a tall cell over a skewed stencil", 10),
    ("a tall cell over a turned stencil", 6),
    ("a tall cell over a flipped stencil", 3),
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
    ("a clip empty in the window", 1600),
    ("an overprint past the window", 1600),
    ("an overprinted line without a width past the window", 1600),
    (
        "an overprint in a tall cell over lines without a width",
        1600,
    ),
    ("an overprinted show past the window", 1600),
    ("an overprint in a tile past the window", 1600),
    ("a mask first used by a tiling", 1600),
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

/// `got` differing samples of the page `name` are those of [`ROUGH`].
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

/// A tile of the families' page and the strip of a pan to the right, 20 columns of it in the
/// tile.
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

//
fn rough_options(window: Window, rough: bool, kept: Option<&KeptDocument>) -> Options {
    let mut options = Options::new(PPI);
    options.window = Some(window);
    options.rough_window = rough;
    options.kept = kept.cloned();
    options
}

/// Families whose rough windows meet every kind it leaves out.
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
    seen_measured(doc, options).0
}

/// [`seen`], and the path work of the render ([`ifpdf_render::Spent::work`]), an error's too.
fn seen_measured(doc: &ifpdf_model::Document, options: &Options) -> (String, u64) {
    let page = doc.page(1).expect("page 1").expect("page");
    let (result, spent, _) = ifpdf_render::render_measured(doc, &page, options);
    let text = match result {
        Ok(r) => format!(
            "{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
            r.plates, r.warnings, r.repairs, r.skipped, r.omitted
        ),
        Err(error) => error.to_string(),
    };
    (text, spent.work)
}

/// A rough render puts no page record and no prepared page, so every exact render after it on the
/// same store, of the same window at k 1 (the last picture of a viewer without smoothing), of a
/// panned one and at k 2, equals the fresh one, plates and notes; and a rough render after them
/// takes none of their pages: it equals a fresh rough one.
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

/// A tile and the strip of a pan rendered rough then exact, again and again, from two threads on
/// one store in opposite orders, while one of them also cancels exact renders halfway, each of a
/// window the store has no page record of: every exact render that finishes, the one after a
/// cancelled render included, equals the fresh one, notes, omissions and warnings included.
///
/// A render on the empty store and those of the first round are cancelled by a flag set before them,
/// so each stops at the first poll it reaches, inside the page, on a machine of any speed: that they
/// stop there is checked. Those of the later rounds are cancelled by a clock, at another place each
/// time, and may end before it.
#[test]
fn rough_and_exact_interleave() {
    // The flag is polled once per 4,096 units of the interpreter's work, 683 of these
    // operators, or 1024 replayed calls: a tail of them, then a bar
    // across both windows that a page cut short does not have. The fills of the tail lie in every
    // window of the test: a replay passes those that miss its window in one call.
    let tail = "78 60 1 1 re f ".repeat(TAIL);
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
        let fresh = |window| seen_measured(&doc, &rough_options(window, false, None));
        let start = Instant::now();
        let (tile, _) = fresh(ROUGH_TILE);
        let whole = start.elapsed();
        let (strip, _) = fresh(ROUGH_STRIP);
        // The render of `window` under a set flag, with its work.
        let stopped = |window| {
            let options = rough_options(window, false, Some(&kept));
            options.cancel.cancel();
            (window, seen_measured(&doc, &options))
        };
        // Nothing is recorded yet: the walk of the page is stopped, those of the rounds may be
        // replays.
        let y = ROUGH_TILE.y + 4;
        let walk = stopped(Window { y, ..ROUGH_TILE });
        let turn = std::sync::Barrier::new(2);
        // The exact results of three rounds and, apart, those under a set flag; none is judged before
        // both threads end. A panic goes on after the last turn: the other thread waits for each.
        let rounds = |order: [Window; 2], cancels: bool| {
            let (mut got, mut cut) = (Vec::new(), Vec::new());
            let mut step = |round: i32, window: Window| {
                seen(&doc, &rough_options(window, true, Some(&kept)));
                let exact = rough_options(window, false, Some(&kept));
                if cancels {
                    let y = window.y + 1 + round;
                    let to = Window { y, ..window };
                    let mut panned = exact.clone();
                    panned.window = Some(to);
                    if round == 0 {
                        cut.push(stopped(to));
                    } else {
                        let ended = cancelled(&doc, &panned, whole / (2 << (2 * round)));
                        got.extend(ended.map(|ended| (to, ended)));
                    }
                    got.push((to, seen(&doc, &panned)));
                }
                got.push((window, seen(&doc, &exact)));
            };
            let mut panicked = None;
            for (round, window) in (0..3).flat_map(|round| order.map(|window| (round, window))) {
                turn.wait();
                if panicked.is_none() {
                    let step = std::panic::AssertUnwindSafe(|| step(round, window));
                    panicked = std::panic::catch_unwind(step).err();
                }
            }
            if let Some(panic) = panicked {
                std::panic::resume_unwind(panic);
            }
            (got, cut)
        };
        let ((a, cut), (b, _)) = std::thread::scope(|scope| {
            let other = scope.spawn(|| rounds([ROUGH_STRIP, ROUGH_TILE], false));
            let a = rounds([ROUGH_TILE, ROUGH_STRIP], true);
            (a, other.join().expect("the second thread"))
        });
        // A set flag gives the error wherever the render ends, so the work tells where it stopped.
        for (window, (got, work)) in std::iter::once(walk).chain(cut) {
            let (_, whole) = fresh(window);
            assert!(got.starts_with("render.cancelled"), "{name} {window:?}");
            assert!(
                work < whole / 2,
                "{name} {window:?}: a cancelled render went on: work {work} of {whole}"
            );
        }
        for (window, got) in a.into_iter().chain(b) {
            let want = match window {
                ROUGH_TILE => tile.clone(),
                ROUGH_STRIP => strip.clone(),
                panned => fresh(panned).0,
            };
            assert!(got == want, "{name} {window:?}: an exact render differs");
        }
    }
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

/// The limits hold in a rough render. The window sizes of [`huge_window_refused`] are refused by
/// the same limit; under each limit a rough render has a least value of its own, no larger than the
/// exact render's, and one below it is refused by that limit.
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

/// What a rough render leaves out whole. Each page holds one object above the window whose own note
/// (an unknown operator in a form's content, a pattern's `/TR /Default`) or counter tells whether
/// it was run: the exact render of the window has it, the rough one does not, and both give the
/// same picture. Of a clip or a tint image that crosses the window, the part outside.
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
            // The box of the clip crosses the window, its two parts lie above it and below the
            // page. (A part without an area inside it would hold a pixel)
            "q 10 45 20 10 re 10 -20 20 10 re W n 50 0 0 50 5 5 cm /X Do Q".to_string(),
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

/// In exact mode (`rough_window = false`), fault-free tint images (Types 0, 2, 3, 4, Indexed
/// over safe Separation, ICCBased with safe `/Alternate`, and Direct spot ignoring a faulting
/// tint function) are cut to the window (byte-equal plates and strictly lower `Spent::work`),
/// while tint images whose function can fault outside the window (Types 0, 3, 4) stay uncut
/// (preserving whole-page plates and notes).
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

/// The records of what is left out are those of the served window. Broken images far from
/// [`ROWS_WINDOW`] and in it, put by a window that meets both and by one that meets only the far
/// one; an image and a form of the content left out by the walk itself, before a run, after the
/// last paint and on a page of no paint; a broken image in a cell no tile of which lies in the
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
    // The cell's image is read for its records and notes alone. The image work of such a run
    // stays the put's.
    let cell = page(&format!("{fills} /Pattern cs /P scn 60 45 20 20 re f"));
    let doc = Arc::new(open(&cell.bytes()));
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    let told = |window: Window, kept: Option<&KeptDocument>| {
        let mut cut = options.clone();
        cut.window = Some(window);
        cut.kept = kept.cloned();
        let page = doc.page(1).expect("page 1").expect("page");
        let rendered = ifpdf_render::render(&doc, &page, &cut).expect("render");
        served_notes(&rendered)
    };
    let fresh = told(ROWS_WINDOW, None);
    assert!(fresh.contains("Omitted {"), "{fresh}");
    assert!(
        fresh.contains("pdf.gs_repair\", text: \"image: "),
        "{fresh}"
    );
    told(RUNS_PUT, Some(&kept));
    assert_eq!(told(ROWS_WINDOW, Some(&kept)), fresh, "cell");
    assert_eq!(kept.stats().prepared_hits, 1);
}

/// A served window tells the notes of its fresh render, no more and no fewer.
#[test]
fn notes_of_a_served_window() {
    let window = |x, y, width, height| Window {
        x,
        y,
        width,
        height,
    };
    for (name, size, content, windows, note) in [
        // The stroke builds the clip in the put; the image's box meets the clip's box, not its area.
        (
            "image under a clip",
            (72, 432),
            "37.12 143.93 m 68.92 165.48 22.49 376.79 18.29 310.64 c W n \
             33.23 256.82 m 66.46 271.18 l 61.06 225.35 l 37.68 297.18 l 53.26 83.72 l h s \
             q 39.97 5.66 2.78 33.30 54.29 142.09 cm /IB Do Q",
            (window(10, 41, 44, 390), window(0, 365, 100, 153)),
            "image: DCT",
        ),
        // The shading leaves the frame of its group in rows that one of the windows builds.
        (
            "shading in a group",
            (144, 108),
            "/Pattern cs /P2 scn /MU gs 78.33 71.27 m 102.44 61.98 l 133.17 36.79 l \
             63.78 85.84 l 138.82 70.95 l h f",
            (window(15, 33, 105, 39), window(17, 0, 64, 132)),
            "fill with a shading pattern",
        ),
        // The put builds the whole clip that the image of a glyph past the other window lies under. The
        // note is that of its `/Interpolate` under the mask: its place in a glyph gives none.
        (
            "stencil of a glyph",
            (72, 576),
            "46.19 221.96 m 63.31 81.24 l 58.22 259.73 l 47.67 223.28 l 29.11 27.52 l h W* n \
             /M gs BT /T3 1 Tf 1 0 0 1 32.09 -189.17 Tm (g) Tj ET",
            (window(20, 285, 19, 466), window(18, 67, 44, 177)),
            "an ImageMask in the compositor drawn without interpolation",
        ),
    ] {
        let doc = Arc::new(open(&drawn_page(size, content).bytes()));
        let kept = KeptDocument::new(doc.clone(), u64::MAX);
        let told = |window: Option<Window>, kept: Option<&KeptDocument>| {
            let mut options = Options::new(PPI);
            options.window = window;
            options.kept = kept.cloned();
            let page = doc.page(1).expect("page 1").expect("page");
            let rendered = ifpdf_render::render(&doc, &page, &options).expect("render");
            served_notes(&rendered)
        };
        assert!(told(None, None).contains(note), "{name}");
        told(Some(windows.0), Some(&kept));
        let fresh = told(Some(windows.1), None);
        assert_eq!(told(Some(windows.1), Some(&kept)), fresh, "{name}");
        assert_eq!(kept.stats().prepared_hits, 1, "{name}");
    }
}

/// A window gives no note that the page lacks for a pixel or an object outside it.
#[test]
fn notes_of_the_window_alone() {
    let window = |x, y, width, height| Window {
        x,
        y,
        width,
        height,
    };
    for (name, size, content, window) in [
        // The side left out by its columns covers the pixel, past them, that two others touch.
        (
            "double painting",
            (144, 108),
            "/A gs 96.33 33.26 m 40.23 20.03 66.10 38.86 13.09 48.92 c s",
            window(64, 104, 53, 42),
        ),
        // The stroke, which the window leaves out, leaves the drawn set that the text's group takes.
        (
            "text group",
            (72, 432),
            "24.22 55.94 69.01 72.75 re S /Pattern cs /P2 scn /O gs \
             BT /T3 1 Tf 1 0 0 1 25.26 73.08 Tm (f) Tj ET /MU gs \
             BT /T3 1 Tf 1 0 0 1 1.65 97.24 Tm (e) Tj ET",
            window(0, 310, 100, 105),
        ),
        // So do the tiles that it leaves out.
        (
            "text group after a tiling",
            (144, 216),
            "q /O gs /S2 sh Q q /Pattern cs /TC scn 20 160 90 20 re f Q \
             /O gs /MU gs /Pattern cs /P2 scn BT /T3 1 Tf 10 0 Td (f) Tj ET",
            window(10, 190, 90, 60),
        ),
    ] {
        let mut page = drawn_page(size, content);
        page.page
            .push_str(" /Group << /S /Transparency /CS /DeviceCMYK >>");
        check_windows(name, &page, &Options::new(PPI), &[window]);
    }
}

/// A window that a `d1` glyph lies past leaves out what the glyph paints, so what it holds does
/// not serve a window on the glyph.
#[test]
fn glyph_past_the_window_that_fills_the_store() {
    check_served_pair(
        "stroke",
        &drawn_page((72, 432), "BT /T3 1 Tf 1 0 0 1 10.72 167.34 Tm (e) Tj ET"),
        &Options::new(PPI),
        (
            Window {
                x: 73,
                y: 398,
                width: 11,
                height: 74,
            },
            Window {
                x: 0,
                y: 313,
                width: 100,
                height: 160,
            },
        ),
    );
}

/// The place of a soft mask left out is that of the operator before its scope, also one the
/// recorder passes to the device without its state: the put, a render of a prepared page and a
/// render without a store say the same.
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

/// Four strips of one level at once through one store, none of them made before, then the strips
/// moved by 37 rows, which no page record of the first round holds: each output equals its fresh
/// render, and each strip of the second round is a replay of the level's one prepared page.
///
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

/// A page holds a fill by a shading that misses the row's window and breaks one condition of the
/// rule: the window tells what the page without a window does, the note the row names among it, and
/// its plates are the page's crop. The fill of a `QUIET` row breaks none, so the window evaluates
/// nothing of it; a page of a `WITHOUT` row has no such note. `TALL` holds at least half of the
/// page's rows, so an area outside it is built whole there.
///
#[test]
fn shading_cull_quiet() {
    const AXIS: &str = "/ShadingType 2 /Coords [0 0 144 0] /Extend [true true]";
    const CMYK: &str = "/ColorSpace /DeviceCMYK";
    const F: &str =
        "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 2.2 >>";
    const F1: &str = "/Function << /FunctionType 2 /Domain [0 1] /C0 [0.2] /C1 [0.9] /N 1 >>";
    const TINT: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 1 >>";
    const TALL: Window = Window {
        x: 150,
        y: 0,
        width: 40,
        height: 150,
    };
    let fill = "/Pattern cs /P0 scn 14.904 84 60 20 re f";
    let plain = |keys: &str| vec![format!("<< {keys} >>").into_bytes()];
    let sep =
        |name: &str, tint: &str| format!("/ColorSpace [/Separation {name} /DeviceCMYK {tint}]");
    let faulty = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ 0.5 sub sqrt dup dup dup }",
    );
    let mask = |content: &str| {
        vec![
            format!("<< {AXIS} {} {F1} >>", sep("/Spot", TINT)).into_bytes(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 144 108] /Group << /S /Transparency /CS /DeviceGray >> \
                 /Resources << /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> /ExtGState << /O << /op true >> >> >>",
                content.as_bytes(),
            ),
        ]
    };
    let p0 = "<< /PatternType 2 /Shading 5 0 R >>";
    // A mask without its `/Group` is left out: the first paint under it tells the record.
    let bare_mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 144 108]",
        b"1 g 0 0 144 80 re f",
    );
    // Its first vertex continues a triangle no vertex has begun.
    let mesh = stream(
        "/ShadingType 4 /ColorSpace /DeviceCMYK /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [14 75 84 104 0 1 0 1 0 1 0 1]",
        &[
            [1, 0, 0, 255, 0, 0, 0],
            [0, 0, 255, 0, 255, 0, 0],
            [0, 255, 0, 0, 0, 255, 0],
        ]
        .concat(),
    );
    let mut wrong = Vec::new();
    for (name, window, content, pattern, objects, want) in [
        (
            "mask",
            NOTES_WINDOW,
            format!("/M gs {fill}"),
            p0,
            vec![format!("<< {AXIS} {CMYK} {F} >>").into_bytes(), bare_mask],
            "soft mask group without /Group",
        ),
        (
            "op_seen",
            NOTES_WINDOW,
            format!("q /O gs {fill} Q /C gs 0 1 0 0 k 90 50 20 20 re f"),
            p0,
            plain(&format!("{AXIS} {CMYK} {F}")),
            "",
        ),
        (
            "mesh",
            NOTES_WINDOW,
            fill.into(),
            p0,
            vec![mesh],
            "the first flag is not 0",
        ),
        (
            "group",
            NOTES_WINDOW,
            format!("/O gs 0 0 0 1 k 90 50 5 5 re f /H gs {fill}"),
            p0,
            plain(&format!("{AXIS} {CMYK} {F}")),
            "the coverage is as for a fill",
        ),
        (
            "edge, tall window",
            TALL,
            format!("/G gs {fill}"),
            p0,
            plain(&format!("{AXIS} {CMYK} {F}")),
            "the coverage is as for a fill",
        ),
        (
            "box, tall window",
            TALL,
            format!("/G gs {fill}"),
            p0,
            plain(&format!("{AXIS} {CMYK} {F} /BBox [0 0 144 108]")),
            "the coverage is as for a fill",
        ),
        (
            "invalid box",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} {CMYK} {F} /BBox [0 0 144]")),
            "/BBox",
        ),
        (
            "quiet box",
            NOTES_WINDOW,
            "/G gs /Pattern cs /P0 scn 14.4 86.4 57.6 14.4 re f".into(),
            p0,
            plain(&format!("{AXIS} {CMYK} {F} /BBox [20 0 60 95]")),
            "QUIET",
        ),
        (
            "quiet alpha",
            NOTES_WINDOW,
            "/G gs /Pattern cs /P0 scn 14.4 86.4 57.6 14.4 re f".into(),
            p0,
            plain(&format!("{AXIS} {CMYK} {F}")),
            "QUIET",
        ),
        (
            "fault",
            NOTES_WINDOW,
            fill.into(),
            p0,
            vec![
                format!("<< {AXIS} {CMYK} /Function 6 0 R >>").into_bytes(),
                faulty.clone(),
            ],
            "function evaluation error",
        ),
        (
            "short extend",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "/ShadingType 2 /Coords [0 0 144 0] /Extend [true] {CMYK} {F}"
            )),
            "shorter than 2 values",
        ),
        (
            "background",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} {CMYK} {F} /Background [0.5]")),
            "invalid /Background",
        ),
        (
            "no function",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} {CMYK}")),
            "no /Function",
        ),
        (
            "output",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "{AXIS} {CMYK} /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1.4 0] /N 1 >>"
            )),
            "QUIET",
        ),
        (
            "range",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "{AXIS} {CMYK} /Function << /FunctionType 3 /Domain [0 1] /Range [0 1 0 1 0 0.5 0 1] /Bounds [0.51] /Encode [0 1 0 1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >> << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 1 >>] >>"
            )),
            "output outside its /Range",
        ),
        (
            "domain",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "{AXIS} {CMYK} /Domain [-1 1] /Function << /FunctionType 2 /Domain [-1 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 0.5 >>"
            )),
            "function evaluation error",
        ),
        (
            "smoothness",
            NOTES_WINDOW,
            "/S gs /Fm Do".into(),
            p0,
            vec![
                format!("<< {AXIS} {CMYK} {F} >>").into_bytes(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 144 108] /Resources << /Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >> >>",
                    fill.as_bytes(),
                ),
            ],
            "WITHOUT /SM in the /ExtGState of a pattern",
        ),
        (
            "indexed",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "{AXIS} /ColorSpace [/Indexed /DeviceCMYK 1 <0000000000FF0000>] {F1}"
            )),
            "Indexed for type 2",
        ),
        (
            "zero axis",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "/ShadingType 2 /Coords [9 0 9 0] /Extend [true true] {CMYK} {F}"
            )),
            "WITHOUT pdf.gs_reading",
        ),
        (
            "far axis",
            TALL,
            fill.into(),
            "<< /PatternType 2 /Shading 5 0 R /Matrix [1000000 0 0 1000000 0 0] >>",
            plain(&format!(
                "/ShadingType 2 /Coords [10 0 11 0] /Extend [true true] {CMYK} {F}"
            )),
            "axial shading with corners outside fixed",
        ),
        (
            "same circles",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "/ShadingType 3 /Coords [40 94 10 40 94 10] /Extend [true true] {CMYK} {F}"
            )),
            "identical circles with /Extend",
        ),
        (
            "large",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!(
                "/ShadingType 3 /Coords [50 50 100000 50 50 200000] {CMYK} {F}"
            )),
            "without /Extend is empty",
        ),
        (
            "names",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} {} {F1}", sep("/N", TINT))),
            "pdf.by_standard",
        ),
        (
            "gray",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} /ColorSpace /DeviceGray {F1}")),
            "",
        ),
        (
            "alternate under op",
            NOTES_WINDOW,
            "/M gs 0 0 0 1 k 0 0 144 108 re f".into(),
            p0,
            mask(&format!("1 g 0 0 144 80 re f /O gs {fill}")),
            "through the alternate under OP",
        ),
        (
            "alternate, faulty tint",
            NOTES_WINDOW,
            "/M gs 0 0 0 1 k 0 0 144 108 re f".into(),
            p0,
            {
                let mut o = mask(&format!("1 g 0 0 144 80 re f {fill}"));
                o[0] = format!("<< {AXIS} {} {F1} >>", sep("/Spot", "7 0 R")).into_bytes();
                o.push(faulty);
                o
            },
            "error evaluating the tint function",
        ),
        (
            "ext",
            NOTES_WINDOW,
            fill.into(),
            "<< /PatternType 2 /Shading 5 0 R /ExtGState << /TR /Default >> >>",
            plain(&format!("{AXIS} {CMYK} {F}")),
            "/TR /Default",
        ),
        (
            "quiet axial",
            NOTES_WINDOW,
            fill.into(),
            p0,
            plain(&format!("{AXIS} {CMYK} {F}")),
            "QUIET",
        ),
        (
            "quiet radial in a mask",
            NOTES_WINDOW,
            "/M gs 0 0 0 1 k 0 0 144 108 re f".into(),
            p0,
            {
                let mut o = mask(&format!("1 g 0 0 144 80 re f {fill}"));
                o[0] = format!(
                    "<< /ShadingType 3 /Coords [40 94 0 40 94 30] /Extend [true true] {} {F1} >>",
                    sep("/Spot", TINT)
                )
                .into_bytes();
                o
            },
            "QUIET",
        ),
    ] {
        let mut pdf = shading_page(
            &content,
            &format!(
                "/Pattern << /P0 {pattern} >> /ExtGState << /G << /ca 0.5 >> /O << /op true >> /H << /ca 0.5 /op true >> /S << /SM 1.5 >> /C << /BM /CompatibleOverprint >> /M << /SMask << /S /Luminosity /G 6 0 R >> >> >> /XObject << /Fm 6 0 R >>"
            ),
            objects,
        );
        pdf.content = content.into_bytes();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let report = |window: Option<Window>| {
            let mut options = Options::new(PPI);
            options.window = window;
            let (result, spent, _) = ifpdf_render::render_measured(&doc, &page, &options);
            let r = result.unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut color = spent.color;
            let ops = color.function_ops;
            (color.function_ops, color.links, color.decoded, color.memory) = (0, 0, 0, 0);
            (
                format!(
                    "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{color:?}",
                    r.warnings, r.repairs, r.repaired, r.skipped, r.omitted
                ),
                ops,
                r.plates,
            )
        };
        let (whole, whole_ops, page_plates) = report(None);
        let (got, ops, window_plates) = report(Some(window));
        if want == "QUIET" {
            if whole_ops == 0 || ops != 0 {
                wrong.push(format!("{name}: ops {ops} of {whole_ops}"));
            }
        } else if let Some(text) = want.strip_prefix("WITHOUT ") {
            if whole.contains(text) {
                wrong.push(format!("{name}: the page holds {text}: {whole}"));
            }
        } else if !whole.contains(want) {
            wrong.push(format!("{name}: the page lacks {want}: {whole}"));
        } else if !got.contains(want) {
            wrong.push(format!("{name}: the window lacks {want}"));
        }
        if got != whole {
            wrong.push(format!("{name}: differs"));
        }
        if let Some(diff) = first_difference(&window_plates, &crop(&page_plates, &window, &[])) {
            wrong.push(format!("{name}: {diff}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A quiet fill keeps no span in the prepared page. A window that misses it puts the page and one
/// that meets it is served, the reverse, and both miss it: each served render equals its fresh one
/// in every field of `Spent`, its records and its plates. The function is held by reference, so the
/// verdict charges the cache its memory.
#[test]
fn shading_cull_served() {
    let objects = vec![
        b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 144 0] /Extend [true true] \
           /Function 6 0 R >>"
            .to_vec(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 0.3 1 0] /N 2.2 >>".to_vec(),
    ];
    let pdf = shading_page(
        "0 1 0 0 k 90 50 20 20 re f /Pattern cs /P0 scn 14.904 84 60 20 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        objects,
    );
    let doc = Arc::new(open(&pdf.bytes()));
    let meets = Window {
        x: 10,
        y: 0,
        width: 60,
        height: 60,
    };
    let below = Window {
        x: 10,
        y: 60,
        width: 60,
        height: 60,
    };
    for (name, put, served) in [
        ("missed, met", NOTES_WINDOW, meets),
        ("met, missed", meets, NOTES_WINDOW),
        ("missed twice", NOTES_WINDOW, below),
    ] {
        let (fresh, got, before, after) = put_then_serve(&doc, put, served, |_| {});
        assert_eq!(got, fresh, "{name}");
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{name}");
    }
    // The pattern is a mesh over Indexed, its indices 1.7: no record of the draw is kept, since
    // one has no place for the note of the index.
    let vertices = [[0, 0, 0, 217], [0, 255, 0, 217], [0, 0, 255, 217]];
    let mesh = shading_page(
        "0 1 0 0 k 90 50 20 20 re f /Pattern cs /P0 scn 14.904 84 60 20 re f",
        "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
        vec![stream(
            "/ShadingType 4 /ColorSpace [/Indexed /DeviceCMYK 2 <00000000 FF000000 00FF0000>] \
             /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [14 75 84 104 0 2]",
            &vertices.concat(),
        )],
    );
    let doc = Arc::new(open(&mesh.bytes()));
    let (fresh, got, before, after) = put_then_serve(&doc, NOTES_WINDOW, below, |_| {});
    assert!(fresh.contains("an Indexed index is rounded"), "{fresh}");
    assert_eq!(got, fresh, "an adjusted index");
    assert_eq!(
        after.prepared_hits,
        before.prepared_hits + 1,
        "an adjusted index"
    );
    // The notes of the pixels of a mesh of type 4 are those of its window. The put's window has
    // pixels whose value is adjusted; the served one has none of the draw, and the conversion of
    // the background alone is left of it there. First the results of a function in an array leave
    // the range of a Separation space, then a component of a vertex is outside [0 1] in an ICCBased
    // space of a wider `/Range`.
    let gamma = ifpdf_color::transform_api::cal_profile_bytes(
        [0.9642, 1.0, 0.8249],
        [0.0; 3],
        &[1.8, 1.8, 1.8],
        Some([
            0.4361, 0.2225, 0.0139, 0.3851, 0.7169, 0.0971, 0.1431, 0.0606, 0.7141,
        ]),
    );
    let head = "/BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8";
    let wide = "/ColorSpace [/ICCBased 6 0 R] /Decode [14 75 84 104 0 2 0 2 0 2]";
    // The same range for a patch over the box.
    let mut patch = vec![0u8];
    for (x, y) in [
        (0, 0),
        (0, 85),
        (0, 170),
        (0, 255),
        (85, 255),
        (170, 255),
        (255, 255),
        (255, 170),
        (255, 85),
        (255, 0),
        (170, 0),
        (85, 0),
    ] {
        patch.extend([x, y]);
    }
    patch.extend([[10, 20, 30], [70, 90, 40], [200, 90, 40], [60, 200, 40]].concat());
    for (name, dict, data, object, note) in [
        (
            "an array of functions",
            "/ShadingType 4 /ColorSpace [/Separation /Spot /DeviceCMYK 6 0 R] /Background [0.4] \
             /Decode [14 75 84 104 0 1] /Function [<< /FunctionType 2 /Domain [0 1] /C0 [0] \
             /C1 [1.5] /N 1 >>]",
            vec![0u8, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255],
            stream(
                "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ dup 0.5 mul 0 0 }",
            ),
            "the colour of a mesh pixel is limited",
        ),
        (
            "a wide range",
            &format!("/ShadingType 4 {wide}"),
            [
                [0u8, 0, 0, 10, 20, 30],
                [0, 255, 0, 200, 90, 40],
                [0, 0, 255, 70, 90, 40],
            ]
            .concat(),
            stream("/N 3 /Range [0 2 0 2 0 2]", &gamma),
            "pdf.gs_limit",
        ),
        (
            "a wide range, a patch",
            &format!("/ShadingType 6 {wide}"),
            patch,
            stream("/N 3 /Range [0 2 0 2 0 2]", &gamma),
            "pdf.gs_limit",
        ),
    ] {
        let page = shading_page(
            "0 1 0 0 k 90 50 20 20 re f /Pattern cs /P0 scn 14.904 84 60 20 re f",
            "/Pattern << /P0 << /PatternType 2 /Shading 5 0 R >> >>",
            vec![stream(&format!("{head} {dict}"), &data), object],
        );
        let doc = Arc::new(open(&page.bytes()));
        let own = put_then_serve(&doc, below, meets, |_| {}).0;
        assert!(own.contains(note), "{name}: {own}");
        let (fresh, got, before, after) = put_then_serve(&doc, meets, below, |_| {});
        assert!(!fresh.contains(note), "{name}: {fresh}");
        assert_eq!(got, fresh, "{name}");
        assert_eq!(after.prepared_hits, before.prepared_hits + 1, "{name}");
    }
}

/// A page of `media` (`0 0 w h`) with what the pages of the random windows
/// (`window_random.rs`) draw with, for the rows shrunk from them.
fn drawn_page((w, h): (u32, u32), content: &str) -> Pdf {
    let ramp = "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >>";
    let axial = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 {w} {h}] /Extend [true true] \
         {ramp} >>"
    );
    let boxed = axial.replacen("<<", "<< /BBox [20 160 110 180]", 1);
    let mut pdf = Pdf::new(&format!("0 0 {w} {h}"), content);
    let mask = |kind: &str| format!("<< /SMask << /Type /Mask /S {kind} /G 5 0 R >> >>");
    // The outlines of the glyph `f` of the random pages, as tall as `h` is.
    let tall = f64::from(h) * 0.9 * 0.6;
    let glyph = format!(
        "30 0 0 3 66 {tall} d1 2.5 3 m 7 3 l 27 {tall} l 22.4 {tall} l h \
         11.3 3 m 14 3 l 19 {tall} l 17.6 {tall} l h f \
         25.3 3 m 28.9 3 l 3.1 {tall} l 1 {tall} l h f"
    );
    let radial = format!(
        "<< /ShadingType 3 /ColorSpace /DeviceGray /Coords [{x} {y} 2 {x} {y} 30] /Function \
         << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>",
        x = w / 2,
        y = h / 2
    );
    pdf.resources = format!(
        "/Shading << /S1 9 0 R /S2 {axial} /S3 {boxed} >> \
         /Pattern << /P3 << /PatternType 2 /Shading {radial} >> /TC 13 0 R \
         /P2 << /PatternType 2 /Shading {axial} >> >> \
         /Font << /T3 7 0 R /F1 17 0 R >> \
         /ExtGState << /M {} /MA {} /O << /OP true /op true /OPM 1 >> \
         /A << /ca 0.5 /CA 0.4 >> /C << /BM /CompatibleOverprint >> /MU << /BM /Multiply >> >> \
         /XObject << /I9 6 0 R /GC 11 0 R /GM 12 0 R /IB 14 0 R >>",
        mask("/Luminosity"),
        mask("/Alpha")
    );
    let group = |content: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] \
                 /Group << /S /Transparency /I true >>"
            ),
            content.as_bytes(),
        )
    };
    let square = bombfonts::tiny_truetype();
    pdf.objects = vec![
        // 5: the group of the soft masks.
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] \
                 /Group << /S /Transparency /CS /DeviceGray >>"
            ),
            format!(
                "0.4 g 0 0 {w} {h} re f 0.9 g 0 {} {w} {} re f",
                h / 3,
                h / 4
            )
            .as_bytes(),
        ),
        // 6: an image with a colour key.
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Mask [80 100]",
            &[0, 90, 180, 250],
        ),
        // 7, 8: the font of the glyph.
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 {w} {h}] /FontMatrix [1 0 0 1 0 0] \
             /FirstChar 101 /LastChar 103 /Widths [30 30 30] \
             /Encoding << /Type /Encoding /Differences [101 /e /f /g] >> \
             /CharProcs << /e 15 0 R /f 8 0 R /g 16 0 R >> >>"
        )
        .into_bytes(),
        stream("", glyph.as_bytes()),
        // 9, 10: a shading by a function of the place.
        format!(
            "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] \
             /Matrix [{w} 0 0 {h} 0 0] /Function 10 0 R >>"
        )
        .into_bytes(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            b"{ 2 copy mul }",
        ),
        // 11, 12: isolated groups of one colour.
        group("1 0 0 0 k 20 20 90 60 re f"),
        group("0 1 0 0 k 20 20 90 60 re f"),
        // 13: a tiling.
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 6 6] /XStep 7 \
             /YStep 7 /Resources << >>",
            b"0.5 g 0 0 4 4 re f",
        ),
        // 14: an image whose data does not decompress.
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
            b"\xff\xd8\xff\xd9",
        ),
        // 15: the glyph `e`: a stroke under a clip.
        stream(
            "",
            format!(
                "30 0 0 0 66 {tall} d1 5 w 5.80 {tall} m 0.98 40.79 l 38.37 12.25 l h W n \
                 50.37 9.66 m 26.19 {tall} l 49.23 11.28 l h 38.13 8.37 21.46 39.52 re \
                 67.61 78.99 m 20.27 11.58 l 6.83 7.83 l h S"
            )
            .as_bytes(),
        ),
        // 16: the glyph `g`: a stencil of one sample, with `/Interpolate`.
        stream(
            "",
            format!(
                "30 0 0 0 66 {h} d1 q 40 0 0 {tall} 5 9 cm \
                 BI /W 1 /H 1 /IM true /I true /D [0 1] /F /AHx ID 00> EI Q"
            )
            .as_bytes(),
        ),
        // 17, 18, 19: a font whose glyph `A` is a square.
        b"<< /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSquare \
           /Encoding /WinAnsiEncoding /FontDescriptor 19 0 R >>"
            .to_vec(),
        stream(&format!("/Length1 {}", square.len()), &square),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSquare /Flags 32 /FontBBox [0 0 1 1] \
           /ItalicAngle 0 /Ascent 800 /Descent 0 /CapHeight 800 /StemV 80 /FontFile2 18 0 R >>"
            .to_vec(),
    ];
    pdf
}

/// The warnings, repairs, skipped kinds and records of a render.
fn served_notes(r: &ifpdf_render::Rendered) -> String {
    format!(
        "{:?}\n{:?}\n{:?}\n{:?}",
        r.warnings, r.repairs, r.skipped, r.omitted
    )
}

/// The warnings, repairs, skipped kinds and records of a render without their numbers, the parts of
/// a merged text (`by the standard (ISO …: a; b): 3 strokes`) one by one.
fn loose_notes(r: &ifpdf_render::Rendered) -> std::collections::BTreeSet<String> {
    let bare = |text: &str| -> String {
        let text = text.replace(|c: char| c.is_ascii_digit(), "");
        ["object", "stroke", "point", "image"]
            .iter()
            .fold(text, |text, noun| text.replace(&format!("{noun}s"), noun))
    };
    let mut out = std::collections::BTreeSet::new();
    for w in &r.warnings {
        let merged = (w.text.strip_prefix("by the standard (ISO 32000-2: "))
            .and_then(|text| text.rsplit_once("): "));
        let parts = merged.map_or(vec![w.text.as_str()], |(items, _)| {
            items.split("; ").collect()
        });
        for part in parts {
            out.insert(format!("{} {:?}: {}", w.code, w.object, bare(part)));
        }
    }
    let lists = [
        r.repairs.iter().map(|w| format!("{w:?}")).collect(),
        r.skipped.iter().map(|w| format!("{w:?}")).collect(),
        (r.omitted.list.iter())
            .map(|w| format!("{:?} {} {}", w.kind, w.reason, w.text))
            .collect::<Vec<_>>(),
    ];
    out.extend(lists.iter().flatten().map(|text| bare(text)));
    out
}

/// Each of `windows`, rendered fresh, paints the crop of the page and gives no note the page lacks;
/// rendered in turn through one store, it is what it is fresh.
fn check_windows(name: &str, pdf: &Pdf, options: &Options, windows: &[Window]) {
    let doc = Arc::new(open(&pdf.bytes()));
    let page = doc.page(1).expect("page 1").expect("page");
    let render = |options: &Options| {
        ifpdf_render::render(&doc, &page, options).unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    let whole = render(options);
    let told = loose_notes(&whole);
    let kept = KeptDocument::new(doc.clone(), u64::MAX);
    for window in windows {
        let want = crop(&whole.plates, window, &unpainted_of(pdf, options));
        let mut cut = options.clone();
        cut.window = Some(*window);
        let fresh = render(&cut);
        if let Some(diff) = first_difference(&fresh.plates, &want) {
            panic!("{name} {window:?}: {diff}");
        }
        let own: Vec<_> = loose_notes(&fresh).difference(&told).cloned().collect();
        assert!(
            own.is_empty(),
            "{name} {window:?}: notes of its own {own:?}"
        );
        cut.kept = Some(kept.clone());
        let served = render(&cut);
        if let Some(diff) = first_difference(&served.plates, &want) {
            panic!("{name} {window:?}, served: {diff}");
        }
        assert_eq!(
            served_notes(&served),
            served_notes(&fresh),
            "{name} {window:?}: served"
        );
    }
}

/// A clip whose box lies in the window, over a clip that is no rectangle: the raster scans it from
/// the box of the whole of the one around it, not from the window's rows.
#[test]
fn clip_scanned_from_its_parent() {
    let content = "137.17 18.73 m 17.36 107.90 l 95.04 80.94 l 21.23 75.50 l 89.61 1.29 l h W* n \
                   q 34.39 27.05 101.85 12.45 re W n /S2 sh Q";
    let window = Window {
        x: 0,
        y: 78,
        width: 200,
        height: 47,
    };
    let pdf = drawn_page((144, 108), content);
    check_windows("clips", &pdf, &Options::new(PPI), &[window]);
}

/// The first object to use a soft mask lies outside the window, and a second one uses it in `q …
/// Q`. A mask taken first in a level that has closed is lost in the gs mode, and a note otherwise
/// ([`check_windows`]): the window knows whose use was the first. Then where it does not look for
/// that: past its bound of searches, with six masks, and once the note stands.
#[test]
fn first_user_of_a_mask_outside() {
    let window = Window {
        x: 0,
        y: 110,
        width: 200,
        height: 40,
    };
    let mut gs = Options::new(PPI);
    gs.gs_mode = true;
    let plain = Options::new(PPI);
    let first = "10 80 20 10 re";
    let seen = "q 10 5 20 10 re f Q 40 5 20 10 re f";
    // The last pair makes no group that would take the mask, and overprint is on already.
    for (name, state, paint) in [
        ("fill", "", "f"),
        ("stroke", "", "S"),
        ("fill and stroke", "", "B"),
        (
            "fill and stroke without a group",
            "/O gs 5 95 5 5 re f /C gs",
            "B",
        ),
    ] {
        let content = format!("0.5 0 0 0 k 0 0.5 0 0 K 3 w {state} /M gs {first} {paint} {seen}");
        let pdf = drawn_page((144, 108), &content);
        check_windows(name, &pdf, &plain, &[window]);
        check_windows(name, &pdf, &gs, &[window]);
    }
    let masks: String = (0..6)
        .map(|k| format!("/M{k} gs {first} f {seen} "))
        .collect();
    let mut pdf = drawn_page((144, 108), &format!("0.5 0 0 0 k {masks}"));
    let states: String = (0..6)
        .map(|k| format!("/M{k} << /SMask << /Type /Mask /S /Luminosity /G 5 0 R >> >> "))
        .collect();
    pdf.resources =
        (pdf.resources).replacen("/ExtGState <<", &format!("/ExtGState << {states}"), 1);
    check_windows("six masks", &pdf, &plain, &[window]);
    let content = format!(
        "/M gs 0.5 0 0 0 k q 10 5 20 10 re f Q 40 5 20 10 re f \
         /MA gs q {first} f Q q 20 0 0 10 80 5 cm /I9 Do Q"
    );
    let pdf = drawn_page((144, 108), &content);
    check_windows("after the note", &pdf, &plain, &[window]);
    // A `d1` glyph whose frame misses the window; its paints are not searched for a note.
    let content = "/M gs BT /T3 0.3 Tf 0 Tr 30 60 Td (e) Tj ET q 40 0 0 20 10 536 cm /I9 Do Q";
    let window = Window {
        x: 0,
        y: 100,
        width: 144,
        height: 200,
    };
    let pdf = drawn_page((72, 576), content);
    check_windows("glyph", &pdf, &Options::new(144), &[window]);
}

/// A fill by a shading in a `d1` glyph is cut by the glyph's frame, also where its region is built
/// in the window's rows alone.
#[test]
fn shading_in_the_frame_of_a_glyph() {
    let content = "/Pattern cs /P3 scn BT /T3 1 Tf 1 0 0 1 30.04 68.95 Tm (f) Tj ET";
    let window = Window {
        x: 30,
        y: 358,
        width: 73,
        height: 340,
    };
    let pdf = drawn_page((72, 576), content);
    check_windows("glyph", &pdf, &Options::new(144), &[window]);
}

/// A `sh` under a clip taller than a block. The first window builds the clip in its rows, where
/// it has nothing, so what it keeps of the shading is not what the second one paints.
#[test]
fn shading_served_under_a_tall_clip() {
    let content = "/A gs q 39.67 93.71 m 61.28 228.90 l W n /S1 sh Q";
    let pdf = drawn_page((72, 576), content);
    let put = Window {
        x: 58,
        y: 1080,
        width: 40,
        height: 55,
    };
    let served = Window {
        x: 0,
        y: 818,
        width: 144,
        height: 318,
    };
    check_windows("sh", &pdf, &Options::new(144), &[put, served]);
}

/// What a page paints first, a mark or a group, decides how a group is composed with it: of cyan
/// and a group of magenta at one half the samples differ by one (its case W4). The window, below
/// the first object, must know which it was.
#[test]
fn first_paint_of_a_page_outside() {
    let window = Window {
        x: 40,
        y: 190,
        width: 60,
        height: 60,
    };
    let mut options = Options::new(100);
    options.bits = ifpdf_render::Bits::Sixteen;
    for (name, first) in [
        ("fill", "20 160 90 20 re f"),
        ("stroke", "3 w 20 160 m 90 170 l S"),
        ("fill under a mask", "/M gs 20 160 90 20 re f"),
        ("glyph", "BT /T3 1 Tf 0.1 0 0 0.1 20 160 Tm (f) Tj ET"),
        ("text", "BT /F1 20 Tf 20 160 Td (A) Tj ET"),
        ("text outside BT", "/F1 20 Tf 1 0 0 1 20 160 Tm (A) Tj"),
        ("image", "90 0 0 20 20 160 cm /I9 Do"),
        ("image that fails", "/A gs 90 0 0 20 20 160 cm /IB Do"),
        ("image off the page", "/A gs 90 0 0 20 -200 160 cm /I9 Do"),
        ("sh", "20 160 90 20 re W n /S2 sh"),
        ("sh in a group", "/A gs 20 160 90 20 re W n /S2 sh"),
        ("shading", "/Pattern cs /P3 scn 50 100 40 20 re f"),
        ("tiling", "/Pattern cs /TC scn 20 160 90 20 re f"),
        (
            "nothing",
            "10 160 m 40 160 l 10 176 l h W n 20 182 m 52 182 l 52 166 l h f",
        ),
    ] {
        let content = format!("q {first} Q /GC Do /A gs /GM Do");
        let pdf = drawn_page((144, 216), &content);
        check_windows(name, &pdf, &options, &[window]);
    }
}

/// A run of a prepared page passes over an image and an `sh` as their cull does, which does not ask
/// of the drawn set of the text after them: the served window keeps the note on the text's group.
///
#[test]
fn text_group_after_a_passed_object() {
    let put = Window {
        x: 100,
        y: 0,
        width: 50,
        height: 60,
    };
    let served = Window {
        x: 10,
        y: 190,
        width: 90,
        height: 60,
    };
    for (name, passed) in [("image", "90 0 0 20 20 160 cm /I9 Do"), ("sh", "/S3 sh")] {
        let content = format!(
            "q /O gs /S2 sh Q q {passed} Q /O gs /A gs /Pattern cs /P2 scn \
             BT /T3 1 Tf 10 0 Td (f) Tj ET"
        );
        let pdf = drawn_page((144, 216), &content);
        let mut options = Options::new(100);
        check_windows(name, &pdf, &options, &[put, served]);
        options.window = Some(served);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let fresh = ifpdf_render::render(&doc, &page, &options).expect("render");
        let note = "a TK group is composed with Normal at alpha 1";
        assert!(served_notes(&fresh).contains(note), "{name}");
    }
}

/// A window off the page does not ask what the page paints first, so its page record serves no
/// window on the page's edge ([`first_paint_of_a_page_outside`]).
#[test]
fn window_off_the_page_that_fills_the_store() {
    let mut options = Options::new(100);
    options.bits = ifpdf_render::Bits::Sixteen;
    let content = "20 30 90 20 re f q 1 0 0 1 -20 130 cm /GC Do /A gs /GM Do Q";
    let window = |x, width| Window {
        x,
        y: 0,
        width,
        height: 90,
    };
    let pdf = drawn_page((144, 216), content);
    check_windows("edge", &pdf, &options, &[window(-50, 20), window(0, 1)]);
}

/// A transparent text painted by a pattern alone takes the drawn set of the last fill, stroke or
/// glyph before it. The window has none of its pixels.
///
#[test]
fn last_drawn_set_from_outside() {
    let window = Window {
        x: 10,
        y: 190,
        width: 90,
        height: 60,
    };
    let mut options = Options::new(100);
    options.gs_mode = true;
    for (name, first) in [
        ("fill", "20 160 90 20 re f"),
        ("overprinted fill", "/O gs 1 0 0 0 k 20 160 90 20 re f"),
        ("overprinted stroke", "/O gs 1 0 0 0 K 20 160 m 90 170 l S"),
        (
            "fill after it",
            "/O gs 1 0 0 0 k 20 160 90 20 re f /C gs 20 190 9 9 re f",
        ),
        ("glyph", "/O gs 0 1 0 0 k BT /T3 0.1 Tf 20 160 Td (f) Tj ET"),
        ("text", "/O gs 0 1 0 0 k BT /F1 20 Tf 20 160 Td (A) Tj ET"),
        (
            "text outside BT",
            "/O gs 1 0 0 0 k /F1 20 Tf 1 0 0 1 20 160 Tm (A) Tj",
        ),
        ("tiling", "/Pattern cs /TC scn 20 160 90 20 re f"),
    ] {
        let content = format!(
            "q /O gs /S2 sh Q q {first} Q /O gs /A gs /Pattern cs /P2 scn BT /T3 1 Tf 10 0 Td (f) Tj ET"
        );
        let pdf = drawn_page((144, 216), &content);
        check_windows(name, &pdf, &options, &[window]);
    }
}

/// A page of 48 x 40 pt with the image /I (object 5), `more` its mask (object 6), and what paints
/// it or a stencil: the tilings /TC (a colour) and /TI (its cell holds /I), the shading /SH, the
/// transparency group /G with /I under the matrix `cm`.
fn filter_page(cm: &str, content: &str, image: Vec<u8>, more: Option<Vec<u8>>) -> Pdf {
    let mut pdf = Pdf::new("0 0 48 40", content);
    let own = "/XObject << /I 5 0 R >>";
    // Only a page that paints by them has the group and the alpha: a page of transparency composes,
    // and draws a stencil without the filter.
    let (group, alpha) = match content.contains("/A gs") {
        true => ("/G 9 0 R", "/ExtGState << /A << /ca 0.5 >> >>"),
        false => ("", ""),
    };
    pdf.resources = format!(
        "/XObject << /I 5 0 R {group} >> /Pattern << /TC 7 0 R /TI 8 0 R \
         /SH << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceCMYK \
         /Coords [0 0 48 40] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
         /C0 [1 0 0 0] /C1 [0 1 0.5 0] /N 1 >> >> >> >> {alpha}"
    );
    pdf.objects = vec![
        image,
        more.unwrap_or_else(|| b"null".to_vec()),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 3 3] /XStep 3 \
             /YStep 3 /Resources << >>",
            b"0 1 1 0 k 0 0 2 2 re f",
        ),
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 48 40] \
                 /XStep 17 /YStep 13 /Resources << {own} >>"
            ),
            format!("0 1 0 0 k q {cm} cm /I Do Q").as_bytes(),
        ),
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 48 40] /Resources << {own} >> \
                 /Group << /S /Transparency /I true >>"
            ),
            format!("0 1 0 0 k q {cm} cm /I Do Q").as_bytes(),
        ),
    ];
    pdf
}

/// The windows of 5 x 4 at 72 ppi (`ppi` / 72 times as many samples) that start at every column
/// and row of the page's image, and one of half of the page: every phase of the filter.
fn filter_windows(ppi: u32) -> Vec<Window> {
    let k = ppi / 72;
    let mut list: Vec<Window> = (0..36 * k)
        .step_by(if k == 1 { 1 } else { 5 })
        .map(|at| Window {
            x: at as i32,
            y: (at * 7 / 8) as i32,
            width: 5 * k,
            height: 4 * k,
        })
        .collect();
    list.push(Window {
        x: 9,
        y: 0,
        width: 30 * k,
        height: 21 * k,
    });
    list
}

/// `w` x `h` and the matrices over it: enlarged 1.5, 2, 2.5 and 8 times, reduced, enlarged along
/// one side and reduced along the other.
const FILTER_SIZES: [(u32, u32, u32, u32); 6] = [
    (8, 6, 12, 9),
    (8, 6, 16, 12),
    (12, 10, 30, 25),
    (4, 3, 32, 24),
    (40, 30, 17, 13),
    (40, 4, 17, 30),
];

/// Random bytes for `w` x `h` samples of `bits` bits.
fn filter_data(w: u32, h: u32, bits: u32) -> Vec<u8> {
    let mut rng = Lcg(0x5323_0001);
    let len = (w * bits).div_ceil(8) * h;
    (0..len).map(|_| rng.below(256) as u8).collect()
}

/// An image kind of the filter: its space, bits, more keys and mask (object 6).
struct FilterKind {
    name: &'static str,
    space: String,
    comps: u32,
    bits: u32,
    extra: &'static str,
    mask: Option<Vec<u8>>,
}

fn filter_kinds() -> Vec<FilterKind> {
    let soft = image_object(
        5,
        4,
        "/DeviceGray",
        8,
        "/Interpolate true",
        &filter_data(5, 4, 8),
    );
    let stencil = stream(
        "/Type /XObject /Subtype /Image /Width 9 /Height 7 /ImageMask true",
        &filter_data(9, 7, 1),
    );
    let gold = "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
                /C0 [0 0 0 0] /C1 [0 0.2 0.9 0.1] /N 1 >>]";
    let colours = "[/Indexed /DeviceRGB 15 <000000 FF0000 00FF00 0000FF 808080 10E070 F0F000 \
                   FFFFFF 102030 405060 708090 A0B0C0 D0E0F0 0F0E0D 0C0B0A 090807>]";
    let tints = format!("[/Indexed {gold} 15 <00102030405060708090A0B0C0D0E0FF>]");
    let kind = |name, space: &str, comps, bits| FilterKind {
        name,
        space: space.into(),
        comps,
        bits,
        extra: "",
        mask: None,
    };
    vec![
        kind("gray 1", "/DeviceGray", 1, 1),
        kind("gray 8", "/DeviceGray", 1, 8),
        kind("gray 16", "/DeviceGray", 1, 16),
        kind("rgb 8", "/DeviceRGB", 3, 8),
        kind("cmyk 8", "/DeviceCMYK", 4, 8),
        kind("cmyk 16", "/DeviceCMYK", 4, 16),
        kind("indexed 4", colours, 1, 4),
        kind("indexed over a tint", &tints, 1, 4),
        kind("tint", gold, 1, 8),
        FilterKind {
            extra: "/Decode [1 0 0.2 0.7 0 1]",
            ..kind("decode", "/DeviceRGB", 3, 8)
        },
        FilterKind {
            extra: "/SMask 6 0 R",
            mask: Some(soft),
            ..kind("soft mask", "/DeviceRGB", 3, 8)
        },
        FilterKind {
            extra: "/Mask 6 0 R",
            mask: Some(stencil),
            ..kind("mask", "/DeviceCMYK", 4, 8)
        },
        FilterKind {
            extra: "/Mask [80 160]",
            ..kind("colour key", "/DeviceGray", 1, 8)
        },
    ]
}

/// The options of the filter's rows: the resolutions of k 1, 2 and 4, 16 bits, the gs mode.
fn filter_options() -> Vec<(&'static str, Options)> {
    let mut sixteen = Options::new(72);
    sixteen.bits = Bits::Sixteen;
    let mut gs = Options::new(72);
    gs.gs_mode = true;
    vec![
        ("k 1", Options::new(72)),
        ("k 2", Options::new(144)),
        ("k 4", Options::new(288)),
        ("16 bits", sixteen),
        ("gs", gs),
    ]
}

/// An image under the `/Interpolate` filter in a window is the crop of the page: every kind at
/// every size, upright. An image with a stream `/Mask` or a colour key is drawn without the filter,
/// by the nearest rows, `/Interpolate` or not: one size of each.
#[test]
fn filtered_images_in_windows() {
    let options = Options::new(72);
    for kind in filter_kinds() {
        let sizes = match kind.name {
            "mask" | "colour key" => 1,
            _ => FILTER_SIZES.len(),
        };
        for (w, h, x, y) in FILTER_SIZES.into_iter().take(sizes) {
            let cm = format!("{x} 0 0 {y} 3 4");
            let image = image_object(
                w,
                h,
                &kind.space,
                kind.bits,
                &format!("/Interpolate true {}", kind.extra),
                &filter_data(w, h, kind.bits * kind.comps),
            );
            let content = format!("q {cm} cm /I Do Q");
            let pdf = filter_page(&cm, &content, image, kind.mask.clone());
            let name = format!("{}, {w} x {h} in {x} x {y}", kind.name);
            check_windows(&name, &pdf, &options, &filter_windows(72));
        }
    }
}

/// Where the image is painted: the page, turned, mirrored and skewed, under a clip that is no
/// rectangle, in a transparency group, under a constant alpha, in a pattern cell.
fn filter_places(x: u32, y: u32) -> Vec<(&'static str, String, String)> {
    let cm = format!("{x} 0 0 {y} 3 4");
    let clip = "3 2 m 40 9 l 30 38 l 1 30 l h W n";
    let paint = |cm: &str| format!("q {cm} cm /I Do Q");
    let turned = [
        ("upright", cm.clone()),
        ("turned by 90", format!("0 {x} -{y} 0 {} 3", y + 4)),
        ("turned by 270", format!("0 -{x} {y} 0 5 {}", x + 3)),
        (
            "turned by 180",
            format!("-{x} 0 0 -{y} {} {}", x + 3, y + 4),
        ),
        ("mirrored", format!("-{x} 0 0 {y} {} 4", x + 3)),
        ("flipped", format!("{x} 0 0 -{y} 3 {}", y + 4)),
        ("turned and mirrored", format!("0 {x} {y} 0 4 3")),
        ("skewed", format!("{x} 4 -5 {y} 9 3")),
    ];
    let mut list: Vec<_> = (turned.into_iter())
        .map(|(name, cm)| (name, paint(&cm), cm))
        .collect();
    for (name, content) in [
        ("clip", format!("{clip} {}", paint(&cm))),
        ("group", "/A gs /G Do".into()),
        ("alpha", format!("/A gs {}", paint(&cm))),
        ("cell", "/Pattern cs /TI scn 2 1 44 38 re f".into()),
    ] {
        list.push((name, content, cm.clone()));
    }
    list
}

/// As [`filtered_images_in_windows`], one image in every place, under every option.
#[test]
fn filtered_images_in_every_place() {
    for (w, h, x, y) in [(8, 6, 28, 21), (40, 30, 27, 20)] {
        let image = image_object(
            w,
            h,
            "/DeviceRGB",
            8,
            "/Interpolate true",
            &filter_data(w, h, 24),
        );
        for (place, content, cm) in filter_places(x, y) {
            let pdf = filter_page(&cm, &content, image.clone(), None);
            for (option, options) in filter_options() {
                let name = format!("{w} x {h}, {place}, {option}");
                check_windows(&name, &pdf, &options, &filter_windows(options.ppi));
            }
        }
    }
}

/// A stencil mask with `/Interpolate`, by the filter (`mask_coverage`) and enlarged into 4w x 4h
/// (`draw_upscaled_mask`): every size, and in every place painted by a colour, a tiling pattern
/// and a shading.
#[test]
fn filtered_stencils_in_windows() {
    let mask = |w: u32, h: u32, extra: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ImageMask true \
                 /Interpolate true {extra}"
            ),
            &filter_data(w, h, 1),
        )
    };
    for (w, h, x, y) in FILTER_SIZES
        .into_iter()
        .chain([(9, 7, 36, 28), (35, 6, 44, 30)])
    {
        for extra in ["", "/Decode [1 0]"] {
            let cm = format!("{x} 0 0 {y} 3 4");
            let content = format!("1 0 0.3 0 k q {cm} cm /I Do Q");
            let pdf = filter_page(&cm, &content, mask(w, h, extra), None);
            let name = format!("{w} x {h} in {x} x {y} {extra}");
            check_windows(&name, &pdf, &Options::new(72), &filter_windows(72));
        }
    }
    for (w, h, x, y) in [(18, 14, 27, 21), (6, 5, 30, 24)] {
        for (place, content, cm) in filter_places(x, y) {
            for (paint, colour) in [
                ("colour", "1 0 0.3 0 k"),
                ("tiling", "/Pattern cs /TC scn"),
                ("shading", "/Pattern cs /SH scn"),
            ] {
                let content = format!("{colour} {content}");
                let pdf = filter_page(&cm, &content, mask(w, h, ""), None);
                for (option, options) in filter_options() {
                    let name = format!("{w} x {h}, {place}, {paint}, {option}");
                    check_windows(&name, &pdf, &options, &filter_windows(options.ppi));
                }
            }
        }
    }
}

/// A stencil mask large enough to be enlarged by several blocks of rows, of 128 here
/// (`MaskPart::blocks`). It is skewed, so its samples go by the nearest rows and each block has the
/// mask's whole width; the page shows its left end over all its rows. A window reads so few rows
/// that they are one block: it holds the page to the right place of each block.
#[test]
fn filtered_stencil_of_several_blocks() {
    let (w, h) = (2100, 260);
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ImageMask true \
             /Interpolate true"
        ),
        &filter_data(w, h, 1),
    );
    let cm = "4250 20 -20 550 10 10";
    let mut pdf = filter_page(cm, &format!("0 1 0 0 k q {cm} cm /I Do Q"), image, None);
    pdf.page = "/MediaBox [0 0 200 580]".into();
    // The mask's rows 0, 128 and 256, where the blocks start, are at about 20, 290 and 560.
    let windows = [10, 150, 275, 420, 545].map(|y| Window {
        x: 60,
        y,
        width: 50,
        height: 30,
    });
    check_windows("2100 x 260", &pdf, &Options::new(72), &windows);
}

/// What the page tells of broken or short data below the window, or of a tint function that faults
/// there, the window tells and paints as the page does.
#[test]
fn filtered_faults_beside_a_window() {
    let short = |bytes: usize, w: u32, h: u32, bits: u32| {
        let mut data = filter_data(w, h, bits);
        data.truncate(bytes);
        data
    };
    // A zlib stream of one stored block, cut in its last sixth: a window at the top reads no row
    // of the fault for its samples.
    let broken = |plain: Vec<u8>| {
        let len = plain.len() as u16;
        let mut data = vec![0x78, 0x01, 0x01];
        data.extend(len.to_le_bytes());
        data.extend((!len).to_le_bytes());
        data.extend(&plain[..plain.len() - plain.len() / 6]);
        data
    };
    let stencil = "/Type /XObject /Subtype /Image /ImageMask true /Interpolate true";
    for (name, image) in [
        (
            "short image",
            image_object(
                16,
                12,
                "/DeviceRGB",
                8,
                "/Interpolate true",
                &short(300, 16, 12, 24),
            ),
        ),
        (
            "broken image",
            image_object(
                16,
                12,
                "/DeviceRGB",
                8,
                "/Interpolate true /Filter /FlateDecode",
                &broken(filter_data(16, 12, 24)),
            ),
        ),
        (
            "short stencil",
            stream(
                &format!("{stencil} /Width 20 /Height 16"),
                &short(20, 20, 16, 1),
            ),
        ),
        (
            // Its enlargement is no larger than its 30 x 24 pixels.
            "short stencil, enlarged",
            stream(&format!("{stencil} /Width 7 /Height 6"), &short(3, 7, 6, 1)),
        ),
        (
            "broken stencil",
            stream(
                &format!("{stencil} /Width 20 /Height 16 /Filter /FlateDecode"),
                &broken(filter_data(20, 16, 1)),
            ),
        ),
        (
            "broken stencil, enlarged",
            stream(
                &format!("{stencil} /Width 7 /Height 6 /Filter /FlateDecode"),
                &broken(filter_data(7, 6, 1)),
            ),
        ),
    ] {
        let cm = "30 0 0 24 3 4";
        let pdf = filter_page(cm, &format!("0 1 0 0 k q {cm} cm /I Do Q"), image, None);
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let told = |window: Option<Window>| {
            let mut options = Options::new(72);
            options.window = window;
            loose_notes(&ifpdf_render::render(&doc, &page, &options).expect("render"))
        };
        let whole = told(None);
        assert!(!whole.is_empty(), "{name}: the page tells nothing");
        // The image's rows on the page are 12 to 35.
        for y in [12, 20, 30] {
            let window = Window {
                x: 6,
                y,
                width: 8,
                height: 4,
            };
            assert_eq!(told(Some(window)), whole, "{name} {window:?}");
        }
        check_windows(name, &pdf, &Options::new(72), &filter_windows(72));
    }
    // On an RGB device the tint function is evaluated: it divides by zero at 0, the image's top
    // half, and the image is left out from there on, in a window below it too.
    let mut samples = vec![200u8; 16 * 12];
    samples[..16 * 6].fill(0);
    let image = image_object(
        16,
        12,
        "[/Separation /Spot /DeviceGray 6 0 R]",
        8,
        "/Interpolate true",
        &samples,
    );
    let fault = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1]",
        b"{ dup 0 eq { 0 div } if }",
    );
    let pdf = filter_page("", "q 30 0 0 24 3 4 cm /I Do Q", image, Some(fault));
    let mut options = Options::new(72);
    options.process = Process::Rgb;
    options.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(SRGB),
    );
    check_windows("tint fault", &pdf, &options, &filter_windows(72));
}

/// What a window costs of a filtered image or stencil follows the window, counted by
/// [`ifpdf_render::Spent`], not timed: the window is the 64th part of the image at each resolution
/// (k 1 and 4), and its filter work, with the 4 rows and columns around it that the filter reads,
/// is under a 16th of the page's. The enlargement of a mask keeps a few rows and bytes more.
#[test]
fn filtered_window_costs_its_part() {
    let stencil = |w: u32, h: u32| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ImageMask true \
                 /Interpolate true"
            ),
            &filter_data(w, h, 1),
        )
    };
    let rgb = |w: u32, h: u32| {
        image_object(
            w,
            h,
            "/DeviceRGB",
            8,
            "/Interpolate true",
            &filter_data(w, h, 24),
        )
    };
    let upright = "320 0 0 320 0 0";
    for (name, cm, image) in [
        ("image", upright, rgb(200, 200)),
        ("stencil", upright, stencil(200, 200)),
        ("enlarged stencil", upright, stencil(64, 64)),
        (
            "enlarged stencil, skewed",
            "300 9 -9 300 9 0",
            stencil(64, 64),
        ),
    ] {
        let mut pdf = filter_page(cm, &format!("0 1 0 0 k q {cm} cm /I Do Q"), image, None);
        pdf.page = "/MediaBox [0 0 320 320]".into();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        for k in [1u32, 4] {
            let spent = |window: Option<Window>| {
                let mut options = Options::new(72 * k);
                options.window = window;
                ifpdf_render::render(&doc, &page, &options)
                    .expect("render")
                    .spent
            };
            let whole = spent(None);
            let part = spent(Some(Window {
                x: 140 * k as i32,
                y: 150 * k as i32,
                width: 40 * k,
                height: 40 * k,
            }));
            let costs = [(part.work, whole.work), (part.pixels, whole.pixels)];
            eprintln!(
                "{name}, k {k}: work, pixels {costs:?}, memory {} of {}",
                part.memory, whole.memory
            );
            // The nearest rows of a skewed mask are sampled over their whole width.
            let share = if name.ends_with("skewed") { 3 } else { 16 };
            for (part, whole) in costs {
                assert!(part * share < whole, "{name}, k {k}: {costs:?}");
            }
            assert!(part.memory < whole.memory, "{name}, k {k}: memory");
            assert_eq!(
                part.image_work, whole.image_work,
                "{name}: every row is read"
            );
        }
    }
}

/// A window in the middle of a sheet at 4608 ppi does not meet a work limit far above what it
/// paints and far under what the sheet costs. Filtering the whole sheet needs more than this limit
/// and is refused with `render.limit` (`work`).
#[test]
fn filtered_window_at_4608_ppi() {
    let rgb = image_object(
        200,
        200,
        "/DeviceRGB",
        8,
        "/Interpolate true",
        &filter_data(200, 200, 24),
    );
    let stencil = stream(
        "/Type /XObject /Subtype /Image /Width 200 /Height 200 /ImageMask true /Interpolate true",
        &filter_data(200, 200, 1),
    );
    let cm = "2160 0 0 2160 0 0";
    for (name, image) in [("image", rgb), ("stencil, enlarged", stencil)] {
        let mut pdf = filter_page(cm, &format!("0 1 0 0 k q {cm} cm /I Do Q"), image, None);
        pdf.page = "/MediaBox [0 0 2160 2160]".into();
        let doc = open(&pdf.bytes());
        let page = doc.page(1).expect("page 1").expect("page");
        let mut options = Options::new(4608);
        options.limits.work = 1 << 24;
        options.window = Some(Window {
            x: 69_000,
            y: 69_000,
            width: 512,
            height: 512,
        });
        let done = ifpdf_render::render(&doc, &page, &options)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        eprintln!(
            "{name}: work {}, pixels {}",
            done.spent.work, done.spent.pixels
        );
    }
}

/// A shape that is repeated keeps its lines at their own samples, so its copies look the same at
/// steps that are not whole pixels of the finished picture: a pattern cell, a Type 3 glyph that is
/// not cached (`d0`), a glyph's stroked outline. The steps are 34 samples, 8.5 pixels.
#[test]
fn repeated_shapes_are_not_placed() {
    let program = bombfonts::tiny_truetype();
    let mut pdf = Pdf::new(
        "0 0 136 120",
        "/Pattern cs /P scn 0 0 136 30 re f \
         0 0 0 1 K 0 w \
         BT /T3 20 Tf 1 0 0 1 10 40 Tm (a) Tj 1 0 0 1 44 40 Tm (a) Tj ET \
         BT /F1 20 Tf 1 Tr 1 0 0 1 10 81 Tm (A) Tj 1 0 0 1 44 81 Tm (A) Tj ET",
    );
    pdf.resources = "/Pattern << /P 8 0 R >> \
         /Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSquare \
            /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >> \
         /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
            /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 7 0 R >> \
            /Encoding << /Type /Encoding /Differences [97 /a] >> \
            /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >> >>"
        .into();
    pdf.objects = vec![
        stream(&format!("/Length1 {}", program.len()), &program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSquare /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 800 /Descent 0 /CapHeight 800 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
        stream("", b"1000 0 d0 0 0 0 1 K 0 w 550 100 m 550 900 l S"),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 34 30] \
             /XStep 34 /YStep 30 /Resources << >>",
            b"0 0 0 1 K 0 w 11 0 m 11 30 l S",
        ),
    ];
    let mut options = Options::new(72);
    options.output_pixel = 4;
    let got = plates(&open(&pdf.bytes()), &options, false);
    let black = got
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == b"Black")
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.as_slice(),
            Samples::U16(_) => panic!("8 bits asked"),
        })
        .expect("the black plate");
    // The four samples about x = 11 of each copy.
    let columns: Vec<usize> = (0..136).filter(|x| black[105 * 136 + x] != 0).collect();
    let copies = [
        9, 10, 11, 12, 43, 44, 45, 46, 77, 78, 79, 80, 111, 112, 113, 114,
    ];
    assert_eq!(columns, copies, "a pattern cell");
    for (name, rows) in [("a Type 3 glyph", 55..85), ("stroked text", 10..45)] {
        let copy = |x: usize| -> Vec<&[u8]> {
            rows.clone()
                .map(|y| &black[y * 136 + x..y * 136 + x + 34])
                .collect()
        };
        assert!(copy(4).concat().iter().any(|&v| v != 0), "{name}: painted");
        assert_eq!(copy(4), copy(38), "{name}");
    }
}

/// At `output_pixel` 1 a line with `/SA true` on an edge of its clip or of the page stands on
/// the pixel inside, and touching lines stay solid: those edges are the page's, not a window's,
/// so every window is the page's crop, its borders along the lines or through them.
#[test]
fn adjusted_lines_on_edges() {
    let round = "18 60 m 42 60 l 46.4 60 50 63.6 50 68 c 50 92 l 50 96.4 46.4 100 42 100 c \
                 18 100 l 13.6 100 10 96.4 10 92 c 10 68 l 10 63.6 13.6 60 18 60 c h";
    let hatch: String = (0..12)
        .map(|i| {
            let (x, y) = (60.3 + f64::from(i), 80.0 + 1.5 * f64::from(i));
            format!("1 w {x} 60 m {x} 76 l S 1.5 w 60 {y} m 110 {y} l S ")
        })
        .collect();
    let content = format!(
        "0 0 0 1 K /Sa gs 1 w 0 0 120 120 re S \
         q 10 10 30 30 re W n 10 10 30 30 re S Q \
         q 50 10 20 20 re W n 50 10 20 20 re S Q q 70 10 20 20 re W n 70 10 20 20 re S Q \
         q /Half gs {round} W n {round} S Q {hatch}"
    );
    let mut pdf = Pdf::new("0 0 120 120", &content);
    pdf.resources = "/ExtGState << /Sa << /SA true >> /Half << /CA 0.5 >> >>".into();
    let doc = open(&pdf.bytes());
    let mut options = Options::new(72);
    let whole = plates(&doc, &options, false);
    for at in 0..121 {
        let window = Window {
            x: 10 * (at % 11),
            y: 10 * (at / 11),
            width: 20,
            height: 15,
        };
        options.window = Some(window);
        let got = plates(&doc, &options, false);
        if let Some(diff) = first_difference(&got, &crop(&whole, &window, &[])) {
            panic!("{window:?}: {diff}");
        }
    }
}

/// ISO 32000-2 10.7.4: a rectangle without a width on a whole pixel paints its column by every way
/// that a path takes to the page, one a column: opaque, translucent, in an isolated group, with a
/// shading and with a tiling pattern, filled and stroked opaque and translucent (the path lies in
/// a gap of the dash, so the fill alone paints), as the clip of a fill and of an image, as the
/// `/BBox` of a shading by `sh` and in a pattern, with a function-based shading, and as a line
/// that begins a subpath after `h`, beside a part with an area in the same column. The windows
/// that cut the page, some through a column, hold what the page has there.
#[test]
fn fills_and_clips_without_area() {
    let ways = [
        "10 10 0 20 re f",
        "/Half gs 20 10 0 20 re f",
        "/Half gs /G Do",
        "/Pattern cs /S scn 40 10 0 20 re f",
        "/Pattern cs /T scn 50 10 0 20 re f",
        "[1 1000] 1 d 60 10 0 20 re B",
        "/Half gs [1 1000] 1 d 70 10 0 20 re B",
        "80 10 0 20 re W n 75 0 10 40 re f",
        "90 10 0 20 re W n 10 0 0 40 85 0 cm \
         BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 00> EI",
        "/ByBox sh",
        "/Pattern cs /SBox scn 105 5 10 30 re f",
        "/Half gs /Pattern cs /SFun scn 120 10 0 20 re f",
        "/Half gs /Pattern cs /S scn 130 30 m 130.5 25 l 130.5 20 l h 130 10 l f",
    ];
    let content: String = (ways.iter())
        .map(|way| format!("q 0.5 w 0 0 0 1 k 0 0 0 1 K {way} Q "))
        .collect();
    let mut pdf = Pdf::new("0 0 140 40", &content);
    let shading = |bbox: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 140 0] /Extend [true true] \
             {bbox} /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] /C1 [0 0 0 1] \
             /N 1 >> >>"
        )
    };
    pdf.resources = format!(
        "/ExtGState << /Half << /ca 0.5 /CA 0.5 >> >> /XObject << /G 5 0 R >> \
         /Shading << /ByBox {} >> /Pattern << /T 6 0 R /S << /PatternType 2 /Shading {} >> \
         /SBox << /PatternType 2 /Shading {} >> /SFun << /PatternType 2 /Shading \
         << /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 140 0 40] /Function 7 0 R >> >> >>",
        shading("/BBox [100 10 100 30]"),
        shading(""),
        shading("/BBox [110 10 110 30]"),
    );
    pdf.objects = vec![
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 140 40] \
             /Group << /S /Transparency /I true >>",
            b"0 0 0 1 k 30 10 0 20 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] \
             /XStep 4 /YStep 4 /Resources << >>",
            b"0 0 0 1 k 0 0 4 4 re f",
        ),
        stream(
            "/FunctionType 4 /Domain [0 140 0 40] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop 0 0 0 1 }",
        ),
    ];
    let options = Options::new(72);
    let (told, whole) = outcome(&open(&pdf.bytes()), &options, false);
    // The frame of the pattern's group holds the pixels too.
    assert!(!told.contains("the coverage is as for a fill"), "{told}");
    let black = whole
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == b"Black")
        .expect("the black plate");
    let Samples::U8(black) = &black.samples else {
        panic!("8 bits");
    };
    for (i, way) in ways.iter().enumerate() {
        let x = 10 * (i + 1);
        let painted: Vec<(usize, usize)> = (0..40)
            .flat_map(|y| (x - 5..x + 5).map(move |x| (x, y)))
            .filter(|(x, y)| black[y * 140 + x] != 0)
            .collect();
        let want: Vec<(usize, usize)> = (10..30).map(|y| (x, y)).collect();
        assert_eq!(painted, want, "{way}");
    }
    let windows = [
        (0, 0, 140, 20),
        (0, 20, 140, 20),
        (0, 0, 60, 40),
        (50, 15, 90, 10),
    ];
    let windows = windows.map(|(x, y, width, height)| Window {
        x,
        y,
        width,
        height,
    });
    check_windows("ways without an area", &pdf, &options, &windows);
}

/// The clip without a width by the rows of a window that is taller than one block of rows
/// ([`ifpdf_raster::FIRST_BLOCK`]) is the page's.
#[test]
fn clip_without_area_in_a_tall_window() {
    let height = 3 * ifpdf_raster::FIRST_BLOCK;
    let content = format!(
        "0 0 0 1 k q 20 10 0 {} re W n 0 0 40 {height} re f Q",
        height - 20
    );
    let pdf = Pdf::new(&format!("0 0 40 {height}"), &content);
    let window = Window {
        x: 5,
        y: 5,
        width: 30,
        height: 2 * ifpdf_raster::FIRST_BLOCK as u32,
    };
    check_crop("clip without a width", &pdf, window, &Options::new(72));
}

/// The bounds of a stroke hold a line of width 0, or of less than an output pixel under `/SA true`,
/// 16 pixels across ([`Options::output_pixel`], ISO 32000-2 8.4.3.2 and 10.7.5). On the whole page
/// each object's line has its 16 pixels across: a frame that cuts it cuts it in a window alike. And
/// each window of 60 × 60 pixels, their borders 5 pixels from a line, is the page's crop. Straight
/// lines stand on whole blocks of 16 × 16 of a raster of 19 × 19 blocks, so a line reaches up to 16
/// pixels past its path's own reach.
#[test]
fn output_pixel_lines() {
    let program = bombfonts::tiny_truetype();
    // User space is the raster's less 4 rows: y goes down.
    let content = "1 0 0 -1 0 300 cm 0 0 0 1 K 0 w \
         65 10 m 65 50 l S 10 125 m 50 125 l S \
         0 150 m 0 230 l S 80 304 m 140 304 l S \
         q 100 10 40 30 re W n 144 5 m 144 50 l S Q \
         0.5 0 0 0 k \
         q /Half gs 90 70 50 40 re B Q \
         q /HalfSa gs 2 w 10 0 0 0.1 0 0 cm 17 700 6 500 re B Q \
         q /Masked gs 65 240 m 65 290 l S Q \
         BT /F1 50 Tf 1 Tr 1 0 0 -1 160 180 Tm (A) Tj ET \
         q /Half gs /Pattern cs /P scn BT /F1 50 Tf 2 Tr 1 0 0 -1 230 180 Tm (A) Tj ET Q \
         0 0 0 1 k BT /T3 60 Tf 0 Tr 1 0 0 -1 100 230 Tm (a) Tj ET \
         [20 10] 0 d 170 245 m 280 245 l S [] 0 d \
         q 60 10 88 80 re W n 158 50 m 290 50 l S Q \
         /Sa gs 24 w 2 j 40 160 m 40 225 l S \
         q 2 J 38.4 w 5 31.2 m 14 31.2 l S 5 69.6 m 75 69.6 l S Q \
         q [20 10] 0 d 16 w 180 196 100 30 re S Q \
         q 120 255 100 45 re W n 150 270 70 100 re S Q";
    let mut pdf = Pdf::new("0 0 304 304", content);
    pdf.resources =
        "/ExtGState << /Sa << /SA true >> /Half << /CA 0.5 >> /HalfSa << /CA 0.5 /SA true >> \
            /Masked << /SMask << /S /Alpha /G 8 0 R >> >> >> \
         /Pattern << /P 9 0 R >> \
         /Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSquare \
            /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >> \
         /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
            /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 7 0 R >> \
            /Encoding << /Type /Encoding /Differences [97 /a] >> \
            /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >> >>"
            .into();
    pdf.objects = vec![
        stream(&format!("/Length1 {}", program.len()), &program),
        b"<< /Type /FontDescriptor /FontName /PdfeTestSquare /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 800 /Descent 0 /CapHeight 800 /StemV 80 /FontFile2 5 0 R >>"
            .to_vec(),
        stream("", b"1000 0 0 0 1000 1000 d1 0 w 500 200 m 500 800 l S"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 304 304] /Group << /S /Transparency >>",
            b"0 g 0 0 304 304 re f",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] \
             /XStep 4 /YStep 4 /Resources << >>",
            b"0.5 0 0 0 k 0 0 4 4 re f",
        ),
    ];
    let doc = open(&pdf.bytes());
    let mut options = Options::new(72);
    options.output_pixel = 16;
    let whole = plates(&doc, &options, false);
    let black = whole
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == b"Black")
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.clone(),
            Samples::U16(_) => panic!("8 bits asked"),
        })
        .expect("the black plate");
    let painted = |cols: std::ops::Range<usize>, rows: std::ops::Range<usize>| {
        rows.flat_map(|y| cols.clone().map(move |x| y * 304 + x))
            .filter(|&at| black[at] != 0)
            .count()
    };
    for (name, got, want) in [
        ("a vertical line", painted(50..80, 34..35), 16),
        ("a horizontal line", painted(30..31, 109..149), 16),
        ("on the page edge", painted(0..20, 194..195), 16),
        ("4 pixels outside the page", painted(110..111, 284..304), 0),
        ("4 pixels outside the clip", painted(100..160, 29..30), 4),
        ("B under /CA", painted(115..116, 59..89), 16),
        ("a thin side of B under /SA", painted(200..201, 59..89), 16),
        ("under a soft mask", painted(50..80, 269..270), 16),
        ("stroked text", painted(150..182, 164..165), 16),
        ("text with a tiling fill", painted(220..250, 164..165), 16),
        ("a Type 3 glyph", painted(105..155, 204..205), 16),
        ("a dash", painted(180..181, 240..260), 16),
        ("an end past the clip", painted(144..160, 40..64), 4 * 16),
        ("24 w under /SA", painted(20..80, 204..205), 32),
        // The second line meets the first, which windows from column 60 on do not hold.
        ("touching lines", painted(62..63, 44..104), 48),
    ] {
        assert_eq!(got, want, "{name}");
    }
    for at in 0..25 {
        let window = Window {
            x: 60 * (at % 5),
            y: 4 + 60 * (at / 5),
            width: 60,
            height: 60,
        };
        options.window = Some(window);
        let got = plates(&doc, &options, false);
        if let Some(diff) = first_difference(&got, &crop(&whole, &window, &[])) {
            panic!("{window:?}: {diff}");
        }
    }
}

/// Windows of the page of [`tiling_page`], 1152 rows: half of it, and fewer rows than that but more
/// than a cell of 150 pt takes.
const HALF_PUT: Window = Window {
    x: 0,
    y: 500,
    width: 144,
    height: 576,
};
const MIDDLE_PUT: Window = Window {
    x: 0,
    y: 600,
    width: 144,
    height: 400,
};

/// The marks of a cell 36 pt wide and `height` pt tall.
fn tall_marks(height: u32) -> String {
    format!(
        "1 0 0 0 k 0 0 36 {} re f 0 1 0 0 k 10 20 10 {} re f",
        height - 10,
        height / 2
    )
}

/// `painted` with a cell of `marks`, `height` pt tall, taller than a block of 256 rows, under the
/// compositor: how many tiles the cell runs for does not follow the window, so the page that the
/// window `put` prepares serves `served`.
fn check_tall_cell(
    name: &str,
    (height, marks): (u32, &str),
    painted: &str,
    windows: (Window, Window),
) {
    let pdf = tiling_page((36, height), marks, "", painted);
    let mut options = Options::new(144);
    options.threads = 2;
    let stats = check_served_pair(name, &pdf, &options, windows);
    assert_eq!(stats.prepared_hits, 1, "{name}: {stats:?}");
}

/// Two bars: a region that is no rectangle.
const TALL_BARS: &str = "5 10 40 540 re 50 10 10 540 re f";

#[test]
fn tall_cell_half_to_small() {
    let windows = (HALF_PUT, FACTS_WINDOW);
    check_tall_cell("path", (300, &tall_marks(300)), TALL_BARS, windows);
}

#[test]
fn tall_cell_small_to_half() {
    let windows = (FACTS_WINDOW, HALF_PUT);
    check_tall_cell("path", (300, &tall_marks(300)), TALL_BARS, windows);
}

/// Both windows are under half of the page: the cell is taller than the smaller one alone.
#[test]
fn tall_cell_middle_to_small() {
    let windows = (MIDDLE_PUT, FACTS_WINDOW);
    check_tall_cell("path", (150, &tall_marks(150)), TALL_BARS, windows);
}

/// An em of 1200 rows: the region of a show of fewer than 1024 is never cut.
#[test]
fn tall_cell_text() {
    let text = "BT /F1 600 Tf 10 Tz 1 0 0 1 2 100 Tm (H) Tj ET";
    let windows = (HALF_PUT, FACTS_WINDOW);
    check_tall_cell("text", (300, &tall_marks(300)), text, windows);
}

#[test]
fn tall_cell_stroke() {
    let line = "6 w 10 20 m 60 560 l S";
    let windows = (HALF_PUT, FACTS_WINDOW);
    check_tall_cell("stroke", (300, &tall_marks(300)), line, windows);
}

/// An inline image, which the resources do not name: the cell is recorded, does more than mark, and
/// its tiles go one by one over the region cut to the window.
#[test]
fn tall_cell_falls_back() {
    let marks = format!(
        "{} q 20 0 0 200 5 30 cm BI /W 2 /H 2 /CS /G /BPC 8 /F /AHx ID 00408000> EI Q",
        tall_marks(300)
    );
    let windows = (HALF_PUT, FACTS_WINDOW);
    check_tall_cell("inline image", (300, &marks), TALL_BARS, windows);
}

/// The counts of `window`'s fresh render of `doc` at `ppi` with the limit `work`; `None`: refused by
/// that limit.
fn spent_of(
    doc: &ifpdf_model::Document,
    options: &Options,
    window: Option<Window>,
    work: Option<u64>,
) -> Option<ifpdf_render::Spent> {
    let mut options = options.clone();
    options.window = window;
    options.limits.work = work.unwrap_or(options.limits.work);
    let page = doc.page(1).expect("page 1").expect("page");
    match ifpdf_render::render_measured(doc, &page, &options) {
        (Ok(_), spent, _) => Some(spent),
        (Err(ifpdf_render::Error::Limit { what: "work", .. }), ..) => None,
        (Err(error), ..) => panic!("{window:?}: {error}"),
    }
}

/// Under a limit of work one below what `half` spends, `half` draws the cell of the fill tile by
/// tile and `small` repeats it; each is served from the page that the other prepared, equals its
/// fresh render, and was rendered again for that.
fn check_departed(name: &str, pdf: &Pdf, (half, small): (Window, Window)) {
    let doc = Arc::new(open(&pdf.bytes()));
    let options = Options::new(PPI);
    let all = spent_of(&doc, &options, Some(half), None).expect("no limit");
    let work = all.work - 1;
    let tiles = [half, small]
        .map(|window| spent_of(&doc, &options, Some(window), Some(work)).map(|spent| spent.tiles));
    assert_eq!(all.tiles, 1, "{name}: {all:?}");
    assert_eq!(tiles[1], Some(1), "{name}: {tiles:?}");
    assert!(tiles[0] > Some(2), "{name}: {tiles:?}");
    for (put, served) in [(half, small), (small, half)] {
        let limits = |options: &mut Options| options.limits.work = work;
        let (fresh, got, before, after) = put_under_then_serve(&doc, (put, limits), served, limits);
        assert_eq!(got, fresh, "{name}: {put:?} to {served:?}");
        assert_eq!(after.redone, before.redone + 1, "{name}: {after:?}");
        assert_eq!(after.prepared_hits, before.prepared_hits, "{name}");
    }
}

/// An area (rows 25 to 55) filled by a cell 20 steps wide, after paths that the larger window
/// alone builds (rows 65 to 95).
#[test]
fn departed_replay_plain() {
    let paths: String = (0..40)
        .map(|i| format!("{} {} l ", 20 + i * 2, 42 + (i % 2) * 16))
        .collect();
    let content = format!("0 0 1 0 k 20 42 m {paths} h f /Pattern cs /T scn 20 70 80 18 re f");
    let mut pdf = Pdf::new(MEDIA, &content);
    pdf.resources = "/Pattern << /T 5 0 R >>".into();
    pdf.objects = vec![stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 72 9] \
         /XStep 3.6 /YStep 9 /Resources << >>",
        b"1 0 0 0 k 0 0 2 5 re f 0 1 0 0 k 68 3 3 4 re f",
    )];
    let window = |y, height| Window {
        x: 0,
        y,
        width: 200,
        height,
    };
    check_departed("plain", &pdf, (window(0, 100), window(20, 40)));
}

//
//
#[test]
fn departed_replay_composed() {
    let bars: String = (0..12)
        .map(|i| format!("{} 0 0 0 k {} 4 1 130 re f ", f64::from(i) / 12.0, 3 * i))
        .collect();
    let pdf = tiling_page((36, 144), &bars, "", "5 10 60 560 re f");
    let window = |y, height| Window {
        x: 0,
        y,
        width: 100,
        height,
    };
    check_departed("composed", &pdf, (window(200, 400), window(300, 60)));
}

/// Of 40 areas, whose box is the page, a window of a sixteenth of the rows pays for its rows, and
/// under a limit that refuses the page it is drawn. The cell is narrow and full of spans, so that
/// its repeat outweighs its one run and the building of the area, which do not follow the rows.
#[test]
fn small_window_pays_its_rows() {
    let bars: String = (0..6)
        .map(|i| format!("{} 0 0 0 k {i}.5 4 0.5 140 re f ", f64::from(i) / 6.0))
        .collect();
    let window = Window {
        x: 0,
        y: 540,
        width: 144,
        height: 72,
    };
    let mut options = Options::new(144);
    options.threads = 2;
    for (name, area) in [
        ("two far squares", "5 5 20 20 re 45 550 20 20 re f "),
        ("a rectangle", "5 5 60 565 re f "),
    ] {
        let [pdf, more] = [40, 41].map(|n| tiling_page((6, 150), &bars, "", &area.repeat(n)));
        let [doc, more] = [&pdf, &more].map(|pdf| open(&pdf.bytes()));
        let work = |doc, window| {
            let spent = spent_of(doc, &options, window, None);
            spent.expect("no limit").work
        };
        let [page, part] = [None, Some(window)].map(|w| work(&more, w) - work(&doc, w));
        assert!(part * 16 <= page * 2, "{name}: {part} beside {page}");
        let limit = work(&doc, Some(window));
        assert!(
            spent_of(&doc, &options, None, Some(limit)).is_none(),
            "{name}: the page is drawn within {limit}"
        );
        let whole = plates(&doc, &options, false);
        let mut limited = options.clone();
        limited.window = Some(window);
        limited.limits.work = limit;
        let got = plates(&doc, &limited, false);
        if let Some(diff) = first_difference(&got, &crop(&whole, &window, &[])) {
            panic!("{name}: {diff}");
        }
    }
}

/// The sums of a repeated cell are built for every row of it in every fill, so a fill of which a
/// small window shows a row or two pays at least in proportion to the rows of the cell: a unit
/// each, of which sixteen are one of `work`.
#[test]
fn small_window_pays_for_the_rows_of_the_cell() {
    let mut options = Options::new(144);
    options.threads = 2;
    for height in [30_000, 300_000] {
        let [one, two] = [1, 2].map(|n| {
            let mut pdf = tiling_page((72, 72), "", "", &"5 443.5 1 1 re f ".repeat(n));
            pdf.objects[1] = stream(
                &format!(
                    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                     /BBox [0 0 0.5 {height}] /XStep 0.5 /YStep {height} /Resources << >>"
                ),
                b"1 0 0 0 k 0 440 0.5 10 re f",
            );
            let spent = spent_of(&open(&pdf.bytes()), &options, Some(FACTS_WINDOW), None);
            spent.expect("no limit")
        });
        assert_eq!((one.tiles, two.tiles), (1, 2), "{height}: {two:?}");
        let (fill, rows) = (two.work - one.work, 2 * height);
        assert!(fill >= rows / 16, "{height}: {fill} for {rows} rows");
    }
}

/// A window that pays for a part of an area keeps its page record to itself, and a larger one is
/// served by the prepared page; of an area it holds whole the record serves both.
#[test]
fn part_of_an_area_cuts_the_record() {
    let mut options = Options::new(144);
    options.threads = 2;
    let windows = (FACTS_WINDOW, FACTS_PUT);
    for (name, area, hits) in [
        ("taller", "5 10 60 540 re f", (0, 1)),
        ("inside", "5.3 450.3 40.4 20.4 re f", (1, 0)),
    ] {
        let marks = "1 0 0 0 k 0 0 9 19 re f 0 1 0 0 k 10 2 7 10 re f";
        let pdf = tiling_page((20, 20), marks, "", area);
        let stats = check_served_pair(name, &pdf, &options, windows);
        assert_eq!((stats.page_hits, stats.prepared_hits), hits, "{name}");
    }
}

/// At 16 bits the marks of the whole page are read for the hull of a group. Here the glyph,
/// mostly below the window, lies between the marks of the cell, so every tile is read for every
/// fill and none marks: the window pays what the page does.
#[test]
fn walk_past_the_window_is_paid() {
    let mut options = Options::new(144);
    options.threads = 2;
    options.bits = ifpdf_render::Bits::Sixteen;
    let marks = "1 0 0 0 k 0 0 4 20 re f 68 0 4 20 re f";
    let show = "BT /F1 500 Tf 10 Tz 1 0 0 1 20 100 Tm (H) Tj ET ";
    let docs = [1, 2].map(|n| open(&tiling_page((72, 20), marks, "", &show.repeat(n)).bytes()));
    let fill = |window| {
        let [one, two] = [&docs[0], &docs[1]].map(|doc| {
            let spent = spent_of(doc, &options, window, None);
            spent.expect("no limit").work
        });
        two - one
    };
    assert_eq!(fill(Some(FACTS_WINDOW)), fill(None));
}

/// The walk of the page outside a small window ends once it has spent what is left of the limit of
/// work, and the tiles then go one by one, as on the page under that limit: the window is drawn
/// where the page is. At 16 bits every one of the tall tiles is read for the hull.
#[test]
fn walk_past_the_window_ends_at_the_limit() {
    let mut options = Options::new(144);
    options.threads = 2;
    options.bits = ifpdf_render::Bits::Sixteen;
    let bars: String = (0..12)
        .map(|i| format!("{} 0 0 0 k {} 4 1 130 re f ", f64::from(i) / 12.0, 3 * i))
        .collect();
    let doc = open(&tiling_page((36, 144), &bars, "", "5 10 60 560 re f").bytes());
    let both = [None, Some(FACTS_WINDOW)];
    let all = both.map(|window| spent_of(&doc, &options, window, None).expect("no limit"));
    assert_eq!(all.each_ref().map(|spent| spent.tiles), [1, 1], "{all:?}");
    let work = all[0].work.min(all[1].work) - 1;
    for window in both {
        let spent = spent_of(&doc, &options, window, Some(work));
        assert!(
            spent.as_ref().is_some_and(|spent| spent.tiles > 2),
            "{window:?}: {spent:?}"
        );
    }
    let whole = plates(&doc, &options, false);
    options.window = Some(FACTS_WINDOW);
    options.limits.work = work;
    let got = plates(&doc, &options, false);
    if let Some(diff) = first_difference(&got, &crop(&whole, &FACTS_WINDOW, &[])) {
        panic!("{diff}");
    }
}

/// No tile of a cell without marks is visited for the charge of a small window: on a turned lattice
/// it costs its columns, however many tiles they hold.
#[test]
fn empty_cell_visits_no_tile() {
    let mut options = Options::new(144);
    options.threads = 2;
    let fill = |step: f64| {
        let [none, one] = ["", "5 10 60 560 re f"].map(|painted| {
            let mut pdf = tiling_page((72, 72), "", "", painted);
            pdf.objects[1] = stream(
                &format!(
                    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 72 72] \
                     /XStep 72 /YStep {step} /Matrix [0.866 0.5 -0.5 0.866 0 0] /Resources << >>"
                ),
                b"",
            );
            let spent = spent_of(&open(&pdf.bytes()), &options, Some(FACTS_WINDOW), None);
            spent.expect("no limit").work
        });
        one - none
    };
    assert_eq!(fill(0.5), fill(72.0));
}
