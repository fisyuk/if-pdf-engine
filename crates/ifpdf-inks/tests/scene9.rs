//! The names `""`, `N`, `No`, `Non` — inks of the plan and of the info, as the spot inks of the
//! renderer; `None` — not an ink. Relations: plan = info; the output of the conversion of `N` to
//! process = the input on a device without `N`; the spot plates of the renderer = the Spot inks of
//! the info ('one set').
//!
#[path = "../../ifpdf-info/tests/common/mod.rs"]
mod common;
mod support;

use std::collections::BTreeSet;

use common::{Doc, sep, stream};
use ifpdf_info::InkKind;
use ifpdf_inks::{Convert, Ticket, plan};
use support::*;

//
const NAMES: [&str; 4] = ["", "N", "No", "Non"];

/// A scene 9 page: the space `/X space`, a fill with the tints `fill`; object 100 — the function of
/// the DeviceN alternate `[c n]` → (c, 0, 0, 0).
fn s9(space: &str, fill: &str) -> Vec<u8> {
    Doc::one(
        format!("/X cs {fill} scn 0 0 100 100 re f").as_bytes(),
        &format!("<</ColorSpace <</X {space}>>>>"),
    )
    .obj(
        100,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop 0 0 0 }",
        ),
    )
    .bytes()
}

/// Separation `/name` at tint 1, the alternate DeviceCMYK M 100.
fn s9_separation(name: &str) -> Vec<u8> {
    s9(&sep(name), "1")
}

/// DeviceN `[/Cyan /N]` at tints 0.6 0.8.
fn s9_device_n() -> Vec<u8> {
    s9("[/DeviceN [/Cyan /N] /DeviceCMYK 100 0 R]", "0.6 0.8")
}

/// Scene 9 pages (a): (case, bytes).
fn cases() -> Vec<(String, Vec<u8>)> {
    let mut cases: Vec<(String, Vec<u8>)> = NAMES
        .iter()
        .map(|name| (format!("Separation /{name}"), s9_separation(name)))
        .collect();
    cases.push(("DeviceN [/Cyan /N]".to_string(), s9_device_n()));
    cases
}

/// Spot inks of the info of the document.
fn info_spots(bytes: &[u8]) -> BTreeSet<String> {
    ifpdf_info::inks_with(&open(bytes), &ifpdf_info::Limits::default(), None)
        .expect("info")
        .inks
        .into_iter()
        .filter(|ink| ink.kind == InkKind::Spot)
        .map(|ink| ink.name)
        .collect()
}

fn convert(inks: &[&str]) -> Ticket {
    Ticket {
        convert: Some(Convert {
            inks: inks.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }),
    }
}

/// The plan of a scene 9 page sees the ink (a) of its name, as the info; `None` — not an ink.
#[test]
fn plan_has_none_prefix_names() {
    for name in NAMES {
        let bytes = s9_separation(name);
        let planned = plan(&open(&bytes), &Ticket::default()).expect("plan");
        let spots: BTreeSet<String> = planned
            .inks
            .iter()
            .filter(|ink| ink.kind == InkKind::Spot)
            .map(|ink| ink.name.clone())
            .collect();
        assert_eq!(spots, BTreeSet::from([name.to_string()]), "/{name}");
        assert!(ifpdf_inks::plan::ink(name.as_bytes()), "/{name}");
    }
    let planned = plan(&open(&s9_device_n()), &Ticket::default()).expect("plan");
    assert!(
        planned
            .inks
            .iter()
            .any(|ink| ink.kind == InkKind::Spot && ink.name == "N"),
        "{:?}",
        planned.inks
    );
    let planned = plan(&open(&s9_separation("None")), &Ticket::default()).expect("plan");
    assert!(
        planned.inks.iter().all(|ink| ink.name != "None"),
        "{:?}",
        planned.inks
    );
    assert!(!ifpdf_inks::plan::ink(b"None"));
}

/// Conversion of `N` to process: the output on an ordinary device = the input on a device without
/// `N`; `N` is not in the output.
#[test]
fn convert_n_equals_unavailable() {
    for (case, input) in [
        ("Separation /N", s9_separation("N")),
        ("DeviceN [/Cyan /N]", s9_device_n()),
    ] {
        let edited = edit(&input, &convert(&["N"])).unwrap_or_else(|e| panic!("{case}: {e:?}"));
        assert_ne!(edited.bytes, input, "{case}: there is an edit");
        assert_eq!(
            plates(&edited.bytes),
            plates_device(&input, &["N"]),
            "{case}"
        );
        assert!(!info_spots(&edited.bytes).contains("N"), "{case}");
    }
}

/// 'One set': the spot plates of the renderer (after C, M, Y, K) = the Spot inks of the info with a
/// plate on the page = the Spot inks painted on it (`plates` — the plate rule of the interpreter,
/// `painted` — the ink rule of the info).
#[test]
fn render_plates_are_info_spots() {
    for (case, bytes) in cases() {
        let rendered: BTreeSet<String> = plates(&bytes)[0][4..]
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let inks = common::data(&bytes).inks;
        let spots = |field: fn(&ifpdf_info::InkData) -> bool| -> BTreeSet<String> {
            inks.iter()
                .filter(|ink| ink.kind == InkKind::Spot && field(ink))
                .map(|ink| ink.name.clone())
                .collect()
        };
        assert_eq!(
            rendered,
            spots(|ink| ink.plates.is_some()),
            "{case}: plates"
        );
        assert_eq!(
            rendered,
            spots(|ink| ink.painted.is_some()),
            "{case}: painted"
        );
    }
}

// `/Process /Components` of a CMYK `/Process` (ISO 32000-2 §8.6.6.5) ----

/// `/Components` names of the C5b pages.
const C5B_COMPONENTS: [&str; 4] = ["Cy", "Ma", "Ye", "Bk"];

/// C5b page: NChannel `[names]` with `/Process << /ColorSpace /DeviceCMYK /Components
/// [components] >>` and attributes `extra`, tones `fill` on `0 0 100 100`; then `content`
/// (with it, resource `/S` — Separation `/Cy`). Object 100 — tint function (alternate
/// paints nothing).
fn c5b(names: &[&str], components: &[&str], extra: &str, fill: &str, content: &str) -> Vec<u8> {
    let list = |items: &[&str]| -> String {
        items
            .iter()
            .map(|name| format!("/{name}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let domain = vec!["0 1"; names.len()].join(" ");
    let pops = vec!["pop"; names.len()].join(" ");
    let separation = match content.is_empty() {
        true => String::new(),
        false => format!("/S {}", sep("Cy")),
    };
    Doc::one(
        format!("/X cs {fill} scn 0 0 100 100 re f {content}").as_bytes(),
        &format!(
            "<</ColorSpace <</X [/DeviceN [{}] /DeviceCMYK 100 0 R <</Subtype /NChannel \
             /Process <</ColorSpace /DeviceCMYK /Components [{}]>> {extra}>>] {separation}>>>>",
            list(names),
            list(components),
        ),
    )
    .obj(
        100,
        &stream(
            &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1 0 1]"),
            format!("{{ {pops} 0 0 0 0 }}").as_bytes(),
        ),
    )
    .bytes()
}

/// C5b pages: (case, bytes, the page renamed to Cyan…Black by place).
fn c5b_cases() -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
    let names = ["Cy", "Ma", "Ye", "Bk", "SpotA"];
    let renamed = ["Cyan", "Magenta", "Yellow", "Black", "SpotA"];
    let fill = "0.1 0.2 0.3 0.4 0.5";
    let colorants = format!("/Colorants <</Cy {} /SpotA {}>>", sep("Cy"), sep("SpotA"));
    let renamed_colorants = format!("/Colorants <</SpotA {}>>", sep("SpotA"));
    vec![
        (
            "[/Cy /Ma /Ye /Bk /SpotA]",
            c5b(&names, &C5B_COMPONENTS, "", fill, ""),
            c5b(&renamed, &renamed[..4], "", fill, ""),
        ),
        (
            "[/Cy /Bk] of [/Bk /Cy /Ma /Ye]",
            c5b(&["Cy", "Bk"], &["Bk", "Cy", "Ma", "Ye"], "", "0.2 0.6", ""),
            c5b(
                &["Magenta", "Cyan"],
                &["Cyan", "Magenta", "Yellow", "Black"],
                "",
                "0.2 0.6",
                "",
            ),
        ),
        (
            "/Colorants with /Cy",
            c5b(&names, &C5B_COMPONENTS, &colorants, fill, ""),
            c5b(&renamed, &renamed[..4], &renamed_colorants, fill, ""),
        ),
    ]
}

/// C5b, one ink set: a `/Components` name of a CMYK `/Process` is the process ink of its
/// place in `ifpdf-info` (no Spot), not a plan ink (`Plan::defined` over no inks lists the
/// whole plan set), and no render plate; spot plates of the render = info spots with
/// plates = info spots painted; plates of each case = those of the page renamed to
/// Cyan…Black by place.
#[test]
fn components_are_process_inks() {
    for (case, bytes, renamed) in c5b_cases() {
        let spots = info_spots(&bytes);
        assert!(
            C5B_COMPONENTS.iter().all(|name| !spots.contains(*name)),
            "{case}: {spots:?}"
        );
        assert_eq!(spots, info_spots(&renamed), "{case}");
        let inks = common::data(&bytes).inks;
        let process = |inks: &[ifpdf_info::InkData]| -> BTreeSet<String> {
            inks.iter()
                .filter(|ink| ink.kind == InkKind::Process && ink.painted.is_some())
                .map(|ink| ink.name.clone())
                .collect()
        };
        assert_eq!(
            process(&inks),
            process(&common::data(&renamed).inks),
            "{case}"
        );
        let planned = plan(&open(&bytes), &Ticket::default()).expect("plan");
        let universe = planned.defined(&[]);
        assert!(
            C5B_COMPONENTS
                .iter()
                .all(|name| !universe.contains(&name.to_string())),
            "{case}: {universe:?}"
        );
        let rendered: BTreeSet<String> = plates(&bytes)[0][4..]
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let with = |field: fn(&ifpdf_info::InkData) -> bool| -> BTreeSet<String> {
            inks.iter()
                .filter(|ink| ink.kind == InkKind::Spot && field(ink))
                .map(|ink| ink.name.clone())
                .collect()
        };
        assert_eq!(rendered, with(|ink| ink.plates.is_some()), "{case}: plates");
        assert_eq!(
            rendered,
            with(|ink| ink.painted.is_some()),
            "{case}: painted"
        );
        assert_eq!(plates(&bytes), plates(&renamed), "{case}: render");
    }
}

/// C5b, conversion never takes a `/Components` name: converting `SpotA` of the NChannel
/// and `Cy` of a Separation on the same page gives the plates of the input on a device
/// without that ink; the NChannel component `Cy` stays a process component.
#[test]
fn convert_skips_components() {
    let names = ["Cy", "Ma", "Ye", "Bk", "SpotA"];
    let colorants = format!("/Colorants <</SpotA {}>>", sep("SpotA"));
    let input = c5b(
        &names,
        &C5B_COMPONENTS,
        &colorants,
        "0.1 0.2 0.3 0.4 0.5",
        "/S cs 1 scn 10 10 20 20 re f",
    );
    for ink in ["SpotA", "Cy"] {
        let edited = edit(&input, &convert(&[ink])).unwrap_or_else(|e| panic!("{ink}: {e:?}"));
        assert_ne!(edited.bytes, input, "{ink}: edited");
        assert_eq!(
            plates(&edited.bytes),
            plates_device(&input, &[ink]),
            "{ink}"
        );
        assert!(!info_spots(&edited.bytes).contains(ink), "{ink}");
    }
}

/// C5b, the plan reads the CMYK test and `/Components` as parsing does: an ICCBased `/Process`
/// whose profile has a real `/N 4.0` is CMYK, and a non-name element of `/Components` is
/// skipped before the first four names are taken. Info spots = plan set: no `/Components` name
/// in either, `SpotA` in both.
#[test]
fn components_read_as_parsing() {
    let bytes = Doc::one(
        b"/X cs 0.1 0.2 0.3 0.4 0.5 scn 0 0 100 100 re f",
        "<</ColorSpace <</X [/DeviceN [/Cy /Ma /Ye /Bk /SpotA] /DeviceCMYK 100 0 R <</Subtype \
         /NChannel /Process <</ColorSpace [/ICCBased 101 0 R] /Components [/Cy 5 /Ma /Ye \
         /Bk]>>>>]>>>>",
    )
    .obj(
        100,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop pop pop pop 0 0 0 0 }",
        ),
    )
    .obj(101, &stream("/N 4.0", b"not a profile"))
    .bytes();
    let spots = info_spots(&bytes);
    let planned = plan(&open(&bytes), &Ticket::default()).expect("plan");
    let universe = planned.defined(&[]);
    for name in C5B_COMPONENTS {
        assert!(!spots.contains(name), "info: {spots:?}");
        assert!(!universe.contains(&name.to_string()), "plan: {universe:?}");
    }
    assert!(spots.contains("SpotA"), "info: {spots:?}");
    assert!(
        universe.contains(&"SpotA".to_string()),
        "plan: {universe:?}"
    );
}
