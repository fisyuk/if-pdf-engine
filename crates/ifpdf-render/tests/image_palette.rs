//! The Indexed table of `/Interpolate` (diff review of S1-17 part 3, item 5; reviewer's probes p1,
//! p2): read by the same code as in the colour conversion (`ifpdf-color`). Relations: a short table
//! with `/Interpolate` and without — drawn as the table padded with zeros, with one and the same
//! drawn note (S1-148 D7); a long table — as a table of exactly the needed length.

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

/// A short table (S1-148 D7; the coordinator's ruling on its step 7 stop): with `/Interpolate` and
/// without, as a string and as a stream, the image is drawn as the same page with the table padded
/// with zeros to (hival + 1)·m bytes, and both paths carry the same drawn note; the 'draft' — `Ok`.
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

/// A long table — the first (hival + 1)·m bytes (S1-15, measurement V5): the drawing as for a table
/// of exactly the needed length, with `/Interpolate` and without, as a string and as a stream; on
/// both paths the same warning 'Indexed table longer than…' (the shared reading `lookup_table`; the
/// coordinator's decisions on the repeated review of part 3, item 5), for the exact one — without
/// it.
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
/// component range of the base (ISO 32000-1 §8.6.6.3), and the filter output — in [0, 1] — R7+ (not
/// done); with a DeviceGray base — drawn.
#[test]
fn interpolate_on_lab_base_left_out() {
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
    // S1-263 P5-5: an `R7+` kind of an allowed shape (the filter has no model for the area of
    // a Lab or ICCBased base): the image left out with an `unmodelled` record naming the kind;
    // without `/Interpolate` it is drawn.
    let named = |rendered: &Rendered| {
        (rendered.omitted.list.iter())
            .any(|o| o.reason == "unmodelled" && o.text.contains("with a Lab or ICCBased base"))
    };
    let interpolated = go(&lab(true), false).expect("drawn");
    assert!(named(&interpolated), "{:?}", interpolated.omitted);
    let plain = go(&lab(false), false).expect("drawn");
    assert!(plain.omitted.is_empty(), "{:?}", plain.omitted);
    assert!(go(&page("<00ff>", true, None), false).is_ok());
}
