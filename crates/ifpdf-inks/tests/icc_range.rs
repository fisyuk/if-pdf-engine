//! The `/Range` of an ICCBased alternate in the ink conversion, read as the render reads it (ISO
//! 32000-2 8.6.5.5, Table 65). The relation: output = input on a device without the inks, over the
//! forms a file can give the `/Range` and over the kinds of space that take the numbers: an RGB
//! profile, a Lab profile, the `/Alternate` of a profile that does not open.
//!
//! The colour of the alternate goes to DeviceCMYK, by the state it is painted in (ISO 32000-2,
//! 8.6.6.4 and 8.6.5.8). The same relation, over the alternates, the writers of colours and the
//! places. The tests of the `/Range` of a kept alternate paint their object under two intents, for
//! which one definition has no numbers.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use support::*;

const SRGB: &[u8] = include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sRGB.icc");
const UNCOATED: &[u8] =
    include_bytes!("../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
const GRAY: &[u8] = include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sGrey-v4.icc");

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

const KINDS: [Kind; 4] = [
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

/// A page with the object of `kind` over the inks X and Y, painted twice, the second time under
/// another intent and beside the page, whose colours have other bounds: X at tint t is t·(r, g, b),
/// the DeviceN `[/X /Y]` is (x·r, y·g, x·b).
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
    let draw = match kind {
        Kind::Shading => "0 0 480 10 re W n /Sh sh",
        _ => "480 0 0 10 0 0 cm /Im Do",
    };
    let draw = format!("q {draw} Q 1 0 0 1 0 10 cm /Perceptual ri {draw}");
    let resources = "<</XObject <</Im 30 0 R>> /Shading <</Sh 30 0 R>>>>";
    let page = Page::new(draw.as_bytes(), resources).extra(" /MediaBox [0 0 480 10]");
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
    converted(input).0
}

/// [`worst`] and the conversion.
fn converted(input: &[u8]) -> (u8, Edited) {
    let ticket = Ticket {
        convert: Some(Convert {
            inks: vec!["X".into(), "Y".into()],
            ..Default::default()
        }),
    };
    let output = edit(input, &ticket).expect("conversion");
    (difference(input, &output.bytes), output)
}

/// The largest difference of a plate sample between `output` and `input` on a device without the
/// inks.
fn difference(input: &[u8], output: &[u8]) -> u8 {
    apart(plates(output), plates_device(input, &["X", "Y"]))
}

/// The largest difference between the plates `got` of a page and those of `want` of the same name.
fn apart(got: Vec<Vec<(String, Vec<u8>)>>, want: Vec<Vec<(String, Vec<u8>)>>) -> u8 {
    let (got, mut want) = (got.concat(), want.concat());
    want.retain(|(name, _)| got.iter().any(|(kept, _)| kept == name));
    assert_eq!((got.len(), want.len()), (4, 4));
    let samples = |plates: Vec<(String, Vec<u8>)>| plates.into_iter().flat_map(|plate| plate.1);
    let pairs = samples(got).zip(samples(want));
    pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
}

/// The conversion left the alternate, of the family `family`, and says so; or it is DeviceCMYK, of
/// which nothing is said.
fn assert_space(output: &Edited, family: &str, kept: bool, row: &str) {
    let hits = find(&output.bytes, family.as_bytes(), &[]).hits;
    let warned = codes(&output.applied).contains(&"inks.convert_not_cmyk");
    assert_eq!((hits > 0, warned), (kept, kept), "{row}: {family}");
}

/// Every kind of page, whose space stays the alternate: an image within 1, within 2 in Lab
/// numbers, whose byte is a wider step, and over CalRGB, what one has there without a `/Range`; a
/// shading within 5, what one over the space without a `/Range` has, by the bands it is painted in.
fn check(alternate: &Alternate<'_>, full: [f32; 3]) {
    for kind in KINDS {
        let (worst, output) = converted(&page(kind, alternate, full));
        let most = match kind {
            Kind::Shading => 5,
            _ if full == LAB || alternate.keys.contains("CalRGB") => 2,
            _ => 1,
        };
        let Alternate { space, keys, .. } = alternate;
        let family = if *space == ICC { "ICCBased" } else { "Lab" };
        assert_space(
            &output,
            family,
            true,
            &format!("{kind:?} over {space} {keys}"),
        );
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
        check(&alternate, RGB);
    }
}

/// A pair with the minimum over the maximum does not panic, and is clamped to in the order of the
/// render: over an RGB profile, and in a Lab space.
#[test]
fn reversed_pairs() {
    for keys in ["/Range [1 0 0 1 0 1]", "/Range [.1 .3 .7 .3 .15 .1]"] {
        let alternate = Alternate {
            space: ICC,
            keys: keys.into(),
            profile: SRGB,
        };
        check(&alternate, RGB);
    }
    for range in ["[20 -20 -20 20]", "[-20 44 0 R -20 44 0 R]"] {
        let space = format!("[/Lab <</WhitePoint [0.9642 1 0.8249] /Range {range}>>]");
        let alternate = Alternate {
            space: &space,
            keys: String::new(),
            profile: SRGB,
        };
        check(&alternate, LAB);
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
        check(&alternate, LAB);
    }
}

/// Over a profile that does not open: the Device space by `/N`, a CalRGB `/Alternate`, by whose
/// `/Range` the render reads samples, and a Lab `/Alternate`, of the white D50 and D65.
#[test]
fn over_a_profile_not_processed() {
    let lab = "/Alternate [/Lab <</WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100]>>]";
    let d65 = "/Alternate [/Lab <</WhitePoint [0.9505 1 1.089] /Range [20 -20 -20 20]>>]";
    let cal = "/Alternate [/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2]>>]";
    for (keys, full) in [
        (cal.into(), RGB),
        (format!("/Range [0 2 0 2 0 2] {cal}"), RGB),
        (format!("/Range [-1 1 -1 1 -1 1] {cal}"), RGB),
        (format!("/Range [0 255 0 255 0 255] {cal}"), RGB),
        (format!("/Range [1 0 1 0 1 0] {cal}"), RGB),
        (format!("/Range [0 100 -100 100 -100 100] {d65}"), LAB),
        (lab.into(), LAB),
        ("/Range [0 .5 0 .5 0 .5]".into(), RGB),
        ("/Range [0 255 0 255 0 255]".into(), RGB),
        ("/Range [1 0 0 1 0 1]".into(), RGB),
        (format!("/Range [0 100 -100 100 -100 100] {lab}"), LAB),
        (format!("/Range [0 50 -20 20 -20 20] {lab}"), LAB),
        (format!("/Range [0 100 20 -20 -20 20] {lab}"), LAB),
    ] {
        let alternate = Alternate {
            space: ICC,
            keys,
            profile: b"not a profile",
        };
        check(&alternate, full);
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
        check(&alternate, full);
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
        check(&alternate, full);
    }
}

/// The kinds of object that are painted with the ink X, or the ink Y beside it, of the alternate
/// `alternate`, where X at the tint t goes from `c0` to `c1`: the name, the content of the page, the
/// object 30. Object 40 is the function of the DeviceN, 45 one of samples.
fn kinds(alternate: &str, c0: &str, c1: &str) -> Vec<(&'static str, String, Vec<u8>)> {
    let x = separation(alternate, c0, c1);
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
    vec![
        fill,
        shading,
        (
            "Separation image",
            draw.to_owned(),
            image(&x, &[0, 51, 102, 128, 200, 255]),
        ),
        (
            "DeviceN image",
            draw.to_owned(),
            image(
                &format!("[/DeviceN [/X /Y] {alternate} 40 0 R]"),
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
    ]
}

/// The Separation X over `alternate`, from `c0` to `c1`.
fn separation(alternate: &str, c0: &str, c1: &str) -> String {
    format!(
        "[/Separation /X {alternate} <</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1>>]"
    )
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
    let x = separation(ICC, "0 0 0 0", ".4 .8 .2 .9");
    let half = kinds(ICC, "0 0 0 0", ".4 .8 .2 .9");
    let reversed = half.iter().take(2).cloned().collect();
    for (range, rows) in [
        ("[0 .5 0 .5 0 .5 0 .5]", half),
        ("[1 0 0 1 0 1 0 1]", reversed),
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

/// A page of 480 × 10 with `content`, X as `x` and the object 30; `spaces`: more colour spaces of the
/// resources. Object 40 is the function of the DeviceN over a space of three components, 41 the
/// profile stream `profile` with the keys `keys`.
fn place(
    content: &str,
    (x, spaces): (&str, &str),
    object: &[u8],
    (keys, profile): (&str, &[u8]),
) -> Doc {
    let page = Page::new(
        content.as_bytes(),
        &format!(
            "<</ColorSpace <</X {x} {spaces}>> /XObject <</Im 30 0 R /Fm 30 0 R>> \
             /Shading <</Sh 30 0 R>> /Pattern <</P 30 0 R>> \
             /ExtGState <</On <</UseBlackPtComp /ON>> \
             /Mask <</SMask <</S /Luminosity /G 30 0 R>>>>>> /Properties <</Oc 50 0 R>>>>"
        ),
    )
    .extra(" /MediaBox [0 0 480 10] /OutputIntents 62 0 R");
    let object: &[u8] = if object.is_empty() { b"<<>>" } else { object };
    Doc::new(vec![page])
        .catalog("/OCProperties <</OCGs [50 0 R] /D <</OFF [50 0 R]>>>>")
        .obj(30, object)
        .obj(
            40,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 100 -100 100 -100 100]",
                b"{ 2 copy add 40 mul 100 exch sub 3 1 roll 60 mul exch 50 mul }",
            ),
        )
        .obj(41, &stream(keys, profile))
        .obj(50, b"<</Type /OCG /Name (Layer)>>")
}

const LAB_60: &str = "[/Lab <</WhitePoint [0.9642 1 0.8249] /Range [-60 60 -60 60]>>]";
const FILL: &str = "/X cs 1 scn 0 0 240 10 re f .5 scn 240 0 240 10 re f";

/// A fill over each alternate the step converts from, whose family only chooses the numbers of
/// the colour conversion. One value of Lab is past its `/Range`.
#[test]
fn alternates_become_cmyk() {
    let (white, icc) = ("/WhitePoint [0.9505 1 1.089]", ("/N 3", SRGB));
    let gamma = format!("[/CalRGB <<{white} /Gamma [1.8 1.8 1.8]>>]");
    let gray = format!("[/CalGray <<{white} /Gamma 2.2>>]");
    for (family, space, c0, c1, icc) in [
        ("Lab", LAB_60, "100 0 0", "50 80 -30", icc),
        ("CalRGB", &gamma, "1 1 1", ".2 .6 .4", icc),
        ("CalGray", &gray, "1", ".3", icc),
        ("ICCBased", ICC, "1 1 1", ".2 .6 .4", icc),
        ("ICCBased", ICC, "1", ".3", ("/N 1", GRAY)),
        ("DeviceRGB", "/DeviceRGB", "1 1 1", ".2 .6 .4", icc),
        ("DeviceGray", "/DeviceGray", "1", ".3", icc),
    ] {
        let x = separation(space, c0, c1);
        let (worst, output) = converted(&place(FILL, (&x, ""), b"", icc).bytes());
        assert!(worst <= 1, "{space}: {worst}");
        assert_space(&output, family, false, space);
    }
}

/// Each writer of colours takes the step, over Lab.
#[test]
fn writers_take_the_colour_step() {
    let mut rows = kinds(LAB_60, "100 0 0", "50 80 -30");
    rows.retain(|(row, _, _)| *row != "shading, samples");
    let stroke = "/X CS .2 SCN 10 w 0 5 m 240 5 l S 1 SCN 240 5 m 480 5 l S";
    rows.push(("stroke", stroke.to_owned(), vec![]));
    let x = separation(LAB_60, "100 0 0", "50 80 -30");
    for (row, content, object) in rows {
        let input = place(&content, (&x, ""), &object, ("/N 3", SRGB)).bytes();
        let (worst, output) = converted(&input);
        let shaded = row.contains("shading") || row.contains("mesh");
        assert!(worst <= if shaded { 5 } else { 1 }, "{row}: {worst}");
        assert_space(&output, "Lab", false, row);
    }
}

/// The numbers are those of the place, the intent and the black point of the state and the
/// `/DefaultRGB` in effect, a hidden layer too, which is switched on for the comparison.
#[test]
fn place_decides_the_colour() {
    let lab = separation(LAB_60, "100 0 0", "50 80 -30");
    let rgb = separation("/DeviceRGB", "1 1 1", ".2 .6 .4");
    let gamma = "/DefaultRGB [/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8]>>]";
    let profile = "/DefaultRGB [/ICCBased 41 0 R]";
    let image = |space: &str, keys: &str, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 6 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace {space} {keys}"
            ),
            data,
        )
    };
    let axial = |space: &str| {
        format!(
            "<</ShadingType 2 /ColorSpace {space} /Coords [0 0 480 0] \
             /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>"
        )
    };
    let tints = [0, 51, 102, 128, 200, 255];
    let pairs = [0, 0, 51, 255, 102, 128, 128, 51, 200, 30, 255, 255];
    let draw = "480 0 0 10 0 0 cm /Im Do";
    let pattern = format!("<</PatternType 2 /Shading {}>>", axial(&lab)).into_bytes();
    let absolute = "/Intent /AbsoluteColorimetric";
    let devicen = "[/DeviceN [/X /Y] /DeviceRGB 40 0 R]".to_owned();
    let hidden = format!("/OC /Oc BDC {FILL} EMC");
    let state = |state: &str| format!("{state} {FILL}");
    for (row, content, x, spaces, object, most) in [
        (
            "intent",
            state("/AbsoluteColorimetric ri"),
            &lab,
            "",
            vec![],
            1,
        ),
        ("black point", state("/On gs"), &lab, "", vec![], 1),
        (
            "image intent",
            draw.into(),
            &lab,
            "",
            image(&lab, absolute, &tints),
            1,
        ),
        (
            "pattern",
            "/AbsoluteColorimetric ri /Pattern cs /P scn 0 0 480 10 re f".into(),
            &lab,
            "",
            pattern,
            5,
        ),
        ("default, fill", FILL.into(), &rgb, gamma, vec![], 1),
        (
            "default, image",
            draw.into(),
            &rgb,
            gamma,
            image(&rgb, "", &tints),
            1,
        ),
        (
            "range, image",
            draw.into(),
            &rgb,
            profile,
            image(&rgb, "", &tints),
            1,
        ),
        (
            "range, DeviceN",
            draw.into(),
            &devicen,
            profile,
            image(&devicen, "", &pairs),
            1,
        ),
        (
            "range, shading",
            "/Sh sh".into(),
            &rgb,
            profile,
            axial(&rgb).into_bytes(),
            5,
        ),
        ("hidden layer", hidden, &rgb, gamma, vec![], 1),
    ] {
        let half = ("/N 3 /Range [0 .5 0 .5 0 .5]", SRGB);
        let mut doc = place(&content, (x, spaces), &object, half);
        if row == "range, DeviceN" {
            let function = "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]";
            doc = doc.obj(40, &stream(function, b"{ 2 copy mul }"));
        }
        let input = doc.bytes();
        let (_, output) = converted(&input);
        let family = if x == &lab { "Lab" } else { "DeviceRGB" };
        assert_space(&output, family, false, row);
        let on = |bytes: &[u8]| {
            let at = bytes.windows(13).position(|w| w == b"/OFF [50 0 R]");
            let mut on = bytes.to_vec();
            on[at.expect("the layer")..][..4].copy_from_slice(b"/ON ");
            on
        };
        assert_eq!(plates(&on(&input)) != plates(&input), row == "hidden layer");
        let worst = difference(&on(&input), &on(&output.bytes));
        assert!(worst <= most, "{row}: {worst}");
    }
}

/// What one set of numbers cannot serve stays in its alternate, with the warning.
#[test]
fn definitions_that_stay() {
    let lab = separation(LAB_60, "100 0 0", "50 80 -30");
    let rgb = separation("/DeviceRGB", "1 1 1", ".2 .6 .4");
    let two = "/X cs 1 scn 0 0 240 10 re f /Perceptual ri";
    let shared = |space: &str| format!("[/Separation /X {space} 45 0 R]");
    let white = "[/Lab <</WhitePoint [0.9505 1 1.089]>>]";
    let gamma = "/DefaultRGB [/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8]>>]";
    let cmyk = ("/N 4", ifpdf_color::builtin_cmyk_profile());
    let pattern = format!(
        "<</PatternType 2 /ExtGState <</RI /Perceptual>> \
         /Shading <</ShadingType 2 /ColorSpace {lab} /Coords [0 0 480 0] \
         /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>>"
    );
    let mask = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 480 10] \
             /Group <</S /Transparency /CS /DeviceCMYK>> /Resources <</ColorSpace <</X {lab}>>>>"
        ),
        FILL.as_bytes(),
    );
    for (row, content, x, spaces) in [
        ("two intents", format!("{two} 240 0 240 10 re f"), &lab, ""),
        (
            "two black points",
            "/X cs 1 scn 0 0 240 10 re f /On gs 240 0 240 10 re f".into(),
            &lab,
            "",
        ),
        (
            "an intent of the pattern",
            "/Pattern cs /P scn 0 0 480 10 re f".into(),
            &lab,
            "",
        ),
        (
            "a luminosity mask",
            "/Mask gs 0 0 0 1 k 0 0 480 10 re f".into(),
            &lab,
            "",
        ),
        (
            "two intents, one in a hidden layer",
            format!("{two} /OC /Oc BDC 240 0 240 10 re f EMC"),
            &lab,
            "",
        ),
        (
            "two alternates",
            "/X cs 1 scn 0 0 240 10 re f".into(),
            &shared(LAB_60),
            &format!("/Z {}", shared(white))[..],
        ),
        (
            "/DefaultCMYK",
            FILL.into(),
            &lab,
            "/DefaultCMYK [/ICCBased 41 0 R]",
        ),
        (
            "not painted, /DefaultRGB",
            "0 0 9 9 re f".into(),
            &rgb,
            gamma,
        ),
    ] {
        let function = b"<</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 80 -30] /N 1>>";
        // A kept shading is within 5, as in `check`.
        let (object, most) = match row {
            "an intent of the pattern" => (pattern.as_bytes(), 5),
            "a luminosity mask" => (&mask[..], 0),
            _ => (&b""[..], 0),
        };
        let doc = place(&content, (x, spaces), object, cmyk).obj(45, function);
        let input = doc.bytes();
        let (worst, output) = converted(&input);
        assert!(worst <= most, "{row}: {worst}");
        let bare = content.replace("/Mask gs", "");
        if bare != content {
            let bare = place(&bare, (x, spaces), object, cmyk).bytes();
            assert_ne!(plates(&input), plates(&bare), "the mask acts");
        }
        let family = if x == &rgb { "DeviceRGB" } else { "Lab" };
        assert_space(&output, family, true, row);
    }
}

/// The numbers are those of the printing condition the file names, and the ICCBased alternate of
/// that condition is DeviceCMYK. A fill over Lab beside one over the profile 41, each on its own
/// half: by the intent of a file that claims PDF/X, in Info or in XMP; by the built-in profile
/// without a claim; without a profile in the intent both stay, and so they do where a page of a
/// PDF/X-6 file has an intent of its own.
#[test]
fn condition_of_the_file() {
    let uncoated = Some(UNCOATED);
    let builtin = ifpdf_color::builtin_cmyk_profile();
    let lab = separation(LAB_60, "100 0 0", "50 40 -30");
    let icc = separation(ICC, "0 0 0 0", ".4 .8 .2 .1");
    let xmp = stream(
        "/Type /Metadata /Subtype /XML",
        br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfxid="http://www.npes.org/pdfx/ns/id/"><pdfxid:GTS_PDFXVersion>PDF/X-4</pdfxid:GTS_PDFXVersion></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    );
    let info = "/Info 60 0 R";
    let metadata = "/Metadata 61 0 R";
    // The claim, the intent, the profile 41, the condition of the reference, whether Lab and ICCBased
    // are kept.
    for (row, trailer, catalog, dest, profile, by, kept) in [
        ("Info", info, "", true, UNCOATED, uncoated, [false, false]),
        (
            "XMP",
            "",
            metadata,
            true,
            UNCOATED,
            uncoated,
            [false, false],
        ),
        ("no claim", "", "", true, UNCOATED, None, [false, true]),
        ("no profile", info, "", false, builtin, None, [true, true]),
        ("page", info, "", true, UNCOATED, uncoated, [true, true]),
    ] {
        let dest = if dest {
            "/DestOutputProfile 41 0 R"
        } else {
            ""
        };
        let intents = format!(
            "/OutputIntents [<</Type /OutputIntent /S /GTS_PDFX \
             /OutputConditionIdentifier (Test) {dest}>>] {catalog}"
        );
        let content = "/X cs 1 scn 0 0 240 10 re f /Y cs 1 scn 240 0 240 10 re f";
        let y = format!("/Y {}", icc.replace("/X", "/Y"));
        let mut doc = place(content, (&lab, &y), b"", ("/N 4", profile))
            .catalog(&intents)
            .trailer(trailer)
            .obj(61, &xmp);
        doc = if row == "page" {
            let own = "[<</S /GTS_PDFX /DestOutputProfile 41 0 R>>]";
            doc.obj(60, b"<</GTS_PDFXVersion (PDF/X-6)>>")
                .obj(62, own.as_bytes())
        } else {
            doc.obj(60, b"<</GTS_PDFXVersion (PDF/X-4)>>")
        };
        let input = doc.bytes();
        let (_, output) = converted(&input);
        let holds = |family: &[u8]| find(&output.bytes, family, &[]).hits > 0;
        assert_eq!([holds(b"Lab"), holds(b"ICCBased")], kept, "{row}");
        assert_eq!(
            codes(&output.applied).contains(&"inks.convert_not_cmyk"),
            kept[0],
            "{row}"
        );
        let reference = |profile| plates_by(&input, &["X", "Y"], profile);
        let worst = apart(plates_by(&output.bytes, &[], by), reference(by));
        assert!(worst <= 1, "{row}: {worst}");
        if by.is_some() {
            let apart = apart(reference(None), reference(by));
            assert!(apart > 10, "the two conditions: {apart}");
        }
    }
}
