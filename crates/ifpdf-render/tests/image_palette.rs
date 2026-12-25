//! The Indexed table of `/Interpolate`: read by the same code as in the colour conversion
//! (`ifpdf-color`). Relations: a short table with `/Interpolate` and without — drawn as the table
//! padded with zeros, with one and the same drawn note; a long table — as a table of exactly the
//! needed length.

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

mod common;

use common::*;
use ifpdf_render::{Error, Options, Rendered, render};

const DRAW: &str = "q 8 0 0 8 1 1 cm /Im0 Do Q";

/// A page with Indexed DeviceGray hival 1, 2 × 1, samples 0 and 1; `lookup` — the table in the
/// space dictionary, `extra` — object 6.
fn page(lookup: &str, interpolate: bool, extra: Option<Vec<u8>>) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 10 10", DRAW);
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    let interp = if interpolate { "/Interpolate true" } else { "" };
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
             /ColorSpace [/Indexed /DeviceGray 1 {lookup}] {interp}"
        ),
        &[0, 1],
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

/// A short table: with `/Interpolate` and without, as a string and as a stream, the image is drawn
/// as the same page with the table padded with zeros to (hival + 1)·m bytes, and both paths carry
/// the same drawn note; the 'draft' — `Ok`.
#[test]
fn short_table_is_the_same_repair_with_interpolate() {
    const NOTE: &str = "Do: image: Indexed table is shorter than (hival + 1)·m bytes";
    for (lookup, short, padded) in [
        ("<80>", None, ("<8000>", None)),
        (
            "6 0 R",
            Some(stream("", b"\x80")),
            ("6 0 R", Some(stream("", b"\x80\x00"))),
        ),
    ] {
        for interpolate in [false, true] {
            let drawn = go(&page(lookup, interpolate, short.clone()), false)
                .unwrap_or_else(|e| panic!("short {lookup}, {interpolate}: {e}"));
            let twin = go(&page(padded.0, interpolate, padded.1.clone()), false)
                .unwrap_or_else(|e| panic!("padded {lookup}, {interpolate}: {e}"));
            assert_eq!(drawn.plates, twin.plates, "{lookup}, {interpolate}");
            assert!(
                drawn
                    .repairs
                    .iter()
                    .any(|w| w.code == "pdf.gs_repair" && w.text.starts_with(NOTE)),
                "{lookup}, {interpolate}: {:?}",
                drawn.repairs
            );
            let draft = go(&page(lookup, interpolate, short.clone()), true);
            assert!(draft.is_ok(), "{lookup}: {:?}", draft.err());
        }
    }
}

/// A long table — the first (hival + 1)·m bytes: the drawing as for a table of exactly the needed
/// length, with `/Interpolate` and without, as a string and as a stream; on both paths the same
/// warning 'Indexed table longer than…' (the shared reading `lookup_table`), for the exact one —
/// without it.
///
#[test]
fn long_table_is_its_first_bytes() {
    let longer = |r: &Rendered| {
        r.warnings
            .iter()
            .filter(|w| w.text.contains("Indexed table is longer"))
            .count()
    };
    for interpolate in [false, true] {
        for (lookup, extra) in [
            ("6 0 R", Some(stream("", b"\x00\xff\x12\x34"))),
            ("<00ff1234>", None),
        ] {
            let long = go(&page(lookup, interpolate, extra), false)
                .unwrap_or_else(|e| panic!("long {lookup}, {interpolate}: {e}"));
            let exact = go(&page("<00ff>", interpolate, None), false)
                .unwrap_or_else(|e| panic!("exact, {interpolate}: {e}"));
            assert_eq!(long.plates, exact.plates, "{lookup}, {interpolate}");
            assert_eq!(
                (longer(&long), longer(&exact)),
                (1, 0),
                "{lookup}, {interpolate}: {:?}",
                long.warnings
            );
        }
    }
}

/// `/Interpolate` of Indexed with a Lab base (and ICCBased): the entry byte is scaled to the
/// component range of the base (ISO 32000-1 §8.6.6.3), and the filter output is in [0, 1]; the
/// hint (ISO 32000-2 §8.9.5.3, Table 87) is not followed there: the page equals the same page
/// without `/Interpolate`, with the `pdf.by_standard` note; with a DeviceGray base — drawn.
#[test]
fn interpolate_on_lab_base_drawn_without_it() {
    let lab = |interpolate: bool| {
        let mut pdf = Pdf::new("0 0 10 10", DRAW);
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        let interp = if interpolate { "/Interpolate true" } else { "" };
        pdf.objects.push(stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace [/Indexed [/Lab << /WhitePoint [0.9505 1 1.089] >>] 1 \
                 <80808040a0c0>] {interp}"
            ),
            &[0, 1],
        ));
        pdf.bytes()
    };
    let noted = |rendered: &Rendered| {
        (rendered.warnings.iter()).any(|w| {
            w.code == ifpdf_content::BY_STANDARD
                && w.text
                    .contains("an Indexed image over a Lab or ICCBased base")
        })
    };
    let interpolated = go(&lab(true), false).expect("drawn");
    let plain = go(&lab(false), false).expect("drawn");
    assert!(
        interpolated.omitted.is_empty(),
        "{:?}",
        interpolated.omitted
    );
    assert_eq!(interpolated.plates, plain.plates);
    assert!(noted(&interpolated), "{:?}", interpolated.warnings);
    assert!(!noted(&plain), "{:?}", plain.warnings);
    assert!(go(&page("<00ff>", true, None), false).is_ok());
}

/// The samples of a turned image in a group with an ICCBased space cost the same at any size of the
/// profile. The two pages differ in the profile alone: a CMYK profile that is none of the set's,
/// and the same with a tail of zeros its tags do not reach; the plates are equal. Before, the
/// records of a sample were looked up by keys that held the whole profile, and the larger one made
/// the page many times slower.
#[test]
fn turned_image_does_not_pay_for_the_profile_size() {
    // The creation date (ICC.1 7.2.8) makes it another profile than the set's.
    let mut profile = ISOCOATED.to_vec();
    profile[24..36].copy_from_slice(&[7, 234, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    let turned = |profile: &[u8]| {
        const W: usize = 120;
        const H: usize = 90;
        let mut pdf = Pdf::new("0 0 140 120", "q 119.1 14.6 -11 89.3 15 5 cm /Im0 Do Q");
        pdf.resources = "/XObject << /Im0 5 0 R >>".into();
        pdf.page
            .push_str(" /Group << /S /Transparency /CS [/ICCBased 7 0 R] >>");
        let image = |space: &str, extra: &str| {
            format!(
                "/Type /XObject /Subtype /Image /Width {W} /Height {H} /BitsPerComponent 8 \
                 /ColorSpace /{space} {extra}"
            )
        };
        let mut rng = Lcg(0x0325);
        let samples: Vec<u8> = (0..W * H * 4).map(|_| rng.below(256) as u8).collect();
        let mask: Vec<u8> = (0..W * H).map(|i| (i % W * 2) as u8).collect();
        pdf.objects
            .push(stream(&image("DeviceCMYK", "/SMask 6 0 R"), &samples));
        pdf.objects.push(stream(&image("DeviceGray", ""), &mask));
        pdf.objects
            .push(stream("/N 4 /Alternate /DeviceCMYK", profile));
        pdf.bytes()
    };
    let small = turned(&profile);
    profile.resize(profile.len() * 4, 0);
    let large = turned(&profile);
    let (one, other) = (go(&small, false).unwrap(), go(&large, false).unwrap());
    assert_eq!(one.plates, other.plates);
    let sizes = [ISOCOATED.len(), profile.len()];
    cpu_time::assert_ratio_below(sizes, 2.0, |larger| {
        let page = [&small, &large][larger];
        cpu_time::per_run(|| (), |()| go(page, false).unwrap()).0
    });
}
