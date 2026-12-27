//! Values written directly in one object: each is judged, whatever others of its name stand in that
//! object.
mod common;

use common::content::{file, page, report, stream};
use ifpdf_conform::Part;
use ifpdf_pdfa::{A1B, A2B};

const SHADING: &str = "/Shading << /ShadingType 2 /ColorSpace [/CalGray << /WhitePoint [0.95 1 1.09] >>] \
                       /Coords [0 0 9 0] /Function << /FunctionType 2 /Domain [0 1] /N 1 >> >>";

const CAL: &str = "[/CalRGB << /WhitePoint [0.95 1 1.09] >>]";

/// How many findings of `rule` the file gets.
fn count(bytes: &[u8], part: &'static Part, rule: &str) -> usize {
    let found = report(bytes, part).findings;
    found.iter().filter(|found| found.rule == rule).count()
}

/// Two shading patterns in the `/Resources` of a page, each with its own `/ExtGState` (ISO 19005-1,
/// 6.4: `/CA` is 1.0 or absent): the fault is found in the first, in the second and in both. Catches
/// the claim of PDF/A-1b for a file whose second state was never judged.
#[test]
fn the_states_of_two_patterns() {
    let found = |first: &str, second: &str| {
        let pattern =
            |alpha| format!("<< /PatternType 2 {SHADING} /ExtGState << /CA {alpha} >> >>");
        let resources = format!(
            "/Pattern << /A {} /B {} >>",
            pattern(first),
            pattern(second)
        );
        let content = b"/Pattern cs /A scn 0 0 9 9 re f /B scn 0 0 9 9 re f";
        count(&page(&resources, content, vec![]), &A1B, "pdfa1:6.4-5")
    };
    assert_eq!(found("1", "0.5"), 1);
    assert_eq!(found("0.5", "1"), 1);
    assert_eq!(found("0.5", "0.5"), 2);
    assert_eq!(found("1", "1"), 0);
}

/// The `/CS` of the group of a page and a colour space its resources name `CS`: each is judged.
/// Catches a space of DeviceRGB passed over for the other.
#[test]
fn the_space_of_a_group_and_one_named_cs() {
    let found = |group: &str, named: &str| {
        let page = format!(
            "/Group << /S /Transparency /CS {group} >> /Resources << /ColorSpace << /CS {named} >> >>"
        );
        let bytes = file("", &page, b"/CS cs", vec![]);
        count(&bytes, &A2B, "pdfa2:6.2.4.3-2")
    };
    let rgb = "[/DeviceRGB]";
    assert_eq!(found(CAL, rgb), 1);
    assert_eq!(found(rgb, CAL), 1);
    assert_eq!(found(rgb, rgb), 2);
    assert_eq!(found(CAL, CAL), 0);
}

/// A page with the Type 3 fonts `/T1` and `/T2` written in its `/Resources` beside `resources`, each
/// with its own (`own`) and the one glyph they share, `glyph`. Only `/T1` is shown.
fn two_fonts(resources: &str, own: [&str; 2], glyph: &str) -> Vec<u8> {
    let [first, second] = own.map(|own| {
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> \
             /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 \
             /Widths [1000] /Resources << {own} >> >>"
        )
    });
    page(
        &format!("{resources} /Font << /T1 {first} /T2 {second} >>"),
        b"BT /T1 12 Tf (a) Tj /T2 12 Tf ET",
        vec![stream("", format!("1000 0 d0 {glyph}").as_bytes())],
    )
}

/// States of one name in the resources of two Type 3 fonts written in a page: each is judged, also
/// of the font that is only selected. Catches a state passed over for the state of another font.
#[test]
fn the_states_of_two_fonts() {
    let found = |first: &str, second: &str| {
        let own = [first, second].map(|alpha| format!("/ExtGState << /G << /CA {alpha} >> >>"));
        let bytes = two_fonts("", [&own[0], &own[1]], "/G gs 0 0 9 9 re S");
        count(&bytes, &A1B, "pdfa1:6.4-5")
    };
    assert_eq!(found("1", "0.5"), 1);
    assert_eq!(found("0.5", "1"), 1);
    assert_eq!(found("0.5", "0.5"), 2);
    assert_eq!(found("1", "1"), 0);
}

/// DeviceRGB in a glyph of two Type 3 fonts written in a page whose `/DefaultRGB` is independent
/// (ISO 19005-2, 6.2.4.3): a violation unless the resources of both fonts have one. Catches the
/// default space of one resource dictionary taken for that of another.
#[test]
fn the_default_spaces_of_two_fonts() {
    let space = format!("/ColorSpace << /DefaultRGB {CAL} >>");
    let found = |own| {
        let bytes = two_fonts(&space, own, "1 0 0 rg 0 0 9 9 re f");
        count(&bytes, &A2B, "pdfa2:6.2.4.3-2")
    };
    assert_eq!(found([&space, ""]), 1);
    assert_eq!(found(["", &space]), 1);
    assert_eq!(found(["", ""]), 1);
    assert_eq!(found([&space, &space]), 0);
}

/// Two states written in two shading patterns of one resource dictionary, and a state whose name holds
/// a `/`: each finding has a place of its own, and the place names the whole way as a PDF file writes
/// its names (ISO 32000-1, 7.3.5). Catches two findings with one place.
#[test]
fn the_way_tells_direct_values_apart() {
    let places = |resources: &str, content: &[u8]| -> Vec<String> {
        let found = report(&page(resources, content, Vec::new()), &A1B).findings;
        let found = found
            .into_iter()
            .filter(|found| found.rule == "pdfa1:6.4-5");
        found.filter_map(|found| found.place.key).collect()
    };
    let state = "<< /CA 0.5 >>";
    let pattern = format!(
        "<< /PatternType 2 /ExtGState {state} /Shading << /ShadingType 2 /ColorSpace \
         [/CalRGB << /WhitePoint [0.95 1 1.09] >>] /Coords [0 0 9 0] /Function << \
         /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >> >>"
    );
    assert_eq!(
        places(
            &format!("/Pattern << /P {pattern} /Q {pattern} >>"),
            b"/Pattern cs /P scn 0 0 9 9 re f /Q scn 0 0 9 9 re f",
        ),
        [
            "Resources/Pattern/P/ExtGState",
            "Resources/Pattern/Q/ExtGState"
        ]
    );
    assert_eq!(
        places(&format!("/ExtGState << /a#2Fb {state} >>"), b"/a#2Fb gs"),
        ["Resources/ExtGState/a#2Fb"]
    );
    // A way past 1,024 bytes is cut after a whole step.
    let long = "n".repeat(1_100);
    assert_eq!(
        places(
            &format!("/ExtGState << /{long} {state} >>"),
            format!("/{long} gs").as_bytes()
        ),
        ["Resources/ExtGState[...]"]
    );
}
