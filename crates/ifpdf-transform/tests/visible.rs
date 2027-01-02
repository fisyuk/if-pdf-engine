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

/// Whether an `sc` or `scn` follows a colour in `/DN<n>` in one of the streams, which `sc` may not
/// (ISO 32000-2, Table 73). `inside`: the stream starts in such a colour.
fn follows_into_devicen(ops: &[String], inside: bool) -> bool {
    let mut devicen = inside;
    // The `scn` of the setting itself comes right after its `cs`.
    let mut own = false;
    for op in ops {
        match op.rsplit(' ').next().unwrap_or_default() {
            "cs" => (devicen, own) = (op.starts_with("/DN"), true),
            "k" | "rg" | "g" => devicen = false,
            "sc" | "scn" if devicen && !own => return true,
            "sc" | "scn" => own = false,
            _ => {}
        }
    }
    false
}

/// What paints with the colour of its caller: a wrapper would lie in the shared stream, the numbers
/// come from the caller. For callers of several colours, and for a stencil inside a path, the
/// setting itself is written in DeviceN, under the names of its own stream; the plates ±1. One
/// caller, also beside a luminosity mask that draws the form too: a wrapper, as before.
///
#[test]
fn visible_inherited_form_two_callers() {
    let form = |more: &str, data: &str| {
        stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] {more}"),
            data.as_bytes(),
        )
    };
    let square = "0 0 40 40 re f";
    let twice = |first: &str, second: &str| {
        format!("/G1 gs {first} q 1 0 0 1 5 5 cm /Fm0 Do Q {second} q 1 0 0 1 55 55 cm /Fm0 Do Q")
    };
    let fm = "/XObject << /Fm0 5 0 R >>";
    let glyph = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                 /FirstChar 97 /LastChar 97 /Widths [1] /Encoding << /Differences [97 /a] >> \
                 /CharProcs << /a 6 0 R >> /Resources << /ProcSet [/PDF] >> >>";
    let stencil = "/Type /XObject /Subtype /Image /ImageMask true /Width 2 /Height 1 \
                   /BitsPerComponent 1";
    // The first colour under the rule, a second caller; settings in place, wrappers.
    let named = "/ProcSet [/PDF]";
    let own = format!("/Resources << {named} >>");
    type Row<'a> = (&'a str, &'a str, String, Vec<Vec<u8>>, (usize, usize));
    let rows: [Row<'_>; 6] = [
        (
            "cmyk untouched",
            fm,
            twice("1 0 0 rg", "0 1 0 0 k"),
            vec![form(&own, square)],
            (0, 1),
        ),
        (
            "other rgb",
            fm,
            twice("1 0 0 rg", "0 0 1 rg"),
            vec![form(&own, square)],
            (0, 2),
        ),
        (
            "sc after the inherited one",
            fm,
            twice("/DeviceRGB cs 1 0 0 sc", "0 0 1 sc"),
            vec![form(
                &format!("/Resources << {OPM1} >>"),
                "0 0 20 40 re f /G0 gs 0 1 0 sc 20 0 20 40 re f",
            )],
            (0, 2),
        ),
        (
            "type 3 glyph",
            "/Font << /T3 5 0 R >>",
            "/G1 gs BT /T3 40 Tf 1 0 0 rg 5 5 Td (a) Tj 0 0 1 rg 50 50 Td (a) Tj ET".to_string(),
            vec![glyph.into(), stream("", b"1 0 d0 0 0 1 1 re f")],
            (0, 2),
        ),
        (
            "stencil inside a path",
            "/XObject << /Im0 5 0 R >>",
            "/G0 gs 1 0 0 rg 0 0 20 20 re f /G1 gs 30 30 40 40 re q 9 0 0 9 80 80 cm /Im0 Do Q f"
                .to_string(),
            vec![stream(stencil, b"A")],
            (0, 1),
        ),
        (
            "a luminosity mask draws it too",
            "/XObject << /Fm0 5 0 R >> /ExtGState << /G1 << /OP true /op true /OPM 1 >> \
             /S1 6 0 R >>",
            "/G1 gs 1 0 0 rg /Fm0 Do /S1 gs 0 1 0 0 k 50 50 9 9 re f".to_string(),
            vec![
                form(&own, square),
                b"<< /SMask << /S /Luminosity /G 7 0 R >> >>".to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                     /Group << /S /Transparency /CS /DeviceGray >> \
                     /Resources << /XObject << /Fm0 5 0 R >> >>",
                    b"1 g /Fm0 Do",
                ),
            ],
            (1, 0),
        ),
    ];
    for (name, extra, content, rest, counts) in rows {
        let make = || {
            let content = format!("1 0 0 0 k 0 0 100 100 re f {content}");
            let states = if extra.contains("ExtGState") {
                ""
            } else {
                OPM1
            };
            doc(
                &format!("{states} {extra}"),
                content.as_bytes(),
                rest.clone(),
            )
        };
        let mut after = make();
        let report = run(&mut after, &plan(|_| {}), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        same_plates(name, &make(), &after);
        assert_eq!((report.devicen, report.devicen_settings), counts, "{name}");
        let page = ops(&after, 4);
        assert!(!follows_into_devicen(&page, false), "{name}: {page:?}");
        if name == "cmyk untouched" {
            assert!(page.iter().any(|op| op == "0 1 0 0 k"), "{page:?}");
        }
        if name == "sc after the inherited one" {
            let form = ops(&after, 5);
            assert!(!follows_into_devicen(&form, true), "{form:?}");
            assert!(form.iter().any(|op| op.ends_with(" k")), "{form:?}");
        }
    }
    let one = || bg(fm, &twice("1 0 0 rg", ""), vec![form("", square)]);
    let (report, _) = visible("one caller", &one);
    assert_eq!((report.devicen, report.devicen_settings), (1, 0));
}

/// A form with `scn` in the space of its caller, called in an ICC-based CMYK and in four spot inks,
/// which no conversion touches: the numbers of the form cannot serve both, whether they are
/// converted, written in DeviceN in place, or inside a wrapper of one of two paints. Nor can
/// DeviceN serve DeviceCMYK under the rule, whose zeros leave what lies beneath (8.6.7).
#[test]
fn visible_form_in_the_space_of_two_callers() {
    let pso = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let fill = "0 1 0 1 scn 0 0 20 20 re f";
    let wrap = "0 1 0 1 scn 0 0 10 20 re f /G1 gs 10 0 10 20 re f";
    let spot = "/G0 gs /SP cs 0 0 0 1 scn";
    // The inner form has another colour too, from the page.
    let inner = "0 1 0 1 scn /In Do";
    for (name, first, second, data, override_embedded) in [
        ("converted", "/G1", spot, fill, false),
        ("in place", "/G1", spot, fill, true),
        ("wrapper", "/G0", spot, wrap, true),
        ("DeviceCMYK, in place", "/G1", "0 0 0 1 k", fill, true),
        ("DeviceCMYK, wrapper", "/G0", "0 0 0 1 k", wrap, true),
        ("DeviceCMYK, inner form", "/G1", "0 0 0 1 k", inner, true),
    ] {
        let mut doc = bg(
            "/XObject << /Fm 5 0 R /In 8 0 R >> /ColorSpace << /CS0 [/ICCBased 6 0 R] \
             /SP [/DeviceN [/S1 /S2 /S3 /S4] /DeviceCMYK 7 0 R] >>",
            &format!(
                "{first} gs /CS0 cs 0 0 0 1 scn q /Fm Do Q \
                 {second} q 1 0 0 1 35 35 cm /Fm Do Q 1 0 0 rg 1 0 0 1 70 70 cm /In Do"
            ),
            vec![
                stream(
                    &format!("{FORM} /Resources << {OPM1} /XObject << /In 8 0 R >> >>"),
                    data.as_bytes(),
                ),
                stream("/N 4", &pso),
                identity4(),
                stream(
                    &format!("{FORM} /Resources << /ProcSet [/PDF] >>"),
                    b"0 0 20 20 re f",
                ),
            ],
        );
        let error = run(
            &mut doc,
            &plan(|t| t.override_embedded = override_embedded),
            &Limits::default(),
        )
        .expect_err(name);
        assert_eq!(error.code, code::CONTEXT, "{name}: {error}");
        assert!(
            error.message.contains("different results across calls"),
            "{name}: {error}"
        );
    }
}

/// Black text between two paints of one colour under the rule: what the black step gives back after
/// the text is the setting as it is written, in DeviceN.
#[test]
fn visible_black_text_gives_the_devicen_back() {
    let make = |text: &str| {
        bg(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
            &format!("/G1 gs 1 0 0 rg 0 0 20 40 re f {text} 40 0 20 40 re f"),
            vec![],
        )
    };
    let mut black = plan(|_| {});
    black.black = Some(ifpdf_transform::BlackPaint {
        sources: Arc::new(ifpdf_color::Profiles::new(
            gray(),
            srgb(),
            coated(),
            coated(),
        )),
        text: true,
        vector: false,
        threshold_l: 90.0,
        threshold_c: 200.0,
    });
    let mut after = make("BT /F1 10 Tf 2 60 Td (A) Tj ET");
    let report = run(&mut after, &black, &Limits::default()).expect("run");
    assert_eq!(report.black.text, (1, 0), "{report}");
    for x in [10, 50] {
        assert_eq!(pixel(&after, x, 80), pixel(&make(""), x, 80), "at {x}");
    }
}

/// The comment of `len` bytes that [`turned`] writes `with` over.
fn unseen(with: &str) -> String {
    format!("%{}\n", "-".repeat(with.len() - 1))
}

/// The file with every `from` of its bytes turned into `to`, of the same length.
fn turned(doc: &Document, from: &str, to: &str) -> Document {
    assert_eq!(from.len(), to.len());
    let mut bytes = saved(doc);
    let places: Vec<usize> = (bytes.windows(from.len()).enumerate())
        .filter_map(|(at, window)| (window == from.as_bytes()).then_some(at))
        .collect();
    assert!(!places.is_empty(), "no {from:?}");
    for at in places {
        bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
    }
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// An annotation that nothing shows (`/F 2`), with the appearance `content` (object 6): the
/// resources of the page and of the appearance, the page's own paint, then `rest` (from 7).
fn hidden(page: [&str; 2], own: &str, content: &str, rest: &[Vec<u8>]) -> Document {
    let [extra, paint] = page;
    let form = format!(
        "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << /ProcSet [/PDF] {own} >>"
    );
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Annots [5 0 R] /Resources << {OPM1} {extra} >> >>"
        )
        .into_bytes(),
        stream("", format!("1 0 0 0 k 0 0 100 100 re f {paint}").as_bytes()),
        b"<< /Type /Annot /Subtype /Stamp /Rect [30 30 70 70] /F 2 /AP << /N 6 0 R >> >>".to_vec(),
        stream(&form, content.as_bytes()),
    ];
    objects.extend(rest.iter().cloned());
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

const SHOWN: [&str; 2] = ["/F 2", "/F 4"];
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 40 40]";
const SQUARE: &str = "0 0 40 40 re f";

/// The colours of what no page shows keep the rule too: shown after the conversion, an
/// appearance looks as the source does.
#[test]
fn hidden_streams_keep_the_rule() {
    let form = |more: &str, data: &str| stream(&format!("{FORM} {more}"), data.as_bytes());
    let fm = "/XObject << /Fm 7 0 R >>";
    let with_fm = format!("{OPM1} {fm}");
    let states = format!("/Resources << {OPM1} >>");
    let rows = [
        (
            "after gs",
            ["", ""],
            OPM1,
            "/G1 gs 1 0 0 rg 0 0 40 40 re f",
            vec![],
        ),
        (
            "before gs",
            ["", ""],
            OPM1,
            "1 0 0 rg /G1 gs 0 0 40 40 re f",
            vec![],
        ),
        (
            "sc",
            ["", ""],
            OPM1,
            "/DeviceRGB cs 1 0 0 sc 0 0 20 40 re f /G1 gs 0 1 0 sc 20 0 10 40 re f \
             /G0 gs 0.5 0.5 0.5 sc 30 0 10 40 re f",
            vec![],
        ),
        (
            "nested",
            ["", ""],
            fm,
            "/DeviceRGB cs 1 0 0 sc /Fm Do",
            vec![form(
                &states,
                "/G1 gs 0 0 20 40 re f /G0 gs 0.5 0.5 0.5 sc 20 0 20 40 re f",
            )],
        ),
        (
            "the page's too",
            [fm, "/G1 gs 1 0 0 rg q 0.2 0 0 0.2 0 0 cm /Fm Do Q"],
            &with_fm,
            "/G1 gs 0 0 1 rg /Fm Do",
            vec![form("", SQUARE)],
        ),
    ];
    for (name, page, own, content, rest) in rows {
        let make = || hidden(page, own, content, &rest);
        let mut after = make();
        run(&mut after, &plan(|_| {}), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        same_plates(name, &make(), &after);
        let [from, to] = SHOWN;
        let source = turned(&make(), from, to);
        assert_ne!(plates(&source), plates(&make()), "{name}: shown");
        same_plates(name, &source, &turned(&after, from, to));
        for (num, inside) in [(6, false), (7, true)] {
            if num == 6 || name == "nested" {
                let ops = ops(&after, num);
                assert!(!follows_into_devicen(&ops, inside), "{name}: {ops:?}");
            }
        }
    }

    // A tiling pattern of the page's resources that nothing paints: a try and its merge.
    let paint = "/Pattern cs /P1 scn 30 30 40 40 re f";
    let red = "/DeviceRGB cs 1 0 0 sc /Fm0 Do";
    for (name, page, content, shown, kept) in [
        ("late", "", "0 0 1 rg /G1 gs 0 0 40 40 re f", SQUARE, 0),
        (
            "shared",
            "/G1 gs 1 0 0 rg /Fm0 Do",
            "0 0 1 rg /Fm0 Do",
            SQUARE,
            1,
        ),
        (
            "own",
            "/Fm0 Do",
            "/G1 gs /Fm0 Do",
            "1 0 0 rg 0 0 40 40 re f",
            1,
        ),
        (
            "sc",
            red,
            "/DeviceRGB cs 1 0 0 sc /Fm0 Do",
            "0 0 10 20 re f 0.1 0.1 0.1 sc 10 0 10 20 re f",
            1,
        ),
    ] {
        let make = || {
            let cell = format!(
                "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] \
                 /XStep 40 /YStep 40 /Resources << {OPM1} /XObject << /Fm0 5 0 R >> >>"
            );
            let named = "/Pattern << /P1 6 0 R >>";
            bg(
                &format!("/XObject << /Fm0 5 0 R /Fm1 7 0 R >> {named}"),
                &format!("q {page} Q /G0 gs /Fm1 Do"),
                vec![
                    form("/Resources << /ProcSet [/PDF] >>", shown),
                    stream(&cell, content.as_bytes()),
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                             /Resources << {named} >>"
                        ),
                        unseen(paint).as_bytes(),
                    ),
                ],
            )
        };
        let mut after = make();
        let report = run(&mut after, &plan(|_| {}), &Limits::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.uncalled_kept, kept, "{name}: {report}");
        same_plates(name, &make(), &after);
        let source = turned(&make(), &unseen(paint), &format!("{paint}\n"));
        assert_ne!(plates(&source), plates(&make()), "{name}: shown");
        let after = turned(&after, &unseen(paint), &format!("{paint}\n"));
        same_plates(name, &source, &after);
    }
}

/// `override_embedded` in a hidden stream: the numbers of an ICC-based CMYK stay, its entry
/// becomes the Device space, and its zeros cover, as `k` of the same numbers under `OPM 0`.
#[test]
fn hidden_icc_based_cmyk_with_override() {
    let pso = stream(
        "/N 4",
        &profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
    );
    let spaces = b"<< /CS0 [/ICCBased 7 0 R] >>".to_vec();
    let own = format!("{OPM1} /ColorSpace << /CS0 [/ICCBased 7 0 R] >>");
    let shared = format!("{OPM1} /ColorSpace 8 0 R");
    let paint = "/G0 gs /CS0 cs 0 1 1 0 sc 0 0 5 5 re f";
    for (name, page, own) in [
        ("its own entry", ["", ""], &own),
        (
            "the entry of the page",
            ["/ColorSpace 8 0 R", paint],
            &shared,
        ),
    ] {
        // The first square is not under the rule, the second has the initial colour.
        let content = "q /CS0 cs 0.2 0.4 0.6 0.3 sc 0 20 20 20 re f Q \
                       /G1 gs /CS0 cs 0 0 20 20 re f 0 1 1 0 sc 20 0 20 40 re f";
        let mut after = hidden(page, own, content, &[pso.clone(), spaces.clone()]);
        run(
            &mut after,
            &plan(|t| t.override_embedded = true),
            &Limits::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let device = |text: &str| {
            let text = text.replace("0 1 1 0 sc", "0 1 1 0 k");
            let text = text.replace("0.6 0.3 sc", "0.6 0.3 k");
            text.replace("/CS0 cs", "0 0 0 0 k").replace("/G1", "/G0")
        };
        let covers = hidden(
            [page[0], &device(page[1])],
            own,
            &device(content),
            &[pso.clone(), spaces.clone()],
        );
        let [from, to] = SHOWN;
        same_plates(name, &turned(&covers, from, to), &turned(&after, from, to));
    }
}

/// A form with `scn` in the space of its caller, which the page calls in an ICC-based CMYK, and an
/// appearance that nobody sees in four spot inks or in DeviceCMYK: the first has numbers of its
/// own, the second keeps the same numbers where the page keeps them, but not under the rule, where
/// its zeros leave what lies beneath and those of the ICC-based space cover. Where they differ,
/// the appearance is held.
#[test]
fn hidden_caller_in_a_space_that_stays() {
    let pso = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    let spaces = "/ColorSpace << /CS0 [/ICCBased 8 0 R] \
                  /SP [/DeviceN [/S1 /S2 /S3 /S4] /DeviceCMYK 9 0 R] >> /XObject << /Fm 7 0 R >>";
    let icc = "/G1 gs /CS0 cs 0 0 0 1 scn";
    let make = |page: &str, second: &str| {
        hidden(
            [spaces, &format!("{page} /Fm Do")],
            &format!("{OPM1} {spaces}"),
            &format!("{second} /Fm Do"),
            &[
                stream(
                    &format!("{FORM} /Resources << /ProcSet [/PDF] >>"),
                    b"0 1 0 1 scn 0 0 20 20 re f",
                ),
                stream("/N 4", &pso),
                identity4(),
            ],
        )
    };
    let with_override = plan(|t| t.override_embedded = true);
    let (spot, under) = ("/SP cs 0 0 0 1 scn", "/G1 gs 0 0 0 1 k");
    for (name, page, second, plan) in [
        ("spot inks", icc, spot, plan(|_| {})),
        ("spot inks, override", icc, spot, with_override.clone()),
        ("two results", icc, "0 0 0 1 k", plan(|_| {})),
        ("under the rule", icc, under, with_override.clone()),
        ("the page under the rule", under, icc, with_override.clone()),
    ] {
        // No print shows the second caller: it stays as written, and the page draws what it draws
        // in the file without it.
        let mut after = make(page, second);
        let before = ops(&after, 6);
        let report = run(&mut after, &plan, &Limits::default()).expect(name);
        assert_eq!(ops(&after, 6), before, "{name}");
        let named = |w: &ifpdf_transform::Warning| {
            w.message.starts_with("not converted in full") && w.places == ["obj 6 0"]
        };
        assert!(report.warnings.iter().any(named), "{name}: {report}");
        let mut alone = turned(&make(page, second), "/Annots [5 0 R]", "/Annots [     ]");
        run(&mut alone, &plan, &Limits::default()).expect(name);
        assert!(
            plates(&alone) == plates(&after),
            "{name}: the page draws another colour"
        );
    }
    // Outside the rule the zeros of both cover, as `k` of the same numbers under `OPM 0`.
    let mut after = make(icc, "0 0 0 1 k");
    run(&mut after, &with_override, &Limits::default()).expect("DeviceCMYK");
    let covers = make("/G0 gs 0 0 0 1 k", "0 0 0 1 k");
    let [from, to] = SHOWN;
    same_plates(
        "DeviceCMYK",
        &turned(&covers, from, to),
        &turned(&after, from, to),
    );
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

/// The resources written in the stream of a hidden form have a `/DN0`; the DeviceN of the process
/// inks gets another name there.
#[test]
fn a_new_devicen_name_is_free_in_the_form() {
    let spot = "[/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
                /C1 [0 1 0 0] /N 1 >>]";
    let mut doc = hidden(
        ["", ""],
        &format!("{OPM1} /ColorSpace << /DN0 {spot} >>"),
        "/G1 gs 1 0 0 rg 0 0 20 40 re f /DN0 cs 1 scn 20 0 20 40 re f",
        &[],
    );
    run(&mut doc, &plan(|_| {}), &Limits::default()).expect("run");
    let form = ops(&doc, 6);
    assert!(form.iter().any(|op| op == "/DN1 cs"), "{form:?}");
    let found = doc.get(ifpdf_model::ObjId { num: 6, r#gen: 0 });
    let found = found.expect("get").expect("object");
    let ifpdf_model::Body::Stream(stream) = &found.body else {
        panic!("no form");
    };
    let spaces = (stream.dict.get(b"Resources").and_then(Object::as_dict))
        .and_then(|resources| resources.get(b"ColorSpace")?.as_dict());
    let spaces = spaces.expect("spaces");
    let Some(Object::Array(kept)) = spaces.get(b"DN0") else {
        panic!("{spaces:?}");
    };
    assert_eq!(
        kept.get(1),
        Some(&Object::Name(ifpdf_model::Name::new(&b"Spot"[..])))
    );
    assert!(spaces.get(b"DN1").is_some(), "{spaces:?}");
}

/// A colour operator, or a `Q`, inside an open path: the paint takes the colour in force at its
/// end, so the setting itself is written in DeviceN and no wrapper before the path.
#[test]
fn a_colour_set_inside_a_path() {
    for content in [
        "/G1 gs 30 30 40 40 re 1 0 0 rg f",
        "/G1 gs 1 0 0 rg q 0 1 0 rg 30 30 40 40 re Q f",
        "/G1 gs 4 w 30 30 40 40 re 1 0 0 RG S",
    ] {
        // The setting is used outside the rule too.
        let paint = content.rsplit(' ').next().expect("paint");
        let content = format!("{content} /G0 gs 2 2 9 9 re {paint}");
        let (report, ops) = visible(&content, &|| bg("", &content, vec![]));
        assert_eq!(
            (report.devicen, report.devicen_settings),
            (0, 1),
            "{content}: {ops:?}"
        );
    }
}
