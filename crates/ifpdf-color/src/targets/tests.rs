//! The conversion target through [`Converter`] against the same gs measurements as the models of
//! step 3: Z1 — fills in a soft mask (`mask/z1*.tsv`), Z3 — objects in groups (`group/z3*.tsv`).
//! The colours of events — from a run of the interpreter over its own PDF; gs is not run in the
//! tests.
//!

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, PaintKind, Sink};
use ifpdf_model::{Bytes, Document};

use super::*;
use crate::convert::{Converter, Options};
use crate::testing;
use crate::{Intent, Profiles, intent_of, planes};

const Z1: &str = include_str!("../mask/z1.tsv");
const Z1C: &str = include_str!("../mask/z1c.tsv");
const Z3: &str = include_str!("../group/z3.tsv");
const Z3B: &str = include_str!("../group/z3b.tsv");
const WIDE: &[u8] = include_bytes!("../group/WideGamutCompat-v4.icc");

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-icc/tests/fixtures/icc")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<<{dict} /Length {}>>stream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A one-page file: resources `resources`, content `content`, objects from 10.
fn file(content: &[u8], resources: &str, objects: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
    let mut all = objects.clone();
    all.insert(1, b"<</Type /Catalog /Pages 2 0 R>>".to_vec());
    all.insert(2, b"<</Type /Pages /Kids [3 0 R] /Count 1>>".to_vec());
    all.insert(
        3,
        format!(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 16 16] /Resources {resources} \
             /Contents 4 0 R>>"
        )
        .into_bytes(),
    );
    all.insert(4, stream("", content));
    let mut out = b"%PDF-1.7\n".to_vec();
    let size = all.keys().max().map_or(1, |max| max + 1);
    let mut offsets = BTreeMap::new();
    for (number, body) in &all {
        offsets.insert(*number, out.len());
        out.extend_from_slice(format!("{number} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f\r\n").as_bytes());
    for number in 1..size {
        match offsets.get(&number) {
            Some(offset) => out.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f\r\n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size} /Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The fill of an event: space, components, intent.
struct Fill {
    space: Arc<ColorSpace>,
    components: Vec<f32>,
    intent: Intent,
}

#[derive(Default)]
struct Recorder {
    fills: Vec<Fill>,
}

impl Sink for Recorder {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { fill: Some(_), .. } = paint.kind {
            let color = &paint.state.fill;
            self.fills.push(Fill {
                space: color.space.clone(),
                components: color.components.iter().map(|&c| c as f32).collect(),
                intent: intent_of(&paint.state.intent),
            });
        }
        Flow::Continue
    }
}

/// A run: the fills in order and the planes of the page.
fn run(doc: &Document) -> (Vec<Fill>, crate::Planes) {
    let interpreter = Interpreter::new(doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let census = interpreter.inks(&page).unwrap();
    let planes = planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut recorder = Recorder::default();
    interpreter.run(&page, &mut recorder).unwrap();
    (recorder.fills, planes)
}

fn open(bytes: Vec<u8>) -> Document {
    Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()).unwrap()
}

/// The spaces of the measurements and the profile streams.
fn resources(objects: &mut BTreeMap<u32, Vec<u8>>) -> String {
    objects.insert(10, stream("/N 3", WIDE));
    objects.insert(11, stream("/N 3", &fixture(testing::SRGB)));
    objects.insert(12, stream("/N 4", &fixture(testing::PSO)));
    objects.insert(13, stream("/N 4", &fixture(testing::ISO)));
    objects.insert(14, stream("/N 1", &fixture(testing::SGREY)));
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{0 0}",
        ),
    );
    objects.insert(
        16,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{0 0 3 -1 roll}",
        ),
    );
    let fn2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    format!(
        "<< /ColorSpace << /SA [/Separation /SpotA /DeviceCMYK {}] /SK [/Separation /SpotK \
         /DeviceCMYK {}] /SR [/Separation /SpotR /DeviceRGB {}] /SG [/Separation /SpotG \
         /DeviceGray {}] /DN [/DeviceN [/SpotA /SpotB] /DeviceCMYK 15 0 R] /IW [/ICCBased 10 0 R] \
         /IS [/ICCBased 11 0 R] /IP [/ICCBased 12 0 R] /II [/ICCBased 13 0 R] /IG [/ICCBased 14 \
         0 R] /LB [/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>] /S3 \
         [/Separation /SpotA /DeviceCMYK {}] /D3 [/DeviceN [/SpotA /SpotB] /DeviceCMYK 16 0 R] \
         >> >>",
        fn2("0 0 0 0", "1 0 0 0"),
        fn2("0 0 0 0", "0 0 0 1"),
        fn2("0 0 0", "1 0 0"),
        fn2("0", "1"),
        fn2("0 0 0 0", "0 0.5 1 0"),
    )
}

/// The colour operator of the measurement kind.
fn paint(kind: &str, values: &str) -> String {
    let space = match kind {
        "cmyk" => return format!("{values} k"),
        "rgb" => return format!("{values} rg"),
        "gray" => return format!("{values} g"),
        "sepC" => "/SA",
        "sepK" => "/SK",
        "sepR" => "/SR",
        "sepG" => "/SG",
        "devn" => "/DN",
        "sep" => "/S3",
        "devn3" => "/D3",
        "iccW" => "/IW",
        "iccS" => "/IS",
        "iccP" => "/IP",
        "iccI" => "/II",
        "iccG" => "/IG",
        "lab" => "/LB",
        other => panic!("kind {other}"),
    };
    format!("{space} cs {values} scn")
}

fn intent_name(name: &str) -> Intent {
    match name {
        "Perceptual" => Intent::Perceptual,
        "Saturation" => Intent::Saturation,
        "AbsoluteColorimetric" => Intent::AbsoluteColorimetric,
        _ => Intent::RelativeColorimetric,
    }
}

/// A measurement row goes through the CMYK profile of the mask — as `through_cmyk` in
/// `mask/tests.rs`: CMYK, Separation and DeviceN with an alternate CMYK, ICCBased with four
/// components.
fn through_mask_cmyk(kind: &str, comps: usize) -> bool {
    matches!(kind, "cmyk" | "sepC" | "sepK" | "devn") || (kind.starts_with("icc") && comps == 4)
}

/// Z1 through [`Converter`] with the target [`Target::MaskGray`]: fills of all kinds (except
/// images) — the mask value `m₁₆ ≫ 8` equals K of the gs measurement. The rows through the CMYK
/// profile of the mask — ±1 (nodes without corrections), the others — exactly; the number of
/// inexact ones equals the measurement.
#[test]
fn mask_target_matches_gs() {
    let mut rows = testing::rows(Z1);
    rows.extend(testing::rows(Z1C));
    rows.retain(|r| !r[0].starts_with("img"));
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    let mut content = String::new();
    for r in &rows {
        content.push_str(&format!(
            "/{} ri {} 0 0 1 1 re f\n",
            r[1],
            paint(r[0], r[2])
        ));
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), rows.len());
    let mut converter = Converter::new(&doc, &planes, &Options::default()).unwrap();
    converter.set_target(Target::MaskGray);
    let mut values = vec![0u16; planes.count()];
    let mut stats: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut inexact = 0usize;
    for (r, fill) in rows.iter().zip(&fills) {
        assert_eq!(fill.intent, intent_name(r[1]));
        let painted = converter
            .convert(&fill.space, &fill.components, fill.intent, &mut values)
            .unwrap();
        assert_eq!(painted, crate::Painted::Ink, "{r:?}");
        let got = (values[0] >> 8) as u8;
        let want: u8 = r[3].parse().unwrap();
        let e = stats.entry(format!("{} {}", r[0], r[1])).or_default();
        e.1 += 1;
        let comps = r[2].split_whitespace().count();
        if got == want {
            e.0 += 1;
        } else if through_mask_cmyk(r[0], comps) && got.abs_diff(want) == 1 {
            e.0 += 1;
            inexact += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!("{}: gs {want}, target {got}", r[2]));
        }
    }
    //
    assert_eq!(inexact, 8, "inexact rows (±1, via CMYK)");
    let total: usize = stats.values().map(|(_, n, _)| n).sum();
    assert_eq!(total, 15_042 - 9 * 256 + 28);
    for (kind, (ok, n, bad)) in &stats {
        assert_eq!(ok, n, "{kind}: {bad:?}");
    }
}

/// The chain of the Z3 container spaces from inside out (`group/tests.rs`, `chain`): `gray`, `rgb`,
/// `cmyk` — Device spaces, `wide`, `pso` — ICCBased from a stream.
fn chain(cont: &str) -> Vec<&'static str> {
    match cont {
        "isoRGB" | "pageRGB" | "percRGB" | "iccS" | "f_isoRGB" | "f_pageRGB" | "spotRGB" => {
            vec!["rgb"]
        }
        "isoGray" | "pageGray" | "spotGray" | "sepCS" => vec!["gray"],
        // The form `/CS [/ICCBased sGrey]` (bytes = the recipe gray): by the standard — with its
        // own profile, not DeviceGray.
        "iccG" => vec!["icc_gray"],
        "iccW" | "pageW" => vec!["wide"],
        "iccP" | "pageP" | "iccPGray" => vec!["pso"],
        "cmykInRGB" | "cmykGrayPerc" => vec!["cmyk", "rgb"],
        "grayInRGB" => vec!["gray", "rgb"],
        "rgbInGray" => vec!["rgb", "gray"],
        "wInRGB" => vec!["wide", "rgb"],
        "f_isoCMYK" => vec!["cmyk"],
        "nonisoRGB" | "f_none" => vec![],
        other => panic!("container {other}"),
    }
}

/// Z3 through [`Converter`] with the target [`Target::Process`] and [`BufferConvert`]: object →
/// group buffer → parent space → plates matched gs in all containers.
#[test]
fn group_target_matches_gs() {
    let mut rows = testing::rows(Z3);
    rows.extend(testing::rows(Z3B));
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    // Markers of the group spaces: `/IW`, `/IP` and Device*; then the objects of the rows.
    let mut content =
        String::from("/IW cs 0 0 0 scn 0 0 1 1 re f /IP cs 0 0 0 0 scn 0 0 1 1 re f\n");
    content.push_str("/S3 cs 0 scn 0 0 1 1 re f /D3 cs 0 0 scn 0 0 1 1 re f\n");
    content.push_str("/IG cs 0 scn 0 0 1 1 re f\n");
    for r in &rows {
        let kind = match r[1] {
            "devn" => "devn3",
            k => k,
        };
        content.push_str(&format!(
            "/{} ri {} 0 0 1 1 re f\n",
            r[2],
            paint(kind, r[3])
        ));
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), rows.len() + 5);
    let marker = |i: usize| fills[i].space.clone();
    let (wide, pso, icc_gray) = (marker(0), marker(1), marker(4));
    let foreign = Arc::new(Profiles::new(
        Arc::from(fixture(testing::SGREY)),
        Arc::from(fixture(testing::SRGB)),
        Arc::from(fixture(testing::PSO)),
        Arc::from(fixture(testing::ISO)),
    ));
    let mut stats: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
    let mut departed: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let icc = [wide, pso, icc_gray];
    for (r, fill) in rows.iter().zip(&fills[5..]) {
        // Comparison with gs: the black point compensation — explicit, as in gs.
        //
        let options = if r[0].starts_with("f_") {
            Options {
                profiles: foreign.clone(),
                bpc: true,
                ..Options::default()
            }
        } else {
            Options {
                bpc: true,
                ..Options::default()
            }
        };
        let want: Vec<u8> = r[4].split(' ').map(|v| v.parse().unwrap()).collect();
        let (got, spent, white) = z3_row(&doc, &planes, &options, r, fill, &icc);
        let e = stats.entry(format!("{} {}", r[0], r[1])).or_default();
        e.1 += 1;
        let listed = GRAY_GROUPS.iter().any(|g| (g.0, g.1) == (r[0], r[1]));
        let ok = if got == want {
            // A row 'matched' — without an exact Ts1 sub-count, except for the white buffer of a
            // DeviceGray group.
            spent.gray_exact[0] == 0 || white
        } else if spent.bpc_iso[0] > 0 && !listed {
            // Left gs by C12 (ISO 18619 at Perceptual and Saturation): with kind C12 in the set
            // (the lcms flag) the row equals gs; the count stays the one of the standard rule
            // (D:342).
            let options = Options {
                color_gs: options.color_gs.with(crate::ColorKind::BpcIso),
                ..options
            };
            let (lcms, lcms_spent, _) = z3_row(&doc, &planes, &options, r, fill, &icc);
            lcms == want && lcms_spent.bpc_iso == spent.bpc_iso
        } else if listed {
            // Went away by Ts1: the exact count at 8 bits, with the kind Ts1 in the set — = gs.
            *departed.entry((r[0], r[1])).or_default() += 1;
            let options = Options {
                color_gs: options.color_gs.with(crate::ColorKind::Gray),
                ..options
            };
            let (curve, curve_spent, _) = z3_row(&doc, &planes, &options, r, fill, &icc);
            spent.gray_exact[0] > 0
                && curve == want
                && curve_spent.gray_exact == [0; 2]
                && curve_spent.gray_first == [0; 2]
        } else {
            false
        };
        if ok {
            e.0 += 1;
        } else if e.2.len() < 3 {
            e.2.push(format!(
                "{} {}: gs {want:?}, target {got:?}, count Ts1 {:?}",
                r[2], r[3], spent.gray_exact
            ));
        }
    }
    let total: usize = stats.values().map(|(_, n, _)| n).sum();
    assert_eq!(total, 3_050 + 250);
    for (cont, (ok, n, bad)) in &stats {
        assert_eq!(ok, n, "{cont}: {bad:?}");
    }
    // The list is not stale: each of its pairs went away by at least one row.
    for (cont, object, why) in GRAY_GROUPS {
        assert!(
            departed.contains_key(&(*cont, *object)),
            "{cont} {object}: {why}"
        );
    }
}

/// The Z3 pairs 'container, object' whose rows go away from gs by the kind Ts1 (the expectation
/// variant per row): in the table — the gs measurement; by the standard the row ≠ gs and the
/// exact Ts1 sub-count at 8 bits > 0, with the kind Ts1 in the set (`gray_curve`) — = gs without
/// a count. The reason — the third field.
const GRAY_GROUPS: &[(&str, &str, &str)] = &[
    (
        "cmykGrayPerc",
        "gray",
        "gray in a DeviceCMYK group under P — K = 1 − g (§10.4.2.3); gs — the K curve by the intent",
    ),
    (
        "grayInRGB",
        "cmyk",
        "DeviceCMYK in a DeviceGray group — §10.4.2.3 (interpretation 10); gs — the link output → sGrey",
    ),
    (
        "iccP",
        "gray",
        "gray in an ICC CMYK group — K = 1 − g; gs — the K curve (tint 0.1328 at R diverges)",
    ),
    (
        "iccPGray",
        "gray",
        "gray in an ICC CMYK group under P — K = 1 − g; gs — the K curve by the intent",
    ),
    ("isoGray", "cmyk", BUFFER),
    ("isoGray", "gray", BUFFER),
    ("isoGray", "rgb", BUFFER),
    ("pageGray", "cmyk", BUFFER),
    ("pageGray", "gray", BUFFER),
    ("pageGray", "rgb", BUFFER),
    ("rgbInGray", "cmyk", BUFFER),
    ("rgbInGray", "gray", BUFFER),
    ("rgbInGray", "rgb", BUFFER),
    ("sepCS", "cmyk", BUFFER),
    ("sepCS", "gray", BUFFER),
    ("sepCS", "rgb", BUFFER),
];

const BUFFER: &str = "the DeviceGray group buffer into CMYK — K = 1 − b (ISO 32000-2 §11.7.2, §10.3.2 → §10.4.2.3); gs — the link sGrey → output";

/// One Z3 row: object → group buffer → parent space → plates (8 bits: process colourants and spot
/// colourants); the conversion count; whether a white DeviceGray buffer converted to CMYK was on
/// the path (the link sGrey and K = 1 − b on it coincide).
fn z3_row(
    doc: &Document,
    planes: &crate::Planes,
    options: &Options,
    r: &[&str],
    fill: &Fill,
    icc: &[Arc<ColorSpace>; 3],
) -> (Vec<u8>, crate::Spent, bool) {
    let mut values = vec![0u16; planes.count()];
    let (mut wbuf, mut obuf) = (Vec::new(), Vec::new());
    let mut converter = Converter::new(doc, planes, options).unwrap();
    let spaces: Vec<GroupSpace> = chain(r[0])
        .into_iter()
        .map(|key| {
            let space = match key {
                "gray" => ColorSpace::DeviceGray,
                "rgb" => ColorSpace::DeviceRGB,
                "cmyk" => ColorSpace::DeviceCMYK,
                "wide" => (*icc[0]).clone(),
                "icc_gray" => (*icc[2]).clone(),
                _ => (*icc[1]).clone(),
            };
            converter.group_space(&space).unwrap().unwrap()
        })
        .collect();
    let target = match spaces.first() {
        Some(space) => Target::Process(space.clone()),
        None => Target::Planes,
    };
    converter.set_target(target);
    let painted = converter
        .convert(&fill.space, &fill.components, fill.intent, &mut values)
        .unwrap();
    assert_eq!(painted, crate::Painted::Ink, "{r:?}");
    let n = spaces.first().map_or(4, GroupSpace::channels);
    let mut buf: Vec<u8> = values[..n].iter().map(|&v| (v >> 8) as u8).collect();
    let spots: Vec<u8> = values[4..planes.named()]
        .iter()
        .map(|&v| (v >> 8) as u8)
        .collect();
    let mut white = false;
    let mut cur = spaces.first().cloned().unwrap_or_else(GroupSpace::output);
    for next in spaces.iter().skip(1).cloned().chain([GroupSpace::output()]) {
        let link = converter
            .buffer_convert(&cur, &next, Intent::RelativeColorimetric)
            .unwrap()
            .unwrap();
        white |= link.gray_k && buf.iter().all(|&b| b == 255);
        let mut out = vec![0u8; next.channels()];
        link.convert(&buf, &mut out, &mut wbuf, &mut obuf).unwrap();
        buf = out;
        cur = next;
    }
    let want_len = r[4].split(' ').count();
    let mut got = buf;
    for i in 4..want_len {
        got.push(spots.get(i - 4).copied().unwrap_or(0));
    }
    (got, converter.spent(), white)
}

//
//
//
#[test]
fn planes_target_is_default() {
    let mut objects = BTreeMap::new();
    let res = resources(&mut objects);
    let mut content = String::new();
    for (kind, values) in [
        ("cmyk", "0.2 0.3 0.4 0.1"),
        ("rgb", "0.5 0.2 0.9"),
        ("gray", "0.37"),
        ("sepC", "0.4"),
        ("sepR", "0.6"),
        ("devn", "0.3 0.8"),
        ("iccW", "0.1 0.7 0.3"),
        ("iccP", "0.1 0.2 0.3 0.4"),
        ("iccG", "0.55"),
        ("lab", "50 20 -30"),
    ] {
        for intent in ["RelativeColorimetric", "Perceptual"] {
            content.push_str(&format!(
                "/{intent} ri {} 0 0 1 1 re f\n",
                paint(kind, values)
            ));
        }
    }
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, planes) = run(&doc);
    assert_eq!(fills.len(), 20);
    let mut a = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let mut b = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let mut c = Converter::new(&doc, &planes, &Options::default()).unwrap();
    b.set_target(Target::MaskGray);
    b.set_target(Target::Planes);
    assert!(matches!(a.target(), Target::Planes));
    let output = c.group_space(&ColorSpace::DeviceCMYK).unwrap().unwrap();
    assert!(output.is_output());
    c.set_target(Target::Process(output));
    for fill in &fills {
        let mut x = vec![0u16; planes.count()];
        let mut y = vec![0u16; planes.count()];
        let mut z = vec![0u16; planes.count()];
        a.convert(&fill.space, &fill.components, fill.intent, &mut x)
            .unwrap();
        b.convert(&fill.space, &fill.components, fill.intent, &mut y)
            .unwrap();
        c.convert(&fill.space, &fill.components, fill.intent, &mut z)
            .unwrap();
        assert_eq!(x, y);
        assert_eq!(x, z, "{:?}", fill.space);
    }
}

// Process colourants and `/All` in groups with their own space (A2) ----

/// Process names (`SC`, `DC`, `IC`) and their twins with names not on the plates (`SZ`, `DZ`,
/// `IZ`: the same alternates and functions — so through the alternate); `/All` with alternates
/// CMYK (`AL`), gray (`AG`), CalRGB (`AC`) and with a function of the wrong dimension (`AB`); the
/// spot colourant `SpotA` (`SA`); ICCBased PSO (`IP`) and the output one (`II`); `/None` over
/// CalRGB (`AN`) and DeviceN `[/None /None]` with a one-output function (`NN`).
fn s129_file() -> Vec<u8> {
    let mut objects = BTreeMap::new();
    objects.insert(12, stream("/N 4", &fixture(testing::PSO)));
    objects.insert(13, stream("/N 4", &fixture(testing::ISO)));
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0 0 }",
        ),
    );
    objects.insert(
        16,
        stream("/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]", b"{ pop }"),
    );
    let f2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    let cyan = f2("0 0 0 0", "0 1 0 0");
    let cal = "[/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]";
    let res = format!(
        "<< /ColorSpace << /SC [/Separation /Cyan /DeviceCMYK {cyan}] /SZ [/Separation /SpotZ \
         /DeviceCMYK {cyan}] /DC [/DeviceN [/Cyan /SpotA] /DeviceCMYK 15 0 R] /DZ [/DeviceN \
         [/SpotZ /SpotY] /DeviceCMYK 15 0 R] /IC [/Indexed [/Separation /Cyan /DeviceCMYK \
         {cyan}] 1 <00FF>] /IZ [/Indexed [/Separation /SpotZ /DeviceCMYK {cyan}] 1 <00FF>] /SA \
         [/Separation /SpotA /DeviceCMYK {}] /AL [/Separation /All /DeviceCMYK {cyan}] /AG \
         [/Separation /All /DeviceGray {}] /AC [/Separation /All {cal} {}] /AB [/Separation \
         /All /DeviceCMYK {}] /IP [/ICCBased 12 0 R] /II [/ICCBased 13 0 R] /AN [/Separation \
         /None {cal} {}] /NN [/DeviceN [/None /None] /DeviceCMYK 16 0 R] >> >>",
        f2("0 0 0 0", "0 0 1 0"),
        f2("1", "0"),
        f2("1 1 1", "0 0.5 1"),
        f2("0", "1"),
        f2("1 1 1", "0 0.5 1"),
    );
    let content = "/SC cs 0.6 scn 0 0 1 1 re f /SZ cs 0.6 scn 0 0 1 1 re f /DC cs 0.6 0.3 scn \
                   0 0 1 1 re f /DZ cs 0.6 0.3 scn 0 0 1 1 re f /IC cs 1 scn 0 0 1 1 re f /IZ cs \
                   1 scn 0 0 1 1 re f /SA cs 1 scn 0 0 1 1 re f /AL cs 0.25 scn 0 0 1 1 re f /AG \
                   cs 0.25 scn 0 0 1 1 re f /AC cs 0.25 scn 0 0 1 1 re f /AB cs 0.25 scn 0 0 1 1 \
                   re f /IP cs 0.25 0.25 0.25 0.25 scn 0 0 1 1 re f /II cs 0 0 0 0 scn 0 0 1 1 re f \
                   /AN cs 0.25 scn 0 0 1 1 re f /NN cs 0.25 0.25 scn 0 0 1 1 re f";
    file(content.as_bytes(), &res, &objects)
}

/// Fills by resource names and the planes of the page without `SpotZ` and `SpotY` (they are not on
/// the plates — Separation and DeviceN with them go through the alternate).
struct S129 {
    doc: Document,
    spaces: BTreeMap<&'static str, Arc<ColorSpace>>,
    planes: crate::Planes,
}

fn s129() -> S129 {
    let doc = open(s129_file());
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let page = doc.page(1).unwrap().unwrap();
    let mut census = interpreter.inks(&page).unwrap();
    let keep: Vec<bool> = census
        .inks
        .spots
        .iter()
        .map(|name| !matches!(name.as_bytes(), b"SpotZ" | b"SpotY"))
        .collect();
    let mut k = keep.iter();
    census.inks.spots.retain(|_| *k.next().unwrap());
    let mut k = keep.iter();
    census.inks.first.retain(|_| *k.next().unwrap());
    let planes = planes(&census.inks, &crate::Limits::default()).unwrap();
    let mut recorder = Recorder::default();
    interpreter.run(&page, &mut recorder).unwrap();
    let names = [
        "SC", "SZ", "DC", "DZ", "IC", "IZ", "SA", "AL", "AG", "AC", "AB", "IP", "II", "AN", "NN",
    ];
    assert_eq!(recorder.fills.len(), names.len());
    let spaces = names
        .into_iter()
        .zip(recorder.fills)
        .map(|(name, fill)| (name, fill.space))
        .collect();
    S129 {
        doc,
        spaces,
        planes,
    }
}

/// A recipe with CMYK PSO (≠ the output ISOcoated): `/CS /DeviceCMYK` is not native.
fn pso_options() -> Options {
    Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::PSO)),
            Arc::from(fixture(testing::ISO)),
        )),
        ..Options::default()
    }
}

impl S129 {
    fn space(&self, name: &str) -> Arc<ColorSpace> {
        self.spaces[name].clone()
    }

    /// The converter of the recipe `options` with the target — a group of the space `group` (`None`
    /// — plates).
    fn converter(&self, options: &Options, group: Option<&ColorSpace>) -> Converter<'_> {
        let mut converter = Converter::new(&self.doc, &self.planes, options).unwrap();
        if let Some(space) = group {
            let group = converter.group_space(space).unwrap().unwrap();
            converter.set_target(Target::Process(group));
        }
        converter
    }

    /// The values and the result of drawing.
    fn paint(
        &self,
        converter: &mut Converter<'_>,
        space: &Arc<ColorSpace>,
        components: &[f32],
    ) -> (Vec<u16>, crate::Painted) {
        let mut values = vec![0u16; self.planes.count()];
        let painted = converter
            .convert(space, components, Intent::RelativeColorimetric, &mut values)
            .unwrap();
        (values, painted)
    }

    /// Groups with their own space (not the output one): the recipe and `/CS`.
    fn own_groups(&self) -> Vec<(&'static str, Options, ColorSpace)> {
        vec![
            ("Gray", Options::default(), ColorSpace::DeviceGray),
            ("RGB", Options::default(), ColorSpace::DeviceRGB),
            ("ICC PSO", Options::default(), (*self.space("IP")).clone()),
            (
                "DeviceCMYK, recipe PSO",
                pso_options(),
                ColorSpace::DeviceCMYK,
            ),
        ]
    }
}

/// R1: in a group with its own space Separation with a process name, DeviceN with a process name
/// and a spot colourant and Indexed over them — wholly through the alternate: the same values as
/// for the twins with names not on the plates (a DeviceN spot colourant is not written either). An
/// ICCBased CMYK group is outside (ISO 32000-2 §11.7.2 (a)):
/// [`c10_process_names_are_icc_cmyk_group_components`].
#[test]
fn s129_process_ink_in_own_group_goes_by_alternate() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        if label == "ICC PSO" {
            continue;
        }
        let mut a = t.converter(&options, Some(&group));
        let mut b = t.converter(&options, Some(&group));
        for (name, twin, components) in [
            ("SC", "SZ", &[0.6f32][..]),
            ("DC", "DZ", &[0.6, 0.3][..]),
            ("IC", "IZ", &[1.0][..]),
        ] {
            let got = t.paint(&mut a, &t.space(name), components);
            let want = t.paint(&mut b, &t.space(twin), components);
            assert_eq!(got.1, crate::Painted::Ink, "{label} {name}");
            assert_eq!(got, want, "{label}: {name} ≠ {twin}");
        }
    }
}

/// R1: native spaces — ICCBased with the bytes of the output profile and `/CS /DeviceCMYK` with the
/// recipe CMYK = the output — the colourant directly, as on the plates; `/CS /DeviceCMYK` with the
/// recipe CMYK ≠ the output — not native (the group is not in the plate space).
#[test]
fn s129_native_groups_paint_directly() {
    let t = s129();
    let plain = Options::default();
    for group in [(*t.space("II")).clone(), ColorSpace::DeviceCMYK] {
        let mut a = t.converter(&plain, Some(&group));
        let mut b = t.converter(&plain, None);
        assert!(matches!(a.target(), Target::Process(g) if g.is_output()));
        for (name, components) in [("SC", &[0.6f32][..]), ("DC", &[0.6, 0.3][..])] {
            let got = t.paint(&mut a, &t.space(name), components);
            let want = t.paint(&mut b, &t.space(name), components);
            assert_eq!(got, want, "{group:?}: {name}");
        }
    }
    let foreign = t.converter(&pso_options(), Some(&ColorSpace::DeviceCMYK));
    assert!(matches!(foreign.target(), Target::Process(g) if !g.is_output()));
}

/// In the ICC PSO group a process name paints as on the plates (two paths to one answer),
/// not through its alternate; Gray, RGB and `/CS /DeviceCMYK` groups — through it. No C10
/// event: gs paints the component too.
///
///
#[test]
fn c10_process_names_are_icc_cmyk_group_components() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        let mut a = t.converter(&options, Some(&group));
        let mut b = t.converter(&options, None);
        let mut twin = t.converter(&options, Some(&group));
        for (name, other, components) in
            [("SC", "SZ", &[0.6f32][..]), ("DC", "DZ", &[0.6, 0.3][..])]
        {
            let got = t.paint(&mut a, &t.space(name), components);
            let by_alternate = t.paint(&mut twin, &t.space(other), components);
            if label == "ICC PSO" {
                let plates = t.paint(&mut b, &t.space(name), components);
                assert_eq!(got, plates, "{label}: {name}");
                assert_ne!(got, by_alternate, "{label}: {name}");
            } else {
                assert_eq!(got, by_alternate, "{label}: {name}");
            }
        }
        assert_eq!(a.spent().group_cie, [0, 0], "{label}");
    }
}

fn by_standard(converter: Converter<'_>) -> bool {
    converter
        .finish()
        .warnings
        .iter()
        .any(|w| w.code == crate::BY_STANDARD)
}

/// R1: the `pdf.by_standard` record only in a CMYK group that is not the output (gs writes the ink
/// into its channel); in Gray and RGB groups (gs also through the alternate) and in a mask, no
/// record. In an ICCBased CMYK group the engine paints the component as gs does: no record.
///
#[test]
fn s129_by_standard_only_in_cmyk_groups() {
    let t = s129();
    for (label, options, group) in t.own_groups() {
        let mut converter = t.converter(&options, Some(&group));
        t.paint(&mut converter, &t.space("SC"), &[0.6]);
        let cmyk = label.contains("CMYK");
        assert_eq!(by_standard(converter), cmyk, "{label}");
    }
    let mut mask = t.converter(&Options::default(), None);
    mask.set_target(Target::MaskGray);
    t.paint(&mut mask, &t.space("SC"), &[0.6]);
    assert!(!by_standard(mask));
}

/// R1, 'Cache': one space object (one resource entry) on a page, in a native and a non-native group
/// of one converter — in each target the same as for a separate converter with this one target.
#[test]
fn s129_one_space_object_keeps_decision_per_target() {
    let t = s129();
    let cyan = t.space("SC");
    for (options, native, foreign) in [
        (
            Options::default(),
            ColorSpace::DeviceCMYK,
            (*t.space("IP")).clone(),
        ),
        (
            pso_options(),
            (*t.space("II")).clone(),
            ColorSpace::DeviceCMYK,
        ),
    ] {
        let mut shared = t.converter(&options, None);
        let targets: Vec<Option<ColorSpace>> = vec![
            None,
            Some(native.clone()),
            Some(foreign.clone()),
            None,
            Some(foreign.clone()),
            Some(native.clone()),
        ];
        for group in &targets {
            let target = match group {
                Some(space) => Target::Process(shared.group_space(space).unwrap().unwrap()),
                None => Target::Planes,
            };
            shared.set_target(target);
            let got = t.paint(&mut shared, &cyan, &[0.6]);
            let mut alone = t.converter(&options, group.as_ref());
            let want = t.paint(&mut alone, &cyan, &[0.6]);
            assert_eq!(got, want, "{group:?}");
        }
    }
}

/// The value of `/All` of tone t in an additive channel of the target — path T of the complement:
/// cv(32760 − frac(t)) (256 of 256 for tones k/256).
fn all_additive(t: f32) -> u16 {
    crate::quant::cv(crate::quant::FRAC_MAX - crate::quant::frac_t(t))
}

/// R2: `/All` of tone t in a group with its own space — the process channels as the group colour
/// 'full colourant' (Gray, RGB — 1 − t: at t = 0.25 the same as the group colour 0.75; CMYK — t:
/// the same as `/All` on the plates), the spot colourants — as `/All` on the plates (path T); the
/// alternate does not act (the alternates CMYK and gray are the same). The tone 114/256
/// distinguishes path T and path K from 1 − t (measurement of step 1, `allpath`).
#[test]
fn s129_all_in_own_group_is_group_color() {
    let t = s129();
    let device = |space: ColorSpace| Arc::new(space);
    for (label, options, group) in t.own_groups() {
        let (own, components): (Arc<ColorSpace>, Vec<f32>) = match label {
            "Gray" => (device(ColorSpace::DeviceGray), vec![0.75]),
            "RGB" => (device(ColorSpace::DeviceRGB), vec![0.75; 3]),
            "ICC PSO" => (t.space("IP"), vec![0.25; 4]),
            _ => (device(ColorSpace::DeviceCMYK), vec![0.25; 4]),
        };
        let additive = matches!(label, "Gray" | "RGB");
        let channels = components.len();
        let mut a = t.converter(&options, Some(&group));
        let (all, painted) = t.paint(&mut a, &t.space("AL"), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink, "{label}");
        let (gray_all, _) = t.paint(&mut a, &t.space("AG"), &[0.25]);
        assert_eq!(all, gray_all, "{label}: the alternate does not apply");
        let mut b = t.converter(&options, Some(&group));
        let (want, _) = t.paint(&mut b, &own, &components);
        assert_eq!(all[..4], want[..4], "{label}: the group colour");
        for tone in [0.25f32, 114.0 / 256.0] {
            let (all, _) = t.paint(&mut a, &t.space("AL"), &[tone]);
            let mut page = t.converter(&options, None);
            let (on_page, _) = t.paint(&mut page, &t.space("AL"), &[tone]);
            if additive {
                assert!(all[..channels].iter().all(|&v| v == all_additive(tone)));
                assert!(all[channels..4].iter().all(|&v| v == 0), "{label}");
            } else {
                assert_eq!(all[..4], on_page[..4], "{label} {tone}: path T");
            }
            assert!(t.planes.count() > 4);
            assert_eq!(all[4..], on_page[4..], "{label} {tone}: spot colourants");
        }
    }
}

/// R2: `/All` of tone t in a mask — gray 1 − t (at t = 0.25 the same as DeviceGray 0.75 in a mask;
/// path T of the complement — the `allpath` measurement); the alternate does not act. In a nested
/// mask group with a service RGB — the group colour (1 − t), without spot colourants, whatever the
/// alternate (the CMYK one, which has no model there, is not prepared).
#[test]
fn s129_all_in_mask() {
    let t = s129();
    let gray = Arc::new(ColorSpace::DeviceGray);
    let mut mask = t.converter(&Options::default(), None);
    mask.set_target(Target::MaskGray);
    let (want, _) = t.paint(&mut mask, &gray, &[0.75]);
    for name in ["AL", "AG"] {
        let (got, painted) = t.paint(&mut mask, &t.space(name), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink);
        assert_eq!(got, want, "{name}");
        let (got, _) = t.paint(&mut mask, &t.space(name), &[114.0 / 256.0]);
        assert_eq!(got[0], all_additive(114.0 / 256.0), "{name}");
        assert!(got[1..].iter().all(|&v| v == 0), "{name}");
    }
    let mut nested = t.converter(&Options::default(), None);
    nested.set_target(Target::Process(GroupSpace::mask(crate::link::Model::Rgb)));
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let (want, _) = t.paint(&mut nested, &rgb, &[0.75; 3]);
    let (got, painted) = t.paint(&mut nested, &t.space("AG"), &[0.25]);
    assert_eq!(painted, crate::Painted::Ink);
    assert_eq!(got[..4], want[..4]);
    assert!(
        got[4..].iter().all(|&v| v == 0),
        "no spot colourants in the mask"
    );
    let (got, painted) = t.paint(&mut nested, &t.space("AL"), &[0.25]);
    assert_eq!(painted, crate::Painted::Ink);
    assert_eq!(got[..4], want[..4]);
}

/// `/All` puts its tint on every colourant whatever its alternate — CMYK with a function, gray,
/// CalRGB — and `/None` paints nothing; the alternate is not prepared, so the CalRGB one, which
/// has no model in a soft mask, does not refuse there. On the plates every plane, the spot one
/// included, holds the same value. The tint function is still checked against the alternate's
/// count (D2): `/All` with a one-output function over CMYK (`AB`) and DeviceN `[/None /None]` with
/// one (`NN`) are not drawn, with the note of their clause.
#[test]
fn s129_all_whatever_alternate() {
    let t = s129();
    for target in [None, Some(Target::MaskGray)] {
        let mut converter = t.converter(&Options::default(), None);
        if let Some(target) = target.clone() {
            converter.set_target(target);
        }
        let (want, painted) = t.paint(&mut converter, &t.space("AL"), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink, "{target:?}");
        for name in ["AG", "AC"] {
            let (got, painted) = t.paint(&mut converter, &t.space(name), &[0.25]);
            assert_eq!(painted, crate::Painted::Ink, "{name} {target:?}");
            assert_eq!(got, want, "{name} {target:?}");
        }
        let (got, painted) = t.paint(&mut converter, &t.space("AN"), &[0.25]);
        assert_eq!(painted, crate::Painted::Nothing, "{target:?}");
        assert!(got.iter().all(|&v| v == 0), "{target:?}");
        if target.is_none() {
            assert!(want.len() > 4, "the spot planes: {want:?}");
            assert!(
                want[0] > 0 && want.iter().all(|&v| v == want[0]),
                "{want:?}"
            );
        }
        for (name, components) in [("AB", &[0.25f32][..]), ("NN", &[0.25, 0.25][..])] {
            let (_, painted) = t.paint(&mut converter, &t.space(name), components);
            assert_eq!(painted, crate::Painted::Nothing, "{name} {target:?}");
        }
        let warnings = converter.finish().warnings;
        for clause in ["§8.6.6.4", "§8.6.6.5"] {
            assert!(
                warnings.iter().any(|w| w.code == "pdf.content"
                    && w.text.contains("does not match the space")
                    && w.text.contains(clause)),
                "{clause} {target:?}: {warnings:?}"
            );
        }
    }
}

/// The 16-bit buffer conversion: [`BufferConvert::convert16`] — the same link as
/// [`BufferConvert::convert`], without ×257 and the reduction. On 8-bit values extended ×257 the
/// reduced output of the 16-bit conversion equals the 8-bit conversion — two paths to one answer;
/// identity copies the samples as is.
#[test]
fn convert16_matches_convert_on_widened() {
    let doc = open(file(b"", "<< >>", &BTreeMap::new()));
    let (_, planes) = run(&doc);
    let mut converter = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let spaces = [
        ColorSpace::DeviceGray,
        ColorSpace::DeviceRGB,
        ColorSpace::DeviceCMYK,
    ];
    let mut state = 0x5130_0c16u64;
    let mut byte = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 40) as u8
    };
    let (mut links, mut identities) = (0, 0);
    for from in &spaces {
        for to in &spaces {
            let a = converter.group_space(from).unwrap().unwrap();
            let b = converter.group_space(to).unwrap().unwrap();
            let link = converter
                .buffer_convert(&a, &b, Intent::RelativeColorimetric)
                .unwrap()
                .unwrap();
            let (n, m) = link.channels();
            let src8: Vec<u8> = (0..n * 256).map(|_| byte()).collect();
            let mut dst8 = vec![0u8; m * 256];
            link.convert(&src8, &mut dst8, &mut Vec::new(), &mut Vec::new())
                .unwrap();
            let src16: Vec<u16> = src8.iter().map(|&v| u16::from(v) * 257).collect();
            let mut dst16 = vec![0u16; m * 256];
            link.convert16(&src16, &mut dst16).unwrap();
            let narrowed: Vec<u8> = dst16.iter().map(|&o| crate::group::narrow(o)).collect();
            assert_eq!(narrowed, dst8, "{from:?} → {to:?}");
            if link.is_identity() {
                identities += 1;
                assert_eq!(dst16, src16, "{from:?}: identity");
            } else {
                links += 1;
            }
        }
    }
    assert!(
        links > 0 && identities > 0,
        "links {links}, identities {identities}"
    );
}

// An RGB or gray device ---

/// A recipe of a device of the model `output`: the profiles of the set — sGrey, sRGB, ISOcoated;
/// the device profile — `output`.
fn device_options(output: &[u8]) -> Options {
    Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::ISO)),
            Arc::from(output),
        )),
        ..Options::default()
    }
}

/// Separation and DeviceN with process names and their twins with spot colourants (one alternate
/// and one function), `/All`, `/None`, DeviceN of `None` only, NChannel `[/Cyan /Spot]` with
/// `/Process` DeviceCMYK and a `/Colorants` entry for `Spot` (M22), its twin without NChannel,
/// Separation with the alternate DeviceCMYK 'full Cyan', ICCBased sRGB.
struct S171 {
    doc: Document,
    spaces: BTreeMap<&'static str, Arc<ColorSpace>>,
}

const S171_NAMES: [&str; 11] = [
    "SC", "SZ", "DC", "DZ", "AL", "NO", "NN", "NC", "NZ", "QC", "IR",
];

fn s171() -> S171 {
    let mut objects = BTreeMap::new();
    objects.insert(
        15,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ exch 0 0 }",
        ),
    );
    objects.insert(
        16,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ pop pop 0 0 1 0 }",
        ),
    );
    objects.insert(
        17,
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            b"{ pop pop 1 0 0 }",
        ),
    );
    objects.insert(18, stream("/N 3", &fixture(testing::SRGB)));
    let f2 = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    let cyan = f2("0 0 0 0", "0 1 0 0");
    let spot = f2("0 0 0 0", "0 1 0 0");
    let attrs = format!(
        "<< /Subtype /NChannel /Process << /ColorSpace /DeviceCMYK /Components [/Cyan /Magenta \
         /Yellow /Black] >> /Colorants << /Spot [/Separation /Spot /DeviceCMYK {spot}] >> >>"
    );
    let res = format!(
        "<< /ColorSpace << /SC [/Separation /Cyan /DeviceCMYK {cyan}] /SZ [/Separation /SpotZ \
         /DeviceCMYK {cyan}] /DC [/DeviceN [/Cyan /SpotA] /DeviceCMYK 15 0 R] /DZ [/DeviceN \
         [/SpotZ /SpotY] /DeviceCMYK 15 0 R] /AL [/Separation /All /DeviceCMYK {cyan}] /NO \
         [/Separation /None /DeviceRGB {}] /NN [/DeviceN [/None /None] /DeviceRGB 17 0 R] /NC \
         [/DeviceN [/Cyan /Spot] /DeviceCMYK 16 0 R {attrs}] /NZ [/DeviceN [/Cyan /Spot] \
         /DeviceCMYK 16 0 R] /QC [/Separation /SpotQ /DeviceCMYK {}] /IR [/ICCBased 18 0 R] >> \
         >>",
        f2("1 1 1", "1 0 0"),
        f2("0 0 0 0", "1 0 0 0"),
    );
    let content = "/SC cs 0.6 scn 0 0 1 1 re f /SZ cs 0.6 scn 0 0 1 1 re f /DC cs 0.6 0.3 scn \
                   0 0 1 1 re f /DZ cs 0.6 0.3 scn 0 0 1 1 re f /AL cs 0.25 scn 0 0 1 1 re f /NO \
                   cs 1 scn 0 0 1 1 re f /NN cs 1 1 scn 0 0 1 1 re f /NC cs 1 0 scn 0 0 1 1 re f \
                   /NZ cs 1 0 scn 0 0 1 1 re f /QC cs 1 scn 0 0 1 1 re f /IR cs 0.5 0.5 0.5 scn \
                   0 0 1 1 re f";
    let doc = open(file(content.as_bytes(), &res, &objects));
    let (fills, _) = run(&doc);
    assert_eq!(fills.len(), S171_NAMES.len());
    let spaces = S171_NAMES
        .into_iter()
        .zip(fills)
        .map(|(name, fill)| (name, fill.space))
        .collect();
    S171 { doc, spaces }
}

impl S171 {
    fn space(&self, name: &str) -> Arc<ColorSpace> {
        self.spaces[name].clone()
    }

    /// A device converter without spot colourant planes.
    fn converter(&self, options: &Options) -> Converter<'_> {
        Converter::new(&self.doc, &crate::Planes::default(), options).unwrap()
    }

    fn paint(
        converter: &mut Converter<'_>,
        space: &Arc<ColorSpace>,
        components: &[f32],
    ) -> (Vec<u16>, crate::Painted) {
        let mut values = vec![0u16; converter.planes().count()];
        let painted = converter
            .convert(space, components, Intent::RelativeColorimetric, &mut values)
            .unwrap();
        (values, painted)
    }
}

/// Step 1 item 1: a group `/CS /DeviceRGB` on an RGB device and `/DeviceGray` on a gray one — the
/// kind `Output`: identity on closing; on plates — the earlier RGB kind with a link.
#[test]
fn s171_device_family_group_is_output() {
    let t = s171();
    for (output, space, model) in [
        (
            testing::SRGB,
            ColorSpace::DeviceRGB,
            crate::link::Model::Rgb,
        ),
        (
            testing::SGREY,
            ColorSpace::DeviceGray,
            crate::link::Model::Gray,
        ),
    ] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        assert!(c.device_additive());
        let group = c.group_space(&space).unwrap().unwrap();
        assert!(group.is_output() && group.is_device_additive(), "{output}");
        assert_eq!(group.model(), model);
        let device = c.output_space();
        assert!(
            c.buffer_convert(&group, &device, Intent::RelativeColorimetric)
                .unwrap()
                .unwrap()
                .is_identity()
        );
        // ICCBased with a profile byte-for-byte equal to the device profile is also the kind
        // `Output`.
        if model == crate::link::Model::Rgb {
            let icc = c.group_space(&t.space("IR")).unwrap().unwrap();
            assert!(icc.is_output(), "ICCBased sRGB");
        }
    }
    let mut plates = t.converter(&Options::default());
    assert!(!plates.device_additive());
    let rgb = plates.group_space(&ColorSpace::DeviceRGB).unwrap().unwrap();
    assert!(!rgb.is_output());
}

/// Step 1 item 2 (R3): on an RGB or gray device the process names are unavailable — Separation and
/// DeviceN with them are drawn through the alternate, like the twins with spot colourants; on
/// plates — differently (`/Cyan` — into its own plate).
#[test]
fn s171_names_go_by_alternate_on_device() {
    let t = s171();
    for output in [testing::SRGB, testing::SGREY] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        for (named, twin, comps) in [("SC", "SZ", &[0.6f32][..]), ("DC", "DZ", &[0.6, 0.3][..])] {
            let (a, pa) = S171::paint(&mut c, &t.space(named), comps);
            let (b, _) = S171::paint(&mut c, &t.space(twin), comps);
            assert_eq!(pa, crate::Painted::Ink, "{output} {named}");
            assert_eq!(a, b, "{output} {named}: via the alternate");
        }
    }
    let mut plates = t.converter(&Options::default());
    let (a, _) = S171::paint(&mut plates, &t.space("SC"), &[0.6]);
    let (b, _) = S171::paint(&mut plates, &t.space("SZ"), &[0.6]);
    assert_ne!(a, b, "plates: /Cyan — into its own plate");
}

/// Step 1 item 2: `All` — the complement of the tone into all channels (§8.6.6.4); `None` and
/// DeviceN of `None` only draw nothing (§8.6.6.5).
#[test]
fn s171_all_and_none_on_device() {
    let t = s171();
    for (output, channels) in [(testing::SRGB, 3), (testing::SGREY, 1)] {
        let options = device_options(&fixture(output));
        let mut c = t.converter(&options);
        let (all, painted) = S171::paint(&mut c, &t.space("AL"), &[0.25]);
        assert_eq!(painted, crate::Painted::Ink);
        assert!(
            all[..channels].iter().all(|&v| v == all_additive(0.25)),
            "{output}"
        );
        assert_eq!(crate::quant::device_eight(all[0]), 191, "M7");
        for name in ["NO", "NN"] {
            let comps: &[f32] = if name == "NO" { &[1.0] } else { &[1.0, 1.0] };
            let (_, painted) = S171::paint(&mut c, &t.space(name), comps);
            assert_eq!(painted, crate::Painted::Nothing, "{output} {name}");
        }
    }
}

/// Step 1 item 2 (M22): NChannel `[/Cyan /Spot]` with `/Process` DeviceCMYK on an RGB device — by
/// components: tones 1 0 — the CMYK leaf (1, 0, 0, 0) to the device, like Separation with the
/// alternate DeviceCMYK 'full Cyan'; without NChannel — through the alternate (CMYK 0 0 1 0).
#[test]
fn s171_nchannel_by_components_on_device() {
    let t = s171();
    let options = device_options(&fixture(testing::SRGB));
    let mut c = t.converter(&options);
    let (nc, _) = S171::paint(&mut c, &t.space("NC"), &[1.0, 0.0]);
    let (qc, _) = S171::paint(&mut c, &t.space("QC"), &[1.0]);
    let (nz, _) = S171::paint(&mut c, &t.space("NZ"), &[1.0, 0.0]);
    assert_eq!(nc[..3], qc[..3], "by components");
    assert_ne!(nc[..3], nz[..3], "the whole alternate is different");
}

/// Step 1 items 3–4: DeviceRGB on an RGB device and DeviceGray on a gray one — without a link, cv =
/// ⌊v·65535⌋ also with a device profile other than sRGB; the 8 bits of the device buffer — by
/// rounding (M5: 255, 127, 64; `≫ 8` would give 63). ICCBased with the bytes of the RGB profile of
/// the set with another device profile — by a link.
#[test]
fn s171_device_family_maps_directly() {
    let t = s171();
    let rgb = [1.0f32, 0.5, 0.25];
    let want: Vec<u16> = rgb.iter().map(|&v| crate::quant::unit(v)).collect();
    for output in [fixture(testing::SRGB), WIDE.to_vec()] {
        let options = device_options(&output);
        let mut c = t.converter(&options);
        let (v, _) = S171::paint(&mut c, &Arc::new(ColorSpace::DeviceRGB), &rgb);
        assert_eq!(v[..3], want[..], "DeviceRGB without a link");
        let eight = c.eight();
        let bytes: Vec<u8> = v[..3].iter().map(|&cv| eight(cv)).collect();
        assert_eq!(bytes, [255, 127, 64], "M5");
        let (icc, _) = S171::paint(&mut c, &t.space("IR"), &[0.5; 3]);
        let half = crate::quant::unit(0.5);
        if output[..] == *WIDE {
            assert_ne!(
                icc[..3],
                [half; 3],
                "ICCBased sRGB into another profile — by a link"
            );
        } else {
            assert_eq!(icc[..3], [half; 3], "ICCBased equal to the device profile");
        }
    }
    let options = device_options(&fixture(testing::SGREY));
    let mut c = t.converter(&options);
    let (v, _) = S171::paint(&mut c, &Arc::new(ColorSpace::DeviceGray), &[0.5]);
    assert_eq!(v[0], crate::quant::unit(0.5));
    assert_eq!(c.eight()(v[0]), 127, "M2");
    let plates = t.converter(&Options::default());
    assert_eq!(plates.eight()(16383), 63, "plates — cv ≫ 8");
}

/// The shading linearity check goes by the same path as the colour: on an RGB device with a
/// profile other than sRGB DeviceRGB — without a link, so 'always linear'; ICCBased sRGB — by a
/// link, so an ICC check.
#[test]
fn s171_device_shading_linearity_follows_color() {
    use crate::convert::Linearity;
    let t = s171();
    let options = device_options(WIDE);
    let mut c = t.converter(&options);
    let device = c.shade_space(&ColorSpace::DeviceRGB).expect("DeviceRGB");
    assert_eq!(
        device.linearity(),
        Linearity::Always,
        "DeviceRGB without a link"
    );
    let icc = c.shade_space(&t.space("IR")).expect("ICCBased");
    assert_eq!(icc.linearity(), Linearity::Icc, "ICCBased sRGB — by a link");
}

/// The decision is by the output of the colour options it is given, so the render and the
/// keep-black correction of `ifpdf-transform` (its target's options) agree. One page whose
/// group `/CS` is an ICCBased CMYK space with the PSO profile composes under the ISOcoated
/// output and does not under the PSO output (its group space is then the output, ISO 32000-2
/// §11.4.7, Table 145).
#[test]
fn page_group_composes_by_the_output_of_the_options() {
    let mut objects = BTreeMap::new();
    objects.insert(10, stream("/N 4", &fixture(testing::PSO)));
    let doc = open(file(
        b"",
        "<<>> /Group <</S /Transparency /CS [/ICCBased 10 0 R]>>",
        &objects,
    ));
    let page = doc.page(1).unwrap().unwrap();
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .unwrap()
        .value;
    let census = interpreter.inks(&page).unwrap();
    let space = census.page_cs.as_deref();
    assert!(matches!(space, Some(ColorSpace::IccBased { .. })));
    let pso_output = Options {
        profiles: Arc::new(Profiles::new(
            Arc::from(fixture(testing::SGREY)),
            Arc::from(fixture(testing::SRGB)),
            Arc::from(fixture(testing::ISO)),
            Arc::from(fixture(testing::PSO)),
        )),
        ..Options::default()
    };
    assert!(page_group_composes(&doc, &page, space, &pso_options()).unwrap());
    assert!(!page_group_composes(&doc, &page, space, &pso_output).unwrap());
}

/// The question takes the walk of the painting. An ICCBased page group whose profile does not
/// decode composes as DeviceRGB by `/N 3`, and does not as DeviceCMYK by `/N 4`, the output's own
/// space (ISO 32000-2 8.6.5.5, Table 65). CalCMYK is DeviceCMYK (8.6.5.1): it composes beside a
/// `/DefaultCMYK` only.
#[test]
fn page_group_composes_by_the_fallback() {
    let composes = |n: u8, cs: &str, default: &str| {
        let mut objects = BTreeMap::new();
        let broken = stream(
            &format!("/N {n} /Filter /FlateDecode"),
            b"not a zlib stream",
        );
        objects.insert(10, broken);
        objects.insert(11, stream("/N 4", &fixture(testing::PSO)));
        let doc = open(file(
            b"",
            &format!("<<{default}>> /Group <</S /Transparency /CS {cs}>>"),
            &objects,
        ));
        let page = doc.page(1).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let census = interpreter.inks(&page).unwrap();
        let space = census.page_cs.as_deref();
        assert!(space.is_some(), "{cs}: the page has no group space");
        page_group_composes(&doc, &page, space, &Options::default()).unwrap()
    };
    assert!(composes(3, "[/ICCBased 10 0 R]", ""));
    assert!(!composes(4, "[/ICCBased 10 0 R]", ""));
    let cal = "[/CalCMYK <</WhitePoint [0.9642 1 0.8249]>>]";
    let default = "/ColorSpace <</DefaultCMYK [/ICCBased 11 0 R]>>";
    assert!(!composes(3, cal, ""));
    assert!(composes(3, cal, default));
}

/// A group over a profile with `B2A1` alone takes a Perceptual object by
/// RelativeColorimetric, with one note, and builds the missing link once.
#[test]
fn group_without_the_table_of_an_intent_takes_relative() {
    let mut iso = fixture(testing::ISO);
    let count = u32::from_be_bytes(iso[128..132].try_into().unwrap()) as usize;
    for entry in iso[132..132 + 12 * count].as_chunks_mut::<12>().0 {
        if &entry[..4] == b"B2A0" || &entry[..4] == b"B2A2" {
            // A signature of no tag, each its own: lcms2 takes no profile with one twice.
            entry[..3].copy_from_slice(b"zzz");
        }
    }
    let objects = BTreeMap::from([(10, stream("/N 4", &iso))]);
    let resources = "<</ColorSpace <</G [/ICCBased 10 0 R]>>>>";
    let doc = open(file(b"/G cs 0 0 0 1 scn 0 0 1 1 re f", resources, &objects));
    let (fills, planes) = run(&doc);
    let mut converter = Converter::new(&doc, &planes, &Options::default()).unwrap();
    let group = converter.group_space(&fills[0].space).unwrap().unwrap();
    converter.set_target(Target::Process(group));
    let mut paint = |intent| {
        let mut values = vec![0u16; planes.count()];
        let rgb = Arc::new(ColorSpace::DeviceRGB);
        let painted = converter
            .convert(&rgb, &[0.2, 0.7, 0.1], intent, &mut values)
            .unwrap();
        assert!(
            matches!(painted, crate::Painted::Ink),
            "{intent:?}: {painted:?}"
        );
        (values, converter.spent().links)
    };
    let (relative, _) = paint(Intent::RelativeColorimetric);
    let (perceptual, links) = paint(Intent::Perceptual);
    assert_eq!(perceptual, relative);
    assert_eq!(paint(Intent::Perceptual), (relative, links));
}

// A page composed under a proof profile ---

/// The set sGrey, sRGB, ISOcoated with the output ISOcoated, black point compensation on, the proof
/// profile `proof` and the black mode `keep`.
fn proof_options(output: &str, proof: Option<&[u8]>, keep: crate::KeepCmyk) -> Options {
    let mut options = device_options(&fixture(output));
    options.bpc = true;
    options.keep_black.cmyk = keep;
    options.overrides = proof.map(|proof| {
        Arc::new(crate::Overrides {
            proof: Some(Arc::from(proof)),
            ..crate::Overrides::default()
        })
    });
    options
}

/// T2, the conversion of the finished page: from a page space P it is the chain
/// `[P, R, R, output]`, RelativeColorimetric; from DeviceGray with a CMYK proof profile R it is
/// K = 1 − g (ISO 32000-2 §10.4.2.3) through R → output.
#[test]
fn s399_the_page_goes_through_the_proof_profile() {
    let page = s129();
    let icc = |bytes: &[u8]| {
        ifpdf_icc::Profile::from_bytes(bytes, &ifpdf_icc::Limits::default()).unwrap()
    };
    let (pso, iso) = (fixture(testing::PSO), fixture(testing::ISO));
    let (gray, rgb) = (fixture(testing::SGREY), fixture(testing::SRGB));
    let chain = |profiles: &[&[u8]], model: ifpdf_icc::Model| {
        let profiles: Vec<_> = profiles.iter().map(|bytes| icc(bytes)).collect();
        ifpdf_icc::Transform::chain(
            &profiles.iter().collect::<Vec<_>>(),
            model,
            ifpdf_icc::Model::Cmyk,
            &crate::profiles::icc_options(Intent::RelativeColorimetric, true),
            &ifpdf_icc::Limits::default(),
        )
        .unwrap()
    };
    use ifpdf_icc::Model::{Cmyk, Gray, Rgb};
    // The page space, the proof profile, the chain and the model of its first profile.
    type Row<'a> = (ColorSpace, &'a [u8], Vec<&'a [u8]>, ifpdf_icc::Model);
    let rows: [Row<'_>; 4] = [
        (ColorSpace::DeviceGray, &pso, vec![&pso, &iso], Cmyk),
        (
            ColorSpace::DeviceRGB,
            &pso,
            vec![&rgb, &pso, &pso, &iso],
            Rgb,
        ),
        (
            ColorSpace::DeviceCMYK,
            &pso,
            vec![&iso, &pso, &pso, &iso],
            Cmyk,
        ),
        (
            ColorSpace::DeviceGray,
            WIDE,
            vec![&gray, WIDE, WIDE, &iso],
            Gray,
        ),
    ];
    for (space, proof, profiles, model) in rows {
        let what = format!("{space:?}, {} profiles", profiles.len());
        let options = proof_options(testing::ISO, Some(proof), crate::KeepCmyk::Off);
        let mut converter = Converter::new(&page.doc, &page.planes, &options).unwrap();
        assert!(converter.compose_under_proof().unwrap().is_some());
        let from = converter.group_space(&space).unwrap().unwrap();
        let convert = converter.page_convert(&from).unwrap().unwrap();
        let channels = from.channels();
        // More pixels than one block of the gray path.
        let pixels: Vec<u16> = (0..200 * channels)
            .map(|i| (i * 7919 % 65536) as u16)
            .collect();
        let link = chain(&profiles, model);
        let expected = |input: &[u16]| {
            let mut inks = vec![0; 200 * 4];
            link.apply(input, &mut inks).unwrap();
            inks
        };
        let gray_k = (channels, model) == (1, Cmyk);
        let input: Vec<u16> = if gray_k {
            (pixels.iter())
                .flat_map(|&g| {
                    let k = crate::quant::unit(1.0 - f32::from(g) / 65535.0);
                    [0, 0, 0, crate::quant::path_k(k)]
                })
                .collect()
        } else {
            pixels.clone()
        };
        let mut ours = vec![0; 200 * 4];
        convert.convert16(&pixels, &mut ours).unwrap();
        assert_eq!(ours, expected(&input), "{what}, 16 bits");
        // An 8-bit page: its finished plates are bytes, K = 255 − g, and they enter the link ×257.
        let bytes: Vec<u8> = pixels.iter().map(|&v| crate::group::narrow(v)).collect();
        let plates: Vec<u8> = if gray_k {
            bytes.iter().flat_map(|&g| [0, 0, 0, 255 - g]).collect()
        } else {
            bytes.clone()
        };
        let input: Vec<u16> = plates.iter().map(|&v| crate::group::widen(v)).collect();
        let narrowed: Vec<u8> = (expected(&input).iter())
            .map(|&v| crate::group::narrow(v))
            .collect();
        let mut ours = vec![0; 200 * 4];
        convert
            .convert(&bytes, &mut ours, &mut Vec::new(), &mut Vec::new())
            .unwrap();
        assert_eq!(ours, narrowed, "{what}, 8 bits");
    }
}

/// T2, an object goes to the proof profile as on a device with that output profile: the black mode
/// acts at Perceptual and not at RelativeColorimetric, where the return leg is one link with no
/// black mode; AbsoluteColorimetric is the intent of this leg alone.
#[test]
fn s399_an_object_goes_to_the_proof_profile_by_its_own_intent() {
    let page = s129();
    let k_only = crate::KeepCmyk::LcmsKOnly;
    let pso = fixture(testing::PSO);
    let paint = |options: &Options, intent: Intent| {
        let mut converter = Converter::new(&page.doc, &page.planes, options).unwrap();
        let back = converter.compose_under_proof().unwrap();
        assert_eq!(back.is_some(), options.overrides.is_some());
        let mut values = vec![0u16; page.planes.count()];
        let black = Arc::new(ColorSpace::DeviceCMYK);
        converter
            .convert(&black, &[0.0, 0.0, 0.0, 0.7], intent, &mut values)
            .unwrap();
        values
    };
    let device = |keep, intent| paint(&proof_options(testing::PSO, None, keep), intent);
    let off = crate::KeepCmyk::Off;
    let composed = proof_options(testing::ISO, Some(&pso), k_only);
    for intent in [Intent::Perceptual, Intent::RelativeColorimetric] {
        assert_ne!(device(k_only, intent), device(off, intent), "{intent:?}");
    }
    let (relative, absolute) = (Intent::RelativeColorimetric, Intent::AbsoluteColorimetric);
    assert_ne!(device(off, absolute), device(off, relative));
    assert_eq!(
        paint(&composed, Intent::Perceptual),
        device(k_only, Intent::Perceptual)
    );
    assert_eq!(paint(&composed, relative), device(off, relative));
    assert_eq!(paint(&composed, absolute), device(off, absolute));
}

/// T2, the proof profile equal to the output profile: the page is the page without the proof, with
/// no conversion after compositing.
#[test]
fn s399_a_proof_equal_to_the_output_is_no_proof() {
    let page = s129();
    let iso = fixture(testing::ISO);
    let rgb = Arc::new(ColorSpace::DeviceRGB);
    let paint = |proof: Option<&[u8]>| {
        let options = proof_options(testing::ISO, proof, crate::KeepCmyk::Off);
        let mut converter = Converter::new(&page.doc, &page.planes, &options).unwrap();
        assert!(converter.compose_under_proof().unwrap().is_none());
        let output = converter.output_space();
        assert!(
            converter
                .page_convert(&output)
                .unwrap()
                .unwrap()
                .is_identity()
        );
        page.paint(&mut converter, &rgb, &[0.1, 0.9, 0.2]).0
    };
    assert_eq!(paint(Some(&iso)), paint(None));
}

/// K = 1 − g of a finished gray page is an event of DeviceGray under a proof profile too, or its
/// note is lost.
#[test]
fn s399_a_gray_page_is_an_event_of_device_gray() {
    let page = s129();
    let pso = fixture(testing::PSO);
    let count = |proof: Option<&[u8]>| {
        let options = proof_options(testing::ISO, proof, crate::KeepCmyk::Off);
        let mut converter = Converter::new(&page.doc, &page.planes, &options).unwrap();
        assert_eq!(
            converter.compose_under_proof().unwrap().is_some(),
            proof.is_some()
        );
        let gray = converter.group_space(&ColorSpace::DeviceGray);
        converter
            .page_convert(&gray.unwrap().unwrap())
            .unwrap()
            .unwrap();
        let spent = converter.spent();
        (spent.gray_exact, spent.gray_device, spent.gray_profile)
    };
    assert_eq!(count(None), ([1, 1], [1, 1], [0, 0]));
    assert_eq!(count(Some(&pso)), count(None));
}

/// The space a page group takes for a profile that does not decode is compared with the proof
/// profile. DeviceRGB by `/N 3` is the page's own space under the sRGB proof and another under a
/// CMYK one; DeviceCMYK by `/N 4` is the output's own under any proof, as a `/CS` without
/// `/DefaultCMYK` is.
#[test]
fn s399_the_fallback_of_a_page_group_is_compared_with_the_proof() {
    let composes = |n: u8, proof: &str| {
        let broken = stream(
            &format!("/N {n} /Filter /FlateDecode"),
            b"not a zlib stream",
        );
        let doc = open(file(
            b"",
            "<<>> /Group <</S /Transparency /CS [/ICCBased 10 0 R]>>",
            &BTreeMap::from([(10, broken)]),
        ));
        let page = doc.page(1).unwrap().unwrap();
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let census = interpreter.inks(&page).unwrap();
        let space = census.page_cs.as_deref();
        assert!(space.is_some(), "the page has no group space");
        let options = proof_options(testing::ISO, Some(&fixture(proof)), crate::KeepCmyk::Off);
        page_group_composes(&doc, &page, space, &options).unwrap()
    };
    assert!(!composes(3, testing::SRGB));
    assert!(composes(3, testing::PSO));
    assert!(!composes(4, testing::PSO));
}
