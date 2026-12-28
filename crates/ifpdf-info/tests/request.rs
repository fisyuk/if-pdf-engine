//! `info_request` — mixing hints per ink (T1), raw object trees (T2), screening per painted object
//! (T3). The inks painted under each set of layers (T2). The files are synthetic; the private keys
//! are invented.
mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::time::Duration;

use common::*;
use ifpdf_info::{
    Data, HintFrom, InkKind, InkValues, LayerInk, LayerInks, MixingData, Request, ScreenData,
    Screening, SpotFunction, TREE_NODES, Transfer, Tree, info_request, info_with, inks_with,
};
use ifpdf_model::{Document, Object};

fn run(bytes: &[u8], request: &Request) -> ifpdf_info::Report {
    let doc = open(bytes);
    let report = info_request(&doc, request, &ifpdf_host::Cancel::new()).expect("no refusal");
    schema::check(&report.data);
    report
}

/// `call`'s result, once `call` has spent less than `bound` of the test thread's CPU time. The
/// info calls run on the calling thread, so the work of other processes on a loaded machine does
/// not enter this clock as it enters the wall clock. A sample at or above the bound is taken
/// again, up to `cpu_time::TRIES` samples, and the first below passes: a stretch of load passes,
/// work that grows fails every sample.
fn cpu_below<T>(bound: Duration, mut call: impl FnMut() -> T) -> T {
    let mut samples = Vec::new();
    for _ in 0..cpu_time::TRIES {
        let (spent, result) = cpu_time::spent(&mut call);
        if spent < bound {
            return result;
        }
        samples.push(spent);
    }
    panic!("thread CPU time at or above {bound:?} in every sample: {samples:?}");
}

/// The test sampler: (i/255)^N, N read from the function it gets.
fn hook(
    _: &Document,
    function: &ifpdf_model::Value,
    _: &mut ifpdf_model::filter::Work,
) -> Option<Vec<f32>> {
    let n = match function.dict()?.get(b"N")? {
        Object::Int(n) => *n as i32,
        _ => return None,
    };
    Some((0..256).map(|i| (i as f32 / 255.0).powi(n)).collect())
}

fn mixing<'a>(data: &'a Data, kind: InkKind, name: &str) -> &'a [MixingData] {
    &ink(data, kind, name).expect("the ink").mixing
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| name.to_string()).collect()
}

fn samples_are(entry: &MixingData, power: i32) {
    let samples = entry
        .dot_gain
        .as_ref()
        .and_then(|gain| gain.samples.as_ref())
        .expect("samples");
    assert_eq!(samples.len(), 256);
    for (i, value) in samples.iter().enumerate() {
        let expected = (i as f64 / 255.0).powi(power);
        assert!((value - expected).abs() < 1e-4, "sample {i}: {value}");
    }
}

/// A DeviceN space over `names` with the 2-in or 1-in tint `tint` and the attributes `attributes`.
fn devicen(names: &str, tint: &str, attributes: &str) -> String {
    format!("[/DeviceN [{names}] /DeviceCMYK {tint} {attributes}]")
}

fn t1_file() -> Vec<u8> {
    let n2 = devicen("/Spot1 /Spot3", "104 0 R", "101 0 R");
    let page1 = format!("<</ColorSpace <</N {n2}>>>>");
    let page2 = format!(
        "<</ColorSpace <</S2 {} /C {} /N {n2}>>>>",
        sep("Spot2"),
        sep("Cyan")
    );
    let page3 = format!(
        "<</ColorSpace <</N {}>>>>",
        devicen(
            "/Spot4",
            "105 0 R",
            "<</MixingHints <</Solidities <</Spot4 (x)>> /PrintingOrder 5>>>>"
        )
    );
    Doc::new(vec![
        Page::new(b"/N cs 1 1 scn 0 0 10 10 re f", &page1),
        Page::new(
            b"/S2 cs 1 scn 0 0 10 10 re f /C cs 1 scn 0 0 5 5 re f /N cs 1 1 scn 0 0 3 3 re f",
            &page2,
        ),
        Page::new(b"/N cs 1 scn 0 0 10 10 re f", &page3),
    ])
    .obj(100, b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /MixingHints <</Solidities <</Spot1 1 /Spot2 0>> /PrintingOrder [/Cyan /Magenta /Yellow /Black /Spot1 /Spot2]>>>>")
    .obj(101, b"<</MixingHints <</Solidities <</Spot1 0.5 /Default 1>> /PrintingOrder [/Spot3 /Spot1] /DotGain <</Spot1 102 0 R /Default 103 0 R>>>>>>")
    .obj(102, b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>")
    .obj(103, b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>")
    .obj(104, &stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{pop pop 0 0 0 0}"))
    .obj(105, b"<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1>>")
    .catalog(" /OutputIntents [100 0 R]")
    .header("1.6")
    .bytes()
}

/// T1: the sources, the scope of `Default` and of the unspecified rule, the samples of the right
/// function, merged places, a malformed entry as a note.
#[test]
fn mixing_hints() {
    let bytes = t1_file();
    let mut request = Request::default();
    request.sample = Some(hook);
    let report = run(&bytes, &request);
    let data = &report.data;
    let order = names(&["Cyan", "Magenta", "Yellow", "Black", "Spot1", "Spot2"]);

    let spot1 = mixing(data, InkKind::Spot, "Spot1");
    assert_eq!(spot1.len(), 2, "{spot1:?}");
    let intent = &spot1[0];
    assert_eq!(intent.intents, vec![0]);
    assert_eq!(
        intent.solidity.map(|s| (s.value, s.from)),
        Some((1.0, HintFrom::Ink))
    );
    assert_eq!(intent.position, Some(4));
    assert_eq!(intent.printing_order.as_ref(), Some(&order));
    let space = &spot1[1];
    assert!(space.intents.is_empty());
    assert_eq!(
        space.solidity.map(|s| (s.value, s.from)),
        Some((0.5, HintFrom::Ink))
    );
    assert_eq!(space.position, Some(1));
    assert_eq!(space.pages, vec![[1, 2]]);
    assert_eq!(space.spaces, vec![names(&["Spot1", "Spot3"])]);
    assert_eq!(space.dot_gain.as_ref().map(|g| g.from), Some(HintFrom::Ink));
    samples_are(space, 2);

    let spot3 = mixing(data, InkKind::Spot, "Spot3");
    assert_eq!(spot3.len(), 2, "{spot3:?}");
    assert_eq!(
        spot3[0].solidity.map(|s| (s.value, s.from)),
        Some((0.0, HintFrom::Unspecified))
    );
    assert_eq!(spot3[0].position, None);
    assert_eq!(
        spot3[1].solidity.map(|s| (s.value, s.from)),
        Some((1.0, HintFrom::Default))
    );
    assert_eq!(spot3[1].position, Some(0));
    assert_eq!(
        spot3[1].dot_gain.as_ref().map(|g| g.from),
        Some(HintFrom::Default)
    );
    samples_are(&spot3[1], 1);

    let spot2 = mixing(data, InkKind::Spot, "Spot2");
    assert_eq!(
        spot2.len(),
        1,
        "the DeviceN's Default must not reach Spot2: {spot2:?}"
    );
    assert_eq!(
        spot2[0].solidity.map(|s| (s.value, s.from)),
        Some((0.0, HintFrom::Ink))
    );
    assert_eq!(spot2[0].position, Some(5));

    let cyan = mixing(data, InkKind::Process, "Cyan");
    assert_eq!(cyan.len(), 1, "{cyan:?}");
    assert_eq!(cyan[0].position, Some(0));
    assert_eq!(
        cyan[0].solidity.map(|s| (s.value, s.from)),
        Some((0.0, HintFrom::Unspecified))
    );

    assert!(data.pages.iter().all(|page| page.error.is_none()));
    assert!(
        report
            .notes
            .iter()
            .any(|note| note.page == Some(3) && note.code == "info.value"),
        "{:?}",
        report.notes
    );
    let spot4 = mixing(data, InkKind::Spot, "Spot4");
    let from_page = spot4
        .iter()
        .find(|entry| entry.pages == vec![[3, 3]])
        .expect("the entry of page 3");
    assert_eq!(from_page.solidity, None);
    assert_eq!(from_page.printing_order, None);

    // Without the sampler: the same entries, no samples.
    let doc = open(&bytes);
    let plain = info_with(&doc, &ifpdf_info::Limits::default(), None).expect("info");
    for ink in &data.inks {
        let mut expected = ink.mixing.clone();
        for entry in &mut expected {
            if let Some(gain) = entry.dot_gain.as_mut() {
                gain.samples = None;
            }
        }
        let found = &ink.name;
        let other = plain
            .data
            .inks
            .iter()
            .find(|i| &i.name == found)
            .expect("ink");
        assert_eq!(other.mixing, expected, "{found}");
    }
    // `inks_with` reads no output intent.
    let list = inks_with(&doc, &ifpdf_info::Limits::default(), None).expect("inks");
    for ink in &list.inks {
        assert!(
            ink.mixing.iter().all(|entry| entry.intents.is_empty()),
            "{}",
            ink.name
        );
    }
    let spot2 = list.inks.iter().find(|i| i.name == "Spot2").expect("Spot2");
    assert!(spot2.mixing.is_empty());
}

/// The test sampler that draws on the call's hook budget: each function costs 100 MB of it; a
/// function over the remainder spends it and gives none.
fn spending(
    doc: &Document,
    function: &ifpdf_model::Value,
    work: &mut ifpdf_model::filter::Work,
) -> Option<Vec<f32>> {
    let Some(left) = work.left().checked_sub(100 << 20) else {
        *work = ifpdf_model::filter::Work::new(0);
        return None;
    };
    *work = ifpdf_model::filter::Work::new(left);
    hook(doc, function, work)
}

/// One DeviceN over `G0`…`G<count - 1>` with a direct `/DotGain` function per colorant (direct:
/// not cached by object, each one a hook call).
fn gain_file(count: usize) -> Vec<u8> {
    let names: String = (0..count).map(|k| format!("/G{k} ")).collect();
    let gains: String = (0..count)
        .map(|k| {
            format!(
                "/G{k} <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N {}>> ",
                k + 1
            )
        })
        .collect();
    let space = devicen(
        &names,
        "101 0 R",
        &format!("<</MixingHints <</DotGain <<{gains}>>>>>>"),
    );
    let content = format!("/N cs {}scn 0 0 10 10 re f", "1 ".repeat(count));
    Doc::new(vec![Page::new(
        content.as_bytes(),
        &format!("<</ColorSpace <</N {space}>>>>"),
    )])
    .obj(
        101,
        &stream(
            &format!(
                "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
                "0 1 ".repeat(count)
            ),
            format!("{{{}0 0 0 0}}", "pop ".repeat(count)).as_bytes(),
        ),
    )
    .header("1.6")
    .bytes()
}

/// The `/DotGain` samples of `G0`…`G<count - 1>`, in the order of the file.
fn gains(data: &Data, count: usize) -> Vec<Option<Vec<f64>>> {
    (0..count)
        .map(|k| {
            let entries = mixing(data, InkKind::Spot, &format!("G{k}"));
            let gain = entries
                .iter()
                .find_map(|entry| entry.dot_gain.as_ref())
                .expect("a /DotGain entry");
            gain.samples.clone()
        })
        .collect()
}

/// The samples share the call's hook budget; past it the call completes, the samples are `null`
/// and the hook limit is the `info.limit` note of the equivalents; the samples before it are
/// those of a call whose hook spends nothing.
#[test]
fn dot_gain_hook_budget() {
    const COUNT: usize = 6;
    let bytes = gain_file(COUNT);
    let mut request = Request::default();
    request.sample = Some(hook);
    let free = run(&bytes, &request);
    request.sample = Some(spending);
    let limited = run(&bytes, &request);
    let limit = |report: &ifpdf_info::Report| {
        report
            .notes
            .iter()
            .any(|note| note.code == "info.limit" && note.text.contains("ink equivalents"))
    };
    assert!(!limit(&free), "{:?}", free.notes);
    assert!(limit(&limited), "{:?}", limited.notes);
    assert!(limited.data.pages.iter().all(|page| page.error.is_none()));
    let free = gains(&free.data, COUNT);
    let limited = gains(&limited.data, COUNT);
    let known: Vec<bool> = limited.iter().map(Option::is_some).collect();
    assert!(free.iter().all(Option::is_some));
    let sampled = known.iter().take_while(|known| **known).count();
    assert!(0 < sampled && sampled < COUNT, "{known:?}");
    assert!(known[sampled..].iter().all(|known| !*known), "{known:?}");
    assert_eq!(limited[..sampled], free[..sampled]);
    // What the ink values read past the budget is not known, never a zero.
    let profile = Icc::v4().bytes(&[]);
    let bytes = values::budget_file(&profile);
    let mut request = Request::default();
    request.ink_values = InkValues::Colors;
    request.output_profile = Some(&profile);
    request.extent = Some(values::ends);
    let free = run(&bytes, &request);
    assert_eq!(
        values::told(&free.data),
        "C0* M0* Y0* K0* Spot+ SpotA0 SpotB0"
    );
    request.extent = Some(spending_ends);
    let limited = run(&bytes, &request);
    assert!(limited.data.pages.iter().all(|page| page.error.is_none()));
    assert_eq!(
        values::told(&limited.data),
        "C?* M?* Y?* K?* Spot+ SpotA? SpotB?"
    );
    // What a file can repeat is charged. 100 tables of 256 bytes do not fit in 10,000; without the
    // ceiling every one is read.
    let bytes = values::tables_file(100);
    let mut request = Request::default();
    request.ink_values = InkValues::Colors;
    assert_eq!(values::told(&run(&bytes, &request).data), "K0*");
    request.limits.ceiling.decoded = 10_000;
    assert_eq!(values::told(&run(&bytes, &request).data), "K?*");
    // An array of functions that does not fit the space is refused before the hook reads it.
    let mut request = Request::default();
    request.ink_values = InkValues::Colors;
    request.extent = Some(whole_array);
    let zero = "C0* M0* Y0* K0*";
    assert_eq!(
        values::told(&run(&values::array_file(4), &request).data),
        zero
    );
    let four = values::FOUR;
    assert_eq!(
        values::told(&run(&values::array_file(5), &request).data),
        four
    );
}

/// Zeros for an array of four functions, the only one asked here.
fn whole_array(
    _: &Document,
    function: &ifpdf_model::Value,
    _: &[[f64; 2]],
    _: &mut ifpdf_model::filter::Work,
) -> Option<Vec<Option<[f32; 2]>>> {
    let ifpdf_model::Object::Array(items) = function.object()? else {
        return None;
    };
    assert_eq!(items.len(), 4, "asked for an array that does not fit");
    Some(vec![Some([0.0; 2]); 4])
}

/// As [`values::ends`] for the first function, which takes the whole budget; then no answer.
fn spending_ends(
    doc: &Document,
    function: &ifpdf_model::Value,
    interval: &[[f64; 2]],
    work: &mut ifpdf_model::filter::Work,
) -> Option<Vec<Option<[f32; 2]>>> {
    if work.left() == 0 {
        return None;
    }
    *work = ifpdf_model::filter::Work::new(0);
    values::ends(doc, function, interval, work)
}

const XMP: &[u8] = b"<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta><?xpacket end=\"w\"?>";

fn t2_file() -> Vec<u8> {
    let mut doc = Doc::new(vec![
        Page::new(b"0 0 1 1 re f", "<<>>").extra(" /MediaBox [0 0 200 200] /PieceInfo 110 0 R"),
        Page::new(b"0 0 2 2 re f", "<<>>").extra(" /MediaBox [0 0 200 200] /PieceInfo 110 0 R"),
        Page::new(b"0 0 3 3 re f", "<<>>").extra(" /MediaBox [0 0 200 200] /PieceInfo 111 0 R"),
    ])
    .obj(
        100,
        b"<</Self 100 0 R /Type 101 0 R /Miss 99 0 R /L [1 2.5 (s) /N true null]>>",
    )
    .obj(101, b"/XKind")
    .obj(102, b"<</K 1>>")
    .obj(
        103,
        &stream(
            "/Type /Metadata /Subtype /XML /Filter /FlateDecode",
            &ifpdf_cos::testing::zlib(XMP),
        ),
    )
    .obj(
        104,
        b"<</Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /XInt (abc)>>",
    )
    .obj(
        110,
        b"<</XApp <</LastModified (D:2026) /Private 112 0 R>>>>",
    )
    .obj(
        111,
        b"<</XApp <</LastModified (D:2026) /Private 200 0 R>>>>",
    )
    .obj(112, b"(shared)")
    // Page 2's content: a Flate stream with a bad zlib header, which fails the page's census.
    .obj(
        Doc::page_object(1) + 1,
        &stream("/Filter /FlateDecode", b"\x78\x02\xff\xff\xff\xff"),
    );
    // A 40-level chain: each object references the next twice.
    for level in 0..40u32 {
        let body = if level == 39 {
            b"<</End true>>".to_vec()
        } else {
            format!("<</A {next} 0 R /B {next} 0 R>>", next = 201 + level).into_bytes()
        };
        doc = doc.obj(200 + level, &body);
    }
    doc.catalog(
        " /XPriv 100 0 R /PieceInfo <</XApp <</Private 102 0 R>>>> /Metadata 103 0 R /OutputIntents [104 0 R]",
    )
    .bytes()
}

fn key<'a>(tree: &'a Tree, name: &str) -> &'a Tree {
    match tree {
        Tree::Dict(entries) | Tree::Stream(entries) => entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("no /{name} in {tree:?}")),
        other => panic!("not a dictionary: {other:?}"),
    }
}

fn nodes(tree: &Tree) -> usize {
    1 + match tree {
        Tree::Array(items) => items.iter().map(nodes).sum(),
        Tree::Dict(entries) | Tree::Stream(entries) => {
            entries.iter().map(|(_, value)| nodes(value)).sum()
        }
        _ => 0,
    }
}

fn has_cut(tree: &Tree) -> bool {
    match tree {
        Tree::Cut => true,
        Tree::Array(items) => items.iter().any(has_cut),
        Tree::Dict(entries) | Tree::Stream(entries) => {
            entries.iter().any(|(_, value)| has_cut(value))
        }
        _ => false,
    }
}

/// T2: every leaf kind, cycles and missing objects, the structural keys not followed, the XMP
/// bytes, grouping of `/PieceInfo` (a page whose census fails included), the bomb cut by the
/// per-tree bound.
#[test]
fn raw_trees() {
    let bytes = t2_file();
    let mut request = Request::default();
    request.trees = true;
    let report = run(&bytes, &request);
    let trees = report.data.trees.as_ref().expect("trees");
    let private = key(&trees.catalog, "XPriv");
    assert_eq!(key(private, "Self"), &Tree::Ref([100, 0]));
    assert_eq!(key(private, "Type"), &Tree::Name("XKind".into()));
    assert_eq!(key(private, "Miss"), &Tree::Null);
    assert_eq!(
        key(private, "L"),
        &Tree::Array(vec![
            Tree::Int(1),
            Tree::Real(2.5),
            Tree::String(b"s".to_vec()),
            Tree::Name("N".into()),
            Tree::Bool(true),
            Tree::Null,
        ])
    );
    assert_eq!(key(&trees.catalog, "Pages"), &Tree::Ref([2, 0]));
    let piece = key(key(&trees.catalog, "PieceInfo"), "XApp");
    assert_eq!(key(key(piece, "Private"), "K"), &Tree::Int(1));
    assert_eq!(trees.xmp.as_deref(), Some(XMP));
    assert_eq!(trees.output_intents.len(), 1);
    assert_eq!(
        key(&trees.output_intents[0], "XInt"),
        &Tree::String(b"abc".to_vec())
    );
    let failed: Vec<_> = report
        .data
        .pages
        .iter()
        .filter(|page| page.error.is_some())
        .map(|page| page.numbers.clone())
        .collect();
    assert_eq!(failed, [vec![[2, 2]]], "page 2's census fails");
    let groups: Vec<_> = trees.piece_info.iter().map(|p| p.pages.clone()).collect();
    assert_eq!(groups, vec![vec![[1, 2]], vec![[3, 3]]]);
    let bomb = &trees.piece_info[1].tree;
    assert!(nodes(bomb) <= TREE_NODES, "{}", nodes(bomb));
    assert!(has_cut(bomb));
    let limits = report
        .notes
        .iter()
        .filter(|note| note.page == Some(3) && note.code == "info.limit")
        .count();
    assert_eq!(limits, 1, "{:?}", report.notes);

    let plain = run(&bytes, &Request::default()).data;
    assert!(plain.trees.is_none());
    let mut rest = report.data.clone();
    rest.trees = None;
    assert_eq!(rest, plain);
}

/// The halftones of T3: H1 type 5 (Spot1 and Default), H2 with Spot1's angle 15 and `/N /Baz`, H3
/// with `/N /Bar`.
fn halftone(angle: u32, private: &str) -> Vec<u8> {
    format!(
        "<</Type /Halftone /HalftoneType 5 /Spot1 <</Type 130 0 R /HalftoneType 1 /Frequency 150 /Angle {angle} /SpotFunction /SimpleDot /TransferFunction /Identity /XPriv <</N /{private}>>>> /Default 131 0 R>>"
    )
    .into_bytes()
}

/// The T3 operands: the stroke, the glyph, the image, the `sh` clip, the pattern rects.
const STROKE: [f64; 4] = [100.0, 100.0, 50.0, 50.0];
const WIDTH: f64 = 4.0;
const MITER: f64 = 10.0;
const GLYPH: [f64; 3] = [10.0, 300.0, 300.0];
const FONT_BBOX: [f64; 4] = [0.0, -200.0, 1000.0, 800.0];
const IMAGE: [f64; 6] = [100.0, 0.0, 0.0, 50.0, 10.0, 20.0];
const CLIP: [f64; 4] = [400.0, 400.0, 50.0, 50.0];
const TILES: [[f64; 4]; 2] = [[500.0, 500.0, 20.0, 20.0], [500.0, 600.0, 20.0, 20.0]];
const PLACES: [[f64; 2]; 2] = [[100.0, 100.0], [200.0, 200.0]];

/// The rect of the `B` of T3's page 4.
const BOTH: [f64; 4] = [300.0, 300.0, 40.0, 40.0];

/// A shading pattern in the Separation `ink`, with the entry `/HT` of its `/ExtGState`.
fn shaded(ink: &str, ht: &str) -> String {
    let state = if ht.is_empty() {
        String::new()
    } else {
        format!(" /ExtGState <</HT {ht}>>")
    };
    format!(
        "<</Type /Pattern /PatternType 2{state} /Shading <</ShadingType 2 /ColorSpace {} /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>>",
        sep(ink)
    )
}

/// T3's page 4: the halftone of a shading pattern. A is H2, B is H3; every row paints in an ink of
/// its own, so the inks under a halftone name the rows.
fn shaded_page(mut doc: Doc) -> Doc {
    let broken = "<</Type /Halftone /HalftoneType 5 /Default <</HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction /SimpleDot /TransferFunction <</FunctionType 2 /Domain [0 1] /N 1>>>>>>";
    let patterns = [
        (160, shaded("Own", "122 0 R")),
        (161, shaded("Start", "")),
        (162, shaded("InForm", "")),
        (163, shaded("Fill", "122 0 R")),
        (164, shaded("Typeless", "<</Frequency 60>>")),
        (165, shaded("Transfer", broken)),
        (166, shaded("Twice", "")),
    ];
    for (number, pattern) in &patterns {
        doc = doc.obj(*number, pattern.as_bytes());
    }
    let square = b"0 0 5 5 re f";
    doc.obj(
        170,
        &form(
            b"/Pattern cs /P scn 0 0 5 5 re f",
            "<</Pattern <</P 162 0 R>>>>",
            "",
        ),
    )
    .obj(171, &form(square, "<<>>", ""))
    .obj(
        172,
        &form(
            b"/Pattern cs /P scn /C gs /F Do",
            "<</Pattern <</P 166 0 R>> /ExtGState <</C <</HT 120 0 R>>>> /XObject <</F 171 0 R>>>>",
            "",
        ),
    )
    .obj(173, &form(b"0 0 5 5 re S", "<<>>", ""))
    // A tiling cell that sets no colour paints in the one at the start of the form that sets it.
    .obj(
        167,
        &stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
            square,
        ),
    )
    .obj(
        174,
        &form(
            b"/Pattern cs /P scn /F Do",
            "<</Pattern <</P 167 0 R>> /XObject <</F 171 0 R>>>>",
            "",
        ),
    )
}

/// Page 4 of [`t3_file`]: its content and resources.
fn shaded_content() -> (String, String) {
    let rect = format!("{} {} {} {}", BOTH[0], BOTH[1], BOTH[2], BOTH[3]);
    let content = [
        "q /A gs /Pattern cs /Own scn 0 0 10 10 re f Q".to_string(),
        "q /A gs /Pattern cs /Start scn 0 0 10 10 re f Q".to_string(),
        "q /A gs /InForm Do Q".to_string(),
        format!("q /A gs 4 w 0 j 10 M /Pattern cs /Fill scn /Line CS 1 SCN {rect} re B Q"),
        "q /A gs /Pattern cs /Typeless scn 0 0 10 10 re f /Transfer scn 0 0 10 10 re f Q"
            .to_string(),
        "q /A gs 0 0 10 10 re W n /Sh sh Q".to_string(),
        "q /A gs /Twice Do Q q /B gs /Twice Do Q".to_string(),
        "q /Pattern CS /Stroke1 SCN /Rim Do /Stroke2 SCN /Rim Do Q".to_string(),
        "q /Pattern cs /Cell1 scn /Tiled Do /Cell2 scn /Tiled Do Q".to_string(),
        "/Pattern cs /Direct1 scn /Square Do /Direct2 scn /Square Do".to_string(),
    ]
    .join("\n");
    let resources = format!(
        "<</ExtGState <</A <</HT 121 0 R>> /B <</HT 122 0 R>>>> /ColorSpace <</Line {}>> /XObject <</InForm 170 0 R /Square 171 0 R /Twice 172 0 R /Rim 173 0 R /Tiled 174 0 R>> /Shading <</Sh <</ShadingType 2 /ColorSpace {} /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>> /Pattern <</Own 160 0 R /Start 161 0 R /Fill 163 0 R /Typeless 164 0 R /Transfer 165 0 R /Direct1 {} /Direct2 {} /Stroke1 {} /Stroke2 {} /Cell1 {} /Cell2 {}>>>>",
        sep("Line"),
        sep("Operator"),
        shaded("Direct1", "121 0 R"),
        shaded("Direct2", "122 0 R"),
        shaded("Stroke1", "121 0 R"),
        shaded("Stroke2", "122 0 R"),
        shaded("Cell1", "121 0 R"),
        shaded("Cell2", "122 0 R"),
    );
    (content, resources)
}

fn t3_file() -> Vec<u8> {
    let resources = format!(
        "<</ExtGState <</GS0 <</HT /Default>> /GS1 <</HT 120 0 R>> /GS2 <</HT 121 0 R>> /GS3 <</HT 122 0 R>> /GS4 <</HT 123 0 R>> /GS5 <</HT 150 0 R>>>> /ColorSpace <</N {} /S1 {}>> /XObject <</F 140 0 R /G 141 0 R /Im 142 0 R>> /Font <</F1 143 0 R>> /Shading <</Sh 145 0 R>> /Pattern <</P 146 0 R>>>>",
        devicen("/Spot1 /Spot2", "147 0 R", ""),
        sep("Spot1"),
    );
    let page1 = format!(
        "0 0 1 0 k 0 0 10 10 re f /GS1 gs /N cs 1 1 scn 10 10 10 10 re f /GS0 gs 0 0 0 1 k 20 20 10 10 re f /GS1 gs /F Do /GS5 gs /F Do /GS2 gs q 1 0 0 1 {} {} cm /G Do Q q 1 0 0 1 {} {} cm /G Do Q",
        PLACES[0][0], PLACES[0][1], PLACES[1][0], PLACES[1][1]
    );
    let page2 = "/GS3 gs /S1 cs 1 scn 0 0 10 10 re f /GS4 gs 0.5 g 0 0 10 10 re f";
    let page3 = format!(
        "/GS2 gs {w} w 0 j {m} M 0 0 1 0 K {} {} {} {} re S BT /F1 {} Tf 1 0 0 1 {} {} Tm (a) Tj ET q {} {} {} {} {} {} cm /Im Do Q q {} {} {} {} re W n /Sh sh Q /Pattern cs /P scn {} {} {} {} re f {} {} {} {} re f",
        STROKE[0],
        STROKE[1],
        STROKE[2],
        STROKE[3],
        GLYPH[0],
        GLYPH[1],
        GLYPH[2],
        IMAGE[0],
        IMAGE[1],
        IMAGE[2],
        IMAGE[3],
        IMAGE[4],
        IMAGE[5],
        CLIP[0],
        CLIP[1],
        CLIP[2],
        CLIP[3],
        TILES[0][0],
        TILES[0][1],
        TILES[0][2],
        TILES[0][3],
        TILES[1][0],
        TILES[1][1],
        TILES[1][2],
        TILES[1][3],
        w = WIDTH,
        m = MITER,
    );
    let media = " /MediaBox [0 0 800 800]";
    let (page4, resources4) = shaded_content();
    let doc = Doc::new(vec![
        Page::new(page1.as_bytes(), &resources).extra(media),
        Page::new(page2.as_bytes(), &resources).extra(media),
        Page::new(page3.as_bytes(), &resources).extra(media),
        Page::new(page4.as_bytes(), &resources4).extra(media),
    ]);
    shaded_page(doc)
    .obj(120, &halftone(45, "Foo"))
    .obj(121, &halftone(15, "Baz"))
    .obj(122, &halftone(45, "Bar"))
    // H1's value in a second object, and an indirect `/Default`.
    .obj(123, &halftone(45, "Foo"))
    .obj(150, b"/Default")
    .obj(130, b"/Halftone")
    .obj(131, b"<</HalftoneType 1 /Frequency 60 /Angle 0 /SpotFunction 132 0 R /TransferFunction 133 0 R>>")
    .obj(132, &stream("/FunctionType 4 /Domain [-1 1 -1 1] /Range [-1 1]", b"{ pop }"))
    .obj(133, &stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ }"))
    .obj(140, &form(b"/S5 cs 1 scn 0 0 5 5 re f", &format!("<</ColorSpace <</S5 {}>>>>", sep("Spot5")), ""))
    .obj(141, &form(b"/S6 cs 1 scn 0 0 10 10 re f", &format!("<</ColorSpace <</S6 {}>>>>", sep("Spot6")), ""))
    .obj(142, &stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", &[0]))
    .obj(143, b"<</Type /Font /Subtype /TrueType /BaseFont /XFont /FirstChar 97 /LastChar 97 /Widths [500] /FontDescriptor 144 0 R>>")
    .obj(
        144,
        format!(
            "<</Type /FontDescriptor /FontName /XFont /Flags 32 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>",
            FONT_BBOX[0], FONT_BBOX[1], FONT_BBOX[2], FONT_BBOX[3]
        )
        .as_bytes(),
    )
    .obj(145, b"<</ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>>>")
    .obj(146, &stream(
        &format!("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <</ColorSpace <</S7 {}>>>>", sep("Spot7")),
        b"/S7 cs 1 scn 0 0 5 5 re f",
    ))
    .obj(147, &stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]", b"{pop pop 0 0 0 0}"))
    .bytes()
}

fn screening(bytes: &[u8], level: Screening) -> (Data, Vec<ScreenData>) {
    let mut request = Request::default();
    request.screening = level;
    let data = run(bytes, &request).data;
    let screens = data.screening.clone().unwrap_or_default();
    (data, screens)
}

fn page_of(screen: &ScreenData, page: u32) -> &ifpdf_info::ScreenPage {
    screen
        .pages
        .iter()
        .find(|p| p.page == page)
        .unwrap_or_else(|| panic!("page {page} in {screen:?}"))
}

fn inks(screen: &ScreenData, page: u32) -> Vec<(String, Option<String>)> {
    page_of(screen, page)
        .inks
        .iter()
        .map(|ink| (ink.name.clone(), ink.component.clone()))
        .collect()
}

fn private(screen: &ScreenData) -> &Tree {
    key(
        key(key(screen.tree.as_ref().expect("tree"), "Spot1"), "XPriv"),
        "N",
    )
}

/// A box of D7: rounded outward to 1/1000.
fn same_box(found: &[f64; 4], expected: [f64; 4]) {
    for (a, b) in found.iter().zip(expected) {
        assert!((a - b).abs() <= 0.001 + 1e-9, "{found:?} vs {expected:?}");
    }
}

fn rect(r: [f64; 4]) -> [f64; 4] {
    [r[0], r[1], r[0] + r[2], r[1] + r[3]]
}

/// T3: the halftone in effect per event, `None` and `/Default` (direct or indirect) one value, the
/// type 5 resolution, distinctness by value (equal values in two objects merged), repeats under
/// other halftones, the cell's state, and the boxes of D7.
#[test]
fn screening_per_object() {
    let bytes = t3_file();
    let (boxed, screens) = screening(&bytes, Screening::Boxes);
    let defaults: Vec<_> = screens.iter().filter(|s| s.halftone.default).collect();
    assert_eq!(defaults.len(), 1, "{screens:?}");
    let default = &screens[0];
    assert!(default.halftone.default);
    assert!(inks(default, 1).iter().any(|(name, _)| name == "Spot5"));

    let by_private = |name: &str| {
        screens
            .iter()
            .find(|s| !s.halftone.default && private(s) == &Tree::Name(name.into()))
            .unwrap_or_else(|| panic!("halftone /{name}"))
    };
    let h1 = by_private("Foo");
    let h2 = by_private("Baz");
    let h3 = by_private("Bar");
    assert_eq!(screens.len(), 4, "default, H1, H2, H3 distinct");
    assert_eq!(h1.objects, ["120 0", "123 0"], "equal values merged");
    assert_eq!(h1.halftone.halftone_type, Some(5));
    let components: Vec<_> = h1
        .halftone
        .components
        .iter()
        .map(|c| c.colorant.as_str())
        .collect();
    assert_eq!(components, ["Default", "Spot1"]);
    let default_part = &h1.halftone.components[0].halftone;
    assert_eq!(default_part.spot_function, Some(SpotFunction::Function));
    assert_eq!(default_part.transfer, Some(Transfer::Function));
    let spot1 = &h1.halftone.components[1].halftone;
    assert_eq!(
        (
            spot1.frequency,
            spot1.angle,
            spot1.spot_function.clone(),
            spot1.transfer
        ),
        (
            Some(150.0),
            Some(45.0),
            Some(SpotFunction::Name("SimpleDot".into())),
            Some(Transfer::Identity)
        )
    );
    assert_eq!(
        inks(h1, 1),
        vec![
            ("Spot1".to_string(), Some("Spot1".to_string())),
            ("Spot2".to_string(), Some("Default".to_string())),
            ("Spot5".to_string(), Some("Default".to_string())),
        ]
    );
    assert_eq!(
        inks(h1, 2),
        vec![("Black".to_string(), Some("Default".to_string()))]
    );
    let h1_pages: Vec<u32> = h1.pages.iter().map(|p| p.page).collect();
    assert_eq!(h1_pages, [1, 2]);
    assert!(h3.pages.iter().any(|p| p.page == 2));
    assert_eq!(
        key(key(h1.tree.as_ref().expect("tree"), "Spot1"), "Type"),
        &Tree::Name("Halftone".into())
    );

    // H2 on page 1: one box per CTM of G.
    let placed = page_of(h2, 1).placed.as_ref().expect("boxes");
    assert_eq!(placed.boxes.len(), 2, "{placed:?}");
    for (found, place) in placed.boxes.iter().zip(PLACES) {
        same_box(
            found,
            [place[0], place[1], place[0] + 10.0, place[1] + 10.0],
        );
    }

    // Page 3 under H2: the stroke, the glyph, the image, `sh`.
    let placed = page_of(h2, 3).placed.as_ref().expect("boxes");
    assert_eq!(placed.count, 4, "{placed:?}");
    let grow = WIDTH / 2.0 * MITER.max(std::f64::consts::SQRT_2);
    let stroke = rect(STROKE);
    same_box(
        &placed.boxes[0],
        [
            stroke[0] - grow,
            stroke[1] - grow,
            stroke[2] + grow,
            stroke[3] + grow,
        ],
    );
    let [size, x, y] = GLYPH;
    same_box(
        &placed.boxes[1],
        [
            x + size * FONT_BBOX[0] * 0.001,
            y + size * FONT_BBOX[1] * 0.001,
            x + size * FONT_BBOX[2] * 0.001,
            y + size * FONT_BBOX[3] * 0.001,
        ],
    );
    same_box(
        &placed.boxes[2],
        [IMAGE[4], IMAGE[5], IMAGE[4] + IMAGE[0], IMAGE[5] + IMAGE[3]],
    );
    same_box(&placed.boxes[3], rect(CLIP));
    // The pattern rects: under the cell's halftone (the page's start state), each its own box.
    assert!(inks(default, 3).iter().any(|(name, _)| name == "Spot7"));
    let tiles = page_of(default, 3).placed.as_ref().expect("boxes");
    assert_eq!(tiles.boxes.len(), 2, "{tiles:?}");
    for (found, tile) in tiles.boxes.iter().zip(TILES) {
        same_box(found, rect(tile));
    }

    // Page 4: a shading pattern under its own halftone, else that at the start of its parent
    // content stream (ISO 32000-2 Table 75), `sh` and plain colours under the one in effect. A
    // form painted again under another start, and a pattern without an object number, run again:
    // in the fill, in the stroke, and at the start of a tiling pattern.
    let names =
        |screen| -> Vec<String> { inks(screen, 4).into_iter().map(|(name, _)| name).collect() };
    assert_eq!(
        names(h2),
        [
            "Cell1", "Direct1", "InForm", "Line", "Operator", "Stroke1", "Twice"
        ]
    );
    assert_eq!(
        names(h3),
        ["Cell2", "Direct2", "Fill", "Own", "Stroke2", "Twice"]
    );
    assert_eq!(names(default), ["Start", "Transfer", "Typeless"]);
    // `B` with a fill under one halftone and a stroke under the other counts once under each.
    let grow = 4.0 / 2.0 * 10.0;
    for screen in [h2, h3] {
        let placed = page_of(screen, 4).placed.as_ref().expect("boxes");
        let found: Vec<_> = placed.boxes.iter().filter(|b| b[0] > 200.0).collect();
        assert_eq!(found.len(), 1, "{placed:?}");
        let rect = rect(BOTH);
        same_box(
            found[0],
            [
                rect[0] - grow,
                rect[1] - grow,
                rect[2] + grow,
                rect[3] + grow,
            ],
        );
        assert_eq!(placed.count as usize, placed.boxes.len());
    }
    let mut request = Request::default();
    request.screening = Screening::Pages;
    let refused: Vec<String> = run(&bytes, &request)
        .notes
        .into_iter()
        .filter(|note| note.page == Some(4))
        .map(|note| format!("{} {}", note.code, note.text))
        .collect();
    let [typeless, transfer] = refused.as_slice() else {
        panic!("{refused:?}");
    };
    assert!(
        typeless.starts_with("info.value page 4: pattern 164 0 /ExtGState /HT: "),
        "{refused:?}"
    );
    assert!(
        transfer.starts_with("info.value page 4: pattern 165 0 /ExtGState /HT: "),
        "{refused:?}"
    );
    // The plain report too tells the direct patterns apart.
    let plain = report(&bytes);
    for name in ["Direct1", "Direct2", "Stroke1", "Stroke2", "Cell1", "Cell2"] {
        let found = ink(&plain.data, InkKind::Spot, name).expect("ink");
        assert_eq!(found.painted.as_deref(), Some(&[[4, 4]][..]), "{name}");
    }

    // The levels: `Pages` lists the same halftones and inks without boxes; `Off` none; the rest
    // of the data is equal.
    let (paged, paged_screens) = screening(&bytes, Screening::Pages);
    let mut expected = screens.clone();
    for screen in &mut expected {
        for page in &mut screen.pages {
            page.placed = None;
        }
    }
    assert_eq!(paged_screens, expected);
    let (off, _) = screening(&bytes, Screening::Off);
    assert!(off.screening.is_none());
    for mut other in [boxed, paged] {
        other.screening = None;
        assert_eq!(other, off);
    }
}

/// The file of `layer_inks`. `/OCGs` lists A (100), B (101), C (102) and D (103); A and D are off
/// for print. X (104) is an OCG outside `/OCGs`. Each painting is a `re f` in its own Separation
/// `S<n>` unless a row says otherwise. Page 4 hides nothing: it keeps the layer facts of its one
/// run.
fn layer_file() -> Vec<u8> {
    let painting = |n: u32| format!("/CS{n} cs 1 scn 0 0 5 5 re f");
    let spaces = |list: &[u32]| {
        let entries: Vec<String> = list
            .iter()
            .map(|n| format!("/CS{n} {}", sep(&format!("S{n}"))))
            .collect();
        format!("/ColorSpace <<{}>>", entries.join(" "))
    };
    let own = |n: u32, extra: &str| {
        form(
            painting(n).as_bytes(),
            &format!("<<{}>>", spaces(&[n])),
            extra,
        )
    };
    let resources = format!(
        "<<{} /Properties <</MA 100 0 R /MB 101 0 R /MC 102 0 R /MX 104 0 R /MM 105 0 R>> /XObject <</Fm1 110 0 R /Fm2 111 0 R /Fm3 112 0 R /Fm4 113 0 R /Im 114 0 R /ImM 122 0 R>> /Pattern <</P1 115 0 R /P2 116 0 R /P3 123 0 R>> /ExtGState <</GSm <</SMask <</Type /Mask /S /Luminosity /G 117 0 R>>>>>>>>",
        spaces(&[1, 2, 3, 9, 11, 16])
    );
    let page1 = [
        // a
        format!("/OC /MA BDC {} EMC", painting(1)),
        // b
        format!("/OC /MA BDC /OC /MB BDC {} EMC EMC", painting(2)),
        // c
        format!("/OC /MM BDC {} EMC", painting(3)),
        // d
        "/Fm1 Do".to_string(),
        // e
        "/OC /MB BDC /Fm2 Do EMC /OC /MC BDC /Fm2 Do EMC".to_string(),
        // f
        "0 0 0 1 k 0 0 5 5 re f /OC /MB BDC 0.5 g 0 0 5 5 re f EMC".to_string(),
        // g
        "/Im Do".to_string(),
        // h
        "/OC /MB BDC q /GSm gs 0.5 g 0 0 5 5 re f Q EMC".to_string(),
        // i
        "/Fm3 Do".to_string(),
        // j
        format!("/OC /MX BDC {} EMC", painting(9)),
        // m
        "/OC /MB BDC /Pattern cs /P1 scn 0 0 10 10 re f EMC /OC /MC BDC 0 0 10 10 re f EMC"
            .to_string(),
        // p: a stencil image mask under its own `/OC` (C), filled with a tiling pattern.
        "/Pattern cs /P3 scn q 50 0 0 50 0 0 cm /ImM Do Q".to_string(),
        // l, the last painting of the page
        format!("/Fm4 Do {}", painting(11)),
    ]
    .join("\n");
    let page2 = format!(
        "/OC /MA BDC {} EMC\n/OC /MA BDC /Pattern cs /P2 scn 0 0 10 10 re f EMC",
        painting(1)
    );
    let media = " /MediaBox [0 0 200 200]";
    let ocg = |name: &str| format!("<</Type /OCG /Name ({name})>>").into_bytes();
    let tiling = |n: u32| {
        stream(
            &format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<{}>>",
                spaces(&[n])
            ),
            painting(n).as_bytes(),
        )
    };
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace {} /OC 102 0 R",
            sep("S6")
        ),
        &[255],
    );
    let mask = form(
        painting(7).as_bytes(),
        &format!("<<{}>>", spaces(&[7])),
        " /Group <</S /Transparency /CS /DeviceGray>>",
    );
    Doc::new(vec![
        Page::new(page1.as_bytes(), &resources).extra(media),
        Page::new(page2.as_bytes(), &resources).extra(&format!("{media} /Annots [118 0 R]")),
        Page::new(b"q Q", &resources).extra(&format!("{media} /Annots [120 0 R]")),
        Page::new(format!("/OC /MB BDC {} EMC", painting(16)).as_bytes(), &resources).extra(media),
    ])
    .catalog(
        " /OCProperties <</OCGs [100 0 R 101 0 R 102 0 R 103 0 R] /D <</OFF [100 0 R 103 0 R]>>>>",
    )
    .obj(100, &ocg("A"))
    .obj(101, &ocg("B"))
    .obj(102, &ocg("C"))
    .obj(103, &ocg("D"))
    .obj(104, &ocg("X"))
    // c: an OCMD whose `/OCGs` is a reference to the array [B C].
    .obj(105, b"<</Type /OCMD /OCGs 106 0 R>>")
    .obj(106, b"[101 0 R 102 0 R]")
    .obj(110, &own(4, " /OC 101 0 R"))
    .obj(111, &own(5, ""))
    // i: hidden by its own `/OC`; the unknown operator gives a note in the run that shows it.
    .obj(
        112,
        &form(
            format!("{} zz", painting(8)).as_bytes(),
            &format!("<<{}>>", spaces(&[8])),
            " /OC 103 0 R",
        ),
    )
    // l: a mark the form leaves open.
    .obj(
        113,
        &form(b"/OC /MCb BDC", "<</Properties <</MCb 101 0 R>>>>", ""),
    )
    .obj(114, &image)
    .obj(115, &tiling(12))
    .obj(116, &tiling(13))
    .obj(117, &mask)
    // k: a printed annotation under C whose appearance is under B.
    .obj(
        118,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 50 50] /F 4 /OC 102 0 R /AP <</N 119 0 R>>>>",
    )
    .obj(119, &own(10, " /OC 101 0 R"))
    // o: a printed annotation hidden by its `/OC`.
    .obj(
        120,
        b"<</Type /Annot /Subtype /Square /Rect [0 0 50 50] /F 4 /OC 103 0 R /AP <</N 121 0 R>>>>",
    )
    .obj(121, &own(14, ""))
    // p: the stencil mask paints its one sample (`/Decode [0 1]`, sample 0).
    .obj(
        122,
        &stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 1 /ImageMask true /OC 102 0 R",
            &[0],
        ),
    )
    .obj(123, &tiling(15))
    .bytes()
}

/// The layers of a set, and for each ink the ranges above zero, zero and not known.
type LayerRow<'a> = (&'a [usize], Vec<(&'a str, [usize; 3])>);

/// The inks painted under each set of layers, every painting whatever its print state, and the
/// switch changes no other field of the report.
#[test]
fn layer_inks() {
    let bytes = layer_file();
    // The test thread's CPU time, not the wall clock: the calls run on this thread, so the
    // load of the machine does not enter it.
    let started = cpu_time::now();
    let off = run(&bytes, &Request::default());
    let mut request = Request::default();
    request.layer_inks = true;
    let mut on = run(&bytes, &request);
    let entry = |layers: &[usize], inks: &[(&str, &[[u32; 2]])]| LayerInks {
        layers: layers.to_vec(),
        inks: inks
            .iter()
            .map(|(name, pages)| LayerInk {
                name: name.to_string(),
                pages: pages.to_vec(),
            })
            .collect(),
    };
    let one: &[[u32; 2]] = &[[1, 1]];
    // Layer indexes: A 0, B 1, C 2, D 3.
    let expected = vec![
        // f: the four process inks outside optional content; j: X is no layer.
        entry(
            &[],
            &[
                ("Black", one),
                ("Cyan", one),
                ("Magenta", one),
                ("S9", one),
                ("Yellow", one),
            ],
        ),
        // a on pages 1 and 2; n: a cell run only when every optional content is shown.
        entry(&[0], &[("S1", &[[1, 2]]), ("S13", &[[2, 2]])]),
        // b: both marks.
        entry(&[0, 1], &[("S2", one)]),
        // f: `0.5 g` under B; l: the mark Fm4 leaves open; m: the cell under B; d; e; page 4.
        entry(
            &[1],
            &[
                ("Black", one),
                ("S11", one),
                ("S12", one),
                ("S16", &[[4, 4]]),
                ("S4", one),
                ("S5", one),
            ],
        ),
        // k: the annotation's `/OC` and its appearance's; c: the OCMD.
        entry(&[1, 2], &[("S10", &[[2, 2]]), ("S3", one)]),
        // m: the cell under C; p: the cell of the image mask's paint; e: Fm2 again; g: the
        // image's own `/OC`.
        entry(
            &[2],
            &[("S12", one), ("S15", one), ("S5", one), ("S6", one)],
        ),
        // i: a form its own `/OC` hides; o: an annotation its `/OC` hides.
        entry(&[3], &[("S14", &[[3, 3]]), ("S8", one)]),
    ];
    // h: no soft mask painting (`S7`) in any set; p: `S15` in no set but C's.
    assert_eq!(on.data.layer_inks.as_ref(), Some(&expected));
    assert!(off.data.layer_inks.is_none());
    // The switch changes no other field, notes included: nothing of the second run but its layer
    // facts is kept (rows h, i, l, n and o).
    on.data.layer_inks = None;
    assert_eq!(on, off);
    // The ink values under each set, and the spot inks only hidden content has.
    let bytes = values::layers_file();
    request.ink_values = InkValues::Colors;
    let both = run(&bytes, &request);
    let told = both.data.ink_values.as_ref().expect("asked");
    let sets: Vec<LayerRow<'_>> = (told.layers.iter().flatten())
        .map(|set| {
            let inks = (set.inks.iter())
                .map(|ink| {
                    let count = [&ink.above, &ink.zero, &ink.unknown].map(Vec::len);
                    (ink.name.as_str(), count)
                })
                .collect();
            (set.layers.as_slice(), inks)
        })
        .collect();
    let expected: [LayerRow<'_>; 4] = [
        // `Else` is that of page 2.
        (&[], vec![("Else", [1, 0, 0]), ("Spot", [0, 0, 1])]),
        (&[0], vec![("Spot", [0, 1, 0])]),
        (&[1], vec![("Spot", [1, 0, 0])]),
        (&[2], vec![("Else", [1, 0, 0]), ("Hid", [1, 0, 0])]),
    ];
    assert_eq!(sets, expected);
    // `0 1 0 0 k` of a hidden form sets the four; nothing on the page paints them.
    assert_eq!(values::told(&both.data), "C* M* Y* K* Else Spot+");
    let spots: Vec<(&str, usize)> = (told.hidden_spots.iter())
        .map(|spot| (spot.name.as_str(), spot.definitions.len()))
        .collect();
    assert_eq!(spots, [("Hid", 2)]);
    // Without `layer_inks` there are no sets, and the rest is the same.
    request.layer_inks = false;
    let alone = run(&bytes, &request);
    let alone = alone.data.ink_values.as_ref().expect("asked");
    assert_eq!(alone.layers, None);
    assert_eq!(
        (&alone.inks, &alone.hidden_spots),
        (&told.inks, &told.hidden_spots)
    );
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// 2000 listed OCGs, all on, nested `BDC /OC` 2000 deep with one painting at each level.
///
fn contexts_file() -> Vec<u8> {
    const DEPTH: u32 = 2000;
    let properties: Vec<String> = (0..DEPTH)
        .map(|i| format!("/L{i} {} 0 R", 100 + i))
        .collect();
    let mut content = String::new();
    for i in 0..DEPTH {
        content.push_str(&format!("/OC /L{i} BDC 0 0 1 1 re f\n"));
    }
    content.push_str(&"EMC ".repeat(DEPTH as usize));
    let listed: Vec<String> = (0..DEPTH).map(|i| format!("{} 0 R", 100 + i)).collect();
    let mut doc = Doc::one(
        content.as_bytes(),
        &format!("<</Properties <<{}>>>>", properties.join(" ")),
    )
    .catalog(&format!(
        " /OCProperties <</OCGs [{}] /D <<>>>>",
        listed.join(" ")
    ));
    for i in 0..DEPTH {
        doc = doc.obj(100 + i, format!("<</Type /OCG /Name (L{i})>>").as_bytes());
    }
    doc.bytes()
}

/// A chain of `depth` nested `BDC /OC` contexts S1 ⊂ … ⊂ Sk, all on, with a `BDC /OC` of each
/// earlier group inside each later context, so each such union is a new pair whose result is a
/// set that exists.
fn unions_file(depth: u32) -> Vec<u8> {
    let properties: Vec<String> = (0..depth)
        .map(|i| format!("/L{i} {} 0 R", 100 + i))
        .collect();
    let mut content = String::new();
    for j in 0..depth {
        content.push_str(&format!("/OC /L{j} BDC 0 0 1 1 re f\n"));
        for i in 0..j {
            content.push_str(&format!("/OC /L{i} BDC EMC "));
        }
    }
    content.push_str(&"EMC ".repeat(depth as usize));
    let listed: Vec<String> = (0..depth).map(|i| format!("{} 0 R", 100 + i)).collect();
    let mut doc = Doc::one(
        content.as_bytes(),
        &format!("<</Properties <<{}>>>>", properties.join(" ")),
    )
    .catalog(&format!(
        " /OCProperties <</OCGs [{}] /D <<>>>>",
        listed.join(" ")
    ));
    for i in 0..depth {
        doc = doc.obj(100 + i, format!("<</Type /OCG /Name (L{i})>>").as_bytes());
    }
    doc.bytes()
}

/// `depth` nested `BDC /OC` contexts, all on, with a `0 0 1 1 re f` at each level, whose sets
/// pass [`ifpdf_info::LAYER_ITEMS`]; then, under the deepest context, `paints` times `0 0 1 1
/// re f` and `/Sh sh` of a shading in `S1`.
fn capped_file(depth: u32, paints: usize) -> Vec<u8> {
    let properties: Vec<String> = (0..depth)
        .map(|i| format!("/L{i} {} 0 R", 100 + i))
        .collect();
    let mut content = String::new();
    for i in 0..depth {
        content.push_str(&format!("/OC /L{i} BDC 0 0 1 1 re f\n"));
    }
    content.push_str(&"0 0 1 1 re f /Sh sh\n".repeat(paints));
    content.push_str(&"EMC ".repeat(depth as usize));
    let listed: Vec<String> = (0..depth).map(|i| format!("{} 0 R", 100 + i)).collect();
    let mut doc = Doc::one(
        content.as_bytes(),
        &format!(
            "<</Properties <<{}>> /Shading <</Sh 99 0 R>>>>",
            properties.join(" ")
        ),
    )
    .catalog(&format!(
        " /OCProperties <</OCGs [{}] /D <<>>>>",
        listed.join(" ")
    ))
    .obj(
        99,
        format!(
            "<</ShadingType 2 /ColorSpace {} /Coords [0 0 1 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
            sep("S1")
        )
        .as_bytes(),
    );
    for i in 0..depth {
        doc = doc.obj(100 + i, format!("<</Type /OCG /Name (L{i})>>").as_bytes());
    }
    doc.bytes()
}

/// A form hidden by its own `/OC` (D, off) holds 4000 `re f` in `S1`.
fn run_two_file() -> Vec<u8> {
    let body = format!("/CS1 cs 1 scn {}", "0 0 1 1 re f ".repeat(4000));
    Doc::one(b"/Fm Do", "<</XObject <</Fm 101 0 R>>>>")
        .catalog(" /OCProperties <</OCGs [100 0 R] /D <</OFF [100 0 R]>>>>")
        .obj(100, b"<</Type /OCG /Name (D)>>")
        .obj(
            101,
            &form(
                body.as_bytes(),
                &format!("<</ColorSpace <</CS1 {}>>>>", sep("S1")),
                " /OC 100 0 R",
            ),
        )
        .bytes()
}

/// The context sets of a hostile nesting are charged to the run's memory, so it ends at `held`
/// instead of growing quadratically, and the unions that build them to the page's elements, so it
/// ends at `items` instead of copying about depth^3 / 3 groups. Past the call's cap, a painting
/// operator under a long context does not copy and look up its set again (SR2). Principle 7.
///
#[test]
fn layer_contexts_bounded() {
    let bytes = contexts_file();
    let mut request = Request::default();
    // `Spent::held` of `Interpreter::census_measured` on this page, set up as `info_request` sets
    // it up: 640 832 with the layers switch off, 17 432 632 with it on.
    //
    request.limits.content.held = 4 << 20;
    let off = run(&bytes, &request);
    assert!(off.data.pages[0].error.is_none());
    request.layer_inks = true;
    let on = run(&bytes, &request);
    let error = on.data.pages[0].error.as_ref().expect("the limit error");
    assert_eq!(error.code, ifpdf_cos::ErrorKind::Limit.code());
    // The kind of the limit is the bound of the work, a counter of the engine, not the clock:
    // the sets are charged to `held` as they are built, so the run stops there.
    assert!(error.text.contains("retained-memory limit"), "{error:?}");
    // The union of each later context with each earlier group is a new pair whose result is a
    // set that exists, so it holds little; its copy is charged to the page's elements by the
    // length of both sets. `Spent::items` of `Interpreter::census_measured` on this page, set
    // up as `info_request` sets it up (scratch run of the SR1 fix): 491 with the layers switch
    // off, 1 391 530 with it on; by calculation, 491 + 160 member sets of one group + the
    // nesting's unions (sum of j + 1, j = 1..159) + the earlier groups' (sum of j * (j + 2), j =
    // 0..159).
    let bytes = unions_file(160);
    let mut request = Request::default();
    request.limits.content.items = 1_000_000;
    let off = run(&bytes, &request);
    assert!(off.data.pages[0].error.is_none());
    request.layer_inks = true;
    let on = run(&bytes, &request);
    let error = on.data.pages[0].error.as_ref().expect("the limit error");
    assert_eq!(error.code, ifpdf_cos::ErrorKind::Limit.code());
    // As above, the kind of the limit bounds the work: the unions stop at `items`.
    assert!(error.text.contains("limit on the elements"), "{error:?}");
    // The sets of 1500 nested contexts pass the call's cap (the sum of j + 3, j = 1..1500, is
    // above 2^20), so the 200 000 `re f` and 200 000 `sh` under the deepest context, of 1500
    // groups, are not recorded. Each (context, space) is tried once on the page, a shading's space
    // by its ink, not at every painting operator. No counter of the engine sees the sink's copies
    // and lookups, so the bound is on the test thread's CPU time. In debug on the Mac: 2.1 s with
    // the fix, 0.9 s of it the nesting. The count of paintings sets the gap between the defect and
    // the slowest CI host, about 2.3 times slower than the Mac.
    //
    let bytes = capped_file(1500, 200_000);
    let mut request = Request::default();
    request.layer_inks = true;
    let on = cpu_below(Duration::from_secs(9), || run(&bytes, &request));
    assert!(on.data.pages[0].error.is_none());
    let capped = on
        .notes
        .iter()
        .filter(|note| note.text.starts_with("layer inks: more than 1048576 items"))
        .count();
    assert_eq!(capped, 1, "{:?}", on.notes);
    // A list of the ink values cut short would read as "nothing painted", so past the cap there
    // is none, and the hidden content of every page is missing.
    let bytes = capped_file(1500, 1);
    request.ink_values = InkValues::Colors;
    let on = run(&bytes, &request);
    let told = on.data.ink_values.as_ref().expect("asked");
    assert_eq!(told.layers, Some(Vec::new()));
    assert_eq!(told.missing_hidden, [[1, 1]]);
    assert!(told.missing.is_empty() && !told.inks.is_empty());
    let capped = (on.notes.iter())
        .filter(|note| note.code == "info.limit" && note.text.starts_with("ink values: more than"))
        .count();
    assert_eq!(capped, 1, "{:?}", on.notes);
    // The names of a space wider than the plates take are gone through once under a context, not
    // at each painting: 40 names 30,000 times are more than the 2^20 items of the call.
    //
    let on = run(&values::wide_file(30_000, "0 0 9 9 re f "), &request);
    let told = on.data.ink_values.as_ref().expect("asked");
    let layers = told.layers.as_ref().expect("asked");
    assert_eq!(
        layers.iter().map(|set| set.inks.len()).collect::<Vec<_>>(),
        [44]
    );
    assert!(told.missing_hidden.is_empty(), "{:?}", on.notes);
    // That of a shading is not shared between paintings: past the bound the page is missing, and
    // no ink of it is told zero.
    request.layer_inks = false;
    let on = run(&values::wide_file(30_000, "/Sh sh "), &request);
    let told = on.data.ink_values.as_ref().expect("asked");
    assert_eq!((told.inks.len(), &told.missing), (0, &vec![[1, 1]]));
    let on = run(&values::wide_file(3, "/Sh sh "), &request);
    let told = on.data.ink_values.as_ref().expect("asked");
    assert_eq!((told.inks.len(), told.missing.len()), (44, 0));
    // A space of 2,000 names that every form parses anew is kept for each of them, and 600 hold
    // more than the 2^20 names of a page.
    for (indexed, inks) in [(false, 2004), (true, 1)] {
        let on = run(&values::alternating_file(3, indexed, ""), &request);
        let told = on.data.ink_values.as_ref().expect("asked");
        assert_eq!((told.inks.len(), told.missing.len()), (inks, 0));
        let on = run(&values::alternating_file(600, indexed, ""), &request);
        let told = on.data.ink_values.as_ref().expect("asked");
        assert_eq!((told.inks.len(), &told.missing), (0, &vec![[1, 1]]));
        let noted = (on.notes.iter())
            .filter(|note| {
                note.code == "info.limit" && note.text.contains("more than 1048576 names")
            })
            .count();
        assert_eq!(noted, 1, "{:?}", on.notes);
    }
    // Its third round: every parse makes its own copy of a name cut at byte 0, so its length counts.
    let long = format!("{}#00", "n".repeat(1280));
    for (tail, inks, missing) in [("#00", 2004, vec![]), (&*long, 0, vec![[1, 1]])] {
        let on = run(&values::alternating_file(60, false, tail), &request);
        let told = on.data.ink_values.as_ref().expect("asked");
        assert_eq!((told.inks.len(), &told.missing), (inks, &missing));
    }
}

/// The run with every optional content shown has the page limits of a run; past one it gives
/// the page a note, not an error, and nothing else.
#[test]
fn layer_run_two_bounded() {
    let bytes = run_two_file();
    let mut request = Request::default();
    // `Spent::operators` of `Interpreter::census_measured` on this page: 1 in the first run, where
    // the form is hidden; 8003 in the run with every optional content shown.
    //
    request.limits.content.operators = 4000;
    let off = run(&bytes, &request);
    request.layer_inks = true;
    let mut on = run(&bytes, &request);
    assert!(on.data.pages[0].error.is_none());
    assert_eq!(on.data.layer_inks, Some(Vec::new()));
    let ours = |note: &ifpdf_info::Note| {
        note.page == Some(1)
            && note.text.contains(
                "layer inks of the page not recorded: the run with every optional content shown failed: ",
            )
    };
    let found: Vec<&ifpdf_info::Note> = on.notes.iter().filter(|note| ours(note)).collect();
    assert_eq!(found.len(), 1, "{:?}", on.notes);
    assert_eq!(found[0].code, ifpdf_cos::ErrorKind::Limit.code());
    // Run 2 stops at the page's operator limit, 4000 of its 8003: the kind of the limit bounds its
    // work, a counter of the engine, not the clock.
    assert!(
        found[0].text.contains("page operator limit exceeded"),
        "{:?}",
        found[0]
    );
    on.notes.retain(|note| !ours(note));
    on.data.layer_inks = None;
    assert_eq!(on, off);
    // The hidden content of the page is missing, whatever `layer_inks` asks.
    request.ink_values = InkValues::Colors;
    for layer_inks in [true, false] {
        request.layer_inks = layer_inks;
        let on = run(&bytes, &request);
        assert!(on.data.pages[0].error.is_none());
        let told = on.data.ink_values.as_ref().expect("asked");
        assert_eq!(told.layers, layer_inks.then(Vec::new));
        assert!(told.missing.is_empty() && told.inks.is_empty(), "{told:?}");
        assert_eq!(told.missing_hidden, [[1, 1]]);
        let notes = (on.notes.iter())
            .filter(|note| {
                let text = "ink values: what optional content hides is not read";
                note.page == Some(1) && note.text.contains(text)
            })
            .count();
        assert_eq!(notes, 1, "{:?}", on.notes);
    }
}

/// A form stream with the dictionary entries `dict` (`/Type /XObject /Subtype /Form` added).
fn form_with(dict: &str, body: &[u8]) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Form {dict}"), body)
}

/// Each listed form's id and placements: (page, matrix, oc).
type Listed = Vec<([u32; 2], Vec<(u32, [f64; 6], Vec<ifpdf_info::FormOc>)>)>;

/// Each form's placements by their enclosing placement: its form and index.
type Parents = Vec<([u32; 2], Vec<Option<([u32; 2], usize)>>)>;

fn parents(data: &Data) -> Parents {
    data.forms
        .as_ref()
        .expect("forms asked")
        .iter()
        .map(|form| {
            let up = form
                .placements
                .iter()
                .map(|placed| {
                    placed
                        .parent
                        .as_ref()
                        .map(|parent| (parent.form, parent.placement))
                })
                .collect();
            (form.id, up)
        })
        .collect()
}

fn listed(data: &Data) -> Listed {
    data.forms
        .as_ref()
        .expect("forms asked")
        .iter()
        .map(|form| {
            let placements = form
                .placements
                .iter()
                .map(|placed| (placed.page, placed.matrix, placed.oc.clone()))
                .collect();
            (form.id, placements)
        })
        .collect()
}

/// The same forms with the same placements, the matrices up to f64 rounding.
fn same_placements(found: &Listed, other: &Listed) {
    assert_eq!(other.len(), found.len());
    for ((id, placements), (id_b, placements_b)) in found.iter().zip(other) {
        assert_eq!(id, id_b);
        assert_eq!(placements.len(), placements_b.len(), "{id:?}");
        for ((page, matrix, oc), (page_b, matrix_b, oc_b)) in placements.iter().zip(placements_b) {
            assert_eq!((page, oc), (page_b, oc_b), "{id:?}");
            for (a, b) in matrix.iter().zip(matrix_b) {
                assert!(
                    (a - b).abs() <= 1e-9 * (1.0 + a.abs()),
                    "{id:?}: {matrix:?} {matrix_b:?}"
                );
            }
        }
    }
}

/// One file, two pages, the rows A, I, P, H, G, S, N and Z, each in its own `q … Q` (objects: A
/// 100…, I 110…, P 120…, H 130…, G 140…, S 150…, N 160…, Z 170…).
fn forms_file() -> Vec<u8> {
    let leaf = |extra: &str| form_with(&format!("/BBox [0 0 100 100] {extra}"), b"0 0 1 1 re f");
    let calling = |extra: &str, resources: &str, body: &[u8]| {
        form_with(
            &format!("/BBox [0 0 100 100] {extra} /Resources {resources}"),
            body,
        )
    };
    let page1 = b"q q 1 0 0 1 10 20 cm /A Do Q q 1 0 0 1 110 20 cm /A Do Q Q \
q 0 g /X1 Do /OC /L1 BDC /X2 Do EMC 1 0 0 rg q 1 0 0 1 0 50 cm /X1 Do Q Q \
q q /Pattern cs /P scn 0 0 50 50 re f Q /W Do Q \
q /OC /L1 BDC /H Do EMC /H2 Do Q \
q BT /T3 12 Tf 10 10 Td (a) Tj ET Q \
q q /SM gs 0 0 10 10 re f Q Q \
q q 1 0 0 1 10 10 cm /Z Do Q q 1 0 0 1 20 10 cm /Z Do Q Q";
    let resources1 = "<</XObject <</A 100 0 R /X1 111 0 R /X2 112 0 R /W 120 0 R /H 131 0 R /H2 132 0 R /Z 170 0 R>> /Pattern <</P 122 0 R>> /Properties <</L1 130 0 R>> /Font <</T3 140 0 R>> /ExtGState <</SM <</SMask <</Type /Mask /S /Luminosity /G 150 0 R>>>>>>>>";
    let page2 = b"q 1 0 0 1 16777217 0 cm 1 0 0 1 -16777216 0 cm 0 1 -1 0 300 0 cm /A Do Q";
    let mut pattern = b"<</Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Matrix [1 0 0 1 7 9] /Resources <</XObject <</W 120 0 R>>>> /Length 5>>\nstream\n".to_vec();
    pattern.extend_from_slice(b"/W Do\nendstream");
    Doc::new(vec![
        Page::new(page1, resources1).extra(" /MediaBox [0 0 200 200] /Annots [160 0 R]"),
        Page::new(page2, "<</XObject <</A 100 0 R>>>>"),
    ])
    .catalog(" /OCProperties <</OCGs [130 0 R] /D <</OFF [130 0 R]>>>>")
    // A
    .obj(
        100,
        &form_with(
            "/Matrix [2 0 0 2 0 0] /BBox [0 0 50 50] /PieceInfo << /Example << /LastModified (D:20261219000000Z) /Private << /K 1 >> >> >> /Resources <</XObject <</B 101 0 R>>>>",
            b"/B Do q 1 0 0 1 5 0 cm /B Do Q",
        ),
    )
    .obj(101, &calling("/Matrix [1 0 0 1 3 4]", "<</XObject <</C 102 0 R>>>>", b"/C Do"))
    .obj(102, &leaf(""))
    // I
    .obj(110, &calling("", "<</XObject <</Fx 113 0 R>>>>", b"/Fx Do"))
    .obj(111, &calling("", "<</XObject <</N 110 0 R>>>>", b"0 g /N Do"))
    .obj(112, &calling("", "<</XObject <</N 110 0 R>>>>", b"/N Do"))
    .obj(113, &leaf(""))
    // P
    .obj(120, &calling("", "<</XObject <</R 121 0 R>>>>", b"/R Do"))
    .obj(121, &leaf("/Matrix [1 0 0 1 2 3]"))
    .obj(122, &pattern)
    // H
    .obj(130, b"<</Type /OCG /Name (L1)>>")
    .obj(131, &leaf(""))
    .obj(132, &leaf("/OC 130 0 R"))
    // G
    .obj(
        140,
        b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs <</a 142 0 R>> /Encoding <</Differences [97 /a]>> /FirstChar 97 /LastChar 97 /Widths [10] /Resources <</XObject <</G1 141 0 R>>>>>>",
    )
    .obj(141, &leaf(""))
    .obj(142, &stream("", b"10 0 d0 /G1 Do"))
    // S
    .obj(
        150,
        &calling(
            "/Group <</S /Transparency /CS /DeviceGray>>",
            "<</XObject <</S1 151 0 R>>>>",
            b"/S1 Do",
        ),
    )
    .obj(151, &leaf(""))
    // N
    .obj(
        160,
        b"<</Type /Annot /Subtype /Square /F 4 /Rect [100 100 120 120] /AP <</N 161 0 R>>>>",
    )
    .obj(
        161,
        &form_with("/BBox [0 0 10 20] /Resources <</XObject <</K 162 0 R>>>>", b"/K Do"),
    )
    .obj(162, &leaf(""))
    // Z
    .obj(170, &calling("/Matrix [1 0 0 0 0 0]", "<</XObject <</Z1 171 0 R>>>>", b"/Z1 Do"))
    .obj(171, &leaf(""))
    .bytes()
}

/// The form region events of a census set up as `info_request` sets it up, with the switch: the
/// ids of the regions skipped as repeats.
#[derive(Default)]
struct Skips(Vec<u32>);

impl ifpdf_content::Sink for Skips {
    fn omitted(&mut self, _: ifpdf_model::Omitted) {}

    fn form_region(&mut self, region: &ifpdf_content::FormRegion<'_>) {
        if region.skipped
            && let ifpdf_content::Scope::Form { form, .. } = region.scope
            && let Some(id) = form.id()
        {
            self.0.push(id.num);
        }
    }
}

#[test]
fn forms_placements() {
    // The test thread's CPU time, not the wall clock: the calls run on this thread, so the
    // load of the machine does not enter it.
    let started = cpu_time::now();
    let bytes = forms_file();
    let at = |page: u32, matrix: [f64; 6]| (page, matrix, Vec::new());
    let mut request = Request::default();
    let off = run(&bytes, &request);
    request.forms = true;
    let on = run(&bytes, &request);
    let found = listed(&on.data);
    // §8.10.1: a placement is the form's `/Matrix` × the CTM at its `Do` (row vectors).
    let expected: Listed = vec![
        // A: [2 0 0 2 0 0] × [1 0 0 1 10 20], × [1 0 0 1 110 20], and on page 2 × [0 1 -1 0 301 0]
        // (16777217 − 16777216 = 1 in f64, 0 in f32, before the rotation).
        (
            [100, 0],
            vec![
                at(1, [2.0, 0.0, 0.0, 2.0, 10.0, 20.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 110.0, 20.0]),
                at(2, [0.0, 2.0, -2.0, 0.0, 301.0, 0.0]),
            ],
        ),
        // B: [1 0 0 1 3 4] × A and [1 0 0 1 3 4] × [1 0 0 1 5 0] × A, under each A.
        (
            [101, 0],
            vec![
                at(1, [2.0, 0.0, 0.0, 2.0, 16.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 26.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 116.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 126.0, 28.0]),
                at(2, [0.0, 2.0, -2.0, 0.0, 293.0, 6.0]),
                at(2, [0.0, 2.0, -2.0, 0.0, 293.0, 16.0]),
            ],
        ),
        // C: no `/Matrix`, at each B.
        (
            [102, 0],
            vec![
                at(1, [2.0, 0.0, 0.0, 2.0, 16.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 26.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 116.0, 28.0]),
                at(1, [2.0, 0.0, 0.0, 2.0, 126.0, 28.0]),
                at(2, [0.0, 2.0, -2.0, 0.0, 293.0, 6.0]),
                at(2, [0.0, 2.0, -2.0, 0.0, 293.0, 16.0]),
            ],
        ),
        // I: N and R1 under both X1 ([1 0 0 1 0 0] and [1 0 0 1 0 50]). X2, hidden, is not
        // listed, nor what it nests. The third X1's N is skipped as a repeat of N's first entry,
        // not of its later, hidden one under X2, which would hide R1's second placement.
        (
            [110, 0],
            vec![
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 50.0]),
            ],
        ),
        (
            [111, 0],
            vec![
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 50.0]),
            ],
        ),
        (
            [113, 0],
            vec![
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 50.0]),
            ],
        ),
        // P: W at page level, R = [1 0 0 1 2 3] × W; in the cell's space R would be at
        // [1 0 0 1 2 3] × [1 0 0 1 7 9] = [1 0 0 1 9 12].
        ([120, 0], vec![at(1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0])]),
        ([121, 0], vec![at(1, [1.0, 0.0, 0.0, 1.0, 2.0, 3.0])]),
        // N: A maps `/BBox` [0 0 10 20] onto `/Rect` [100 100 120 120] (§12.5.5): scale 2, 1.
        ([161, 0], vec![at(1, [2.0, 0.0, 0.0, 1.0, 100.0, 100.0])]),
        ([162, 0], vec![at(1, [2.0, 0.0, 0.0, 1.0, 100.0, 100.0])]),
        // Z: [1 0 0 0 0 0] × [1 0 0 1 10 10] and × [1 0 0 1 20 10]; singular, so Z1 is not listed.
        (
            [170, 0],
            vec![
                at(1, [1.0, 0.0, 0.0, 0.0, 10.0, 10.0]),
                at(1, [1.0, 0.0, 0.0, 0.0, 20.0, 10.0]),
            ],
        ),
    ];
    assert_eq!(found, expected);
    // The enclosing placements: the nested forms of a repeat link to the repeat's own placement
    // (B under A's second, R1 under N's second), the index counts over the pages (B on page 2
    // under A's third), no link passes through the pattern cell (R under the page-level W), and
    // the appearance's nested form links to the appearance (K).
    let up = |form: u32, placement: usize| Some(([form, 0], placement));
    let expected_parents: Parents = vec![
        ([100, 0], vec![None, None, None]),
        (
            [101, 0],
            vec![
                up(100, 0),
                up(100, 0),
                up(100, 1),
                up(100, 1),
                up(100, 2),
                up(100, 2),
            ],
        ),
        ([102, 0], (0..6).map(|at| up(101, at)).collect()),
        ([110, 0], vec![up(111, 0), up(111, 1)]),
        ([111, 0], vec![None, None]),
        ([113, 0], vec![up(110, 0), up(110, 1)]),
        ([120, 0], vec![None]),
        ([121, 0], vec![up(120, 0)]),
        ([161, 0], vec![None]),
        ([162, 0], vec![up(161, 0)]),
        ([170, 0], vec![None, None]),
    ];
    let found_parents = parents(&on.data);
    assert_eq!(found_parents, expected_parents);
    let forms = on.data.forms.as_ref().expect("forms");
    for form in forms {
        assert_eq!(form.piece_info, form.id == [100, 0], "{:?}", form.id);
        match form.id {
            [100, 0] => assert_eq!(form.bbox, [0.0, 0.0, 50.0, 50.0]),
            [161, 0] => assert_eq!(form.bbox, [0.0, 0.0, 10.0, 20.0]),
            _ => {}
        }
    }
    // (b) A run that skips nothing lists the same placements, up to f64 rounding, and the same
    // links: there they come from the recorded nesting alone.
    request.screening = Screening::Boxes;
    let boxes_data = run(&bytes, &request).data;
    assert_eq!(parents(&boxes_data), found_parents);
    same_placements(&found, &listed(&boxes_data));
    // (c) The census does skip the repeats of rows A, I (the third X1's N) and P (the page-level
    // W).
    let doc = open(&bytes);
    let layers = doc.layers().expect("layers");
    let mut census = ifpdf_content::Interpreter::with_layers(
        &doc,
        layers,
        ifpdf_content::Options {
            limits: ifpdf_info::Limits::default().content,
            ..ifpdf_content::Options::default()
        },
    );
    census.set_gs_reading(true);
    census.set_census_detail(ifpdf_content::CensusDetail::Base);
    census.set_census_forms(true);
    let mut skips = Skips::default();
    let page = doc.page(1).expect("page 1").expect("page");
    census.census(&page, &mut skips).expect("census");
    for id in [100, 110, 120] {
        assert!(skips.0.contains(&id), "{id} not skipped: {:?}", skips.0);
    }
    // (d) Off: `null`, with `forms_hidden` alone too; on, every other field and note is the same.
    assert_eq!(off.data.forms, None);
    let mut stripped = on.clone();
    stripped.data.forms = None;
    assert_eq!(stripped, off);
    let mut alone = Request::default();
    alone.forms_hidden = true;
    assert_eq!(run(&bytes, &alone), off);
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// Forms `F0`…`F19` (objects 200…219), `Fj` painting `F(j−1)` twice; page 1 paints `F19` (2^20
/// − 1 placements), page 2 `F1` (3), page 3 `F6` (127).
fn bounded_file() -> Vec<u8> {
    let mut doc = Doc::new(
        [219, 201, 206]
            .iter()
            .map(|object| Page::new(b"/F Do", &format!("<</XObject <</F {object} 0 R>>>>")))
            .collect(),
    )
    .obj(200, &form_with("/BBox [0 0 100 100]", b"0 0 1 1 re f"));
    for j in 1..20u32 {
        doc = doc.obj(
            200 + j,
            &form_with(
                &format!(
                    "/BBox [0 0 100 100] /Resources <</XObject <</P {} 0 R>>>>",
                    199 + j
                ),
                b"/P Do q 1 0 0 1 1 0 cm /P Do Q",
            ),
        );
    }
    doc.bytes()
}

#[test]
fn forms_bounded() {
    let mut request = Request::default();
    request.forms = true;
    // The census runs each form once per key, the second `/P Do` of each a repeat, so the page
    // runs of pages 1, 2 and 3 have 1 + 5k + 2 operators, k the forms above `F0` (98, 8, 33). A
    // census that runs every repeat runs `F(j)` 2^(19 − j) times on page 1: 1 + 5 (2^19 − 1) +
    // 2 · 2^19 = 3 670 012 operators. The operator limit of a page is the bound of that work, a
    // counter of the engine, not the clock.
    //
    request.limits.content.operators = 1000;
    let doc = open(&bounded_file());
    let report = info_request(&doc, &request, &ifpdf_host::Cancel::new()).expect("no refusal");
    assert!(
        report.data.pages.iter().all(|page| page.error.is_none()),
        "{:?}",
        report.data.pages
    );
    let forms = report.data.forms.as_ref().expect("forms");
    let on_page = |page: u32| {
        forms
            .iter()
            .flat_map(|form| &form.placements)
            .filter(|placed| placed.page == page)
            .count()
    };
    let (first, second, third) = (on_page(1), on_page(2), on_page(3));
    let items = ifpdf_info::FORM_ITEMS;
    assert!(first < items && first > items - 100, "{first}");
    assert_eq!(second, 3);
    assert_eq!(third, items - first - second);
    assert!(third < 127);
    let page_note = format!(
        "forms: more than {items} items (form regions, placements, optional content) on page 1; the rest of its forms are not listed"
    );
    let call_note = format!(
        "forms: more than {items} items (placements, optional content) in the call; further ones are not listed"
    );
    let limit = |page: Option<u32>, text: &str| {
        report
            .notes
            .iter()
            .filter(|note| note.page == page && note.code == "info.limit" && note.text == text)
            .count()
    };
    // A note with a page carries the page in its text.
    assert_eq!(
        limit(Some(1), &format!("page 1: {page_note}")),
        1,
        "{:?}",
        report.notes
    );
    assert_eq!(limit(None, &call_note), 1, "{:?}", report.notes);
}

//
//
//
//
//
fn hidden_file() -> Vec<u8> {
    let leaf = |extra: &str| form_with(&format!("/BBox [0 0 100 100] {extra}"), b"0 0 1 1 re f");
    let content = b"q q 1 0 0 1 10 0 cm /OC /L2 BDC /A Do EMC Q q 1 0 0 1 60 0 cm /A Do Q Q \
q /OC /L1 BDC /H Do EMC Q \
q /H2 Do Q q /V Do Q q /W Do Q";
    let resources = "<</XObject <</A 310 0 R /H 320 0 R /H2 330 0 R /V 350 0 R /W 351 0 R>> /Properties <</L1 300 0 R /L2 301 0 R>>>>";
    Doc::new(vec![
        Page::new(content, resources).extra(" /MediaBox [0 0 200 200] /Annots [340 0 R]"),
    ])
    .catalog(" /OCProperties <</OCGs [300 0 R 301 0 R] /D <</OFF [300 0 R]>>>>")
    .obj(300, b"<</Type /OCG /Name (L1)>>")
    .obj(301, b"<</Type /OCG /Name (L2)>>")
    .obj(302, b"<</Type /OCG /Name (LX)>>")
    .obj(303, b"<</Type /OCMD /OCGs [301 0 R 300 0 R] /P /AllOn>>")
    .obj(304, b"<</Type /OCMD /OCGs [300 0 R] /P /AnyOff /VE 999 0 R>>")
    .obj(305, b"<</Type 352 0 R /OCGs [300 0 R] /VE [/And 301 0 R]>>")
    .obj(352, b"/OCMD")
    .obj(350, &leaf("/OC 304 0 R"))
    .obj(351, &leaf("/OC 305 0 R"))
    .obj(
        310,
        &form_with("/BBox [0 0 100 100] /Resources <</XObject <</B 311 0 R>>>>", b"/B Do"),
    )
    .obj(311, &leaf("/OC 302 0 R"))
    .obj(
        320,
        &form_with(
            "/BBox [0 0 100 100] /Resources <</ColorSpace <</CS0 [/Separation /Spot /DeviceGray <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>>>",
            b"/CS0 cs 1 scn 0 0 1 1 re f",
        ),
    )
    .obj(
        330,
        &form_with(
            "/BBox [0 0 100 100] /OC 303 0 R /Resources <</XObject <</K 331 0 R>>>>",
            b"/K Do",
        ),
    )
    .obj(331, &leaf(""))
    .obj(
        340,
        b"<</Type /Annot /Subtype /Square /F 4 /OC 300 0 R /Rect [100 100 120 120] /AP <</N 341 0 R>>>>",
    )
    .obj(341, &form_with("/BBox [0 0 20 20]", b"0 0 1 1 re f"))
    .bytes()
}

#[test]
fn forms_hidden_layers() {
    // The test thread's CPU time, not the wall clock: the calls run on this thread, so the
    // load of the machine does not enter it.
    let started = cpu_time::now();
    let bytes = hidden_file();
    let entry =
        |object: u32, membership: bool, layers: &[usize], printed: bool| ifpdf_info::FormOc {
            object: Some([object, 0]),
            membership,
            layers: layers.to_vec(),
            printed: Some(printed),
            expression: object == 305,
        };
    let (l1, l2, lx, m) = (
        entry(300, false, &[0], false),
        entry(301, false, &[1], true),
        entry(302, false, &[], true),
        entry(303, true, &[0, 1], false),
    );
    let last = vec![
        ([350, 0], vec![vec![entry(304, true, &[0], true)]]),
        ([351, 0], vec![vec![entry(305, true, &[1], true)]]),
    ];
    let ocs = |data: &Data| -> Vec<([u32; 2], Vec<Vec<ifpdf_info::FormOc>>)> {
        listed(data)
            .into_iter()
            .map(|(id, placements)| (id, placements.into_iter().map(|(_, _, oc)| oc).collect()))
            .collect()
    };
    let row_s = vec![
        ([310, 0], vec![vec![l2.clone()], vec![]]),
        (
            [311, 0],
            vec![vec![l2.clone(), lx.clone()], vec![lx.clone()]],
        ),
    ];
    let default = run(&bytes, &Request::default());
    let mut request = Request::default();
    request.forms = true;
    // (a) Row S and the last two only.
    let alone = run(&bytes, &request);
    assert_eq!(ocs(&alone.data), [row_s.clone(), last.clone()].concat());
    // (b) Every row.
    request.forms_hidden = true;
    let hidden = run(&bytes, &request);
    let mut every = row_s.clone();
    every.push(([320, 0], vec![vec![l1.clone()]]));
    every.push(([330, 0], vec![vec![m.clone()]]));
    every.push(([331, 0], vec![vec![m.clone()]]));
    every.push(([341, 0], vec![vec![l1.clone()]]));
    every.extend(last);
    assert_eq!(ocs(&hidden.data), every);
    // The placements whose entries all print are those of (a).
    let mut printed = listed(&hidden.data);
    for (_, placements) in &mut printed {
        placements.retain(|(_, _, oc)| oc.iter().all(|entry| entry.printed == Some(true)));
    }
    printed.retain(|(_, placements)| !placements.is_empty());
    same_placements(&printed, &listed(&alone.data));
    // (c) Nothing else of the second run is kept: `/Spot` is not painted on page 1.
    let mut stripped = hidden.clone();
    stripped.data.forms = None;
    assert_eq!(stripped, default);
    // (d) One second run serves both switches.
    let mut inks = Request::default();
    inks.layer_inks = true;
    let inks_alone = run(&bytes, &inks);
    request.layer_inks = true;
    let both = run(&bytes, &request);
    assert_eq!(both.data.forms, hidden.data.forms);
    assert_eq!(both.data.layer_inks, inks_alone.data.layer_inks);
    request.forms_hidden = false;
    let shown_alone = run(&bytes, &request);
    assert_eq!(shown_alone.data.forms, alone.data.forms);
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// Page 1 paints a form under `L1` (off) with two forms in it, one under `G`, a group outside
/// `/OCGs` whose `/Intent` is a reference loop, and `K` under `G2`, a group that is on, whose
/// `/Intent` refers to a missing object. Page 2 paints `K`.
#[test]
fn forms_printed_not_read() {
    let started = cpu_time::now();
    let leaf = |extra: &str| form_with(&format!("/BBox [0 0 100 100] {extra}"), b"0 0 1 1 re f");
    let bytes = Doc::new(vec![
        Page::new(b"/F Do", "<</XObject <</F 510 0 R>>>>"),
        Page::new(b"/K Do", "<</XObject <</K 512 0 R>>>>"),
    ])
    .catalog(" /OCProperties <</OCGs [500 0 R 502 0 R] /D <</OFF [500 0 R]>>>>")
    .obj(500, b"<</Type /OCG /Name (L1)>>")
    .obj(501, b"<</Type /OCG /Name (G) /Intent 503 0 R>>")
    .obj(502, b"<</Type /OCG /Name (G2) /Intent 599 0 R>>")
    .obj(503, b"504 0 R")
    .obj(504, b"503 0 R")
    .obj(
        510,
        &form_with(
            "/BBox [0 0 100 100] /OC 500 0 R /Resources <</XObject <</A 511 0 R /K 512 0 R>>>>",
            b"/A Do /K Do",
        ),
    )
    .obj(511, &leaf("/OC 501 0 R"))
    .obj(512, &leaf("/OC 502 0 R"))
    .bytes();
    let plain = run(&bytes, &Request::default());
    let missing = |note: &ifpdf_info::Note| note.code == "pdf.missing_object";
    let pages: Vec<_> = plain.notes.iter().filter(|note| missing(note)).collect();
    assert_eq!(pages.len(), 1, "{:?}", plain.notes);
    assert_eq!(pages[0].page, Some(2));
    let mut request = Request::default();
    request.forms = true;
    request.forms_hidden = true;
    let mut on = run(&bytes, &request);
    let printed: Vec<_> = listed(&on.data)
        .into_iter()
        .map(|(id, placements)| {
            let of = |(page, _, oc): (u32, _, Vec<ifpdf_info::FormOc>)| {
                (
                    page,
                    oc.iter().map(|entry| entry.printed).collect::<Vec<_>>(),
                )
            };
            (id[0], placements.into_iter().map(of).collect::<Vec<_>>())
        })
        .collect();
    assert_eq!(
        printed,
        vec![
            (510, vec![(1, vec![Some(false)])]),
            (511, vec![(1, vec![Some(false), None])]),
            (
                512,
                vec![(1, vec![Some(false), Some(true)]), (2, vec![Some(true)])]
            ),
        ]
    );
    // One note, with the code the reading of the loop gives.
    let doc = open(&bytes);
    let layers = doc.layers().expect("layers");
    let group = Object::Ref(ifpdf_model::ObjId::new(501, 0));
    let code = layers.visible(&group).expect_err("the loop").code();
    let own = |note: &ifpdf_info::Note| {
        note.page == Some(1)
            && note.code == code
            && note
                .text
                .starts_with("page 1: forms: whether optional content 501 0 prints is not read: ")
    };
    assert_eq!(
        on.notes.iter().filter(|note| own(note)).count(),
        1,
        "{:?}",
        on.notes
    );
    on.notes.retain(|note| !own(note));
    on.data.forms = None;
    assert_eq!(on, plain);
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// Page 1 paints `F1` and the hidden `H2` of 200 operators, page 2 the hidden `H3`.
///
fn hidden_bounded_file() -> Vec<u8> {
    let leaf = |extra: &str, body: &[u8]| form_with(&format!("/BBox [0 0 100 100] {extra}"), body);
    Doc::new(vec![
        Page::new(b"/F1 Do /H2 Do", "<</XObject <</F1 400 0 R /H2 401 0 R>>>>"),
        Page::new(b"/H3 Do", "<</XObject <</H3 402 0 R>>>>"),
    ])
    .catalog(" /OCProperties <</OCGs [403 0 R] /D <</OFF [403 0 R]>>>>")
    .obj(400, &leaf("", b"0 0 1 1 re f"))
    .obj(
        401,
        &leaf("/OC 403 0 R", "0 0 1 1 re f\n".repeat(100).as_bytes()),
    )
    .obj(402, &leaf("/OC 403 0 R", b"0 0 1 1 re f"))
    .obj(403, b"<</Type /OCG /Name (L1)>>")
    .bytes()
}

#[test]
fn forms_hidden_bounded() {
    // The test thread's CPU time, not the wall clock: the calls run on this thread, so the
    // load of the machine does not enter it.
    let started = cpu_time::now();
    let bytes = hidden_bounded_file();
    let mut request = Request::default();
    request.limits.content.operators = 100;
    request.limits.ceiling.operators = 50;
    let off = run(&bytes, &request);
    assert!(off.data.unread.is_empty());
    request.forms = true;
    request.forms_hidden = true;
    let mut on = run(&bytes, &request);
    let ids = |data: &Data| -> Vec<(u32, [u32; 2])> {
        listed(data)
            .into_iter()
            .flat_map(|(id, placements)| placements.into_iter().map(move |(page, ..)| (page, id)))
            .collect()
    };
    assert_eq!(ids(&on.data), vec![(1, [400, 0])]);
    let failed = |note: &ifpdf_info::Note| {
        note.page == Some(1)
            && note.text.starts_with(
                "page 1: forms: forms that optional content hides are not listed: the run with every optional content shown failed: ",
            )
    };
    let ceiling = |note: &ifpdf_info::Note| {
        note.page == Some(2)
            && note.code == "info.limit"
            && note.text.starts_with("page 2: forms: the runs with every optional content shown passed the call work limit: operators is ")
            && note.text.ends_with("; forms that optional content hides on pages 2–2 are not listed")
    };
    let found: Vec<_> = on.notes.iter().filter(|note| failed(note)).collect();
    assert_eq!(found.len(), 1, "{:?}", on.notes);
    assert_eq!(found[0].code, ifpdf_cos::ErrorKind::Limit.code());
    assert_eq!(
        on.notes.iter().filter(|note| ceiling(note)).count(),
        1,
        "{:?}",
        on.notes
    );
    on.notes.retain(|note| !failed(note) && !ceiling(note));
    let forms = on.data.forms.take();
    assert_eq!(on, off);
    // Without the ceiling, page 2 runs its second run and lists `H3`.
    request.limits.ceiling = ifpdf_info::Limits::default().ceiling;
    let free = run(&bytes, &request);
    assert_eq!(ids(&free.data), vec![(1, [400, 0]), (2, [402, 0])]);
    // `features_shown` alone has the same bound and says both gaps.
    let shown_failed = |note: &ifpdf_info::Note| {
        note.page == Some(1)
            && note.code == ifpdf_cos::ErrorKind::Limit.code()
            && note.text.starts_with(
                "page 1: features: the features with every optional content shown are not given: that run failed: ",
            )
    };
    let shown_ceiling = |note: &ifpdf_info::Note| {
        note.page == Some(2)
            && note.code == "info.limit"
            && note.text.starts_with("page 2: features: the runs with every optional content shown passed the call work limit: operators is ")
            && note.text.ends_with("; the features with every optional content shown on pages 2–2 are not given")
    };
    let count = |report: &ifpdf_info::Report, of: &dyn Fn(&ifpdf_info::Note) -> bool| {
        report.notes.iter().filter(|note| of(note)).count()
    };
    let not_given = Some(vec![ifpdf_info::ShownFeatures {
        pages: vec![[1, 2]],
        features: None,
    }]);
    let mut features = Request::default();
    features.limits = request.limits;
    features.features_shown = true;
    let free = run(&bytes, &features).data.features_shown.expect("asked");
    assert_eq!(free.len(), 2, "{free:?}");
    assert_eq!((&free[0].pages, &free[0].features), (&vec![[1, 1]], &None));
    assert_eq!(free[1].pages, vec![[2, 2]]);
    assert!(free[1].features.is_some());
    features.limits.ceiling.operators = 50;
    let mut shown = run(&bytes, &features);
    assert_eq!(shown.data.features_shown, not_given);
    assert_eq!(count(&shown, &shown_failed), 1, "{:?}", shown.notes);
    assert_eq!(count(&shown, &shown_ceiling), 1, "{:?}", shown.notes);
    shown
        .notes
        .retain(|note| !shown_failed(note) && !shown_ceiling(note));
    shown.data.features_shown = None;
    assert_eq!(shown, off);
    // With the forms, each consumer has its own two notes, and the forms do not change.
    features.forms = true;
    features.forms_hidden = true;
    let both = run(&bytes, &features);
    assert_eq!(both.data.features_shown, not_given);
    assert_eq!(both.data.forms, forms);
    for of in [
        &failed as &dyn Fn(&_) -> bool,
        &ceiling,
        &shown_failed,
        &shown_ceiling,
    ] {
        assert_eq!(count(&both, of), 1, "{:?}", both.notes);
    }
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// `L1` (600) in `/OFF` when `off`, `L2` (601) on. Pages 1 and 3 paint an interpolated image with
/// an interpolated `/SMask` under its own `/OC` `L1`, page 2 a plain image in a `BDC` of `L2`,
/// page 4 a plain image and a form under `L1` that fills with a coloured tiling cell without an
/// image.
fn features_file(off: bool) -> Vec<u8> {
    let image = |extra: &str| {
        let dict = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
        stream(&format!("{dict} {extra}"), b"\x80")
    };
    let hidden = || Page::new(b"/I Do", "<</XObject <</I 610 0 R>>>>");
    Doc::new(vec![
        hidden(),
        Page::new(
            b"/OC /L2 BDC /J Do EMC",
            "<</XObject <</J 612 0 R>> /Properties <</L2 601 0 R>>>>",
        ),
        hidden(),
        Page::new(b"/J Do /F Do", "<</XObject <</J 612 0 R /F 620 0 R>>>>"),
    ])
    .catalog(&format!(
        " /OCProperties <</OCGs [600 0 R 601 0 R] /D <<{}>>>>",
        if off { "/OFF [600 0 R]" } else { "" }
    ))
    .obj(600, b"<</Type /OCG /Name (L1)>>")
    .obj(601, b"<</Type /OCG /Name (L2)>>")
    .obj(610, &image("/OC 600 0 R /Interpolate true /SMask 611 0 R"))
    .obj(611, &image("/Interpolate true"))
    .obj(612, &image(""))
    .obj(
        620,
        &form_with(
            "/BBox [0 0 100 100] /OC 600 0 R /Resources <</Pattern <</P 621 0 R>>>>",
            b"/Pattern cs /P scn 0 0 50 50 re f",
        ),
    )
    .obj(
        621,
        &stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
            b"0 0 5 5 re f",
        ),
    )
    .bytes()
}

#[test]
fn features_shown_pages() {
    let started = cpu_time::now();
    let bytes = features_file(true);
    let of = |data: &Data, page: u32| -> Vec<String> {
        let entry = data
            .pages
            .iter()
            .find(|entry| entry.numbers.iter().any(|[a, b]| (*a..=*b).contains(&page)))
            .expect("the page");
        entry.features.clone().expect("features")
    };
    let has = |list: &[String], name: &str| list.iter().any(|found| found == name);
    let plain = run(&bytes, &Request::default());
    assert_eq!(plain.data.features_shown, None);
    let visible = run(&features_file(false), &Request::default()).data;
    let mut request = Request::default();
    request.features_shown = true;
    let mut on = run(&bytes, &request);
    let shown = on.data.features_shown.take();
    // The full list of a page is what the page has with no layer off.
    let entry = |pages: &[[u32; 2]]| ifpdf_info::ShownFeatures {
        pages: pages.to_vec(),
        features: Some(of(&visible, pages[0][0])),
    };
    let expected = vec![entry(&[[1, 1], [3, 3]]), entry(&[[4, 4]])];
    assert_eq!(shown.as_ref(), Some(&expected));
    // The layer hides what the lists are asked for.
    let first = expected[0].features.as_deref().unwrap_or_default();
    for name in ["image_interpolate", "image_smask_interpolate"] {
        assert!(
            has(first, name) && !has(&of(&plain.data, 1), name),
            "{name}"
        );
    }
    let last = expected[1].features.as_deref().unwrap_or_default();
    assert!(has(last, "image") && has(last, "tiling_colored"));
    assert!(!has(&of(&plain.data, 4), "tiling_colored"));
    // Nothing else of the report changes.
    assert_eq!(on, plain);
    // One second run serves the three switches.
    let mut inks = Request::default();
    inks.layer_inks = true;
    let mut forms = Request::default();
    forms.forms = true;
    forms.forms_hidden = true;
    request.layer_inks = true;
    request.forms = true;
    request.forms_hidden = true;
    let all = run(&bytes, &request).data;
    assert_eq!(all.features_shown, shown);
    assert_eq!(all.forms, run(&bytes, &forms).data.forms);
    assert_eq!(all.layer_inks, run(&bytes, &inks).data.layer_inks);
    let spent = cpu_time::now() - started;
    assert!(spent < Duration::from_secs(1), "{spent:?}");
}

/// A digest the host holds is carried as given, and the rest of the report stays the same.
#[test]
fn file_digest_of_the_host() {
    let bytes = Doc::one(b"0 0 10 10 re f", "<<>>").bytes();
    let computed = run(&bytes, &Request::default());
    let mut request = Request::default();
    request.file_sha256 = Some([0xab; 32]);
    let mut given = run(&bytes, &request);
    assert_eq!(given.data.file.sha256, "ab".repeat(32));
    assert_ne!(computed.data.file.sha256, given.data.file.sha256);
    given.data.file.sha256 = computed.data.file.sha256.clone();
    assert_eq!(format!("{:?}", given.data), format!("{:?}", computed.data));
}

/// A region painted again under another value, mode or group tells what the last of them gives too
/// (`values::repeat_rows`), and neither the values nor the starts of the patterns multiply the
/// runs.
#[test]
fn ink_values_of_repeats() {
    let (output, other) = (
        Icc::v4().bytes(&[]),
        Icc::v4().bytes(&[(b"desc", desc_tag(b"Z"))]),
    );
    let mut wrong = Vec::new();
    for row in values::repeat_rows(&output, &other) {
        let told = values::told(
            &run(
                &row.bytes,
                &row.request(&output, values::ends, values::whites),
            )
            .data,
        );
        if told != row.told {
            wrong.push(format!("{}\n  told {told:?}, not {:?}", row.name, row.told));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let mut request = Request::default();
    request.ink_values = InkValues::Colors;
    // The page has 20,000 operators and the form 1,000: 10 runs of it fit in the limit, 100 do not.
    request.limits.content.operators = 90_000;
    let report = run(&values::colours_file(10_000), &request);
    assert_eq!(report.data.pages[0].error, None);
    assert_eq!(values::told(&report.data), "C+* M+* Y+* K+*");
    // A form has at most 11 operators: 8 forms, each run once for each of the 5 bits of a stroke
    // colour in each of at most 9 states, fit in; 4^7 runs of the last one do not.
    request.limits.content.operators = 8 * 5 * 9 * 11;
    let report = run(&values::chain_file(), &request);
    assert_eq!(report.data.pages[0].error, None);
    assert_eq!(values::told(&report.data), "C+* M+* Y+* K+*");
}

/// `ink_values` changes no other list.
///
///
#[test]
fn ink_values_leave_the_rest() {
    let (output, other) = (
        Icc::v4().bytes(&[]),
        Icc::v4().bytes(&[(b"desc", desc_tag(b"Z"))]),
    );
    let mut rows: Vec<(String, Vec<u8>, &[&str])> = Vec::new();
    for row in values::rule_rows(&output, &other)
        .into_iter()
        .chain(values::repeat_rows(&output, &other))
    {
        rows.push((row.name, row.bytes, row.gains));
    }
    for (name, bytes) in [
        ("budget", values::budget_file(&output)),
        ("layers", values::layers_file()),
        ("nested", values::nested_file()),
        ("chain", values::chain_file()),
        ("t3", t3_file()),
        ("layer", layer_file()),
        ("hidden", hidden_file()),
    ] {
        rows.push((name.to_string(), bytes, &[]));
    }
    // The names of the inks each list has.
    let names = |data: &Data| -> [std::collections::BTreeSet<String>; 3] {
        let painted = (data.inks.iter()).filter(|ink| ink.painted.is_some());
        let layers = data.layer_inks.iter().flatten().flat_map(|set| &set.inks);
        let screens = data
            .screening
            .iter()
            .flatten()
            .flat_map(|screen| &screen.pages);
        [
            painted.map(|ink| ink.name.clone()).collect(),
            layers.map(|ink| ink.name.clone()).collect(),
            screens
                .flat_map(|page| page.inks.iter().map(|ink| ink.name.clone()))
                .collect(),
        ]
    };
    for (name, bytes, gains) in rows {
        let mut request = Request::default();
        request.layer_inks = true;
        request.screening = Screening::Pages;
        request.forms = true;
        let off = run(&bytes, &request);
        assert_eq!(off.data.ink_values, None);
        request.ink_values = InkValues::Colors;
        request.output_profile = Some(&output);
        request.extent = Some(values::ends);
        let mut on = run(&bytes, &request);
        assert!(on.data.ink_values.take().is_some());
        let forms = on.data.forms.iter_mut().flatten();
        for (form, plain) in forms.zip(off.data.forms.iter().flatten()) {
            for (placed, plain) in form.placements.iter_mut().zip(&plain.placements) {
                let largest = plain
                    .matrix
                    .iter()
                    .fold(0.0, |most: f64, v| most.max(v.abs()));
                let near = (placed.matrix.iter().zip(&plain.matrix))
                    .all(|(a, b)| (a - b).abs() <= 1e-9 * largest);
                assert!(near, "{name}: {:?} {:?}", placed.matrix, plain.matrix);
                placed.matrix = plain.matrix;
            }
        }
        if !gains.is_empty() {
            for (mut plain, found) in names(&off.data).into_iter().zip(names(&on.data)) {
                for gain in gains {
                    assert!(plain.insert(gain.to_string()), "{name}: {gain} is not lost");
                }
                assert_eq!(plain, found, "{name}");
            }
            on.data.inks.clone_from(&off.data.inks);
            on.data.layer_inks.clone_from(&off.data.layer_inks);
            on.data.screening.clone_from(&off.data.screening);
        }
        assert_eq!(on, off, "{name}");
    }
}
