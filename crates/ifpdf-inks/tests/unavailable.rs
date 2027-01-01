//! Reference for replacing a spot ink with process: the render option `unavailable` — the ink is
//! not on the device. Relations: an empty list — the plates as before byte for byte; Separation
//! and DeviceN — as a twin where the same colour is painted in the alternate space; NChannel — by
//! components with the R9 mixing.
//!
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, stream};
use ifpdf_inks::{Convert, Ticket};
use support::*;

/// Background: Magenta 100 % without overprint.
const BACK: &str = "0 1 0 0 k 0 0 100 100 re f\n";
/// Tint 1 in the alternate: (0.8 0 0.4 0.2) — a zero Magenta over a background M 100 %.
///
const X: &str = "[/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.8 0 0.4 0.2] /N 1>>]";
const Y: &str = "[/Separation /Y /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.9 0] /N 1>>]";
const GS: &str = "/ExtGState <</OP <</OP true /op true /OPM 1>>>>";

fn page(body: &str, resources: &str) -> Page {
    Page::new(format!("{BACK}{body}").as_bytes(), resources).extra(" /MediaBox [0 0 100 100]")
}

/// Page V1: a fill at tint 0.5, a stroke at tint 1, the initial colour after `cs` (tint 1).
fn b1(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}/X cs 0.5 scn 10 10 30 30 re f /X CS 1 SCN 4 w 60 15 m 90 15 l S /X cs 60 60 30 30 re f"
        ),
        &format!("<</ColorSpace <</X {X}>> {GS}>>"),
    )
}

/// Twin V1: the same colour in DeviceCMYK.
fn b1_twin(op: bool) -> Page {
    let gs = if op { "/OP gs " } else { "" };
    page(
        &format!(
            "{gs}0.4 0 0.2 0.1 k 10 10 30 30 re f 0.8 0 0.4 0.2 K 4 w 60 15 m 90 15 l S 0.8 0 0.4 0.2 k 60 60 30 30 re f"
        ),
        &format!("<<{GS}>>"),
    )
}

/// V2: alternates Lab, DeviceRGB, DeviceGray (tint 1). The resource names are not `/L`, `/R`, `/G`:
/// `/G` is the abbreviation of DeviceGray of an inline image, gs 10.08.0 on `/G cs` writes 'used
/// inline colour space inappropriately' and does not paint the square (step 2.3).
fn b2() -> Page {
    page(
        "/La cs 1 scn 5 5 25 25 re f /Rg cs 1 scn 35 5 25 25 re f /Gy cs 1 scn 65 5 25 25 re f",
        "<</ColorSpace <</La [/Separation /X [/Lab <</WhitePoint [0.9505 1 1.089]>>] \
         <</FunctionType 2 /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -30] /N 1>>] \
         /Rg [/Separation /X /DeviceRGB <</FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.2 0.6 0.4] /N 1>>] \
         /Gy [/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1>>]>>>>",
    )
}

fn b2_twin() -> Page {
    page(
        "/L cs 50 60 -30 sc 5 5 25 25 re f 0.2 0.6 0.4 rg 35 5 25 25 re f 0.3 g 65 5 25 25 re f",
        "<</ColorSpace <</L [/Lab <</WhitePoint [0.9505 1 1.089]>>]>>>>",
    )
}

/// V3: DeviceN `[/X /Y]` and `[/X /Cyan]` — as a whole through the alternate.
fn b3() -> Page {
    page(
        "/D cs 0.5 0.7 scn 10 10 30 30 re f /C cs 0.6 0.3 scn 60 60 30 30 re f",
        "<</ColorSpace <</D [/DeviceN [/X /Y] /DeviceCMYK 100 0 R] \
         /C [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R]>>>>",
    )
}

/// V4: NChannel `[/X /Cyan]` with a record of X, without it, and NChannel `[/X /Y]`.
fn b4() -> Page {
    b4_of(X, Y, "")
}

/// V4 with the `/Colorants` entries `x`, `y` of `/N` and `/P`, and the `/ColorSpace` resources
/// `more` beside the spaces.
fn b4_of(x: &str, y: &str, more: &str) -> Page {
    page(
        &format!(
            "/N cs 0.5 0.3 scn 5 5 25 25 re f /M cs 0.5 0.3 scn 35 5 25 25 re f \
             /P cs 0.5 0.7 scn 65 5 25 25 re f {}",
            "/OP gs /N cs 1 0.2 scn 5 60 25 25 re f"
        ),
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {x}>>>>] \
             /M [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R <</Subtype /NChannel>>] \
             /P [/DeviceN [/X /Y] /DeviceCMYK 100 0 R <</Subtype /NChannel /Colorants <</X {x} /Y {y}>>>>] \
             {more}>> {GS}>>"
        ),
    )
}

/// NChannel `[/X]` (alternate: tint 1 → (0 0.3 0.9 0)) whose `/Colorants` entry of X is `entry`,
/// beside the resource `/CB [/Foo]`, a value that is no Separation.
fn b5(entry: &str) -> Page {
    page(
        "/B cs 0.6 scn 10 10 30 30 re f",
        &format!(
            "<</ColorSpace <</B [/DeviceN [/X] /DeviceCMYK \
             <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.3 0.9 0] /N 1>> \
             <</Subtype /NChannel /Colorants <</X {entry}>>>>] /CB [/Foo]>>>>"
        ),
    )
}

fn doc(pages: Vec<Page>) -> Vec<u8> {
    // 100: (x, y) → (0,8x 0,3y 0,9y 0,2x); 101: (x, c) → (min(1, 0,8x + c) 0 0,4x 0,2x).
    Doc::new(pages)
        .obj(
            100,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul exch 0.2 mul 3 -1 roll dup 0.3 mul exch 0.9 mul 3 -1 roll }",
            ),
        )
        .obj(
            101,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ exch dup 0.8 mul 3 -1 roll add 1 2 copy gt { exch } if pop exch 0 exch dup 0.4 mul exch 0.2 mul }",
            ),
        )
        .bytes()
}

fn names(pages: &[Vec<(String, Vec<u8>)>]) -> Vec<Vec<String>> {
    pages
        .iter()
        .map(|page| page.iter().map(|(name, _)| name.clone()).collect())
        .collect()
}

#[test]
fn empty_list_keeps_plates() {
    let input = doc(vec![b1(false), b1(true), b2(), b3(), b4()]);
    assert_eq!(plates_device(&input, &[]), plates(&input));
}

#[test]
fn separation_equals_alternate_twin() {
    let input = doc(vec![b1(false), b1(true), b2()]);
    let twin = doc(vec![b1_twin(false), b1_twin(false), b2_twin()]);
    let reference = plates_device(&input, &["X"]);
    assert_eq!(names(&reference)[0], ["Cyan", "Magenta", "Yellow", "Black"]);
    let twin = plates(&twin);
    assert_eq!(reference[0], twin[0], "V1 without overprint");
    // Under OP through the alternate all four process inks are painted (Table 148): a zero Magenta
    // knocks out the background — as a twin without overprint.
    assert_eq!(reference[1], twin[1], "V1 under OP OPM 1");
    assert_eq!(reference[2], twin[2], "V2");
}

#[test]
fn device_n_whole_alternate() {
    let input = doc(vec![b3()]);
    let reference = plates_device(&input, &["X"]);
    // Y is on the device, but DeviceN [/X /Y] as a whole in the alternate (§8.6.6.5): the Y plate
    // stays (registration), empty on it.
    let full = plates_device(&input, &["X", "Y"]);
    assert_eq!(reference[0].get(..4), full[0].get(..4));
    assert_eq!(
        names(&reference)[0],
        ["Cyan", "Magenta", "Yellow", "Black", "Y"]
    );
    assert!(
        reference[0][4].1.iter().all(|&v| v == 0),
        "the Y plate is empty"
    );
}

#[test]
fn nchannel_by_components() {
    let input = doc(vec![b4()]);
    let reference = plates_device(&input, &["X"]);
    let at = |name: &str, x: usize, y: usize| -> u8 {
        let plane = reference[0]
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("plate {name}"));
        plane.1[(99 - y) * 100 + x]
    };
    // N: X 0,5 → (0,4 0 0,2 0,1), Cyan 0,3; C = 1 − 0,7·0,6 = 0,58.
    let expect = |v: f32| (v * 255.0).round() as u8;
    assert!(at("Cyan", 15, 15).abs_diff(expect(0.58)) <= 1);
    assert!(at("Yellow", 15, 15).abs_diff(expect(0.2)) <= 1);
    assert!(at("Black", 15, 15).abs_diff(expect(0.1)) <= 1);
    assert_eq!(
        at("Magenta", 15, 15),
        0,
        "without overprint M is knocked out"
    );
    // M: there is no record of X — as a whole through the alternate: function 101 (x, c) → (min(1,
    // 0.8x + c) 0 0.4x 0.2x).
    assert!(at("Cyan", 45, 15).abs_diff(expect(0.7)) <= 1);
    // P: [/X /Y], Y on the device — the Y plate at tint 0.7, X — through the `/Colorants` record.
    assert!(at("Y", 75, 15).abs_diff(expect(0.7)) <= 1);
    assert!(at("Cyan", 75, 15).abs_diff(expect(0.4)) <= 1);
    assert_eq!(at("Magenta", 75, 15), 0);
    // Under OP: process inks are painted, spot inks kept (Table 148); X 1 → (0.8 0 0.4 0.2), Cyan
    // 0.2: C = 1 − 0.2·0.8 = 0.84; M is knocked out (all four process inks are painted).
    assert!(at("Cyan", 15, 70).abs_diff(expect(0.84)) <= 1);
    assert_eq!(at("Magenta", 15, 70), 0);
}

/// A `/Colorants` entry written as a name that the `/ColorSpace` resources hold (the render reads
/// as gs reads) paints as that value written in the entry. (a): V4 with the entries `/CX`, `/CY`
/// holding X, Y; (b): an entry holding `[/Foo]`, no Separation, paints as that array written there
/// (the whole alternate), never an error. With Y also off the device, `/P` reads both held values,
/// each by its own key.
#[test]
fn held_colorant_name_reads_as_value() {
    let more = format!("/CX {X} /CY {Y}");
    let input = doc(vec![b4_of("/CX", "/CY", &more), b5("/CB")]);
    let twin_doc = doc(vec![b4_of(X, Y, &more), b5("[/Foo]")]);
    let reference = plates_device(&input, &["X"]);
    let twin = plates_device(&twin_doc, &["X"]);
    assert_eq!(reference[0], twin[0], "(a): the held Separations");
    assert_eq!(
        reference[1], twin[1],
        "(b): a held value that is no Separation"
    );
    assert_eq!(
        plates_device(&input, &["X", "Y"])[0],
        plates_device(&twin_doc, &["X", "Y"])[0],
        "(a) without X and Y: each held value by its key"
    );
}

/// The ink's own `/Colorants` entry in the conversion (ISO 32000-2, 8.6.6.5): the only component of
/// an NChannel goes by it into the alternate of the entry, as the render paints it off the device;
/// beside another component an entry joins the mix as CMYK, by the colour conversion too. What the
/// entry cannot give goes by the whole alternate, with the warning: a function without the
/// components of its alternate, and beside another component a Device colour that a `/Default*` of
/// the resources may stand for.
#[test]
fn nchannel_converted_by_the_own_entry() {
    let entry = |alternate: &str, c1: &str| {
        let c0 = "0 ".repeat(c1.split(' ').count());
        format!(
            "[/Separation /X {alternate} <</FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1>>]"
        )
    };
    let rgb = entry("/DeviceRGB", "0.9 0.3 0.1");
    let output = entry("[/ICCBased 104 0 R]", "0.5 0 1 0");
    let shading = axial_page(
        &format!(
            "[/DeviceN [/X] /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
             /C1 [0 0.3 0.9 0] /N 1>> <</Subtype /NChannel /Colorants <</X {rgb}>>>>]"
        ),
        "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>",
    );
    let range = "/Range [0 .2 0 .2 0 .2 0 .2]";
    let mut default = own_mix(&rgb);
    let gamma = "[/CalRGB <</WhitePoint [0.9505 1 1.089] /Gamma [1.8 1.8 1.8]>>]";
    let named = format!("<</ColorSpace <</DefaultRGB {gamma} ");
    default.resources = default.resources.replacen("<</ColorSpace <<", &named, 1);
    // The page, the keys of the profile 104, how far off the reference (a shading in RGB within 5, by
    // the bands it is painted in, as in `icc_range.rs`), whether warned.
    for (row, page, keys, most, whole) in [
        ("DeviceRGB", b5(&rgb), "", Some(1), false),
        (
            "ICCBased RGB",
            b5(&entry("[/ICCBased 105 0 R]", "0.9 0.3 0.1")),
            "",
            Some(1),
            false,
        ),
        (
            "Lab",
            b5(&entry(
                "[/Lab <</WhitePoint [0.9642 1 0.8249]>>]",
                "60 40 -30",
            )),
            "",
            Some(1),
            false,
        ),
        ("a shading", shading, "", Some(5), false),
        (
            "one output for DeviceRGB",
            b5(&entry("/DeviceRGB", "0.9")),
            "",
            Some(1),
            true,
        ),
        ("a mix", own_mix(&output), "", Some(1), false),
        ("a mix, a /Range", own_mix(&output), range, Some(1), false),
        ("a mix, DeviceRGB", own_mix(&rgb), "", Some(1), false),
        ("a mix, /DefaultRGB", default, "", None, true),
    ] {
        let input = Doc::new(vec![page])
            .obj(
                101,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ exch pop 0 0 0 }",
                ),
            )
            .obj(
                104,
                &stream(&format!("/N 4 {keys}"), ifpdf_color::builtin_cmyk_profile()),
            )
            .obj(
                105,
                &stream(
                    "/N 3",
                    include_bytes!("../../ifpdf-icc/tests/fixtures/icc/sRGB.icc"),
                ),
            )
            .bytes();
        let ticket = Ticket {
            convert: Some(Convert {
                inks: vec!["X".into()],
                ..Default::default()
            }),
        };
        let edited = edit(&input, &ticket).expect(row);
        let warned = codes(&edited.applied).contains(&"inks.convert_nchannel");
        assert_eq!(warned, whole, "{row}");
        let (got, want) = (plates(&edited.bytes), plates_device(&input, &["X"]));
        assert_eq!(names(&got), names(&want), "{row}");
        let planes = got[0].iter().zip(&want[0]);
        let worst = planes
            .flat_map(|((_, got), (_, want))| got.iter().zip(want))
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(most.is_none() || worst <= most, "{row}: {worst:?}");
    }
}

/// NChannel `[/X /Cyan]` with the `/Colorants` entry `x` of X.
fn own_mix(x: &str) -> Page {
    page(
        "/N cs 0.5 0.3 scn 5 5 25 25 re f",
        &format!(
            "<</ColorSpace <</N [/DeviceN [/X /Cyan] /DeviceCMYK 101 0 R \
             <</Subtype /NChannel /Colorants <</X {x}>>>>]>>>>"
        ),
    )
}

/// The plate threshold for shadings — our renderer against ours; the threshold 13 of the 'smooth
/// colour' class is for comparison with gs, here it would miss a sampling error.
///
const SMOOTH: u8 = 4;

/// An axial shading over the whole page (cause A G1).
fn axial_page(space: &str, function: &str) -> Page {
    page(
        "q 0 0 100 100 re W n /Sh sh Q",
        &format!(
            "<</Shading <</Sh <</ShadingType 2 /ColorSpace {space} /Coords [0 0 100 0] \
             /Extend [true true] /Function {function}>>>>>>"
        ),
    )
}

/// A shading in an NChannel with an unavailable ink (cause A G1): the R9 mixing is nonlinear in t,
/// the reference checks linearity in plate levels, as for the alternate. X at tint x — (0.5x 0 x
/// 0), Cyan at tint c; t ↦ (x, c) = (1 − t, t): C = 1 − (1 − 0.5x)(1 − c) = 0.5 + 0.5t², Y = 1 − t.
/// The twin — the same shading in DeviceCMYK with a type 4 function that computes the mixing
/// (object 103).
#[test]
fn nchannel_shading_mix_not_linear() {
    let nchannel = "[/DeviceN [/X /Cyan] /DeviceCMYK 102 0 R <</Subtype /NChannel /Colorants \
                    <</X [/Separation /X /DeviceCMYK <</FunctionType 2 /Domain [0 1] \
                    /C0 [0 0 0 0] /C1 [0.5 0 1 0] /N 1>>]>> /Process <</ColorSpace /DeviceCMYK \
                    /Components [/Cyan /Magenta /Yellow /Black]>>>>]";
    let objects = |page: Page| {
        Doc::new(vec![page])
            .obj(
                102,
                &stream(
                    "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ exch dup 0.5 mul 1 exch sub 3 -1 roll 1 exch sub mul 1 exch sub exch 0 exch 0 }",
                ),
            )
            .obj(
                103,
                &stream(
                    "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
                    b"{ dup 0.5 mul 0.5 add 1 index 1 exch sub mul 1 exch sub exch 1 exch sub 0 exch 0 }",
                ),
            )
            .bytes()
    };
    let input = objects(axial_page(
        nchannel,
        "<</FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1>>",
    ));
    let twin = objects(axial_page("/DeviceCMYK", "103 0 R"));
    let reference = plates_device(&input, &["X"]);
    let twin = plates(&twin);
    assert_eq!(names(&reference), names(&twin));
    let mut most = 0;
    for ((_, got), (_, want)) in reference[0].iter().zip(&twin[0]) {
        for (a, b) in got.iter().zip(want) {
            most = most.max(a.abs_diff(*b));
        }
    }
    assert!(
        most <= SMOOTH,
        "reference against twin: difference up to {most}"
    );
    // The expectation by the formula in the middle of the row (t ≈ 0.5): C = 0.5 + 0.5t²; by the
    // straight line between the ends (0.5 and 1) it would be 0.75.
    let cyan = &reference[0][0].1;
    let t = 50.5 / 100.0;
    let want = ((0.5 + 0.5 * t * t) * 255.0f32).round() as u8;
    assert!(cyan[50 * 100 + 50].abs_diff(want) <= SMOOTH);
}
