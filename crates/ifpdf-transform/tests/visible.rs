//! Overprint `overprint: Visible` (T5) — a write of DeviceN `[/Cyan
//! /Magenta /Yellow /Black]` instead of `k` under `OP` + `OPM 1`.
//!
//! Step 0a: the engine render (`ifpdf-render`) paints such a DeviceN like the source — the C plate
//! under the object is knocked out, as for an RGB source, while for `k` with the same numbers C
//! stays (gs paints the same way; ISO 32000-2 §11.7.4.3 — the non-zero overprint mode only for
//! DeviceCMYK).
use std::sync::Arc;

use ifpdf_model::{Bytes, Document, Limits as OpenLimits};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn gray() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sGrey-v4.icc")
}

fn srgb() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/sRGB.icc")
}

fn coated() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// A type 4 function `{}`: four inputs → four outputs (T5).
fn identity4() -> Vec<u8> {
    stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{}",
    )
}

/// 1 — catalog, 2 — pages, 3 — page (`resources`), 4 — content, then `rest`.
fn doc(resources: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// The pixel (C, M, Y, K) 0–255 of page 1 at the point (`x`, `y`) from the upper left corner;
/// the render on P (`coated`), 72 ppi.
fn pixel(doc: &Document, x: usize, y: usize) -> [u8; 4] {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    let plates = &rendered.plates;
    let at = y * plates.width as usize + x;
    let mut out = [0u8; 4];
    for (i, plane) in plates.planes.iter().take(4).enumerate() {
        out[i] = match &plane.samples {
            ifpdf_render::Samples::U8(s) => s[at],
            ifpdf_render::Samples::U16(s) => (s[at] >> 8) as u8,
        };
    }
    out
}

const OPM1: &str =
    "/ExtGState << /G1 << /OP true /op true /OPM 1 >> /G0 << /OP true /op true /OPM 0 >> >>";

/// The background `1 0 0 0 k` over the whole sheet, over it a 40×40 square under `gs` with the
/// painting `paint`.
fn page(gs: &str, paint: &str) -> Document {
    let content = format!("1 0 0 0 k 0 0 100 100 re f /{gs} gs {paint} 30 30 40 40 re f");
    doc(
        &format!(
            "{OPM1} /ColorSpace << /DN0 [/DeviceN [/Cyan /Magenta /Yellow /Black] /DeviceCMYK 5 0 R] >>"
        ),
        content.as_bytes(),
        vec![identity4()],
    )
}

/// Step 0a: the DeviceN of the process colourants under `OPM 1` knocks out C, as the source; `k`
/// with the same numbers leaves C; `k` under `OPM 0` — as DeviceN.
#[test]
fn render_devicen_process_inks_knock_out_like_source() {
    let source = pixel(&page("G1", "1 0 0 rg"), 50, 50);
    let numbers = "0 0.918 0.973 0";
    let devicen = pixel(&page("G1", &format!("/DN0 cs {numbers} scn")), 50, 50);
    let cmyk = pixel(&page("G1", &format!("{numbers} k")), 50, 50);
    let opm0 = pixel(&page("G0", &format!("{numbers} k")), 50, 50);
    let background = pixel(&page("G1", "1 0 0 rg"), 5, 5);
    assert_eq!(background, [255, 0, 0, 0], "background");
    assert_eq!(source[0], 0, "the source knocks out C: {source:?}");
    assert_eq!(
        devicen[0], source[0],
        "DeviceN: {devicen:?}, source {source:?}"
    );
    assert_eq!(cmyk[0], 255, "`k` under OPM 1 keeps C: {cmyk:?}");
    assert_eq!(opm0, devicen, "`k` under OPM 0 = DeviceN");
}

// --- Step 2: the DeviceN write ---

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{ObjId, Object, SaveOptions};
use ifpdf_transform::{Blend, ColorTarget, Limits, Model, Overprint, Plan, Sources, code, run};

fn plan(f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let mut target = ColorTarget::new(coated(), Sources::new(gray(), srgb(), coated()));
    f(&mut target);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        other => format!("{other:?}"),
    }
}

/// The operators of the stream `num` as rows 'operands operator'.
fn ops(doc: &Document, num: u32) -> Vec<String> {
    operators(doc, OpTarget::Stream(ObjId { num, r#gen: 0 }))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// The plates of page 1 (8 bits, P, BPC of the target), all pixels.
fn plates(doc: &Document) -> Vec<Vec<u8>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = ifpdf_render::Bits::Eight;
    options.bpc = plan(|_| {}).colors.expect("colors").bpc;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .take(4)
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.to_vec(),
            ifpdf_render::Samples::U16(s) => s.iter().map(|v| (v >> 8) as u8).collect(),
        })
        .collect()
}

/// The plates before and after the conversion are equal ±1.
fn same_plates(name: &str, before: &Document, after: &Document) {
    let (a, b) = (plates(before), plates(after));
    for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
        for (i, (u, v)) in x.iter().zip(y).enumerate() {
            assert!(
                u.abs_diff(*v) <= 1,
                "{name}: plate {plane}, pixel {i}: {u} → {v}"
            );
        }
    }
}

/// A document with the background `1 0 0 0 k`: the content `content` (object 4), the resources
/// `extra`, then `rest` (from 5).
fn bg(extra: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    doc(
        &format!("{OPM1} {extra}"),
        format!("1 0 0 0 k 0 0 100 100 re f {content}").as_bytes(),
        rest,
    )
}

/// Conversion at `Visible`: the plates ±1 to the source; the operators of stream 4 after.
fn visible(name: &str, make: &dyn Fn() -> Document) -> (ifpdf_transform::Report, Vec<String>) {
    let mut after = make();
    let report = run(&mut after, &plan(|_| {}), &Limits::default())
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    same_plates(name, &make(), &after);
    (report, ops(&after, 4))
}

/// Fill, stroke, `B`, a stencil `Do` and `BI … /IM true` under `OPM 1` with a zero: a setting
/// used for painting only under the rule — DeviceN in place; the plates ±1 to the source.
#[test]
fn visible_devicen_kinds() {
    let image = "/XObject << /Im0 5 0 R >>";
    let mask = || {
        stream(
            "/Type /XObject /Subtype /Image /ImageMask true /Width 2 /Height 1 \
             /BitsPerComponent 1",
            b"A",
        )
    };
    let cases: [(&str, &str, &str, Vec<Vec<u8>>); 5] = [
        ("fill", "", "/G1 gs 1 0 0 rg 30 30 40 40 re f", vec![]),
        ("stroke", "", "/G1 gs 1 0 0 RG 9 w 30 30 40 40 re S", vec![]),
        (
            "B",
            "",
            "/G1 gs 1 0 0 rg 1 0 0 RG 9 w 30 30 40 40 re B",
            vec![],
        ),
        (
            "stencil Do",
            image,
            "/G1 gs 1 0 0 rg q 40 0 0 40 30 30 cm /Im0 Do Q",
            vec![mask()],
        ),
        (
            "BI",
            "",
            "/G1 gs 1 0 0 rg q 40 0 0 40 30 30 cm BI /W 2 /H 1 /IM true ID A EI Q",
            vec![],
        ),
    ];
    for (name, extra, content, rest) in cases {
        let make = || bg(extra, content, rest.clone());
        let (report, ops) = visible(name, &make);
        assert_eq!(
            report.devicen_settings,
            if name == "B" { 2 } else { 1 },
            "{name}"
        );
        assert_eq!(report.devicen, 0, "{name}");
        assert!(
            ops.iter().any(|o| o == "/DN0 cs" || o == "/DN0 CS"),
            "{name}: {ops:?}"
        );
    }
}

/// The `k` numbers of the same place at `overprint: Gs` (T15): DeviceN writes the same ones.
fn gs_numbers(make: &dyn Fn() -> Document, op: &str) -> String {
    let mut doc = make();
    run(
        &mut doc,
        &plan(|t| t.overprint = Overprint::Gs),
        &Limits::default(),
    )
    .expect("gs");
    let found = ops(&doc, 4)
        .into_iter()
        .rev()
        .find(|o| o.ends_with(&format!(" {op}")) && o.split(' ').count() == 5)
        .expect("k");
    found[..found.len() - op.len() - 1].to_string()
}

fn at(ops: &[String], what: &str) -> usize {
    ops.iter()
        .position(|o| o == what)
        .unwrap_or_else(|| panic!("{what}: {ops:?}"))
}

/// An ICCBased of four components under `OPM 1`, painted `0 1 1 0 sc`. Its own profile is P: the
/// source has the zero rule itself (ISO 32000-2, 8.6.5.7), so the plates are those of the source.
/// It is P only by `override_embedded`: the numbers stay and cover, as `k` of the same numbers
/// under `OPM 0`.
#[test]
fn visible_icc_based_cmyk() {
    let make = |profile: &[u8], gs: &str, paint: &str| {
        bg(
            "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
            &format!("/{gs} gs {paint} 30 30 40 40 re f"),
            vec![stream("/N 4", profile)],
        )
    };
    let icc = "/CS0 cs 0 1 1 0 sc";
    let (report, _) = visible("ICC = P", &|| make(&coated(), "G1", icc));
    assert_eq!(report.devicen + report.devicen_settings, 0);

    let pso = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let mut after = make(&pso, "G1", icc);
    let report = run(
        &mut after,
        &plan(|t| t.override_embedded = true),
        &Limits::default(),
    )
    .expect("run");
    assert!(report.devicen + report.devicen_settings > 0, "{report}");
    let covers = make(&pso, "G0", "0 1 1 0 k");
    assert_eq!(pixel(&covers, 50, 50), [0, 255, 255, 0]);
    same_plates("override", &covers, &after);
}

/// A setting used for painting both under the rule and without it: a wrapper — DeviceN before the
/// first span of the path construction, the return `k` after the painting operator; the next
/// painting without `OPM` — with the old `k`; the DeviceN numbers — the `k` numbers at `Gs`.
#[test]
fn visible_wraps_path_and_returns_k() {
    let make = || {
        bg(
            "",
            "/G1 gs 1 0 0 rg 0 0 50 50 re f /G0 gs 50 50 50 50 re f",
            vec![],
        )
    };
    let numbers = gs_numbers(&make, "k");
    let (report, ops) = visible("wrap", &make);
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
    let set = at(&ops, "/DN0 cs");
    assert_eq!(ops[set + 1], format!("{numbers} scn"), "{ops:?}");
    assert_eq!(
        ops[set + 2],
        "0 0 50 50 re",
        "before the first span of the path: {ops:?}"
    );
    assert_eq!(ops[set + 3], "f");
    assert_eq!(ops[set + 4], format!("{numbers} k"), "return: {ops:?}");
    assert_eq!(ops[set - 1], format!("{numbers} k"), "setting: {ops:?}");
}

/// Text: `Tr 1` takes the stroke's `OP` flag (`op` is false), `Tr 0` with a false `op` — without
/// DeviceN; the wrapper — before `Tj`, the return `K` after.
#[test]
fn visible_text_stroke_flag_and_wrap() {
    let extra = "/Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                 /ExtGState << /G2 << /OP true /op false /OPM 1 >> /G0 << /OPM 0 >> >>";
    let make = |tr: u8| {
        move || {
            doc(
                extra,
                format!(
                    "/G2 gs 1 0 0 RG 1 0 0 rg BT /F0 9 Tf {tr} Tr 1 1 Td (A) Tj ET \
                     /G0 gs 0 0 5 5 re B"
                )
                .as_bytes(),
                vec![],
            )
        }
    };
    let numbers = gs_numbers(&make(1), "K");
    let mut doc = make(1)();
    let report = run(&mut doc, &plan(|_| {}), &Limits::default()).expect("Tr 1");
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
    let ops = ops(&doc, 4);
    let set = at(&ops, "/DN0 CS");
    assert_eq!(ops[set + 1], format!("{numbers} SCN"), "{ops:?}");
    assert!(ops[set + 2].ends_with(" Tj"), "before Tj: {ops:?}");
    assert_eq!(ops[set + 3], format!("{numbers} K"), "return: {ops:?}");
    let mut doc = make(0)();
    let report = run(&mut doc, &plan(|_| {}), &Limits::default()).expect("Tr 0");
    assert_eq!(
        report.devicen + report.devicen_settings,
        0,
        "Tr 0 at op false"
    );
}

/// Two `sc` in a row in one space and an `sc` in a second `/Contents` stream: the setting before
/// the `sc` of its channel — by wrappers (otherwise the next `sc` would go into DeviceN, Table 73);
/// the last — DeviceN in place; the plates ±1.
#[test]
fn visible_next_sc_keeps_wraps() {
    let icc = stream("/N 3", &srgb());
    let make = |split: bool| {
        let first = "1 0 0 0 k 0 0 100 100 re f /G1 gs /CS0 cs 1 0 0 sc 0 0 50 50 re f";
        let second = "0 1 0 sc 50 50 50 50 re f";
        let (contents, streams) = if split {
            (
                "[4 0 R 5 0 R]",
                vec![stream("", first.as_bytes()), stream("", second.as_bytes())],
            )
        } else {
            (
                "4 0 R",
                vec![
                    stream("", format!("{first} {second}").as_bytes()),
                    b"null".to_vec(),
                ],
            )
        };
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} \
                 /Resources << {OPM1} /ColorSpace << /CS0 [/ICCBased 6 0 R] >> >> >>"
            )
            .into_bytes(),
        ];
        objects.extend(streams);
        objects.push(icc.clone());
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    for split in [false, true] {
        let name = if split { "second /Contents" } else { "two sc" };
        let mut after = make(split);
        let report = run(&mut after, &plan(|_| {}), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        same_plates(name, &make(split), &after);
        assert_eq!((report.devicen, report.devicen_settings), (1, 1), "{name}");
        let ops = ops(&after, 4);
        // The initial colour after `cs` and the first `sc` — with the old operators.
        let sc = ops.iter().filter(|o| o.ends_with(" sc")).count();
        assert_eq!(sc, 2, "{name}: the first sc is in place: {ops:?}");
        assert!(
            ops[at(&ops, "/DN0 cs") - 1].ends_with(" sc"),
            "{name}: {ops:?}"
        );
    }
}

/// A form in two calls — under `OPM 1` and under `OPM 0`: DeviceN if at least one call needs it
/// (wrappers), with no refusal; the plates ±1.
#[test]
fn visible_form_called_with_both_modes() {
    let make = || {
        bg(
            "/XObject << /Fm0 5 0 R >>",
            "/G1 gs q 1 0 0 1 5 5 cm /Fm0 Do Q /G0 gs q 1 0 0 1 55 55 cm /Fm0 Do Q",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"1 0 0 rg 0 0 40 40 re f",
            )],
        )
    };
    let (report, _) = visible("form", &make);
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
}

/// A form paints with an inherited colour: the wrapper lies in the shared form, the numbers come
/// from the caller's setting. A second caller with another colour (an untouched `k`, another
/// RGB) — the refusal 'overprint mode 1 with zero tone (DeviceN)' with a place in the form, the
/// document is the old one; both calls under one setting — a wrapper, the plates ±1.
///
#[test]
fn visible_inherited_form_two_callers() {
    let make = |second: &str| {
        let content = format!(
            "/G1 gs 1 0 0 rg q 1 0 0 1 5 5 cm /Fm0 Do Q {second} q 1 0 0 1 55 55 cm /Fm0 Do Q"
        );
        bg(
            "/XObject << /Fm0 5 0 R >>",
            &content,
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 40 40]",
                b"0 0 40 40 re f",
            )],
        )
    };
    for (name, second) in [("cmyk untouched", "0 1 0 0 k"), ("other rgb", "0 0 1 rg")] {
        let mut doc = make(second);
        let before = saved(&doc);
        let error = run(&mut doc, &plan(|_| {}), &Limits::default()).expect_err(name);
        assert_eq!(error.code, code::NOT_READY, "{name}: {error}");
        assert!(
            error
                .message
                .contains("overprint mode 1 with zero tone (DeviceN)"),
            "{name}: {error}"
        );
        assert!(
            error.places.iter().any(|p| p.starts_with("obj 5 0 ")),
            "{name}: the place in the form: {error}"
        );
        assert_eq!(saved(&doc), before, "{name}: the document is changed");
    }
    let (report, _) = visible("one caller", &|| make(""));
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
}

/// The `Gray` and `Rgb` targets — without rule T5: DeviceN is not written.
#[test]
fn visible_other_models_without_devicen() {
    for model in [Model::Gray, Model::Rgb] {
        // A source with a zero after the write at the target: cyan at RGB, RGB black at gray.
        let paint = if model == Model::Gray {
            "0 0 0 rg"
        } else {
            "1 0 0 0 k"
        };
        let mut doc = bg("", &format!("/G1 gs {paint} 30 30 40 40 re f"), vec![]);
        let destination = if model == Model::Gray { gray() } else { srgb() };
        let report = run(
            &mut doc,
            &plan(|t| {
                t.model = model;
                t.destination = destination;
            }),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("{model:?}: {e}"));
        assert_eq!(report.devicen + report.devicen_settings, 0, "{model:?}");
        assert!(
            !ops(&doc, 4).iter().any(|o| o.starts_with("/DN")),
            "{model:?}"
        );
    }
}

/// Determinism (principle 5): two runs — the same bytes. A bomb: 10⁵ wrappers at a small
/// `Limits::memory` — `pdf.limit`, the document is the old one.
#[test]
fn visible_deterministic_and_bounded() {
    let make = || {
        bg(
            "",
            "/G1 gs 1 0 0 rg 0 0 50 50 re f /G0 gs 0 0 5 5 re f",
            vec![],
        )
    };
    let once = || {
        let mut doc = make();
        run(&mut doc, &plan(|_| {}), &Limits::default()).expect("run");
        saved(&doc)
    };
    assert_eq!(once(), once());
    let paints = "0 0 1 1 re f ".repeat(100_000);
    let mut doc = bg(
        "",
        &format!("/G1 gs 1 0 0 rg {paints} /G0 gs 0 0 1 1 re f"),
        vec![],
    );
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.memory = 1 << 20;
    let error = run(&mut doc, &plan(|_| {}), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error:?}");
    assert_eq!(saved(&doc), before);
}

/// A document with a form group `/CS /DeviceRGB` (`Replace`) and a DeviceN under `OPM 1` with a
/// zero in it (`Visible`): `Report` and the written bytes.
fn p1v_outcome() -> String {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
         /Group << /S /Transparency /I true /CS /DeviceRGB >> \
         /Resources << /ExtGState << /G1 << /OP true /op true /OPM 1 >> >> >>",
        b"/G1 gs 1 0 0 rg 0 0 50 50 re f",
    );
    let mut doc = bg("/XObject << /F 5 0 R >>", "/F Do", vec![form]);
    let report = run(
        &mut doc,
        &plan(|t| t.blend = Some(Blend::Replace)),
        &Limits::default(),
    )
    .expect("run");
    assert!(
        report.devicen + report.devicen_settings > 0 && report.groups.replaced == 1,
        "{report:?}"
    );
    let bytes = saved(&doc);
    let fnv = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{report:?}\nbytes {} {fnv:016x}", bytes.len())
}

#[test]
fn p1v_deterministic_child() {
    if std::env::var_os("S152_P1V_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", p1v_outcome());
    }
}

/// The same input and plan — the same bytes and `Report` in two processes (principle 5).
#[test]
fn p1v_deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "p1v_deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_P1V_CHILD", "1")
        .output()
        .expect("the second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("the result of the second process");
    assert_eq!(theirs, p1v_outcome());
}
