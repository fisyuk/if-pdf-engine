//! A10 of brief S1-43 (the `info` part): `order`, `definitions` (source, alternate, function,
//! equivalent through the hook, pages), `inks_with` on an edited document, `name_bytes`.
mod common;

use common::*;
use ifpdf_content::ColorSpace;
use ifpdf_info::{DefSource, InkKind, Limits, info_with, inks_with, name, name_bytes};
use ifpdf_model::{Document, Name, Object, Put};

/// Separation with a type 2 function in DeviceGray.
fn sep_gray(name: &str) -> String {
    format!(
        "[/Separation /{name} /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.25] /N 1>>]"
    )
}

/// Test hook: the component and the component count of the alternate instead of computing — a check
/// of passing the space and the component number.
fn probe(
    _: &Document,
    space: &ColorSpace,
    component: usize,
    _: &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]> {
    match space {
        ColorSpace::Separation { alternate, .. } | ColorSpace::DeviceN { alternate, .. } => Some([
            component as f64,
            alternate.components() as f64,
            0.123_456,
            1.0,
        ]),
        _ => None,
    }
}

fn data_with(bytes: &[u8]) -> ifpdf_info::Data {
    let doc = open(bytes);
    let report = info_with(&doc, &Limits::default(), Some(probe)).expect("info");
    common::schema::check(&report.data);
    report.data
}

/// (name, kind, order) in the order of `order`.
fn orders(data: &ifpdf_info::Data) -> Vec<(String, InkKind, u32)> {
    let mut list: Vec<_> = data
        .inks
        .iter()
        .map(|ink| (ink.name.clone(), ink.kind, ink.order))
        .collect();
    list.sort_by_key(|entry| entry.2);
    list
}

#[test]
fn order_by_first_registration_page_by_page() {
    let first = format!(
        "<</ColorSpace <</B {} /K {} /L {}>>>>",
        sep("SpotB"),
        sep("Black"),
        sep("All")
    );
    let second = format!(
        "<</ColorSpace <</C {} /A {} /B {}>>>>",
        sep("SpotC"),
        sep("SpotA"),
        sep("SpotB")
    );
    let bytes = Doc::new(vec![
        Page::new(
            b"/B cs 1 scn 0 0 10 10 re f /K cs 1 scn 0 0 5 5 re f /L cs 1 scn 0 0 2 2 re f",
            &first,
        ),
        Page::new(
            b"/C cs 1 scn 0 0 10 10 re f /A cs 1 scn 0 0 5 5 re f /B cs 1 scn 1 1 2 2 re f 1 0 0 0 k 0 0 1 1 re f",
            &second,
        ),
    ])
    .bytes();
    let data = data_with(&bytes);
    assert_eq!(
        orders(&data),
        [
            ("Cyan".into(), InkKind::Process, 1),
            ("Magenta".into(), InkKind::Process, 2),
            ("Yellow".into(), InkKind::Process, 3),
            ("Black".into(), InkKind::Process, 4),
            ("SpotB".into(), InkKind::Spot, 5),
            ("SpotC".into(), InkKind::Spot, 6),
            ("SpotA".into(), InkKind::Spot, 7),
            ("All".into(), InkKind::All, 8),
        ]
    );
    // The order of the field, not of the array: the array is still by kind and name.
    let names: Vec<&str> = data.inks.iter().map(|ink| ink.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "SpotA", "SpotB", "SpotC", "Black", "Cyan", "Magenta", "Yellow", "All"
        ]
    );
}

#[test]
fn order_puts_unregistered_spots_after_registered() {
    // A colourant of a DeviceN that names `All`, beyond the capacity: painted, but without a plate
    // (dropped, S1-148; every other colourant beyond it is registered since S1-172 D8).
    let resources = format!(
        "<</ColorSpace <</Z {} /NV [/DeviceN [/All /SpotB] /DeviceCMYK 103 0 R]>>>>",
        sep("Zed")
    );
    let bytes = Doc::one(
        b"/Z cs 1 scn 0 0 1 1 re f /NV cs 1 1 scn 0 0 1 1 re f",
        &resources,
    )
    .obj(
        103,
        &stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop 0 0 0 1 }",
        ),
    )
    .bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "SpotB").expect("SpotB");
    assert!(spot.plates.is_none() && spot.dropped.is_some());
    // The `All` of the DeviceN is registered as its colourant (gs: the content table's
    // `devn_all_among`); the unregistered SpotB comes after both, though first by its bytes.
    assert_eq!(
        orders(&data),
        [
            ("Zed".into(), InkKind::Spot, 5),
            ("All".into(), InkKind::Spot, 6),
            ("SpotB".into(), InkKind::Spot, 7)
        ]
    );
}

#[test]
fn definitions_by_value_with_pages_and_sources() {
    // Pages 1 and 3 — one definition by value (the function — different objects with equal data),
    // page 2 — alternate DeviceGray.
    let p1 = "<</ColorSpace <</S [/Separation /Spot /DeviceCMYK 200 0 R]>>>>";
    let p2 = format!("<</ColorSpace <</S {}>>>>", sep_gray("Spot"));
    let p3 = "<</ColorSpace <</S [/Separation /Spot /DeviceCMYK 201 0 R]>>>>";
    let function = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{0.5 mul 0 0 0}",
    );
    let bytes = Doc::new(vec![
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", p1),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", &p2),
        Page::new(b"/S cs 1 scn 0 0 10 10 re f", p3),
    ])
    .obj(200, &function)
    .obj(201, &function)
    .bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "Spot").expect("Spot");
    let defs: Vec<_> = spot
        .definitions
        .iter()
        .map(|def| {
            (
                def.source,
                def.alternate.as_str(),
                def.components,
                def.function,
                def.pages.clone(),
            )
        })
        .collect();
    assert_eq!(
        defs,
        [
            (
                DefSource::Separation,
                "DeviceCMYK",
                4,
                Some(4),
                vec![[1, 1], [3, 3]]
            ),
            (
                DefSource::Separation,
                "DeviceGray",
                1,
                Some(2),
                vec![[2, 2]]
            ),
        ]
    );
    // The hook receives the registration space and the component; 4 characters.
    assert_eq!(
        spot.definitions[0].equivalent,
        Some([0.0, 4.0, 0.1235, 1.0])
    );
    // Without the hook — `null`; the rest is equal.
    let plain = common::data(&bytes);
    let without = ink(&plain, InkKind::Spot, "Spot").expect("Spot");
    assert!(
        without
            .definitions
            .iter()
            .all(|def| def.equivalent.is_none())
    );
    assert_eq!(without.definitions.len(), 2);
}

#[test]
fn definitions_devicen_component_and_colorants() {
    // DeviceN [/Cyan /A /B] without `/Colorants` for B, with an entry for A.
    let resources = "<</ColorSpace <</D [/DeviceN [/Cyan /A /B] /DeviceCMYK 102 0 R <</Colorants <</A 103 0 R>>>>]>>>>";
    let bytes = Doc::one(b"/D cs 1 1 1 scn 0 0 10 10 re f", resources)
        .obj(
            102,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{pop pop 0 0 0}",
            ),
        )
        .obj(103, sep_gray("A").as_bytes())
        .bytes();
    let data = data_with(&bytes);
    let a = ink(&data, InkKind::Spot, "A").expect("A");
    let b = ink(&data, InkKind::Spot, "B").expect("B");
    assert_eq!(a.definitions.len(), 1);
    assert_eq!(
        (
            a.definitions[0].source,
            a.definitions[0].alternate.as_str(),
            a.definitions[0].equivalent
        ),
        (
            DefSource::Colorants,
            "DeviceGray",
            Some([0.0, 1.0, 0.1235, 1.0])
        )
    );
    assert_eq!(
        (
            b.definitions[0].source,
            b.definitions[0].alternate.as_str(),
            b.definitions[0].equivalent
        ),
        (
            DefSource::Devicen,
            "DeviceCMYK",
            Some([2.0, 4.0, 0.1235, 1.0])
        )
    );
    // Process — without definitions.
    let cyan = ink(&data, InkKind::Process, "Cyan").expect("Cyan");
    assert!(cyan.definitions.is_empty());
}

#[test]
fn indexed_base_is_separation_source() {
    let resources = format!("<</ColorSpace <</I [/Indexed {} 1 <00ff>]>>>>", sep("Spot"));
    let bytes = Doc::one(b"/I cs 1 sc 0 0 10 10 re f", &resources).bytes();
    let data = data_with(&bytes);
    let spot = ink(&data, InkKind::Spot, "Spot").expect("Spot");
    assert_eq!(spot.definitions[0].source, DefSource::Separation);
}

#[test]
fn inks_with_reads_edited_document() {
    let resources = format!("<</ColorSpace <</S {}>>>>", sep("Spot"));
    let bytes = Doc::one(b"/S cs 1 scn 0 0 10 10 re f", &resources).bytes();
    let mut doc = open(&bytes);
    let before = inks_with(&doc, &Limits::default(), None)
        .expect("inks")
        .inks;
    assert_eq!(before.len(), 1);
    // Edit: a new object in memory — `info` refuses, `inks_with` reads.
    doc.add(Put::Object(Object::Name(Name::new("X"))))
        .expect("edit");
    assert!(info_with(&doc, &Limits::default(), None).is_err());
    let after = inks_with(&doc, &Limits::default(), None)
        .expect("inks of the edited one")
        .inks;
    assert_eq!(after, before);
}

#[test]
fn name_bytes_inverts_name() {
    for bytes in [
        &b"PANTONE 185 C"[..],
        b"A#C4",
        b"A\xC4",
        "Голубой #1".as_bytes(),
        b"#",
        b"",
    ] {
        assert_eq!(name_bytes(&name(bytes)).expect("reversible"), bytes);
    }
    assert_eq!(name_bytes("#2a").expect("asterisk"), b"*");
    assert_eq!(name_bytes("#2A#41").expect("letter case"), b"*A");
    assert!(name_bytes("A#4").is_err());
    assert!(name_bytes("A#zz").is_err());
}

/// Re-review of the fixes, M2: two pages, each with a direct Separation `/S` with a direct type 3
/// function nested `levels` times; the functions differ only at the very depth. Beyond the limit
/// the definition signatures stay separate, as with shallow nesting (the unknown part of a direct
/// value is the registration's own), and there is a note `info.limit`; with the shallow one — none.
#[test]
fn deep_direct_definitions_stay_apart() {
    fn nested(levels: usize, c1: &str) -> String {
        let mut function =
            format!("<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1>>");
        for _ in 0..levels {
            function = format!(
                "<</FunctionType 3 /Domain [0 1] /Functions [{function}] /Bounds [] /Encode [0 1]>>"
            );
        }
        function
    }
    let split = |levels: usize| {
        let page = |c1: &str| {
            Page::new(
                b"/CS cs 1 scn 0 0 10 10 re f",
                &format!(
                    "<</ColorSpace <</CS [/Separation /S /DeviceCMYK {}]>>>>",
                    nested(levels, c1)
                ),
            )
        };
        let bytes = Doc::new(vec![page("1 0 0 0"), page("0 1 0 0")]).bytes();
        let report = ifpdf_info::info(&open(&bytes), &Limits::default()).expect("info");
        let ink = report
            .data
            .inks
            .iter()
            .find(|ink| ink.name == "S")
            .expect("S");
        let pages: Vec<_> = ink
            .definitions
            .iter()
            .map(|definition| definition.pages.clone())
            .collect();
        let limited = report.notes.iter().any(|note| note.code == "info.limit");
        (pages, limited)
    };
    let (shallow, shallow_limited) = split(3);
    assert_eq!(shallow.len(), 2, "{shallow:?}");
    assert!(!shallow_limited);
    let (deep, deep_limited) = split(8);
    assert_eq!(deep, shallow);
    assert!(deep_limited);
}
