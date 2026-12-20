//! Own keep-black modes in the render (brief S1-54 Ch1b; `design.md`, 'Ch1', 'Checks'): `cmyk: Pure
//! | KOnly`, `gray: Pure | KOnly`, `rgb: Pure`. Every check is a relation: a page in the mode
//! against its Device twin or against the same page at `OFF`, 8 and 16 bits, ±0. Profiles: `gray`
//! sGrey, `rgb` sRGB, `cmyk` = output = ISO Coated v2 (P); `<CGATS>` and `<PSO>` are CMYK ≠ P;
//! `<G>` is the grey γ 1.0 profile of CalGray (D50 white, black 0).

mod common;

use std::sync::Arc;

use common::{CGATS, GREY, ISOCOATED, PSO, Pdf, SRGB, open, render, stream};
use ifpdf_render::{
    Bits, ColorGs, ColorKind, KeepBlack, KeepCmyk, KeepGray, KeepRgb, Options, Profiles, Rendered,
    Samples,
};

const BITS: [Bits; 2] = [Bits::Eight, Bits::Sixteen];
const D50: [f32; 3] = [0.9642, 1.0, 0.8249];
const CALGRAY: &str = "[/CalGray << /WhitePoint [0.9642 1 0.8249] >>]";
const CALRGB: &str = "[/CalRGB << /WhitePoint [0.9642 1 0.8249] >>]";

/// `<G>`: grey γ 1.0, the profile the render builds for CalGray γ 1.0.
fn g_profile() -> Vec<u8> {
    ifpdf_color::transform_api::cal_profile_bytes(D50, [0.0; 3], &[1.0], None)
}

fn cmyk(mode: KeepCmyk) -> KeepBlack {
    KeepBlack {
        cmyk: mode,
        ..KeepBlack::OFF
    }
}

fn gray(mode: KeepGray) -> KeepBlack {
    KeepBlack {
        gray: mode,
        ..KeepBlack::OFF
    }
}

fn rgb(mode: KeepRgb) -> KeepBlack {
    KeepBlack {
        rgb: mode,
        ..KeepBlack::OFF
    }
}

/// The five own modes.
fn own() -> [KeepBlack; 5] {
    [
        cmyk(KeepCmyk::Pure),
        cmyk(KeepCmyk::KOnly),
        gray(KeepGray::Pure),
        gray(KeepGray::KOnly),
        rgb(KeepRgb::Pure),
    ]
}

fn options(keep: KeepBlack, bits: Bits) -> Options {
    let mut options = Options::new(72);
    options.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(ISOCOATED),
        Arc::from(ISOCOATED),
    );
    options.bits = bits;
    options.bpc = true;
    options.keep_black = keep;
    options
}

fn run(pdf: &Pdf, options: &Options) -> Rendered {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, options).unwrap_or_else(|e| panic!("render: {e}"))
}

fn plates(rendered: &Rendered) -> Vec<Vec<u16>> {
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            Samples::U8(v) => v.iter().map(|&b| u16::from(b)).collect(),
            Samples::U16(v) => v.clone(),
        })
        .collect()
}

/// Plates of two renders are equal, all of them or columns `x0..x1` only.
fn same_in(a: &Rendered, b: &Rendered, columns: Option<(u32, u32)>, what: &str) {
    let width = a.plates.width as usize;
    assert_eq!(a.plates.width, b.plates.width, "{what}: width");
    let (pa, pb) = (plates(a), plates(b));
    assert_eq!(pa.len(), pb.len(), "{what}: plates");
    let mut diff = 0usize;
    let mut first = None;
    for (plane, (x, y)) in pa.iter().zip(&pb).enumerate() {
        for (at, (u, v)) in x.iter().zip(y).enumerate() {
            let column = (at % width) as u32;
            if columns.is_some_and(|(lo, hi)| column < lo || column >= hi) {
                continue;
            }
            if u != v {
                diff += 1;
                first.get_or_insert((plane, at % width, at / width, *u, *v));
            }
        }
    }
    assert!(diff == 0, "{what}: {diff} samples differ, first {first:?}");
}

fn same(a: &Rendered, b: &Rendered, what: &str) {
    same_in(a, b, None, what);
}

fn differ(a: &Rendered, b: &Rendered, what: &str) {
    assert!(plates(a) != plates(b), "{what}: the check is empty");
}

fn cmyk_at(rendered: &Rendered, x: u32, y: u32) -> [u16; 4] {
    let plates = &rendered.plates;
    let at = (y * plates.width + x) as usize;
    let mut out = [0u16; 4];
    for (value, plane) in out.iter_mut().zip(&plates.planes) {
        *value = match &plane.samples {
            Samples::U8(v) => u16::from(v[at]),
            Samples::U16(v) => v[at],
        };
    }
    out
}

fn full(bits: Bits) -> u16 {
    match bits {
        Bits::Eight => 255,
        _ => u16::MAX,
    }
}

/// Page 40 × 10 with the paint kinds of one colour, 10 × 10 each: fill, stroke, Type 3 glyph
/// (text), stencil mask. `fill` and `stroke` set the colour; `res` — more resources;
/// objects 5–7 are the font, its glyph and the mask, `extra` — objects 8, 9, …
fn paint_page(fill: &str, stroke: &str, res: &str, extra: &[Vec<u8>]) -> Pdf {
    let content = format!(
        "{fill} 0 0 10 10 re f\n{stroke} 10 w 10 5 m 20 5 l S\n\
         {fill} BT /T3 10 Tf 20 0 Td (a) Tj ET\n{fill} q 10 0 0 10 30 0 cm /M Do Q\n"
    );
    let mut pdf = Pdf::new("0 0 40 10", &content);
    pdf.resources = format!("/Font << /T3 5 0 R >> /XObject << /M 7 0 R >> {res}");
    pdf.objects.push(
        b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
          /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
          /FirstChar 97 /LastChar 97 /Widths [1] /Resources << >> >>"
            .to_vec(),
    );
    pdf.objects.push(stream("", b"1 0 0 0 1 1 d1 0 0 1 1 re f"));
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true \
         /BitsPerComponent 1",
        &[0],
    ));
    pdf.objects.extend(extra.iter().cloned());
    pdf
}

/// Colour operators of a space: `/C` from the resources, or the Device operator `device`.
fn ops(space: Option<&str>, value: &str, device: &str) -> (String, String) {
    match space {
        Some(_) => (format!("/C cs {value} scn"), format!("/C CS {value} SCN")),
        None => (
            format!("{value} {device}"),
            format!("{value} {}", device.to_uppercase()),
        ),
    }
}

/// Paint page of a source: `space` — the array of `/C` (`None` — the Device space),
/// `default` — `/Default…` entry, `profiles` — objects 8, 9, …
fn source_page(
    space: Option<&str>,
    default: &str,
    value: &str,
    device: &str,
    profiles: &[Vec<u8>],
) -> Pdf {
    let (fill, stroke) = ops(space, value, device);
    let c = space.map(|s| format!("/C {s}")).unwrap_or_default();
    let res = format!("/ColorSpace << {c} {default} >>");
    paint_page(&fill, &stroke, &res, profiles)
}

/// `cmyk`: ICCBased `<CGATS>` and DeviceCMYK under `/DefaultCMYK` `<CGATS>` — `0 0 0 k` at
/// `KOnly` = DeviceCMYK `0 0 0 k` on P; at `Pure` only k = 1, the rest = `OFF`; off the axis
/// (`0.01 0 0 1`, `0.00002 0 0 1`: u = 1 at C) both = `OFF`.
#[test]
fn cmyk_equals_device_twin() {
    let profiles = [stream("/N 4", CGATS)];
    let sources = [
        (Some("[/ICCBased 8 0 R]"), ""),
        (None, "/DefaultCMYK [/ICCBased 8 0 R]"),
    ];
    let values = [
        "0 0 0 0",
        "0 0 0 0.2",
        "0 0 0 0.5",
        "0 0 0 0.99",
        "0 0 0 1",
        "0.01 0 0 1",
        "0.00002 0 0 1",
    ];
    for bits in BITS {
        for value in values {
            let twin = run(
                &source_page(None, "", value, "k", &profiles),
                &options(KeepBlack::OFF, bits),
            );
            let axis = value.starts_with("0 0 0 ");
            for (space, default) in sources {
                let pdf = source_page(space, default, value, "k", &profiles);
                let off = run(&pdf, &options(KeepBlack::OFF, bits));
                if value == "0 0 0 1" || value == "0 0 0 0.5" {
                    differ(&off, &twin, &format!("{space:?} {value} OFF ≠ twin"));
                }
                let what = format!("{space:?} {value} {bits:?}");
                let konly = run(&pdf, &options(cmyk(KeepCmyk::KOnly), bits));
                same(
                    &konly,
                    if axis { &twin } else { &off },
                    &format!("KOnly {what}"),
                );
                let pure = run(&pdf, &options(cmyk(KeepCmyk::Pure), bits));
                let want = if value == "0 0 0 1" { &twin } else { &off };
                same(&pure, want, &format!("Pure {what}"));
            }
        }
    }
}

/// `rgb: Pure`: `0 0 0 rg`, ICCBased sRGB and CalRGB `0 0 0` = DeviceCMYK `0 0 0 1`;
/// `0.001 0 0` = `OFF`.
#[test]
fn rgb_black_equals_device_twin() {
    let profiles = [stream("/N 3", SRGB)];
    let sources = [None, Some("[/ICCBased 8 0 R]"), Some(CALRGB)];
    for bits in BITS {
        let twin = run(
            &source_page(None, "", "0 0 0 1", "k", &profiles),
            &options(KeepBlack::OFF, bits),
        );
        for space in sources {
            let what = format!("{space:?} {bits:?}");
            let black = source_page(space, "", "0 0 0", "rg", &profiles);
            let off = run(&black, &options(KeepBlack::OFF, bits));
            differ(&off, &twin, &format!("{what} OFF ≠ twin"));
            same(
                &run(&black, &options(rgb(KeepRgb::Pure), bits)),
                &twin,
                &format!("black {what}"),
            );
            let near = source_page(space, "", "0.001 0 0", "rg", &profiles);
            same(
                &run(&near, &options(rgb(KeepRgb::Pure), bits)),
                &run(&near, &options(KeepBlack::OFF, bits)),
                &format!("0.001 {what}"),
            );
        }
    }
}

/// Grey sources of the checks: ICCBased sGrey and `<G>`, CalGray γ 1.0, DeviceGray under
/// `/DefaultGray` `<G>`. Objects 8 — sGrey, 9 — `<G>`.
fn gray_sources() -> [(Option<&'static str>, &'static str); 4] {
    [
        (Some("[/ICCBased 8 0 R]"), ""),
        (Some("[/ICCBased 9 0 R]"), ""),
        (Some(CALGRAY), ""),
        (None, "/DefaultGray [/ICCBased 9 0 R]"),
    ]
}

fn gray_profiles() -> Vec<Vec<u8>> {
    vec![stream("/N 1", GREY), stream("/N 1", &g_profile())]
}

/// `gray: Pure`: vector 0 = DeviceCMYK `0 0 0 1`; 0.5 = `OFF`.
#[test]
fn gray_pure_only_zero() {
    let profiles = gray_profiles();
    for bits in BITS {
        let twin = run(
            &source_page(None, "", "0 0 0 1", "k", &profiles),
            &options(KeepBlack::OFF, bits),
        );
        for (space, default) in gray_sources() {
            let what = format!("{space:?} {default} {bits:?}");
            let zero = source_page(space, default, "0", "g", &profiles);
            same(
                &run(&zero, &options(gray(KeepGray::Pure), bits)),
                &twin,
                &format!("0 {what}"),
            );
            let half = source_page(space, default, "0.5", "g", &profiles);
            same(
                &run(&half, &options(gray(KeepGray::Pure), bits)),
                &run(&half, &options(KeepBlack::OFF, bits)),
                &format!("0.5 {what}"),
            );
        }
    }
}

/// Grey pages of one source for `gray: KOnly`: vector g = 0…1 step 0.001, images 8 bit (256
/// values) and 16 bit (65 536), axial shading, Indexed base, alternate of a spot. Objects 8,
/// 9 — profiles, 10 — image or shading.
fn gray_kinds(space: Option<&str>, default: &str) -> Vec<(&'static str, Pdf)> {
    let profiles = gray_profiles();
    let array = space.unwrap_or("/DeviceGray");
    let res = |more: &str| {
        let c = space.map(|s| format!("/C {s}")).unwrap_or_default();
        format!("/ColorSpace << {c} {default} {more} >>")
    };
    let page = |media: &str, content: &str, more: &str, object: Option<Vec<u8>>| {
        let mut pdf = Pdf::new(media, content);
        pdf.resources = res(more);
        pdf.objects.push(stream("", b""));
        pdf.objects.push(stream("", b""));
        pdf.objects.push(stream("", b""));
        pdf.objects.extend(profiles.iter().cloned());
        pdf.objects.extend(object);
        pdf
    };
    let mut out = Vec::new();
    let mut vector = String::new();
    for i in 0..=1000 {
        let v = format!("{:.3}", f64::from(i) / 1000.0);
        let (fill, _) = ops(space, &v, "g");
        vector.push_str(&format!("{fill} {i} 0 1 1 re f\n"));
    }
    out.push(("vector", page("0 0 1001 1", &vector, "", None)));
    let image = |w: u32, h: u32, bpc: u32, data: Vec<u8>| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {array} \
                 /BitsPerComponent {bpc}"
            ),
            &data,
        )
    };
    let eight: Vec<u8> = (0..=255).collect();
    out.push((
        "image 8",
        page(
            "0 0 256 1",
            "q 256 0 0 1 0 0 cm /Im Do Q",
            "",
            Some(image(256, 1, 8, eight.clone())),
        ),
    ));
    let sixteen: Vec<u8> = (0..=u16::MAX).flat_map(|v| v.to_be_bytes()).collect();
    out.push((
        "image 16",
        page(
            "0 0 256 256",
            "q 256 0 0 256 0 0 cm /Im Do Q",
            "",
            Some(image(256, 256, 16, sixteen)),
        ),
    ));
    for pdf in out.iter_mut().skip(1) {
        pdf.1.resources.push_str(" /XObject << /Im 10 0 R >>");
    }
    let mut shading = page(
        "0 0 256 1",
        "/Sh sh",
        "",
        Some(
            format!(
                "<< /ShadingType 2 /ColorSpace {array} /Coords [0 0 256 0] /Extend [true true] \
                 /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>"
            )
            .into_bytes(),
        ),
    );
    shading.resources.push_str(" /Shading << /Sh 10 0 R >>");
    out.push(("shading", shading));
    let table: String = eight.iter().map(|b| format!("{b:02X}")).collect();
    let mut indexed = page(
        "0 0 256 1",
        "q 256 0 0 1 0 0 cm /Im Do Q",
        "",
        Some(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 256 /Height 1 \
                 /ColorSpace [/Indexed {array} 255 <{table}>] /BitsPerComponent 8"
            ),
            &eight,
        )),
    );
    indexed.resources.push_str(" /XObject << /Im 10 0 R >>");
    out.push(("Indexed", indexed));
    let mut spot = String::new();
    for i in 0..=10 {
        spot.push_str(&format!(
            "/S cs {:.1} scn {} 0 10 10 re f\n",
            f64::from(i) / 10.0,
            10 * i
        ));
    }
    out.push((
        "spot",
        page(
            "0 0 110 10",
            &spot,
            &format!(
                "/S [/Separation /Spot {array} << /FunctionType 2 /Domain [0 1] /C0 [0] \
                 /C1 [1] /N 1 >>]"
            ),
            None,
        ),
    ));
    out
}

fn spot_options(keep: KeepBlack, bits: Bits) -> Options {
    let mut options = options(keep, bits);
    options.unavailable = vec![b"Spot".to_vec()];
    options
}

/// `gray: KOnly`: every grey source on every kind = the DeviceGray twin at `OFF`, ±0; the
/// source at `OFF` differs from the twin (the check is not empty).
#[test]
fn gray_konly_equals_device_gray() {
    let twins = gray_kinds(None, "");
    for bits in BITS {
        let twins: Vec<Rendered> = twins
            .iter()
            .map(|(_, pdf)| run(pdf, &spot_options(KeepBlack::OFF, bits)))
            .collect();
        for (space, default) in gray_sources() {
            let mut any = false;
            for ((kind, pdf), twin) in gray_kinds(space, default).iter().zip(&twins) {
                let what = format!("{space:?} {default} {kind} {bits:?}");
                let got = run(pdf, &spot_options(gray(KeepGray::KOnly), bits));
                same(&got, twin, &what);
                any |= plates(&run(pdf, &spot_options(KeepBlack::OFF, bits))) != plates(twin);
            }
            assert!(
                any,
                "{space:?} {default} {bits:?}: OFF = twin on every kind"
            );
        }
    }
}

/// Images and shadings go as `OFF` at the own modes: RGB image (0, 0, 0), (1, 0, 0) at
/// `rgb: Pure`; ICCBased `<CGATS>` image with C = M = Y = 0 at `cmyk: Pure | KOnly`; axial
/// shading `<CGATS>` `0 0 0 1` → `0.5 0 0 1` at `KOnly`.
#[test]
fn images_and_shadings_are_off() {
    let image = |space: &str, data: &[u8]| {
        let mut pdf = Pdf::new("0 0 2 1", "q 2 0 0 1 0 0 cm /Im Do Q");
        pdf.resources = "/XObject << /Im 6 0 R >>".into();
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {space} \
                 /BitsPerComponent 8"
            ),
            data,
        ));
        pdf
    };
    let rgb_image = image("/DeviceRGB", &[0, 0, 0, 255, 0, 0]);
    let cmyk_image = image("[/ICCBased 5 0 R]", &[0, 0, 0, 255, 0, 0, 0, 128]);
    let mut shading = Pdf::new("0 0 72 10", "/Sh sh");
    shading.resources = "/Shading << /Sh 6 0 R >>".into();
    shading.objects.push(stream("/N 4", CGATS));
    shading.objects.push(
        b"<< /ShadingType 2 /ColorSpace [/ICCBased 5 0 R] /Coords [20 0 52 0] \
          /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 1] \
          /C1 [0.5 0 0 1] /N 1 >> >>"
            .to_vec(),
    );
    let cases = [
        (&rgb_image, rgb(KeepRgb::Pure)),
        (&cmyk_image, cmyk(KeepCmyk::Pure)),
        (&cmyk_image, cmyk(KeepCmyk::KOnly)),
        (&shading, cmyk(KeepCmyk::KOnly)),
    ];
    for bits in BITS {
        for (n, (pdf, keep)) in cases.iter().enumerate() {
            same(
                &run(pdf, &options(*keep, bits)),
                &run(pdf, &options(KeepBlack::OFF, bits)),
                &format!("case {n} {keep:?} {bits:?}"),
            );
        }
    }
}

/// Fill and image of one space on one page (Ch1/Rollback 13), both orders: the fill goes by the
/// rule (= its Device twin), the image as `OFF`. `cmyk: KOnly` — ICCBased `<CGATS>` `0 0 0 1`;
/// `rgb: Pure` — DeviceRGB `0 0 0`.
#[test]
fn fill_and_image_of_one_space() {
    let page = |space: &str, fill: &str, data: &[u8], image_first: bool| {
        let fill = format!("{fill} 0 0 1 1 re f\n");
        let image = "q 1 0 0 1 1 0 cm /Im Do Q\n";
        let content = if image_first {
            format!("{image}{fill}")
        } else {
            format!("{fill}{image}")
        };
        let mut pdf = Pdf::new("0 0 2 1", &content);
        pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >> /XObject << /Im 6 0 R >>".into();
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {space} \
                 /BitsPerComponent 8"
            ),
            data,
        ));
        pdf
    };
    let cases = [
        (
            cmyk(KeepCmyk::KOnly),
            "[/ICCBased 5 0 R]",
            "/C cs 0 0 0 1 scn",
            vec![0, 0, 0, 255],
        ),
        (rgb(KeepRgb::Pure), "/DeviceRGB", "0 0 0 rg", vec![0, 0, 0]),
    ];
    for bits in BITS {
        for (keep, space, fill, data) in &cases {
            for image_first in [false, true] {
                let what = format!("{keep:?} image first {image_first} {bits:?}");
                let pdf = page(space, fill, data, image_first);
                let twin = page(space, "0 0 0 1 k", data, image_first);
                let got = run(&pdf, &options(*keep, bits));
                same(&got, &run(&twin, &options(KeepBlack::OFF, bits)), &what);
                differ(&run(&pdf, &options(KeepBlack::OFF, bits)), &got, &what);
            }
        }
    }
}

/// Indexed and alternate go as `OFF` (repeated review, M2): Indexed over `<CGATS>` with the entry
/// (0, 0, 0, 1) and a spot with the alternate `<CGATS>` `0 0 0 1` (no plate of its own) at `cmyk:
/// Pure | KOnly`; Indexed over DeviceRGB with the entry (0, 0, 0) at `rgb: Pure`.
#[test]
fn indexed_and_alternate_are_off() {
    let mut pdf = Pdf::new(
        "0 0 30 10",
        "/I cs 0 scn 0 0 10 10 re f /S cs 1 scn 10 0 10 10 re f /R cs 0 scn 20 0 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /I [/Indexed [/ICCBased 5 0 R] 0 <000000FF>] \
                     /R [/Indexed /DeviceRGB 0 <000000>] \
                     /S [/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] \
                     /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>"
        .into();
    pdf.objects.push(stream("/N 4", CGATS));
    for bits in BITS {
        let off = run(&pdf, &spot_options(KeepBlack::OFF, bits));
        for keep in [
            cmyk(KeepCmyk::Pure),
            cmyk(KeepCmyk::KOnly),
            rgb(KeepRgb::Pure),
        ] {
            same(
                &run(&pdf, &spot_options(keep, bits)),
                &off,
                &format!("{keep:?} {bits:?}"),
            );
        }
    }
}

/// Cell of a `PaintType 2` pattern with the base ICCBased `<CGATS>` and `0 0 0 1` at
/// `cmyk: Pure` = the same cell with the base DeviceCMYK on P.
#[test]
fn uncolored_cell() {
    let page = |base: &str| {
        let mut pdf = Pdf::new("0 0 20 10", "/PC cs 0 0 0 1 /P scn 0 0 20 10 re f");
        pdf.resources = format!("/ColorSpace << /PC [/Pattern {base}] >> /Pattern << /P 6 0 R >>");
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 10 10] \
             /XStep 10 /YStep 10 /Resources << >>",
            b"0 0 10 10 re f",
        ));
        pdf
    };
    let icc = page("[/ICCBased 5 0 R]");
    for bits in BITS {
        let twin = run(&page("/DeviceCMYK"), &options(KeepBlack::OFF, bits));
        differ(&run(&icc, &options(KeepBlack::OFF, bits)), &twin, "OFF");
        same(
            &run(&icc, &options(cmyk(KeepCmyk::Pure), bits)),
            &twin,
            &format!("{bits:?}"),
        );
    }
}

/// Form with an isolated group `/CS cs` and `body`, on a page with `/BM /Multiply` (the
/// group is composed), objects from 5.
fn group_page(group_cs: &str, body: &str, res: &str, objects: Vec<Vec<u8>>, form: usize) -> Pdf {
    let mut pdf = Pdf::new("0 0 20 10", "/GS0 gs /F Do");
    pdf.resources =
        format!("/ExtGState << /GS0 << /BM /Multiply >> >> /XObject << /F {form} 0 R >>");
    pdf.objects = objects;
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 20 10] \
             /Group << /S /Transparency /I true /CS {group_cs} >> /Resources << {res} >>"
        ),
        body.as_bytes(),
    ));
    pdf
}

/// Groups (T4): CMYK group ≠ P (`<PSO>`) at `KOnly` = `OFF` of the page where the object is written
/// in the group's space as `0 0 0 k` (K only of the object survives the link into the group, not
/// the buffer → P); at `Pure` the `0 0 0 1` square as well, `0 0 0 0.5` = `OFF`.
#[test]
fn cmyk_group_not_output() {
    let objects = || vec![stream("/N 4", CGATS), stream("/N 4", PSO)];
    let body = "/C cs 0 0 0 1 scn 0 0 10 10 re f /C cs 0 0 0 0.5 scn 10 0 10 10 re f";
    let pdf = group_page(
        "[/ICCBased 6 0 R]",
        body,
        "/ColorSpace << /C [/ICCBased 5 0 R] >>",
        objects(),
        7,
    );
    let twin = group_page(
        "[/ICCBased 6 0 R]",
        body,
        "/ColorSpace << /C [/ICCBased 6 0 R] >>",
        objects(),
        7,
    );
    for bits in BITS {
        let off = run(&pdf, &options(KeepBlack::OFF, bits));
        let twin = run(&twin, &options(KeepBlack::OFF, bits));
        differ(&off, &twin, "OFF");
        same(
            &run(&pdf, &options(cmyk(KeepCmyk::KOnly), bits)),
            &twin,
            &format!("KOnly {bits:?}"),
        );
        let pure = run(&pdf, &options(cmyk(KeepCmyk::Pure), bits));
        same_in(&pure, &twin, Some((0, 10)), &format!("Pure 1 {bits:?}"));
        same_in(&pure, &off, Some((10, 20)), &format!("Pure 0.5 {bits:?}"));
    }
}

/// Groups at `gray: KOnly` (repeated review, S2): an ICC grey group (`<G>`) with DeviceCMYK `0.2
/// 0.4 0.6 0.1`, ICC sGrey `0.5` and ICC `<G>` `0.3` = the twin where the group `/CS` and the ICC
/// grey spaces are DeviceGray, at `OFF`; a `/DeviceRGB` group with ICC `<G>` `0.5` = the twin with
/// DeviceGray `0.5 g`.
#[test]
fn gray_groups() {
    let objects = || vec![stream("/N 1", GREY), stream("/N 1", &g_profile())];
    let body = "0.2 0.4 0.6 0.1 k 0 0 5 10 re f /A cs 0.5 sc 5 0 5 10 re f \
                /B cs 0.3 sc 10 0 10 10 re f";
    let icc = "/ColorSpace << /A [/ICCBased 5 0 R] /B [/ICCBased 6 0 R] >>";
    let device = "/ColorSpace << /A /DeviceGray /B /DeviceGray >>";
    let pdf = group_page("[/ICCBased 6 0 R]", body, icc, objects(), 7);
    let twin = group_page("/DeviceGray", body, device, objects(), 7);
    let rgb_body = "/B cs 0.5 sc 0 0 20 10 re f";
    let rgb_pdf = group_page("/DeviceRGB", rgb_body, icc, objects(), 7);
    let rgb_twin = group_page("/DeviceRGB", "0.5 g 0 0 20 10 re f", "", objects(), 7);
    for bits in BITS {
        for (pdf, twin, what) in [(&pdf, &twin, "grey group"), (&rgb_pdf, &rgb_twin, "RGB")] {
            let twin = run(twin, &options(KeepBlack::OFF, bits));
            differ(&run(pdf, &options(KeepBlack::OFF, bits)), &twin, what);
            same(
                &run(pdf, &options(gray(KeepGray::KOnly), bits)),
                &twin,
                &format!("{what} {bits:?}"),
            );
        }
    }
}

/// Page group `/CS /DeviceRGB` (with `/BM /Multiply`: composed) with `0 0 0 rg` and ICCBased
/// `<CGATS>` `0 0 0 1` inside: at `rgb: Pure` and `cmyk: KOnly` = `OFF` (destination not
/// CMYK); the group acts (`OFF` with it ≠ `OFF` without it).
#[test]
fn rgb_page_group_is_off() {
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "/GS0 gs 0 0 0 rg 0 0 10 10 re f /C cs 0 0 0 1 scn 10 0 10 10 re f",
    );
    pdf.resources =
        "/ColorSpace << /C [/ICCBased 5 0 R] >> /ExtGState << /GS0 << /BM /Multiply >> >>".into();
    pdf.objects.push(stream("/N 4", CGATS));
    for bits in BITS {
        let plain = run(&pdf, &options(KeepBlack::OFF, bits));
        let mut grouped = pdf.clone();
        grouped
            .page
            .push_str(" /Group << /S /Transparency /CS /DeviceRGB >>");
        let off = run(&grouped, &options(KeepBlack::OFF, bits));
        differ(&off, &plain, "page group");
        for keep in [rgb(KeepRgb::Pure), cmyk(KeepCmyk::KOnly)] {
            same(
                &run(&grouped, &options(keep, bits)),
                &off,
                &format!("{keep:?} {bits:?}"),
            );
        }
    }
}

/// Soft masks: a luminosity mask (group `/CS` DeviceGray and DeviceCMYK) with ICC grey and
/// ICC CMYK content; plates at every own mode = `OFF`.
#[test]
fn soft_mask_is_off() {
    for cs in ["/DeviceGray", "/DeviceCMYK"] {
        let mut pdf = Pdf::new("0 0 20 10", "/GS1 gs 0.2 0.3 0.4 0.5 k 0 0 20 10 re f");
        pdf.resources =
            "/ExtGState << /GS1 << /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >> >>".into();
        pdf.objects.push(stream("/N 1", &g_profile()));
        pdf.objects.push(stream("/N 4", CGATS));
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 20 10] \
                 /Group << /S /Transparency /I true /CS {cs} >> \
                 /Resources << /ColorSpace << /A [/ICCBased 5 0 R] /C [/ICCBased 6 0 R] >> >>"
            ),
            b"/A cs 0 sc 0 0 10 10 re f /C cs 0 0 0 1 scn 10 0 10 10 re f",
        ));
        for bits in BITS {
            let off = run(&pdf, &options(KeepBlack::OFF, bits));
            for keep in own() {
                same(
                    &run(&pdf, &options(keep, bits)),
                    &off,
                    &format!("{cs} {keep:?} {bits:?}"),
                );
            }
        }
    }
}

/// One isolated group `/CS <G>` (one stream object) inside a luminosity mask and outside it
/// on the same page, `gray: KOnly`: in the mask as `OFF`, outside as the DeviceGray twin.
/// Content DeviceCMYK: in a mask group it goes by the mask profiles, in a DeviceGray group by
/// ISO 32000-2 §10.4.2.3, so a group of the mask taken for DeviceGray shows.
#[test]
fn gray_group_in_and_out_of_mask() {
    let page = |outside: usize| {
        let mut pdf = Pdf::new(
            "0 0 20 10",
            "q /GS1 gs 0.2 0.3 0.4 0.5 k 0 0 10 10 re f Q q 1 0 0 1 10 0 cm /X Do Q",
        );
        pdf.resources = format!(
            "/ExtGState << /GS1 << /SMask << /Type /Mask /S /Luminosity /G 8 0 R >> >> >> \
             /XObject << /X {outside} 0 R >>"
        );
        pdf.objects.push(stream("/N 1", &g_profile()));
        for cs in ["[/ICCBased 5 0 R]", "/DeviceGray"] {
            pdf.objects.push(stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                     /Group << /S /Transparency /I true /CS {cs} >> \
                     /Resources << /ExtGState << /M << /BM /Multiply >> >> >>"
                ),
                b"/M gs 0.2 0.4 0.6 0.1 k 0 0 10 10 re f",
            ));
        }
        pdf.objects.push(stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
             /Group << /S /Transparency /I true /CS /DeviceGray >> \
             /Resources << /XObject << /X 6 0 R >> >>",
            b"/X Do",
        ));
        pdf
    };
    let pdf = page(6);
    let twin = page(7);
    for bits in BITS {
        let off = run(&pdf, &options(KeepBlack::OFF, bits));
        let twin = run(&twin, &options(KeepBlack::OFF, bits));
        same_in(&twin, &off, Some((0, 10)), "twin mask part = OFF");
        let got = run(&pdf, &options(gray(KeepGray::KOnly), bits));
        same(&got, &twin, &format!("{bits:?}"));
        differ(&off, &twin, "outside");
    }
}

/// `gray: KOnly` keeps the refusals of `OFF` (coordinator's ruling of 2026-12-06 on the Ch1b stop)
/// and reads a not processed profile as its fallback space (S1-50 C7; coordinator's ruling of
/// 2026-12-07 on the S1-50 catch-up stop, item 1). ICCBased N = 1 whose profile stream does not
/// decode — the S1-50 `sp.icc.bad` page of the stand (`icc.bad.decode`: `/N 1 /Alternate
/// /DeviceGray /Filter /FlateDecode`, the data not zlib) — and N = 1 with an RGB profile (sRGB), as
/// a fill and as the `/CS` of an isolated group. The fill with the bad profile is its `/Alternate`
/// (ISO 32000-2 §8.6.5.5, Table 65): it renders, at `OFF` as the DeviceGray twin at `OFF`, at
/// `gray: KOnly` as the twin at `gray: KOnly`. The other forms: the outcome at `gray: KOnly` (error
/// code or plates) = the outcome at `OFF`; at `OFF` the bad profile as a group `/CS` is its
/// `/Alternate` too (ISO 32000-2 8.6.5.5, Table 66; S1-263 P5, the coordinator's ruling on the
/// group space stop: the page as the group with `/CS /DeviceGray`), the RGB
/// profile renders as a group and, since S1-138 (D6; measure `s1138_spaces` `icc_n1rgb`: gs draws
/// by the profile), as a fill read with the profile's three components (the check is not empty).
/// With sGrey both forms render in both modes (the refusal is the profile's).
#[test]
fn gray_konly_bad_profile_as_fallback_or_refused() {
    let bad = stream(
        "/N 1 /Alternate /DeviceGray /Filter /FlateDecode",
        b"not a zlib stream",
    );
    let not_grey = stream("/N 1 /Alternate /DeviceGray", SRGB);
    let good = stream("/N 1 /Alternate /DeviceGray", GREY);
    let fill = |profile: &Vec<u8>| {
        let mut pdf = Pdf::new("0 0 10 10", "/C cs 0 sc 0 0 10 10 re f");
        pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >>".into();
        pdf.objects.push(profile.clone());
        pdf
    };
    let group = |profile: &Vec<u8>| {
        group_page(
            "[/ICCBased 5 0 R]",
            "0 g 0 0 20 10 re f",
            "",
            vec![profile.clone()],
            6,
        )
    };
    let outcome = |pdf: &Pdf, keep: KeepBlack, bits: Bits| {
        let doc = open(&pdf.bytes());
        let page = doc.page(1).unwrap().unwrap();
        render(&doc, &page, &options(keep, bits))
            .map(|rendered| plates(&rendered))
            .map_err(|e| e.code().to_string())
    };
    let konly = gray(KeepGray::KOnly);
    // The fallback twin of the bad-profile fill: its `/Alternate`.
    let twin = Pdf::new("0 0 10 10", "/DeviceGray cs 0 sc 0 0 10 10 re f");
    for bits in BITS {
        for (what, page) in [
            ("fill", &fill as &dyn Fn(&Vec<u8>) -> Pdf),
            ("group", &group),
        ] {
            for (profile, name) in [(&bad, "bad"), (&not_grey, "not grey")] {
                let pdf = page(profile);
                let off = outcome(&pdf, KeepBlack::OFF, bits);
                if name == "bad" && what == "fill" {
                    assert!(off.is_ok(), "{what} {name} {bits:?}: OFF {:?}", off.err());
                    for keep in [KeepBlack::OFF, konly] {
                        assert!(
                            outcome(&pdf, keep, bits) == outcome(&twin, keep, bits),
                            "{what} {name} {keep:?} {bits:?}: not the DeviceGray twin"
                        );
                    }
                    continue;
                }
                if name == "bad" {
                    // The group takes its `/Alternate` (S1-263 P5, Table 66): the page as the
                    // group with `/CS /DeviceGray`.
                    let twin = group_page("/DeviceGray", "0 g 0 0 20 10 re f", "", vec![], 5);
                    assert!(
                        off == outcome(&twin, KeepBlack::OFF, bits),
                        "{what} {name} {bits:?}: OFF {:?}, not the DeviceGray group",
                        off.as_ref().err()
                    );
                } else if what == "fill" {
                    // Refused before S1-138 (/N ≠ the profile's channels); drawn since (D6).
                    assert!(off.is_ok(), "{what} {name} {bits:?}: OFF {:?}", off.err());
                }
                assert!(
                    outcome(&pdf, konly, bits) == off,
                    "{what} {name} {bits:?}: KOnly {:?}, OFF {:?}",
                    outcome(&pdf, konly, bits).err(),
                    off.err()
                );
            }
            for keep in [KeepBlack::OFF, konly] {
                let got = outcome(&page(&good), keep, bits);
                assert!(got.is_ok(), "{what} sGrey {bits:?}: {:?}", got.err());
            }
        }
    }
}

/// Outcome of a page: the plates, or the error code.
fn outcome(pdf: &Pdf, keep: KeepBlack, bits: Bits) -> Result<Vec<Vec<u16>>, String> {
    let doc = open(&pdf.bytes());
    let page = doc.page(1).unwrap().unwrap();
    render(&doc, &page, &options(keep, bits))
        .map(|rendered| plates(&rendered))
        .map_err(|e| e.code().to_string())
}

/// `profile` with the tag `tag` renamed: the tag table starts at byte 128 with the tag count,
/// entries of 12 bytes begin with the signature (ICC.1:2010 §7.3.1, §7.3.2). The profile still
/// loads; a link that needs the tag is not built.
fn renamed(profile: &[u8], tag: &[u8; 4]) -> Vec<u8> {
    let mut out = profile.to_vec();
    let count = u32::from_be_bytes(out[128..132].try_into().unwrap()) as usize;
    let at = (0..count)
        .map(|index| 132 + 12 * index)
        .find(|&at| &out[at..at + 4] == tag)
        .unwrap();
    out[at..at + 4].copy_from_slice(b"zzzz");
    out
}

/// Own modes read an ICCBased whose link is not built as its fallback space (S1-50 C7, ISO 32000-2
/// §8.6.5.5, Table 65; coordinator's ruling of 2026-12-07 on the S1-50 catch-up stop, item 3 (a);
/// before C7 this was the link refusal of `OFF`, diff review Ch1b, D1). An ICCBased without
/// `/Alternate` whose colour tag is renamed (CGATS `A2B0`, sRGB `rTRC`, sGrey `kTRC`) painted with
/// the black of the mode is the Device space of its `/N`: at `OFF` it renders as the Device twin at
/// `OFF`, at the mode as the twin at the same mode.
#[test]
fn own_modes_unlinked_profile_as_fallback() {
    let cases = [
        (
            renamed(CGATS, b"A2B0"),
            4,
            "/DeviceCMYK",
            "0 0 0 1",
            vec![cmyk(KeepCmyk::Pure), cmyk(KeepCmyk::KOnly)],
        ),
        (
            renamed(SRGB, b"rTRC"),
            3,
            "/DeviceRGB",
            "0 0 0",
            vec![rgb(KeepRgb::Pure)],
        ),
        (
            renamed(GREY, b"kTRC"),
            1,
            "/DeviceGray",
            "0",
            vec![gray(KeepGray::Pure)],
        ),
    ];
    for bits in BITS {
        for (profile, n, device, value, modes) in &cases {
            let mut pdf = Pdf::new("0 0 10 10", &format!("/C cs {value} scn 0 0 10 10 re f"));
            pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >>".into();
            pdf.objects.push(stream(&format!("/N {n}"), profile));
            let twin = Pdf::new(
                "0 0 10 10",
                &format!("{device} cs {value} scn 0 0 10 10 re f"),
            );
            let off = outcome(&pdf, KeepBlack::OFF, bits);
            assert!(off.is_ok(), "N = {n} {bits:?}: OFF {:?}", off.err());
            assert!(
                off == outcome(&twin, KeepBlack::OFF, bits),
                "N = {n} {bits:?}: OFF is not the {device} twin"
            );
            for keep in modes {
                assert!(
                    outcome(&pdf, *keep, bits) == outcome(&twin, *keep, bits),
                    "N = {n} {keep:?} {bits:?}: not the {device} twin"
                );
            }
        }
    }
}

/// `gray: KOnly` keeps the CalGray readings of `OFF` (diff review Ch1b, D2–D4; S1-252 D2). A fill
/// in a CalGray with `/WhitePoint` or `/BlackPoint` not of three numbers is broken input (ISO
/// 32000-2 Table 62): in both modes the fill is not drawn, the page is (the plates of the page
/// without it), with a `pdf.content` note naming the table. A CalGray without `/WhitePoint` is read
/// with the D50 white (ICC.1:2010 §7.2.16) and a `pdf.gs_repair` note: in each mode the outcome of
/// `valid` (D50, `/Gamma` 1), which at `KOnly` is DeviceGray (`gray_konly_equals_device_gray`).
/// CalGray as the `/CS` of an isolated group is drawn by its profile (S1-252 P3f), a broken one is
/// left out (broken data, no fallback in the standard: S1-263 P5, the coordinator's ruling on the
/// group space stop; one `colour` record, the page drawn) in both modes, also nested in the group
/// of a luminosity mask. A
/// nested non-isolated CalGray group of the mask and the `/CS` of the mask's own group render at
/// `OFF` whatever the CalGray (measured, Ch1b diff review). Every page but the fill without
/// `/WhitePoint`: outcome at `KOnly` = outcome at `OFF`; the DeviceGray twins render.
#[test]
fn gray_konly_keeps_cal_gray_refused() {
    let valid = "[/CalGray << /WhitePoint [0.9642 1 0.8249] >>]";
    let no_white = "[/CalGray << /Gamma 1 >>]";
    let broken = [
        "[/CalGray << /WhitePoint [0.9642 1] >>]",
        "[/CalGray << /WhitePoint [0.9642 1 0.8249] /BlackPoint [0 0] >>]",
    ];
    let fill = |cs: &str| {
        let mut pdf = Pdf::new("0 0 10 10", "/C cs 0 sc 0 0 10 10 re f");
        pdf.resources = format!("/ColorSpace << /C {cs} >>");
        pdf
    };
    let group = |cs: &str| group_page(cs, "0 g 0 0 20 10 re f", "", vec![], 5);
    // Mask group 5 with `/CS outer` paints the nested group 6 (`/CS inner`, `/I` by `isolated`).
    let mask = |outer: &str, inner: &str, isolated: bool| {
        let mut pdf = Pdf::new("0 0 10 10", "/GS1 gs 0.2 0.3 0.4 0.5 k 0 0 10 10 re f");
        pdf.resources = "/ExtGState << /GS1 << /SMask << /Type /Mask /S /Luminosity \
                         /G 5 0 R >> >> >>"
            .into();
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency /I true /CS {outer} >> \
                 /Resources << /XObject << /X 6 0 R >> >>"
            ),
            b"0.8 g 0 0 10 10 re f /X Do",
        ));
        let i = if isolated { "/I true" } else { "" };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency {i} /CS {inner} >>"
            ),
            b"0.3 g 0 0 5 10 re f",
        ));
        pdf
    };
    let gray_cs = "/DeviceGray";
    let konly = gray(KeepGray::KOnly);
    let note = |rendered: &Rendered, code: &str, text: &str| {
        let notes = if code == "pdf.gs_repair" {
            &rendered.repairs
        } else {
            &rendered.warnings
        };
        notes
            .iter()
            .any(|w| w.code == code && w.text.contains(text))
    };
    for bits in BITS {
        let blank = outcome(&Pdf::new("0 0 10 10", ""), KeepBlack::OFF, bits);
        for keep in [KeepBlack::OFF, konly] {
            let what = format!("fill {no_white} {keep:?} {bits:?}");
            let got = run(&fill(no_white), &options(keep, bits));
            assert_eq!(
                plates(&got),
                plates(&run(&fill(valid), &options(keep, bits))),
                "{what}"
            );
            assert!(
                note(&got, "pdf.gs_repair", "CalGray without /WhitePoint"),
                "{what}: {:?}",
                got.repairs
            );
            for cs in broken {
                let what = format!("fill {cs} {keep:?} {bits:?}");
                let got = run(&fill(cs), &options(keep, bits));
                assert_eq!(Ok(plates(&got)), blank, "{what}");
                assert!(
                    note(&got, "pdf.content", "Tables 62, 63"),
                    "{what}: {:?}",
                    got.warnings
                );
            }
        }
        let mut pages = Vec::new();
        for cs in broken {
            pages.push((format!("fill {cs}"), fill(cs), Some(false)));
        }
        for cs in [no_white].into_iter().chain(broken).chain([valid]) {
            // S1-252 P3f: a CalGray group space is drawn; a broken one has no space, its group
            // left out (S1-263 P5: broken data, record `colour`).
            let left = broken.contains(&cs);
            pages.push((format!("group {cs}"), group(cs), Some(left)));
            let nested = mask(gray_cs, cs, true);
            pages.push((format!("mask, isolated {cs}"), nested, Some(left)));
            let nested = mask(gray_cs, cs, false);
            pages.push((format!("mask, non-isolated {cs}"), nested, Some(false)));
            pages.push((
                format!("mask group {cs}"),
                mask(cs, gray_cs, false),
                Some(false),
            ));
        }
        pages.push(("group twin".into(), group(gray_cs), Some(false)));
        for isolated in [true, false] {
            let twin = mask(gray_cs, gray_cs, isolated);
            pages.push((format!("mask twin {isolated}"), twin, Some(false)));
        }
        for (what, pdf, left) in &pages {
            let off = outcome(pdf, KeepBlack::OFF, bits);
            if let Some(left) = left {
                assert!(off.is_ok(), "{what} {bits:?}: OFF {:?}", off.as_ref().err());
                let rendered = run(pdf, &options(KeepBlack::OFF, bits));
                let records = (rendered.omitted.list.iter())
                    .filter(|record| {
                        record.kind == ifpdf_model::Painted::Form && record.reason == "colour"
                    })
                    .count();
                assert_eq!(records, usize::from(*left), "{what} {bits:?}");
            }
            // A drawn CalGray page group of the form is read as DeviceGray at `KOnly` (S1-54
            // Ch1b): its outcome is that of the DeviceGray twin group; every other page keeps the
            // outcome of `OFF`.
            let drawn_cal_group = what.starts_with("group [") && *left == Some(false);
            let expected = if drawn_cal_group {
                outcome(&group(gray_cs), konly, bits)
            } else {
                off
            };
            assert_eq!(outcome(pdf, konly, bits), expected, "{what} {bits:?}");
        }
    }
}

/// Overprint (decision 2): ICCBased `<CGATS>` `0 0 0 1` at `KOnly` under `/op true /OPM 1`
/// over cyan: C = M = Y = 0, K full (ICCBased stays a knockout, §8.6.7); at `OFF` the object
/// is composite — (184, 171, 151, 197) on 8 bits at BPC on (`measurements.md` §3, §7), cyan
/// does not show. DeviceCMYK `0 0 0 1 k` at P there: all plates = `OFF` (C from the cyan).
#[test]
fn overprint() {
    let mut pdf = Pdf::new(
        "0 0 20 10",
        "1 0 0 0 k 0 0 20 10 re f /OP gs /C cs 0 0 0 1 scn 0 0 10 10 re f \
         0 0 0 1 k 10 0 10 10 re f",
    );
    pdf.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >> \
                     /ExtGState << /OP << /op true /OP true /OPM 1 >> >>"
        .into();
    pdf.objects.push(stream("/N 4", CGATS));
    for bits in BITS {
        let off = run(&pdf, &options(KeepBlack::OFF, bits));
        let got = run(&pdf, &options(cmyk(KeepCmyk::KOnly), bits));
        let max = full(bits);
        assert_eq!(cmyk_at(&got, 5, 5), [0, 0, 0, max], "{bits:?}");
        if bits == Bits::Eight {
            let composite = cmyk_at(&off, 5, 5);
            let want = [184, 171, 151, 197];
            assert!(
                composite.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1),
                "OFF {composite:?}"
            );
        }
        same_in(&got, &off, Some((10, 20)), &format!("DeviceCMYK {bits:?}"));
        assert_eq!(cmyk_at(&off, 15, 5)[0], max, "cyan under DeviceCMYK");
    }
}

/// Absolute (decision 34): `cmyk`, `rgb`, `gray: Pure` = `OFF`; `gray: KOnly` = DeviceGray.
#[test]
fn absolute() {
    let ri = "/AbsoluteColorimetric ri ";
    let with_ri = |mut pdf: Pdf| {
        let mut content = ri.as_bytes().to_vec();
        content.extend_from_slice(&pdf.content);
        pdf.content = content;
        pdf
    };
    let cgats = [stream("/N 4", CGATS)];
    let gray_profiles = gray_profiles();
    let cases = [
        (
            cmyk(KeepCmyk::Pure),
            source_page(Some("[/ICCBased 8 0 R]"), "", "0 0 0 1", "k", &cgats),
        ),
        (
            cmyk(KeepCmyk::KOnly),
            source_page(Some("[/ICCBased 8 0 R]"), "", "0 0 0 0.5", "k", &cgats),
        ),
        (
            rgb(KeepRgb::Pure),
            source_page(None, "", "0 0 0", "rg", &cgats),
        ),
        (
            gray(KeepGray::Pure),
            source_page(Some("[/ICCBased 8 0 R]"), "", "0", "g", &gray_profiles),
        ),
    ];
    for bits in BITS {
        for (keep, pdf) in &cases {
            let pdf = with_ri(pdf.clone());
            same(
                &run(&pdf, &options(*keep, bits)),
                &run(&pdf, &options(KeepBlack::OFF, bits)),
                &format!("{keep:?} {bits:?}"),
            );
        }
        let twin = run(
            &with_ri(source_page(None, "", "0.3", "g", &gray_profiles)),
            &options(KeepBlack::OFF, bits),
        );
        for space in ["[/ICCBased 9 0 R]", CALGRAY] {
            let pdf = with_ri(source_page(Some(space), "", "0.3", "g", &gray_profiles));
            same(
                &run(&pdf, &options(gray(KeepGray::KOnly), bits)),
                &twin,
                &format!("KOnly {space} {bits:?}"),
            );
        }
    }
}

/// Ts1 (gs rule of ICC grey, `ColorKind::Gray`): ICCBased sGrey (= `gray` of the set) `0` at
/// Perceptual goes by the page grey link, `gray: Pure` there = DeviceCMYK `0 0 0 1`; at Relative
/// (grey curve) — as `OFF`.
#[test]
fn c1_icc_grey() {
    let profiles = gray_profiles();
    let page = |ri: &str, value: &str, device: &str, space: Option<&str>| {
        let mut pdf = source_page(space, "", value, device, &profiles);
        let mut content = format!("/{ri} ri ").into_bytes();
        content.extend_from_slice(&pdf.content);
        pdf.content = content;
        pdf
    };
    let c1 = |keep: KeepBlack, bits: Bits| {
        let mut options = options(keep, bits);
        options.color_gs = ColorGs::NONE.with(ColorKind::Gray);
        options
    };
    let sgrey = Some("[/ICCBased 8 0 R]");
    for bits in BITS {
        let pdf = page("Perceptual", "0", "g", sgrey);
        let twin = run(
            &page("Perceptual", "0 0 0 1", "k", None),
            &c1(KeepBlack::OFF, bits),
        );
        differ(
            &run(&pdf, &c1(KeepBlack::OFF, bits)),
            &twin,
            "Perceptual OFF",
        );
        same(
            &run(&pdf, &c1(gray(KeepGray::Pure), bits)),
            &twin,
            &format!("Perceptual {bits:?}"),
        );
        let pdf = page("RelativeColorimetric", "0", "g", sgrey);
        same(
            &run(&pdf, &c1(gray(KeepGray::Pure), bits)),
            &run(&pdf, &c1(KeepBlack::OFF, bits)),
            &format!("Relative {bits:?}"),
        );
    }
}

/// Determinism at the own modes: threads 1 and 18 byte for byte; a second process (this test
/// run again) gives the same hash of the plates.
#[test]
fn determinism() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    let cgats = [stream("/N 4", CGATS)];
    let pages = [
        source_page(Some("[/ICCBased 8 0 R]"), "", "0 0 0 1", "k", &cgats),
        source_page(None, "", "0 0 0", "rg", &cgats),
        source_page(Some(CALGRAY), "", "0", "g", &cgats),
    ];
    for keep in own() {
        for pdf in &pages {
            let mut options = options(keep, Bits::Sixteen);
            options.threads = 1;
            let one = plates(&run(pdf, &options));
            options.threads = 18;
            assert!(
                plates(&run(pdf, &options)) == one,
                "{keep:?}: threads 1 and 18"
            );
            one.hash(&mut hasher);
        }
    }
    let hash = format!("{:016x}", hasher.finish());
    if std::env::var_os("PDFE_KEEP_BLACK_OWN_CHILD").is_some() {
        println!("hash {hash}");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "determinism",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("PDFE_KEEP_BLACK_OWN_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("hash {hash}")),
        "another process: {stdout}"
    );
}

/// `gray: KOnly` replaces a grey profile that loads without building its link: an ICCBased N = 1
/// with sGrey whose `kTRC` is renamed. As a fill it is its fallback space, DeviceGray by `/N`
/// (S1-50 C7, ISO 32000-2 §8.6.5.5, Table 65; coordinator's ruling of 2026-12-07 on the S1-50
/// catch-up stop, item 2): at `OFF` it renders as the DeviceGray twin at `OFF`, at `gray: KOnly` as
/// the twin at `gray: KOnly`. As the `/CS` of an isolated group it takes DeviceGray by `/N` at
/// `OFF` too (ISO 32000-2 8.6.5.5, Table 66; S1-263 P5, the coordinator's ruling on the group space
/// stop): the DeviceGray twin at `OFF`; at `gray: KOnly` it renders as its DeviceGray twin at `OFF`
/// (coordinator's ruling of 2026-12-06 on the diff review of Ch1b, question 2, option (d)).
#[test]
fn gray_konly_replaces_unlinkable_grey_profile() {
    let profile = || vec![stream("/N 1", &renamed(GREY, b"kTRC"))];
    let mut fill = Pdf::new("0 0 10 10", "/C cs 0.5 sc 0 0 10 10 re f");
    fill.resources = "/ColorSpace << /C [/ICCBased 5 0 R] >>".into();
    fill.objects = profile();
    let fill_twin = Pdf::new("0 0 10 10", "0.5 g 0 0 10 10 re f");
    let body = "0.2 0.4 0.6 0.1 k 0 0 20 10 re f";
    let group = group_page("[/ICCBased 5 0 R]", body, "", profile(), 6);
    let group_twin = group_page("/DeviceGray", body, "", profile(), 6);
    for bits in BITS {
        for (what, pdf, twin) in [("fill", &fill, &fill_twin), ("group", &group, &group_twin)] {
            let off = outcome(pdf, KeepBlack::OFF, bits);
            let konly_twin = outcome(twin, gray(KeepGray::KOnly), bits);
            let twin = outcome(twin, KeepBlack::OFF, bits);
            if what == "fill" {
                assert!(
                    off == twin,
                    "{what} {bits:?}: OFF is not the DeviceGray twin"
                );
                assert!(
                    outcome(pdf, gray(KeepGray::KOnly), bits) == konly_twin,
                    "{what} {bits:?}: KOnly is not KOnly on the twin"
                );
            } else {
                // DeviceGray by `/N` (S1-263 P5, Table 66): the DeviceGray twin.
                assert!(
                    off == twin,
                    "{what} {bits:?}: OFF is not the DeviceGray twin"
                );
            }
            assert!(twin.is_ok(), "{what} {bits:?}: twin {:?}", twin.err());
            assert_eq!(
                outcome(pdf, gray(KeepGray::KOnly), bits),
                twin,
                "{what} {bits:?}: KOnly"
            );
        }
    }
}
