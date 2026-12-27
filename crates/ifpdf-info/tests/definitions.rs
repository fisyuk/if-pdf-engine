//! `order`, `definitions` (source, alternate, function, equivalent through the hook, pages),
//! `inks_with` on an edited document, `name_bytes`.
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
    // (dropped).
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

/// Two pages, each with a direct Separation `/S` with a direct type 3 function nested `levels`
/// times; the functions differ only at the very depth. Beyond the limit the definition signatures
/// stay separate, as with shallow nesting (the unknown part of a direct value is the registration's
/// own), and there is a note `info.limit`; with the shallow one — none.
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

/// (source, alternate) of each definition of the spot ink `name`.
fn sources(data: &ifpdf_info::Data, name: &str) -> Vec<(DefSource, String)> {
    ink(data, InkKind::Spot, name)
        .unwrap_or_else(|| panic!("no ink {name}"))
        .definitions
        .iter()
        .map(|def| (def.source, def.alternate.clone()))
        .collect()
}

/// Every definition of an ink that the spaces of a page give, one ink per way of setting the
/// second one; `inks_with` lists the same, and two runs over one file give the same bytes.
///
#[test]
fn every_definition_a_page_sets() {
    use DefSource::{Colorants, Devicen, Separation};
    // The spaces by resource name: `S…` a Separation over DeviceCMYK, `G…` one over DeviceGray.
    let mut spaces = String::new();
    let mut space = |name: &str, value: String| spaces.push_str(&format!("/{name} {value} "));
    let devicen = |names: &str, attributes: &str| {
        format!("[/DeviceN [{names}] /DeviceCMYK 100 0 R {attributes}]")
    };
    for name in [
        "Kind",
        "Devn",
        "Colr",
        "Ref",
        "Name",
        "Unpainted",
        "Form",
        "Sh",
        "Pat",
        "Img",
        "Ix",
        "Inl",
        "Mask",
    ] {
        space(&format!("S{name}"), sep(name));
    }
    space("STint", sep("Tint"));
    space("GTint", sep("Tint").replace("0 1 0 0", "1 0 0 0"));
    space("GKind", sep_gray("Kind"));
    space("SEqual", "101 0 R".into());
    space("GEqual", "102 0 R".into());
    space("GDevn", devicen("/Devn /Other", ""));
    space("SNdev", devicen("/Ndev /Other", ""));
    space("GNdev", sep("Ndev"));
    let entry = |name: &str, value: &str| {
        devicen(
            &format!("/{name} /Other"),
            &format!("<</Colorants <</{name} {value}>>>>"),
        )
    };
    space("GColr", entry("Colr", &sep_gray("Colr")));
    space("GRef", entry("Ref", "103 0 R"));
    space("GName", entry("Name", "/Held"));
    space("Held", sep_gray("Name"));
    space("GUnpainted", sep_gray("Unpainted"));
    space("GIx", format!("[/Indexed {} 1 <00FF>]", sep_gray("Ix")));
    space("GInl", sep_gray("Inl"));
    // Deeper than a signature is written: equal to nothing but itself.
    let mut deep = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>".to_owned();
    for _ in 0..8 {
        deep = format!(
            "<</FunctionType 3 /Domain [0 1] /Functions [{deep}] /Bounds [] /Encode [0 1]>>"
        );
    }
    space("SDeep", format!("[/Separation /Deep /DeviceGray {deep}]"));
    let mut content = String::new();
    for name in [
        "Tint",
        "Kind",
        "Equal",
        "Devn",
        "Ndev",
        "Colr",
        "Ref",
        "Name",
        "Unpainted",
        "Form",
        "Sh",
        "Pat",
        "Img",
        "Ix",
        "Inl",
        "Mask",
        "Deep",
    ] {
        content.push_str(&format!("/S{name} cs\n"));
    }
    content.push_str("/GTint cs 1 scn 0 0 9 9 re f\n");
    for name in [
        "Kind",
        "Equal",
        "Devn",
        "Ndev",
        "Colr",
        "Ref",
        "Name",
        "Unpainted",
        "Ix",
    ] {
        content.push_str(&format!("/G{name} cs\n"));
    }
    content.push_str(
        "/SDeep cs /FmForm Do /ImImg Do /ShSh sh /Pattern cs /PPat scn 0 0 9 9 re f\n\
         BI /W 1 /H 1 /BPC 8 /CS /GInl ID 0 EI\n/GsMask gs 0 0 9 9 re f",
    );
    let shading = |name: &str| {
        format!(
            "<</ShadingType 2 /Coords [0 0 9 0] /Function <</FunctionType 2 /Domain [0 1] /N 1>> /ColorSpace {}>>",
            sep_gray(name)
        )
    };
    let resources = format!(
        "<</ColorSpace <<{spaces}>> /XObject <</FmForm 104 0 R /ImImg 105 0 R>> \
         /Shading <</ShSh {}>> /Pattern <</PPat <</PatternType 2 /Shading {}>>>> \
         /ExtGState <</GsMask <</SMask <</S /Luminosity /G 106 0 R>>>>>>>>",
        shading("Sh"),
        shading("Pat")
    );
    let inner = |name: &str| format!("<</ColorSpace <</G {}>>>>", sep_gray(name));
    let bytes = Doc::one(content.as_bytes(), &resources)
        .obj(
            100,
            &stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{0 0}",
            ),
        )
        .obj(101, sep("Equal").as_bytes())
        .obj(102, sep("Equal").as_bytes())
        .obj(103, sep_gray("Ref").as_bytes())
        .obj(104, &form(b"/G cs", &inner("Form"), ""))
        .obj(
            105,
            &stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {}",
                    sep_gray("Img")
                ),
                b"0",
            ),
        )
        .obj(
            106,
            &form(
                b"/G cs 1 scn 0 0 9 9 re f",
                &inner("Mask"),
                " /Group <</S /Transparency /CS /DeviceGray>>",
            ),
        )
        .bytes();
    let data = data_with(&bytes);
    let (cmyk, gray) = ("DeviceCMYK", "DeviceGray");
    for (name, wanted) in [
        ("Tint", vec![(Separation, cmyk), (Separation, cmyk)]),
        ("Kind", vec![(Separation, cmyk), (Separation, gray)]),
        ("Equal", vec![(Separation, cmyk)]),
        ("Devn", vec![(Separation, cmyk), (Devicen, cmyk)]),
        ("Ndev", vec![(Devicen, cmyk), (Separation, cmyk)]),
        ("Colr", vec![(Separation, cmyk), (Colorants, gray)]),
        ("Ref", vec![(Separation, cmyk), (Colorants, gray)]),
        ("Name", vec![(Separation, cmyk), (Colorants, gray)]),
        ("Unpainted", vec![(Separation, cmyk), (Separation, gray)]),
        ("Form", vec![(Separation, cmyk), (Separation, gray)]),
        ("Sh", vec![(Separation, cmyk), (Separation, gray)]),
        ("Pat", vec![(Separation, cmyk), (Separation, gray)]),
        ("Img", vec![(Separation, cmyk), (Separation, gray)]),
        ("Ix", vec![(Separation, cmyk), (Separation, gray)]),
        ("Inl", vec![(Separation, cmyk), (Separation, gray)]),
        ("Mask", vec![(Separation, cmyk)]),
        ("Deep", vec![(Separation, gray)]),
    ] {
        let wanted: Vec<_> = wanted
            .into_iter()
            .map(|(source, alternate)| (source, alternate.to_owned()))
            .collect();
        assert_eq!(sources(&data, name), wanted, "{name}");
    }
    let listed = inks_with(&open(&bytes), &Limits::default(), Some(probe)).expect("inks");
    for ink in &listed.inks {
        let same = data.inks.iter().find(|same| same.name == ink.name);
        assert_eq!(
            Some(&ink.definitions),
            same.map(|same| &same.definitions),
            "{}",
            ink.name
        );
    }
    let json = |data: &ifpdf_info::Data| serde_json::to_string(data).expect("json");
    assert_eq!(json(&data), json(&data_with(&bytes)));
}

/// The order is that of the first setting over the document, not of the definitions that lead
/// a page, and the pages of a definition are all those that set it.
#[test]
fn definitions_in_order_of_setting_with_all_pages() {
    let page = |content: &[u8], spaces: &[(&str, &str)]| {
        let spaces: String = spaces
            .iter()
            .map(|(name, alternate)| {
                let zero = vec!["0"; if *alternate == "DeviceRGB" { 3 } else { 1 }].join(" ");
                format!(
                    "/{name} [/Separation /X /{alternate} <</FunctionType 2 /Domain [0 1] /C0 [{zero}] /C1 [{zero}] /N 1>>] "
                )
            })
            .collect();
        Page::new(content, &format!("<</ColorSpace <<{spaces}>>>>"))
    };
    let bytes = Doc::new(vec![
        page(b"/A cs /B cs", &[("A", "DeviceGray"), ("B", "DeviceRGB")]),
        Page::new(b"/C cs", &format!("<</ColorSpace <</C {}>>>>", sep("X"))),
        page(b"/B cs", &[("B", "DeviceRGB")]),
    ])
    .bytes();
    let data = data_with(&bytes);
    let got: Vec<_> = ink(&data, InkKind::Spot, "X")
        .expect("X")
        .definitions
        .iter()
        .map(|def| (def.alternate.as_str(), def.pages.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("DeviceGray", vec![[1, 1]]),
            ("DeviceRGB", vec![[1, 1], [3, 3]]),
            ("DeviceCMYK", vec![[2, 2]]),
        ]
    );
}

/// The `/C1` of the tint transform of a Separation as its equivalent.
fn tint_end(
    _: &Document,
    space: &ColorSpace,
    _: usize,
    _: &mut ifpdf_model::filter::Work,
) -> Option<[f64; 4]> {
    let ColorSpace::Separation { tint, .. } = space else {
        return None;
    };
    match tint.object()?.as_dict()?.get(b"C1")? {
        Object::Array(items) => match items.first()? {
            Object::Real(real) => Some([real.value(), 0.0, 0.0, 0.0]),
            _ => None,
        },
        _ => None,
    }
}

/// 300 definitions of one ink on a page: 256 are listed, the first registration first,
/// and one note names the ink.
#[test]
fn definitions_of_an_ink_on_a_page_are_bounded() {
    let mut spaces = String::new();
    let mut content = String::new();
    for index in (1..=300).rev() {
        spaces.push_str(&format!(
            "/S{index} [/Separation /X /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.{index:03}] /N 1>>] "
        ));
        content.push_str(&format!("/S{index} cs "));
    }
    let bytes = Doc::one(content.as_bytes(), &format!("<</ColorSpace <<{spaces}>>>>")).bytes();
    let report = info_with(&open(&bytes), &Limits::default(), Some(tint_end)).expect("info");
    let x = ink(&report.data, InkKind::Spot, "X").expect("X");
    let ends: Vec<f64> = x
        .definitions
        .iter()
        .map(|def| def.equivalent.expect("equivalent")[0])
        .collect();
    let set: Vec<f64> = (45..=300).rev().map(|k| f64::from(k) / 1000.0).collect();
    assert_eq!(ends, set);
    let limits: Vec<_> = report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .collect();
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert!(limits[0].text.contains("X has more than 256"), "{limits:?}");
}

/// One content and one resource dictionary serve 51 pages, each with two inks past the bound of
/// a page and with names of 2 kB. The notes have a bound of their own, the rest is one number,
/// and a name is cut between two characters.
#[test]
fn notes_of_the_definition_bounds_are_bounded() {
    const PAGES: usize = 51;
    let mut spaces = String::new();
    let mut content = String::new();
    for ink in ["A", "BB"] {
        let name = format!("{ink}{}", "é".repeat(1000));
        for index in 1..=257 {
            spaces.push_str(&format!(
                "/{ink}{index} [/Separation /{name} /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.{index:03}] /N 1>>] "
            ));
            content.push_str(&format!("/{ink}{index} cs "));
        }
    }
    let pages = (0..PAGES)
        .map(|_| Page::new(content.as_bytes(), "900 0 R"))
        .collect();
    let bytes = Doc::new(pages)
        .obj(900, format!("<</ColorSpace <<{spaces}>>>>").as_bytes())
        .bytes();
    let report = info_with(&open(&bytes), &Limits::default(), None).expect("info");
    let limits: Vec<&str> = report
        .notes
        .iter()
        .filter(|note| note.code == "info.limit")
        .map(|note| note.text.as_str())
        .collect();
    let (rest, named) = limits.split_last().expect("notes");
    assert!(rest.contains(" 2 more notes "), "{rest}");
    assert_eq!(named.len() + 2, 2 * PAGES);
    for (index, text) in named.iter().enumerate() {
        // 127 bytes: the cut of the first name falls between two characters, that of the second
        // inside one.
        let cut =
            [("A", 63), ("BB", 62)].map(|(ink, count)| format!("{ink}{}…", "é".repeat(count)));
        assert_eq!(
            *text,
            format!(
                "page {}: ink definitions: {} has more than 256 distinct definitions on the page; the further ones are not listed",
                index / 2 + 1,
                cut[index % 2]
            )
        );
    }
}
