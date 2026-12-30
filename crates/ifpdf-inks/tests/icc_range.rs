//! The `/Range` of an ICCBased alternate in the ink conversion, read as the render reads it (ISO
//! 32000-2 8.6.5.5, Table 65). The relation: output = input on a device without the inks, over the
//! forms a file can give the `/Range` and over the kinds of space that take the numbers: an RGB
//! profile, a Lab profile, the `/Alternate` of a profile that does not open.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use support::*;

const SRGB: &[u8] = include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sRGB.icc");

/// An ICC v2 profile with Lab data and PCS (class `spac`): `wtpt` D50 and an identity lut16 `A2B0`
/// of grid 2 (ICC.1:2001-04 6.5.7; as `image_kinds.rs` of `ifpdf-render`).
fn lab_profile() -> Vec<u8> {
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut wtpt = b"XYZ \0\0\0\0".to_vec();
    wtpt.extend([0.9642, 1.0, 0.8249].iter().flat_map(|&v| s15(v)));
    let mut lut = b"mft2\0\0\0\0\x03\x03\x02\0".to_vec();
    for k in 0..9 {
        lut.extend(s15(if k % 4 == 0 { 1.0 } else { 0.0 }));
    }
    lut.extend([0, 2, 0, 2]);
    let ends = [0u8, 0, 0xff, 0xff].repeat(3);
    lut.extend(&ends);
    for i in 0..8u32 {
        for k in [2, 1, 0] {
            lut.extend(if i >> k & 1 == 1 { [0xff; 2] } else { [0; 2] });
        }
    }
    lut.extend(&ends);
    let (mut table, mut body) = (Vec::new(), Vec::new());
    for (sig, data) in [(b"wtpt", &wtpt), (b"A2B0", &lut)] {
        table.extend(sig);
        table.extend((156 + body.len() as u32).to_be_bytes());
        table.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let mut out = vec![0u8; 128];
    out[8..12].copy_from_slice(&[2, 0x40, 0, 0]);
    for (at, sig) in [(12, b"spac"), (16, b"Lab "), (20, b"Lab "), (36, b"acsp")] {
        out[at..at + 4].copy_from_slice(sig);
    }
    out[68..80].copy_from_slice(&wtpt[8..]);
    out.extend(2u32.to_be_bytes());
    out.extend(&table);
    out.extend(&body);
    let size = (out.len() as u32).to_be_bytes();
    out[..4].copy_from_slice(&size);
    out
}

/// The kinds of object that take a colour from the converted ink.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Separation,
    Indexed,
    DeviceN,
    Shading,
}

const IMAGES: &[Kind] = &[Kind::Separation, Kind::Indexed, Kind::DeviceN];
const ALL: &[Kind] = &[
    Kind::Separation,
    Kind::Indexed,
    Kind::DeviceN,
    Kind::Shading,
];

/// The alternate of the inks X and Y, and the profile stream 41: its keys and data.
struct Alternate<'a> {
    space: &'a str,
    keys: String,
    profile: &'a [u8],
}

/// A page with the object of `kind` over the inks X and Y: X at tint t is t·(r, g, b), the
/// DeviceN `[/X /Y]` is (x·r, y·g, x·b).
fn page(kind: Kind, alternate: &Alternate<'_>, [r, g, b]: [f32; 3]) -> Vec<u8> {
    let space = alternate.space;
    let x = format!(
        "[/Separation /X {space} <</FunctionType 2 /Domain [0 1] /C0 [0 0 0] \
         /C1 [{r} {g} {b}] /N 1>>]"
    );
    let image = |space: &str, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space}"
            ),
            data,
        )
    };
    let object = match kind {
        Kind::Separation => image(&x, &[0, 51, 102, 128, 200, 255]),
        Kind::Indexed => image(
            &format!("[/Indexed {x} 5 <00336680C8FF>]"),
            &[0, 1, 2, 3, 4, 5],
        ),
        Kind::DeviceN => image(
            &format!("[/DeviceN [/X /Y] {space} 40 0 R]"),
            &[0, 0, 51, 255, 102, 128, 128, 51, 200, 30, 255, 255],
        ),
        Kind::Shading => format!(
            "<</ShadingType 2 /ColorSpace {x} /Coords [0 0 480 0] \
             /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>"
        )
        .into_bytes(),
    };
    let draw: &[u8] = match kind {
        Kind::Shading => b"/Sh sh",
        _ => b"480 0 0 10 0 0 cm /Im Do",
    };
    let page = Page::new(draw, "<</XObject <</Im 30 0 R>> /Shading <</Sh 30 0 R>>>>")
        .extra(" /MediaBox [0 0 480 10]");
    let function = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [-300 300 -300 300 -300 300]",
        format!("{{ exch dup {r} mul 3 1 roll {b} mul exch {g} mul exch }}").as_bytes(),
    );
    Doc::new(vec![page])
        .obj(30, &object)
        .obj(40, &function)
        .obj(
            41,
            &stream(&format!("/N 3 {}", alternate.keys), alternate.profile),
        )
        .obj(42, b"[0 .5 0 .5 0 .5]")
        .obj(43, b"0.5")
        .obj(44, b"20")
        .bytes()
}

/// The largest difference of a plate sample between the converted page and the source on a device
/// without the inks.
fn worst(input: &[u8]) -> u8 {
    let ticket = Ticket {
        convert: Some(Convert {
            inks: vec!["X".into(), "Y".into()],
            ..Default::default()
        }),
    };
    let output = edit(input, &ticket).expect("conversion").bytes;
    let got = plates(&output).concat();
    let mut want = plates_device(input, &["X", "Y"]).concat();
    want.retain(|(name, _)| got.iter().any(|(kept, _)| kept == name));
    assert_eq!((got.len(), want.len()), (4, 4));
    let samples = |plates: Vec<(String, Vec<u8>)>| plates.into_iter().flat_map(|plate| plate.1);
    let pairs = samples(got).zip(samples(want));
    pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
}

/// Every row over `kinds`: an image within 1, within 2 in Lab numbers, whose byte is a wider step,
/// and over CalRGB, what one has there without a `/Range`;
/// a shading within 5, what one over the space without a `/Range` has, by the bands it is painted
/// in.
fn check(alternate: &Alternate<'_>, kinds: &[Kind], full: [f32; 3]) {
    for &kind in kinds {
        let worst = worst(&page(kind, alternate, full));
        let most = match kind {
            Kind::Shading => 5,
            _ if full == LAB || alternate.keys.contains("CalRGB") => 2,
            _ => 1,
        };
        let Alternate { space, keys, .. } = alternate;
        assert!(worst <= most, "{kind:?} over {space} {keys}: {worst}");
    }
}

const ICC: &str = "[/ICCBased 41 0 R]";
const RGB: [f32; 3] = [0.4, 0.8, 0.2];
const LAB: [f32; 3] = [60.0, 40.0, -30.0];

/// Over an RGB profile: a `/Range` narrower than [0 1] and the default; by reference, whole and by
/// number; wider, empty, too long; one that is not 2·N numbers, so absent.
#[test]
fn over_an_rgb_profile() {
    for keys in [
        "",
        "/Range [0 1 0 1 0 1]",
        "/Range [0 .5 0 .5 0 .5]",
        "/Range 42 0 R",
        "/Range [0 43 0 R 0 43 0 R 0 43 0 R]",
        "/Range [0 255 0 255 0 255]",
        "/Range [-1 1 .5 .5 2 3]",
        "/Range [0 .5 0 .5 0 .5 0 .5]",
        "/Range [0 .5 0 .5]",
        "/Range [0 .5 0 /A 0 .5]",
    ] {
        let alternate = Alternate {
            space: ICC,
            keys: keys.into(),
            profile: SRGB,
        };
        check(&alternate, ALL, RGB);
    }
}

/// A pair with the minimum over the maximum does not panic, and is clamped to in the order of the
/// render: over an RGB profile, and in a Lab space. There without a shading: one painted straight
/// in such a space is clamped twice and differs from a fill in it.
#[test]
fn reversed_pairs() {
    for keys in ["/Range [1 0 0 1 0 1]", "/Range [.1 .3 .7 .3 .15 .1]"] {
        let alternate = Alternate {
            space: ICC,
            keys: keys.into(),
            profile: SRGB,
        };
        check(&alternate, ALL, RGB);
    }
    for (range, kinds) in [
        ("[20 -20 -20 20]", IMAGES),
        ("[-20 44 0 R -20 44 0 R]", ALL),
    ] {
        let space = format!("[/Lab <</WhitePoint [0.9642 1 0.8249] /Range {range}>>]");
        let alternate = Alternate {
            space: &space,
            keys: String::new(),
            profile: SRGB,
        };
        check(&alternate, kinds, LAB);
    }
}

/// Over a Lab profile its own range stands, whatever the `/Range`.
#[test]
fn over_a_lab_profile() {
    let profile = lab_profile();
    for keys in [
        "",
        "/Range [0 100 -128 127 -128 127]",
        "/Range [0 1 0 1 0 1]",
        "/Range [0 100 20 -20 -20 20]",
    ] {
        let alternate = Alternate {
            space: ICC,
            keys: keys.into(),
            profile: &profile,
        };
        check(&alternate, ALL, LAB);
    }
}

/// Over a profile that does not open: the Device space by `/N`, a CalRGB `/Alternate`, by whose
/// `/Range` the render reads samples, and a Lab `/Alternate`, of the white D50 and D65. The rows
/// without a shading: one painted straight in such a space differs from a fill in it.
///
#[test]
fn over_a_profile_not_processed() {
    let lab = "/Alternate [/Lab <</WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100]>>]";
    let d65 = "/Alternate [/Lab <</WhitePoint [0.9505 1 1.089] /Range [20 -20 -20 20]>>]";
    let cal = "/Alternate [/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2]>>]";
    for (keys, kinds, full) in [
        (cal.into(), IMAGES, RGB),
        (format!("/Range [0 2 0 2 0 2] {cal}"), IMAGES, RGB),
        (format!("/Range [-1 1 -1 1 -1 1] {cal}"), IMAGES, RGB),
        (format!("/Range [0 255 0 255 0 255] {cal}"), IMAGES, RGB),
        (format!("/Range [1 0 1 0 1 0] {cal}"), IMAGES, RGB),
        (
            format!("/Range [0 100 -100 100 -100 100] {d65}"),
            IMAGES,
            LAB,
        ),
        (lab.into(), IMAGES, LAB),
        ("/Range [0 .5 0 .5 0 .5]".into(), ALL, RGB),
        ("/Range [0 255 0 255 0 255]".into(), ALL, RGB),
        ("/Range [1 0 0 1 0 1]".into(), IMAGES, RGB),
        (
            format!("/Range [0 100 -100 100 -100 100] {lab}"),
            IMAGES,
            LAB,
        ),
        (format!("/Range [0 50 -20 20 -20 20] {lab}"), IMAGES, LAB),
        (format!("/Range [0 100 20 -20 -20 20] {lab}"), IMAGES, LAB),
    ] {
        let alternate = Alternate {
            space: ICC,
            keys,
            profile: b"not a profile",
        };
        check(&alternate, kinds, full);
    }
    // An RGB header does not make a profile open: of version 5 it does not, and the Lab `/Alternate`
    // stands in; whole it does, and the numbers are on [0 1].
    let mut fifth = SRGB.to_vec();
    fifth[8] = 5;
    for (profile, full) in [(&fifth[..], LAB), (SRGB, RGB)] {
        let alternate = Alternate {
            space: ICC,
            keys: lab.into(),
            profile,
        };
        check(&alternate, IMAGES, full);
    }
    // The header alone, which says Lab: the render reads an image without `/Decode` by the Lab range,
    // though a Device space stands in.
    let cut = &lab_profile()[..100];
    for (keys, full) in [
        ("", RGB),
        (
            "/Range [0 100 0 100 0 100] /Alternate /DeviceRGB",
            [0.6, 0.2, 0.6],
        ),
    ] {
        let alternate = Alternate {
            space: ICC,
            keys: keys.into(),
            profile: cut,
        };
        check(&alternate, IMAGES, full);
    }
}

/// The output profile with a `/Range`: the space becomes DeviceCMYK, so every writer of numbers
/// clamps them itself. X at tint t is t·(.4, .8, .2, .9). The reversed pair, which a function
/// cannot have as its `/Range`, over a fill and a shading.
#[test]
fn over_the_output_profile() {
    let sampled = String::from_utf8_lossy(&stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [3] /BitsPerSample 8 \
         /Filter /ASCIIHexDecode",
        b"00C8FF>",
    ))
    .into_owned();
    let x = "[/Separation /X [/ICCBased 41 0 R] <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [.4 .8 .2 .9] /N 1>>]";
    let image = |space: &str, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space}"
            ),
            data,
        )
    };
    let axial = |function: &str| {
        format!("<</ShadingType 2 /ColorSpace {x} /Coords [0 0 480 0] /Function {function}>>")
            .into_bytes()
    };
    let steps = "0 0 160 10 re f .5 scn 160 0 160 10 re f 1 scn 320 0 160 10 re f";
    let draw = "480 0 0 10 0 0 cm /Im Do";
    let corners = [
        (0, 0, 0),
        (255, 0, 255),
        (0, 255, 0),
        (255, 0, 255),
        (0, 255, 0),
        (255, 255, 255),
    ];
    let mesh: Vec<u8> = corners.iter().flat_map(|&(x, y, t)| [0, x, y, t]).collect();
    let fill = ("fill", format!("/X cs .2 scn {steps}"), vec![]);
    let shading = (
        "shading, a program",
        "/Sh sh".to_owned(),
        axial("<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>"),
    );
    let half = vec![
        fill.clone(),
        shading.clone(),
        (
            "Separation image",
            draw.to_owned(),
            image(x, &[0, 51, 102, 128, 200, 255]),
        ),
        (
            "DeviceN image",
            draw.to_owned(),
            image(
                "[/DeviceN [/X /Y] [/ICCBased 41 0 R] 40 0 R]",
                &[0, 0, 51, 255, 102, 128, 128, 51, 200, 30, 255, 255],
            ),
        ),
        (
            "Indexed",
            draw.to_owned(),
            image(
                &format!("[/Indexed {x} 5 <00336680C8FF>]"),
                &[0, 1, 2, 3, 4, 5],
            ),
        ),
        (
            "inline image",
            "480 0 0 10 0 0 cm BI /W 6 /H 1 /BPC 8 /CS /X /F /AHx ID 00336680C8FF> EI".to_owned(),
            vec![],
        ),
        ("shading, samples", "/Sh sh".to_owned(), axial("45 0 R")),
        (
            "mesh without a function",
            "/Sh sh".to_owned(),
            stream(
                &format!(
                    "/ShadingType 4 /ColorSpace {x} /BitsPerCoordinate 8 /BitsPerComponent 8 \
                     /BitsPerFlag 8 /Decode [0 480 0 10 0 1]"
                ),
                &mesh,
            ),
        ),
        (
            "inherited colour",
            "/X cs .2 scn /Fm Do".to_owned(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 480 10]",
                steps.as_bytes(),
            ),
        ),
    ];
    for (range, rows) in [
        ("[0 .5 0 .5 0 .5 0 .5]", half),
        ("[1 0 0 1 0 1 0 1]", vec![fill, shading]),
    ] {
        for (row, content, object) in rows {
            let page = Page::new(
                content.as_bytes(),
                &format!(
                    "<</ColorSpace <</X {x}>> /XObject <</Im 30 0 R /Fm 30 0 R>> \
                     /Shading <</Sh 30 0 R>>>>"
                ),
            )
            .extra(" /MediaBox [0 0 480 10]");
            let mut doc = Doc::new(vec![page])
                .obj(
                    40,
                    &stream(
                        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                        b"{ exch dup .4 mul exch .8 mul 3 -1 roll dup .2 mul exch .9 mul }",
                    ),
                )
                .obj(
                    41,
                    &stream(
                        &format!("/N 4 /Range {range}"),
                        ifpdf_color::builtin_cmyk_profile(),
                    ),
                )
                .obj(45, sampled.as_bytes());
            if !object.is_empty() {
                doc = doc.obj(30, &object);
            }
            let worst = worst(&doc.bytes());
            let shaded = row.contains("shading") || row.contains("mesh");
            let most = if shaded { 5 } else { 1 };
            assert!(worst <= most, "{row}, /Range {range}: {worst}");
        }
    }
}
