//! The Indexed table of `/Interpolate`: read by the same code as in the colour conversion
//! (`ifpdf-color`). Relations: a short table with `/Interpolate` and without — drawn as the table
//! padded with zeros, with one and the same drawn note; a long table — as a table of exactly the
//! needed length; over a base whose components have ranges the filter works on the entries.
//!

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

mod common;

use common::*;
use ifpdf_render::{Bits, Error, Options, Rendered, Samples, render};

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

/// The colours of four entries of three components.
const ENTRIES: [u8; 12] = [
    0x50, 0x28, 0xc8, 0xc8, 0xdc, 0x3c, 0x8c, 0x82, 0x14, 0x1e, 0x5a, 0xa0,
];

/// An image of 6 x 6 samples of 8 bits at 60 x 60 pt in `space`, an ICCBased one over object 6.
fn ranged(space: &str, samples: &[u8], interpolate: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 80 80", "q 60 0 0 60 10 10 cm /Im0 Do Q");
    pdf.resources = "/XObject << /Im0 5 0 R >>".into();
    let interp = if interpolate { "/Interpolate true" } else { "" };
    pdf.objects.push(stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 6 /Height 6 /BitsPerComponent 8 \
             /ColorSpace {space} {interp}"
        ),
        samples,
    ));
    pdf.objects.push(stream("/N 3", SRGB));
    pdf.bytes()
}

/// `bytes` on the 8-bit plates, or on the composite CMYK device (`contone`), where an image
/// enlarged in rows is converted before the filter.
fn eight(bytes: &[u8], contone: bool) -> Rendered {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.bits = Bits::Eight;
    options.contone_samples = contone;
    let rendered = render(&doc, &page, &options).expect("drawn");
    assert!(rendered.omitted.is_empty(), "{:?}", rendered.omitted);
    rendered
}

/// The largest difference of two 8-bit renders.
fn apart(one: &Rendered, other: &Rendered) -> u8 {
    let bytes = |rendered: &Rendered| -> Vec<u8> {
        (rendered.plates.planes.iter())
            .flat_map(|plane| match &plane.samples {
                Samples::U8(samples) => samples.clone(),
                Samples::U16(_) => panic!("8 bits asked"),
            })
            .collect()
    };
    let (one, other) = (bytes(one), bytes(other));
    assert_eq!(one.len(), other.len());
    (one.iter().zip(&other)).fold(0, |most, (a, b)| most.max(a.abs_diff(*b)))
}

/// `/Interpolate` of an Indexed image over an ICCBased or Lab base: the filter gives the
/// components of an entry, each a byte / 255, and they are scaled to the ranges of the base as the
/// entries are (ISO 32000-2, 8.6.6.3).
///
/// - Over a base whose ranges are in order the image is the same image without Indexed, whose
///   samples are the entries, to the 2 levels of two ways of rounding: converted first and filtered
///   after (ICCBased, the composite device), and filtered first (Lab, the plates). The note on the
///   `/Range` of a Lab base stays.
/// - Over reversed pairs a sample of an image is clamped to an end and an entry is not, so the twin
///   is the image itself without the key, one index in every sample: the filter changes nothing.
#[test]
fn interpolate_over_ranged_base_is_by_entries() {
    let indexed = |base: &str| {
        let table: String = ENTRIES.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("[/Indexed {base} 3 <{table}>]")
    };
    let lab = |range: &str| format!("[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [{range}] >>]");
    let noise: Vec<u8> = (0..36u32)
        .map(|i| (i % 6, i / 6))
        .map(|(x, y)| ((x * x + 3 * y + x * y) % 4) as u8)
        .collect();
    let direct: Vec<u8> = (noise.iter())
        .flat_map(|&v| ENTRIES[3 * usize::from(v)..][..3].to_vec())
        .collect();
    let in_order = lab("-50 100 0 60");
    let reversed = indexed(&lab("100 -100 100 -100"));
    let says = |rendered: &Rendered, text: &str| {
        (rendered.warnings.iter())
            .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains(text))
    };
    let mut failed = Vec::new();
    let mut check = |row: &str, rendered: &Rendered, as_twin: bool| {
        let unfiltered = says(rendered, "drawn without interpolation");
        if !as_twin || unfiltered {
            let said = &rendered.warnings;
            failed.push(format!(
                "{row}: as its twin {as_twin}, unfiltered {unfiltered}, {said:?}"
            ));
        }
    };
    for (row, base, contone) in [
        ("ICCBased, converted first", "[/ICCBased 6 0 R]", true),
        ("Lab, filtered first", in_order.as_str(), false),
    ] {
        let image = eight(&ranged(&indexed(base), &noise, true), contone);
        let most = apart(&image, &eight(&ranged(base, &direct, true), contone));
        let noted = says(&image, "goes into the /Range of the base");
        check(
            &format!("{row}, {most} levels"),
            &image,
            most <= 2 && noted != contone,
        );
    }
    let image = eight(&ranged(&reversed, &[0; 36], true), false);
    let plain = eight(&ranged(&reversed, &[0; 36], false), false);
    let same = image.plates == plain.plates && image.warnings == plain.warnings;
    check("Lab, reversed pairs", &image, same);
    assert!(failed.is_empty(), "{}", failed.join("\n"));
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
