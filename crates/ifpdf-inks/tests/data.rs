//! `info` with the equivalent evaluator (`order` = the order of the `separate` plates,
//! `definitions`, `equivalent` = the equivalent of the renderer plate); A9 (determinism in a
//! process) — in the product (`pdfe-ink-manager/tests/data.rs`), the determinism of the conversion
//! — `convert_images.rs`.
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use common::{Doc, Page, form, stream};
use ifpdf_info::{DefSource, Limits, info_with};
use ifpdf_render::{Options, render};
use support::*;

/// Two pages: B, then A (p. 1), C (p. 2); A — DeviceCMYK, B — DeviceGray, C — Lab; X — only in a
/// non-printing annotation, U — only in an unused resource, H — only by a type 5 halftone key.
fn sample() -> Vec<u8> {
    let first = "<</ColorSpace <</B [/Separation /B /DeviceGray 101 0 R] /A [/Separation /A /DeviceCMYK 100 0 R] \
        /U [/Separation /U /DeviceCMYK 100 0 R]>> \
        /ExtGState <</H <</HT <</Type /Halftone /HalftoneType 5 /Default 105 0 R /H 105 0 R>>>>>>>>";
    let second = "<</ColorSpace <</C [/Separation /C [/Lab <</WhitePoint [0.9505 1 1.089]>>] 102 0 R] \
        /A2 [/Separation /A /DeviceGray 101 0 R]>>>>";
    Doc::new(vec![
        Page::new(
            b"/B cs 1 scn 0 0 10 10 re f /A cs 1 scn 20 0 10 10 re f /H gs",
            first,
        )
        .extra(" /MediaBox [0 0 100 100] /Annots [110 0 R]"),
        Page::new(
            b"/C cs 1 scn 0 0 10 10 re f /A2 cs 1 scn 20 0 10 10 re f",
            second,
        )
        .extra(" /MediaBox [0 0 100 100]"),
    ])
    .obj(
        100,
        b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.2 0.7 0.1 0.05] /N 1>>",
    )
    .obj(
        101,
        b"<</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.25] /N 1>>",
    )
    .obj(
        102,
        &stream(
            "/FunctionType 4 /Domain [0 1] /Range [0 100 -128 127 -128 127]",
            b"{dup 100 mul exch pop 40 20}",
        ),
    )
    .obj(
        105,
        b"<</Type /Halftone /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction /Round>>",
    )
    .obj(
        110,
        b"<</Type /Annot /Subtype /Square /Rect [50 50 60 60] /F 0 /AP <</N 111 0 R>>>>",
    )
    .obj(
        111,
        &form(
            b"/X cs 1 scn 0 0 5 5 re f",
            "<</ColorSpace <</X [/Separation /X /DeviceCMYK 100 0 R]>>>>",
            "",
        ),
    )
    .bytes()
}

/// Order of the `separate` plates by the document: the first appearance of the name, page by page.
fn plate_order(bytes: &[u8]) -> Vec<String> {
    let mut order = Vec::new();
    for page in plates(bytes) {
        for (name, _) in page {
            if !order.contains(&name) {
                order.push(name);
            }
        }
    }
    order
}

#[test]
fn a10_info_fields() {
    let bytes = sample();
    let doc = open(&bytes);
    let report = info_with(&doc, &Limits::default(), Some(ifpdf_inks::equivalent)).expect("info");
    let inks = &report.data.inks;
    // `order` — the order of the `separate` plates (process 1–4 always).
    let mut by_order: Vec<(u32, String)> = inks
        .iter()
        .map(|ink| (ink.order, ink.name.clone()))
        .collect();
    by_order.sort();
    let plates: Vec<String> = plate_order(&bytes)
        .into_iter()
        .filter(|name| inks.iter().any(|ink| ink.name == *name))
        .collect();
    let ordered: Vec<String> = by_order.into_iter().map(|(_, name)| name).collect();
    assert_eq!(ordered, plates);
    assert_eq!(ordered, ["B", "A", "C"]);
    // Definitions: A — two (DeviceCMYK on p. 1, DeviceGray on p. 2).
    let a = inks.iter().find(|ink| ink.name == "A").expect("A");
    let defs: Vec<_> = a
        .definitions
        .iter()
        .map(|def| {
            (
                def.source,
                def.alternate.as_str(),
                def.pages.clone(),
                def.equivalent,
            )
        })
        .collect();
    assert_eq!(
        defs,
        [
            (
                DefSource::Separation,
                "DeviceCMYK",
                vec![[1, 1]],
                Some([0.2, 0.7, 0.1, 0.05])
            ),
            (
                DefSource::Separation,
                "DeviceGray",
                vec![[2, 2]],
                Some([0.0, 0.0, 0.0, 0.75])
            ),
        ]
    );
    let c = inks.iter().find(|ink| ink.name == "C").expect("C");
    assert_eq!(
        (
            c.definitions[0].alternate.as_str(),
            c.definitions[0].equivalent
        ),
        ("Lab", None)
    );
    // Without a hook — `null`.
    let plain = info_with(&doc, &Limits::default(), None).expect("info");
    assert!(
        plain
            .data
            .inks
            .iter()
            .flat_map(|ink| ink.definitions.iter())
            .all(|def| def.equivalent.is_none())
    );
}

/// The equivalent of `definitions` = the equivalent of the renderer plate (frac 0…32760).
#[test]
fn a10_equivalent_matches_render() {
    let bytes = sample();
    let doc = open(&bytes);
    let report = info_with(&doc, &Limits::default(), Some(ifpdf_inks::equivalent)).expect("info");
    let page = doc.page(1).expect("page").expect("page");
    let rendered = render(&doc, &page, &Options::new(72)).expect("render");
    let mut checked = 0;
    for plane in &rendered.plates.planes {
        let name = ifpdf_info::name(plane.name.as_bytes());
        let Some(ink) = report.data.inks.iter().find(|ink| ink.name == name) else {
            continue;
        };
        let (Some(def), Some(frac)) = (ink.definitions.first(), plane.equivalent) else {
            continue;
        };
        let Some(ours) = def.equivalent else { continue };
        for (value, frac) in ours.iter().zip(frac) {
            let diff = (value * 32760.0 - f64::from(frac)).abs();
            assert!(diff <= 2.0, "{name}: {ours:?} against {frac:?}");
        }
        checked += 1;
    }
    assert_eq!(checked, 2, "A and B");
}
