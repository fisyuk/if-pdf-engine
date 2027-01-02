//! Shadings in translatable spaces: types 2 and 3 and their functions are converted to
//! type-0 pieces, `/Background` converted, Separation and ICC = P shadings change only
//! their space. Acceptance: ΔE00 (T13) on the shading field against the source render on
//! P; structure of the written function.

use std::sync::Arc;

use ifpdf_model::{Bytes, Dict, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, ImageEncode, Limits, Plan, Report, Sources, run};

#[path = "common/delta_e.rs"]
mod delta_e;
use delta_e::{pixels, t13};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const GREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";

fn plan() -> Plan {
    let sources = Sources::new(profile(GREY), profile(SRGB), profile(P));
    let mut target = ColorTarget::new(profile(P), sources);
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Objects 1…: catalog, pages, page `w` × `h` (`resources`), content, then `rest` from 5.
fn doc(w: u32, h: u32, resources: &str, content: &[u8], rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents 4 0 R /Resources \
             << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest.iter().cloned());
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// Shading `5 0 R` as `/Sh0` painted by `sh` over a `w` × `h` page.
fn painted(w: u32, h: u32, shading: &str, rest: &[Vec<u8>]) -> Document {
    let mut objects = vec![shading.as_bytes().to_vec()];
    objects.extend(rest.iter().cloned());
    doc(w, h, "/Shading << /Sh0 5 0 R >>", b"/Sh0 sh", &objects)
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

fn reopened(doc: &Document) -> Document {
    Document::open(Bytes::from(saved(doc)), &OpenLimits::default()).expect("reopen")
}

fn dict(doc: &Document, num: u32) -> Dict {
    let value = doc
        .value(ObjId { num, r#gen: 0 })
        .expect("value")
        .expect("object");
    value.dict().cloned().expect("dict")
}

/// `run` of `make()`, then T13 on the whole page (the shading field): mean ≤ 0.5,
/// p99 ≤ 2.0, share over 5 ≤ 0.1 %; two runs give the same bytes (principle 5).
fn converted(name: &str, make: &dyn Fn() -> Document) -> (Report, Document) {
    let plan = plan();
    let mut after = make();
    let report =
        run(&mut after, &plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    let a = pixels(&make(), &plan);
    let b = pixels(&after, &plan);
    if let Err(e) = t13(&a, &b) {
        panic!("{name}: {e}");
    }
    let mut again = make();
    run(&mut again, &plan, &Limits::default()).expect(name);
    assert_eq!(saved(&again), saved(&after), "{name}: two runs");
    (report, reopened(&after))
}

fn name(dict: &Dict, key: &[u8]) -> Option<Vec<u8>> {
    dict.get(key).and_then(Object::as_name).map(<[u8]>::to_vec)
}

fn int(dict: &Dict, key: &[u8]) -> Option<i64> {
    dict.get(key).and_then(Object::as_int)
}

const RED_BLUE: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";

/// Types 2 and 3 in DeviceRGB, ICCBased RGB and Lab with type 2, steep type 2 (N = 200,
/// its steep end spread over the page by `/Domain [0.9 1]`),
/// type 0 and type 4 functions: ΔE (T13); `/ColorSpace /DeviceCMYK`, the function one
/// type-0 piece of 1 024 16-bit samples with 4 outputs.
#[test]
fn axial_and_radial() {
    let srgb = profile(SRGB);
    let icc = stream("/N 3", &srgb);
    let lab = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-128 127 -128 127] >>]";
    let samples: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2]).collect();
    let sampled = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [256] /BitsPerSample 8",
        &samples,
    );
    let program = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
        b"{ dup dup mul exch 1 exch sub 0.5 }",
    );
    let cases: Vec<(&str, String, Vec<Vec<u8>>)> = vec![
        (
            "axial RGB",
            format!(
                "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Extend [true \
                 true] /Function {RED_BLUE} >>"
            ),
            vec![],
        ),
        (
            "axial RGB N 200",
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Domain [0.9 1] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 1 0] /C1 [0 0 1] /N 200 >> >>"
                .to_string(),
            vec![],
        ),
        (
            "radial ICC RGB",
            format!(
                "<< /ShadingType 3 /ColorSpace [/ICCBased 6 0 R] /Coords [50 10 0 50 10 60] \
                 /Function {RED_BLUE} >>"
            ),
            vec![icc.clone()],
        ),
        (
            "axial Lab",
            format!(
                "<< /ShadingType 2 /ColorSpace {lab} /Coords [0 0 100 0] /Function << \
                 /FunctionType 2 /Domain [0 1] /C0 [30 60 -40] /C1 [90 -50 70] /N 1 >> >>"
            ),
            vec![],
        ),
        (
            "axial type 0",
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function 6 0 R >>"
                .to_string(),
            vec![sampled],
        ),
        (
            "axial type 4",
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function 6 0 R >>"
                .to_string(),
            vec![program],
        ),
    ];
    for (label, shading, rest) in cases {
        let make = || painted(100, 20, &shading, &rest);
        let (report, d) = converted(label, &make);
        assert_eq!(report.shadings, 1, "{label}: {report}");
        let sh = dict(&d, 5);
        assert_eq!(
            name(&sh, b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        let Some(Object::Ref(f)) = sh.get(b"Function") else {
            panic!("{label}: /Function {:?}", sh.get(b"Function"));
        };
        let function = dict(&d, f.num);
        assert_eq!(int(&function, b"FunctionType"), Some(0), "{label}");
        assert_eq!(int(&function, b"BitsPerSample"), Some(16), "{label}");
        assert_eq!(
            function.get(b"Size"),
            Some(&Object::Array(vec![Object::Int(1024)])),
            "{label}"
        );
        assert!(
            matches!(function.get(b"Range"), Some(Object::Array(r)) if r.len() == 8),
            "{label}"
        );
    }
}

/// A hard stop (type 3 stitching, `/Bounds [0.5]`) seen through `/Domain [0.49 0.51]`: the
/// written function keeps `/Bounds` with one piece per interval, so the stop stays hard
/// (ΔE, T13); a function array whose components stitch at 0.3 and 0.7: one piece per
/// interval of the union, 3 pieces with 4 outputs each.
#[test]
fn stitching_and_arrays() {
    let stop = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] /Domain [0.49 \
                0.51] /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 \
                1] /Functions [<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0.2 0] /N \
                1 >> << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0.2 1] /N 1 >>] >> >>";
    let (_, d) = converted("hard stop", &|| painted(200, 4, stop, &[]));
    let sh = dict(&d, 5);
    let Some(Object::Dict(function)) = sh.get(b"Function") else {
        panic!("hard stop: /Function {:?}", sh.get(b"Function"));
    };
    assert_eq!(int(function, b"FunctionType"), Some(3));
    assert_eq!(
        function.get(b"Bounds"),
        Some(&Object::Array(vec![Object::Real(
            ifpdf_model::Real::new(0.5).expect("real")
        )]))
    );
    let ramp = |c0: &str, c1: &str| {
        format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c0}] /C1 [{c1}] /N 1 >>")
    };
    let array = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function [{} << \
         /FunctionType 3 /Domain [0 1] /Bounds [0.3] /Encode [0 1 0 1] /Functions [{} {}] >> \
         << /FunctionType 3 /Domain [0 1] /Bounds [0.7] /Encode [0 1 1 0] /Functions [{} {}] \
         >>] >>",
        ramp("0", "1"),
        ramp("1", "0.2"),
        ramp("0.4", "0.9"),
        ramp("0", "1"),
        ramp("0.5", "0.1"),
    );
    let (_, d) = converted("function array", &|| painted(100, 20, &array, &[]));
    let sh = dict(&d, 5);
    let Some(Object::Dict(function)) = sh.get(b"Function") else {
        panic!("function array: /Function {:?}", sh.get(b"Function"));
    };
    let Some(Object::Array(pieces)) = function.get(b"Functions") else {
        panic!("function array: {function:?}");
    };
    assert_eq!(pieces.len(), 3, "function array: {function:?}");
}

/// `/Background` of a shading pattern (§8.7.4.5.1: used by a pattern fill, ignored by
/// `sh`) is converted: the area outside the axis keeps its colour (ΔE, T13); the shading
/// is direct in the pattern, so the pattern object is edited.
#[test]
fn background_in_pattern() {
    let pattern = "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords \
                   [40 0 60 0] /Background [0 0.6 0.2] /Function << /FunctionType 2 /Domain [0 \
                   1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    let make = || {
        doc(
            100,
            20,
            "/Pattern << /P0 5 0 R >>",
            b"/Pattern cs /P0 scn 0 0 100 20 re f",
            &[pattern.as_bytes().to_vec()],
        )
    };
    let (report, d) = converted("background", &make);
    assert_eq!(report.shadings, 1, "{report}");
    let pattern = dict(&d, 5);
    let Some(Object::Dict(sh)) = pattern.get(b"Shading") else {
        panic!("background: {pattern:?}");
    };
    assert!(
        matches!(sh.get(b"Background"), Some(Object::Array(b)) if b.len() == 4),
        "{sh:?}"
    );
}

/// Separation over DeviceRGB: only the space object changes, the function stays byte for
/// byte; ICCBased = P: only the name `/DeviceCMYK`.
#[test]
fn space_only() {
    let p = profile(P);
    let sep = "<< /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceRGB << /FunctionType 2 \
               /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>] /Coords [0 0 100 0] /Function \
               << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>";
    let mut d = painted(100, 20, sep, &[]);
    let before = dict(&d, 5).get(b"Function").cloned();
    let report = run(&mut d, &plan(), &Limits::default()).expect("separation");
    assert_eq!((report.shadings, report.shading_spaces), (0, 1), "{report}");
    let d = reopened(&d);
    let sh = dict(&d, 5);
    assert_eq!(sh.get(b"Function").cloned(), before, "separation function");
    let Some(Object::Array(space)) = sh.get(b"ColorSpace") else {
        panic!("separation: {sh:?}");
    };
    assert_eq!(
        space.get(2).and_then(Object::as_name),
        Some(&b"DeviceCMYK"[..])
    );
    let icc = "<< /ShadingType 2 /ColorSpace [/ICCBased 6 0 R] /Coords [0 0 100 0] /Function \
               << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.5 0 0] /N 1 >> >>";
    let mut d = painted(100, 20, icc, &[stream("/N 4", &p)]);
    let before = dict(&d, 5).get(b"Function").cloned();
    run(&mut d, &plan(), &Limits::default()).expect("ICC = P");
    let d = reopened(&d);
    let sh = dict(&d, 5);
    assert_eq!(
        name(&sh, b"ColorSpace").as_deref(),
        Some(&b"DeviceCMYK"[..])
    );
    assert_eq!(sh.get(b"Function").cloned(), before, "ICC = P function");
}

/// A type 4 mesh without `/Function` waits for steps 2.3, 2.4 (`transform.not_ready`
/// «shading»); one shading under two intents: `transform.context`; samples
/// over `Limits::memory`: `pdf.limit`. Each leaves the bytes unchanged.
#[test]
fn shading_refusals() {
    let refused = |label: &str, mut d: Document, limits: &Limits, code: &str, kind: &str| {
        let before = saved(&d);
        let error = run(&mut d, &plan(), limits).expect_err(label);
        assert_eq!(error.code, code, "{label}: {error}");
        assert!(error.message.contains(kind), "{label}: {error}");
        assert_eq!(saved(&d), before, "{label}");
    };
    // Three whole vertices and a cut fourth: broken mesh data.
    let mesh = stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 10 0 10 0 1 0 1 0 1]",
        &[
            0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255,
        ],
    );
    refused(
        "mesh without /Function, cut",
        doc(10, 10, "/Shading << /Sh0 5 0 R >>", b"/Sh0 sh", &[mesh]),
        &Limits::default(),
        "transform.not_ready",
        "mesh data",
    );
    let mut no_rounds = Limits::default();
    no_rounds.mesh_rounds = 0;
    refused(
        "mesh without /Function, no rounds",
        mesh_doc(&red_blue_mesh(4)),
        &no_rounds,
        "transform.not_ready",
        "mesh subdivision limit",
    );
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] /Function {RED_BLUE} >>"
    );
    let two = doc(
        10,
        10,
        "/Shading << /Sh0 5 0 R >>",
        b"/Sh0 sh /Perceptual ri /Sh0 sh",
        &[shading.as_bytes().to_vec()],
    );
    refused(
        "two intents",
        two,
        &Limits::default(),
        "transform.context",
        "shading in different contexts",
    );
    let mut small = Limits::default();
    small.memory = 4096;
    refused(
        "memory",
        painted(10, 10, &shading, &[]),
        &small,
        "pdf.limit",
        "memory",
    );
    // Function size limits (`ifpdf_color::Limits::function_bytes`): a type 4 program longer
    // than the limit, and a type 0 table whose /Size × outputs × /BitsPerSample bits
    // (2³¹ × 3 × 32) exceed the default limit.
    let program = format!("{{ {} dup dup }}", "0 pop ".repeat(20));
    let mut short = Limits::default();
    short.color.function_bytes = 64;
    assert!(program.len() > short.color.function_bytes);
    let calc = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
        program.as_bytes(),
    );
    let by_ref = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 10 0] /Function 6 0 R >>";
    refused(
        "program length",
        painted(10, 10, by_ref, &[calc]),
        &short,
        "pdf.limit",
        "function_bytes",
    );
    let table = stream(
        "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [2147483647] \
         /BitsPerSample 32",
        &[],
    );
    refused(
        "sample count",
        painted(10, 10, by_ref, &[table]),
        &Limits::default(),
        "pdf.limit",
        "function_bytes",
    );
}

/// Type 1 (step 2.2): one 2-input type 0 of 512 × 512 nodes (T13, `GRID`) over the former
/// `/Domain`; the sharp diagonal synthetic of step 0.3 (`sharpd`, red → blue over 0.02 of the
/// diagonal) and a function over `[0 2 0 1]`: ΔE (T13) against the source render.
#[test]
fn type1_grid() {
    let sharpd = b"{ add 1 sub 50 mul 0.5 add dup 0 lt { pop 0 } if dup 1 gt { pop 1 } if dup 1 \
                   exch sub 0 exch }";
    let wide = b"{ exch 0.5 mul exch 2 copy mul 3 1 roll }";
    let cases: [(&str, &str, &str, &[u8]); 2] = [
        ("sharpd", "[0 1 0 1]", "[100 0 0 100 0 0]", sharpd),
        ("domain 0 2", "[0 2 0 1]", "[50 0 0 100 0 0]", wide),
    ];
    for (label, domain, matrix, program) in cases {
        let function = stream(
            &format!("/FunctionType 4 /Domain {domain} /Range [0 1 0 1 0 1]"),
            program,
        );
        let shading = format!(
            "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain {domain} /Matrix {matrix} \
             /Function 6 0 R >>"
        );
        let make = || painted(100, 100, &shading, std::slice::from_ref(&function));
        let (report, d) = converted(label, &make);
        assert_eq!(report.shadings, 1, "{label}: {report}");
        let sh = dict(&d, 5);
        assert_eq!(
            name(&sh, b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        let Some(Object::Ref(f)) = sh.get(b"Function") else {
            panic!("{label}: /Function {:?}", sh.get(b"Function"));
        };
        let function = dict(&d, f.num);
        assert_eq!(
            function.get(b"Size"),
            Some(&Object::Array(vec![Object::Int(512), Object::Int(512)])),
            "{label}"
        );
        let Some(Object::Array(written)) = function.get(b"Domain") else {
            panic!("{label}: {function:?}");
        };
        let source: Vec<i64> = domain
            .trim_matches(['[', ']'])
            .split(' ')
            .map(|v| v.parse().expect("domain"))
            .collect();
        let written: Vec<i64> = written.iter().filter_map(Object::as_int).collect();
        assert_eq!(written, source, "{label}");
    }
}

/// Gray and RGB targets (all three models, decision 2): a constant shading writes, at every
/// node, the sample the renderer reads as the value the vector path writes for the same
/// colour (`quant::unit` of both). A type 4 mesh with a parametric `/Function` keeps its
/// data; its function is converted (ΔE, T13, on the CMYK target).
#[test]
fn models_and_mesh_function() {
    use ifpdf_transform::Model;
    let cases = [
        (Model::Gray, "/DeviceRGB", "1 0.4 0", "rg", 1usize),
        (Model::Rgb, "/DeviceCMYK", "0.2 0.9 0 0.1", "k", 3),
    ];
    for (model, space, color, op, n) in cases {
        let sources = Sources::new(profile(GREY), profile(SRGB), profile(P));
        let destination = if model == Model::Gray { GREY } else { SRGB };
        let mut target = ColorTarget::new(profile(destination), sources);
        target.model = model;
        let mut plan = Plan::default();
        plan.colors = Some(target);
        let shading = format!(
            "<< /ShadingType 2 /ColorSpace {space} /Coords [0 0 10 0] /Function << \
             /FunctionType 2 /Domain [0 1] /C0 [{color}] /C1 [{color}] /N 1 >> >>"
        );
        let content = format!("{color} {op} 0 0 1 1 re f /Sh0 sh");
        let mut d = doc(
            10,
            10,
            "/Shading << /Sh0 5 0 R >>",
            content.as_bytes(),
            &[shading.into_bytes()],
        );
        run(&mut d, &plan, &Limits::default()).unwrap_or_else(|e| panic!("{model:?}: {e}"));
        let d = reopened(&d);
        let decoded = |num: u32| -> Vec<u8> {
            let value = d
                .value(ObjId { num, r#gen: 0 })
                .expect("value")
                .expect("object");
            let stream = value.stream().expect("stream");
            let mut out = Vec::new();
            let mut work = ifpdf_model::filter::Work::new(1 << 30);
            d.decode(stream, 1 << 30, &mut work, |b| out.extend_from_slice(b))
                .expect("decode");
            out
        };
        let text = String::from_utf8(decoded(4)).expect("content");
        let tokens: Vec<&str> = text.split_ascii_whitespace().collect();
        let at = tokens
            .iter()
            .position(|t| *t == "g" || *t == "rg")
            .unwrap_or_else(|| panic!("{model:?}: {text}"));
        let vector: Vec<f32> = tokens[at - n..at]
            .iter()
            .map(|t| t.parse().expect("number"))
            .collect();
        let sh = dict(&d, 5);
        let Some(Object::Ref(f)) = sh.get(b"Function") else {
            panic!("{model:?}: {sh:?}");
        };
        let samples = decoded(f.num);
        assert_eq!(samples.len(), 1024 * n * 2, "{model:?}");
        for node in samples.chunks(n * 2) {
            for (k, pair) in node.chunks(2).enumerate() {
                let s = u16::from_be_bytes([pair[0], pair[1]]);
                assert_eq!(
                    ifpdf_color::quant::unit(f32::from(s) / 65535.0),
                    ifpdf_color::quant::unit(vector[k]),
                    "{model:?} component {k}"
                );
            }
        }
    }
    // Type 4 with `/Function`: vertices (flag, x, y, t) at 8 bits, two triangles.
    let mesh = stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 100 0 100 0 1] /Function << /FunctionType 2 /Domain [0 1] \
         /C0 [1 0 0] /C1 [0 0 1] /N 1 >>",
        &[0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255, 1, 255, 255, 255],
    );
    let make = || {
        doc(
            100,
            100,
            "/Shading << /Sh0 5 0 R >>",
            b"/Sh0 sh",
            std::slice::from_ref(&mesh),
        )
    };
    let source = make();
    let (report, d) = converted("mesh with /Function", &make);
    assert_eq!(report.shadings, 1, "{report}");
    let data = |doc: &Document| -> Vec<u8> {
        let value = doc
            .value(ObjId { num: 5, r#gen: 0 })
            .expect("value")
            .expect("object");
        let mut out = Vec::new();
        let mut work = ifpdf_model::filter::Work::new(1 << 30);
        doc.decode(value.stream().expect("stream"), 1 << 30, &mut work, |b| {
            out.extend_from_slice(b)
        })
        .expect("decode");
        out
    };
    assert_eq!(data(&d), data(&source), "mesh data kept");
}

/// Decoded data of stream `num`.
fn decoded(doc: &Document, num: u32) -> Vec<u8> {
    let value = doc
        .value(ObjId { num, r#gen: 0 })
        .expect("value")
        .expect("object");
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 30);
    doc.decode(value.stream().expect("stream"), 1 << 30, &mut work, |b| {
        out.extend_from_slice(b)
    })
    .expect("decode");
    out
}

/// Red → blue over a 100 × 100 page in DeviceRGB, 8-bit coordinates (`/Decode [0 100 0
/// 100]`), components and flags. Type 4: two triangles (flags 0, 0, 0, 1); type 5: a 2 × 2
/// lattice; type 6: one patch with straight edges; type 7: the same with inner points
/// pulled off the bilinear places. Red at x = 0, blue at x = 100.
fn red_blue_mesh(kind: u8) -> Vec<u8> {
    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    let vertex = |flag: Option<u8>, x: u8, y: u8, c: [u8; 3]| -> Vec<u8> {
        flag.into_iter().chain([x, y]).chain(c).collect()
    };
    let (data, extra): (Vec<u8>, &str) = match kind {
        4 => (
            [
                vertex(Some(0), 0, 0, RED),
                vertex(Some(0), 255, 0, BLUE),
                vertex(Some(0), 0, 255, RED),
                vertex(Some(1), 255, 255, BLUE),
            ]
            .concat(),
            "/BitsPerFlag 8",
        ),
        5 => (
            [
                vertex(None, 0, 0, RED),
                vertex(None, 255, 0, BLUE),
                vertex(None, 0, 255, RED),
                vertex(None, 255, 255, BLUE),
            ]
            .concat(),
            "/VerticesPerRow 2",
        ),
        _ => {
            // Stream order p00 p01 p02 p03 p13 p23 p33 p32 p31 p30 p20 p10 (p11 p12 p22
            // p21), colours c00 c03 c33 c30 (§8.7.4.5.8).
            let mut points: Vec<u8> = vec![
                0, 0, 0, 85, 0, 170, 0, 255, 85, 255, 170, 255, 255, 255, 255, 170, 255, 85, 255,
                0, 170, 0, 85, 0,
            ];
            if kind == 7 {
                points.extend([100, 60, 60, 190, 200, 200, 190, 60]);
            }
            (
                [
                    vec![0],
                    points,
                    RED.to_vec(),
                    RED.to_vec(),
                    BLUE.to_vec(),
                    BLUE.to_vec(),
                ]
                .concat(),
                "/BitsPerFlag 8",
            )
        }
    };
    let dict = format!(
        "/ShadingType {kind} /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         {extra} /Decode [0 100 0 100 0 1 0 1 0 1]"
    );
    stream(&dict, &data)
}

/// Mesh stream `shading` as `5 0 R` painted by `sh` over a 100 × 100 page.
fn mesh_doc(shading: &[u8]) -> Document {
    doc(
        100,
        100,
        "/Shading << /Sh0 5 0 R >>",
        b"/Sh0 sh",
        &[shading.to_vec()],
    )
}

/// Meshes without `/Function` (steps 2.3, 2.4, T8): red → blue as a type 4 pair of
/// triangles, a type 5 lattice, a type 6 and a type 7 patch: ΔE (T13) against the source
/// render; the split count reported agrees with the written cells (each split adds three
/// cells); DeviceCMYK at 16 bits with `/Decode [0 1 …]`, coordinates as before.
#[test]
fn meshes() {
    // Bytes of a written cell: type 4, three vertices (flag, x, y, 4 × 16 bits); type 5,
    // a vertex (x, y, 4 × 16 bits); types 6 and 7, flag, 12 or 16 points, 4 colours.
    let cases: [(u8, usize, usize); 4] = [(4, 2, 33), (5, 2, 10), (6, 1, 57), (7, 1, 65)];
    for (kind, cells_in, cell_bytes) in cases {
        let label = format!("type {kind}");
        let shading = red_blue_mesh(kind);
        let make = || mesh_doc(&shading);
        let (report, d) = converted(&label, &make);
        assert_eq!(report.shadings, 1, "{label}: {report}");
        assert!(report.mesh_splits > 0, "{label}: no split");
        let sh = dict(&d, 5);
        assert_eq!(
            name(&sh, b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        assert_eq!(int(&sh, b"BitsPerComponent"), Some(16), "{label}");
        assert_eq!(int(&sh, b"BitsPerCoordinate"), Some(8), "{label}");
        let decode: Vec<i64> = match sh.get(b"Decode") {
            Some(Object::Array(items)) => items.iter().filter_map(Object::as_int).collect(),
            other => panic!("{label}: /Decode {other:?}"),
        };
        assert_eq!(decode, [0, 100, 0, 100, 0, 1, 0, 1, 0, 1, 0, 1], "{label}");
        let data = decoded(&d, 5);
        let cells_out = if kind == 5 {
            let k = int(&sh, b"VerticesPerRow").expect("VerticesPerRow") as usize;
            assert_eq!(data.len(), k * k * cell_bytes, "{label}: square lattice");
            2 * (k - 1) * (k - 1)
        } else {
            assert_eq!(data.len() % cell_bytes, 0, "{label}");
            data.len() / cell_bytes
        };
        assert_eq!(cells_out, cells_in + 3 * report.mesh_splits, "{label}");
        if kind == 4 {
            assert!(
                data.chunks(11).all(|v| v[0] == 0),
                "{label}: split triangles start anew"
            );
        }
    }
}

/// A mesh needing no split keeps its cells and flags: a type 4 pair of triangles (flags
/// 0, 0, 0, 1) in one colour.
#[test]
fn mesh_kept() {
    let flat: Vec<u8> = [[0u8, 0, 0], [0, 255, 0], [0, 0, 255], [1, 255, 255]]
        .iter()
        .flat_map(|v| v.iter().copied().chain([200, 120, 40]))
        .collect();
    let shading = stream(
        "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
         /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1]",
        &flat,
    );
    let make = || mesh_doc(&shading);
    let (report, d) = converted("one colour", &make);
    assert_eq!((report.shadings, report.mesh_splits), (1, 0), "{report}");
    let data = decoded(&d, 5);
    assert_eq!(data.len(), 4 * 11);
    let flags: Vec<u8> = data.chunks(11).map(|v| v[0]).collect();
    assert_eq!(flags, [0, 0, 0, 1]);
}

/// A type 5 row the data cannot hold is refused before it is allocated: of 2⁶³ − 1
/// vertices, of 10¹², and of one more than the four in the data.
#[test]
fn lattice_row_longer_than_data() {
    for per_row in [i64::MAX, 1_000_000_000_000, 5] {
        let shading = stream(
            &format!(
                "/ShadingType 5 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /VerticesPerRow {per_row} /Decode [0 100 0 100 0 1 0 1 0 1]"
            ),
            &[0; 4 * 5],
        );
        let mut d = mesh_doc(&shading);
        let before = saved(&d);
        let error = run(&mut d, &plan(), &Limits::default()).expect_err("refused");
        assert_eq!(error.code, "transform.not_ready", "{per_row}: {error}");
        assert!(error.message.contains("mesh data"), "{per_row}: {error}");
        assert_eq!(saved(&d), before, "{per_row}");
    }
}

/// A pattern whose `/Shading` is a reference (`6 0 R`), drawn by a pattern fill and by the
/// pattern of a direct pattern dictionary in the resources: the shading object itself is
/// converted (ΔE, T13), each pattern dictionary byte for byte.
#[test]
fn pattern_shading_by_reference() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {RED_BLUE} >>"
    );
    let cases = [
        ("indirect pattern", "/Pattern << /P0 5 0 R >>"),
        (
            "direct pattern",
            "/Pattern << /P0 << /PatternType 2 /Shading 6 0 R >> >>",
        ),
    ];
    for (label, resources) in cases {
        let make = || {
            doc(
                100,
                20,
                resources,
                b"/Pattern cs /P0 scn 0 0 100 20 re f",
                &[
                    b"<< /PatternType 2 /Shading 6 0 R >>".to_vec(),
                    shading.as_bytes().to_vec(),
                ],
            )
        };
        let source = make();
        let (report, d) = converted(label, &make);
        assert_eq!(report.shadings, 1, "{label}: {report}");
        assert_eq!(dict(&d, 5), dict(&source, 5), "{label}: pattern kept");
        assert_eq!(
            name(&dict(&d, 6), b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
    }
}

/// Direct dictionary at `path` from object `num`.
fn at(doc: &Document, num: u32, path: &[&[u8]]) -> Dict {
    let mut found = dict(doc, num);
    for key in path {
        found = found
            .get(key)
            .and_then(Object::as_dict)
            .cloned()
            .unwrap_or_else(|| panic!("no {:?}", String::from_utf8_lossy(key)));
    }
    found
}

/// A shading written directly in a resource dictionary (step 2.1): a `/Shading` entry
/// painted by `sh`, a `/Pattern` entry holding its shading directly, and an entry of an
/// indirect `/Shading` dictionary beside an unpainted one. The painted entry is converted
/// (ΔE, T13) in place; the unpainted entry stays as it was.
#[test]
fn direct_resource_entries() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {RED_BLUE} >>"
    );
    let other = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 50 0] /Function {RED_BLUE} >>"
    );
    let fill: &[u8] = b"/Pattern cs /P0 scn 0 0 100 20 re f";
    type Case<'a> = (&'a str, String, &'a [u8], Vec<Vec<u8>>, u32, &'a [&'a [u8]]);
    let cases: [Case<'_>; 3] = [
        (
            "shading entry",
            format!("/Shading << /Sh0 {shading} >>"),
            b"/Sh0 sh",
            Vec::new(),
            3,
            &[b"Resources", b"Shading", b"Sh0"],
        ),
        (
            "pattern entry",
            format!("/Pattern << /P0 << /PatternType 2 /Shading {shading} >> >>"),
            fill,
            Vec::new(),
            3,
            &[b"Resources", b"Pattern", b"P0", b"Shading"],
        ),
        (
            "indirect /Shading",
            "/Shading 5 0 R".to_owned(),
            b"/Sh0 sh",
            vec![format!("<< /Sh0 {shading} /Sh1 {other} >>").into_bytes()],
            5,
            &[b"Sh0"],
        ),
    ];
    for (label, resources, content, rest, num, path) in cases {
        let make = || doc(100, 20, &resources, content, &rest);
        let source = make();
        let (report, d) = converted(label, &make);
        assert_eq!(report.shadings, 1, "{label}: {report}");
        assert_eq!(
            name(&at(&d, num, path), b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        if num == 5 {
            assert_eq!(at(&d, 5, &[b"Sh1"]), at(&source, 5, &[b"Sh1"]), "{label}");
        }
    }
}

/// A pattern shading inside a soft mask (masks keep their originals byte for byte): the
/// mask group, its pattern and its RGB shading stay as they were, while the RGB shading the
/// page paints under that mask converts (ΔE, T13).
#[test]
fn soft_mask_shading_untouched() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {RED_BLUE} >>"
    );
    let ramp = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function \
                << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >>";
    let make = || {
        doc(
            100,
            20,
            "/Shading << /Sh0 5 0 R >> /ExtGState << /G0 << /Type /ExtGState /SMask \
             << /S /Luminosity /G 6 0 R >> >> >>",
            b"q /G0 gs /Sh0 sh Q",
            &[
                shading.as_bytes().to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 20] /Group << /S \
                     /Transparency /CS /DeviceRGB >> /Resources << /Pattern << /P1 7 0 R >> >>",
                    b"/Pattern cs /P1 scn 0 0 100 20 re f",
                ),
                b"<< /PatternType 2 /Shading 8 0 R >>".to_vec(),
                ramp.as_bytes().to_vec(),
            ],
        )
    };
    let source = make();
    let (report, d) = converted("soft mask", &make);
    assert_eq!(report.shadings, 1, "{report}");
    assert_eq!(
        name(&dict(&d, 5), b"ColorSpace").as_deref(),
        Some(&b"DeviceCMYK"[..])
    );
    for num in [6, 7, 8] {
        assert_eq!(dict(&d, num), dict(&source, num), "object {num} kept");
    }
    assert_eq!(decoded(&d, 6), decoded(&source, 6), "mask content kept");
}

/// Brief «Checks», shadings: «a profile linear in CMYK: ±1». P is
/// `tests/data/s152_cmyk_linear.icc` (A2B0 and B2A0 inverse affine maps, K = 0 out), the source
/// an `ICCBased` copy of it with other bytes, so the conversion is the identity on CMY with K =
/// 0 and the written pieces must reproduce the source function: plates ±1 at 8 bits against the
/// source render over the whole field, for a type 2 with a nonlinear (N = 2) function, a type 3
/// and a stitched hard stop.
#[test]
fn cmyk_linear_profile() {
    let linear = profile("ifpdf-transform/tests/data/s152_cmyk_linear.icc");
    let mut copy = linear.to_vec();
    copy[0x50..0x54].copy_from_slice(b"test");
    let sources = Sources::new(profile(GREY), profile(SRGB), linear.clone());
    let mut target = ColorTarget::new(linear, sources);
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    let icc = stream("/N 4", &copy);
    let curve = "<< /FunctionType 2 /Domain [0 1] /C0 [0.1 0.9 0.2 0] /C1 [0.8 0.1 0.6 0] /N 2 >>";
    let stop = "<< /FunctionType 3 /Domain [0 1] /Bounds [0.4] /Encode [0 1 0 1] /Functions [\
                << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.5 0.2 0.9 0] /N 1 >> \
                << /FunctionType 2 /Domain [0 1] /C0 [1 0.7 0 0] /C1 [0.3 1 0.1 0] /N 1 >>] >>";
    let cases = [
        (
            "axial",
            format!(
                "<< /ShadingType 2 /ColorSpace [/ICCBased 6 0 R] /Coords [0 0 100 0] /Function {curve} /Extend [true true] >>"
            ),
        ),
        (
            "radial",
            format!(
                "<< /ShadingType 3 /ColorSpace [/ICCBased 6 0 R] /Coords [50 10 0 50 10 60] /Function {curve} /Extend [true true] >>"
            ),
        ),
        (
            "hard stop",
            format!(
                "<< /ShadingType 2 /ColorSpace [/ICCBased 6 0 R] /Coords [0 0 100 0] /Function {stop} /Extend [true true] >>"
            ),
        ),
    ];
    for (label, shading) in &cases {
        let make = || painted(100, 20, shading, std::slice::from_ref(&icc));
        let mut after = make();
        let report =
            run(&mut after, &plan, &Limits::default()).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(report.shadings, 1, "{label}: {report}");
        let after = reopened(&after);
        assert_eq!(
            name(&dict(&after, 5), b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        let a = pixels(&make(), &plan);
        let b = pixels(&after, &plan);
        assert_eq!(a.len(), b.len(), "{label}");
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            for c in 0..4 {
                assert!(
                    x[c].abs_diff(y[c]) <= 257,
                    "{label} pixel {i} plate {c}: {} vs {}",
                    x[c] / 257,
                    y[c] / 257
                );
            }
        }
    }
}

/// The type 1 grid evaluates the colour function at 512 × 512 nodes, so nodes × the
/// function's cost counts against `Limits::work` before the sampling starts. The same
/// shading passes a work limit with a short program and exceeds it with a program 2,000
/// operators longer: `pdf.limit`, the document bytes unchanged.
///
#[test]
fn shading_sampling_is_charged() {
    let make = |extra: usize| {
        let program = format!("{{ 2 copy mul {}}}", "1 pop ".repeat(extra));
        let function = stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            program.as_bytes(),
        );
        painted(
            100,
            100,
            "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] \
             /Matrix [100 0 0 100 0 0] /Function 6 0 R >>",
            &[function],
        )
    };
    let mut limits = Limits::default();
    limits.work = 8_000_000;
    let mut short = make(0);
    run(&mut short, &plan(), &limits).expect("short program");
    let mut long = make(1_000);
    let before = saved(&long);
    let error = run(&mut long, &plan(), &limits).expect_err("long program");
    assert_eq!(error.code, ifpdf_transform::code::LIMIT, "{error}");
    assert_eq!(saved(&long), before);
}

/// The nodes of all shadings of a document share `function_ops` of the colour limits, in the units
/// of the cost of a function. One type 1 grid of a cheap function is 2^18 nodes of about 100 units,
/// so it passes 40 million and two are `pdf.limit`, the document bytes unchanged.
#[test]
fn shadings_share_the_function_limit() {
    let make = |more: bool| {
        let shading = "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] \
                       /Matrix [100 0 0 100 0 0] /Function 5 0 R >>";
        doc(
            100,
            100,
            &format!(
                "/Shading << /Sh0 {shading} {} >>",
                if more {
                    format!("/Sh1 {shading}")
                } else {
                    String::new()
                }
            ),
            if more { b"/Sh0 sh /Sh1 sh" } else { b"/Sh0 sh" },
            &[stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
                b"{ 2 copy mul }",
            )],
        )
    };
    let mut limits = Limits::default();
    limits.color.function_ops = 40_000_000;
    run(&mut make(false), &plan(), &limits).expect("one shading");
    let mut two = make(true);
    let before = saved(&two);
    let error = run(&mut two, &plan(), &limits).expect_err("two shadings");
    assert_eq!(error.code, ifpdf_transform::code::LIMIT, "{error}");
    assert_eq!(saved(&two), before);
}

/// The nodes of an `/Order 3` table whose `/Decode` is wider than its `/Range` are checked once, at
/// the first evaluation, so a shading pays the check once and not for each of its 2^18 nodes. A
/// node costs 256 units and 64 for its colour, 84 million for the grid; the check of 60 by 60
/// nodes, 54,000, would be 14,000 million if every node paid it.
#[test]
fn cubic_node_check_is_charged_once() {
    let mut doc = doc(
        100,
        100,
        "/Shading << /Sh0 << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] \
         /Matrix [100 0 0 100 0 0] /Function 5 0 R >> >>",
        b"/Sh0 sh",
        &[stream(
            "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Decode [0 2 0 2 0 2] \
             /Size [60 60] /BitsPerSample 8 /Order 3",
            &[64; 60 * 60 * 3],
        )],
    );
    let mut limits = Limits::default();
    limits.color.function_ops = 100_000_000;
    run(&mut doc, &plan(), &limits).expect("the check is paid once");
}

/// A direct entry of an indirect `/Shading` subdictionary is one place whichever resource
/// dictionary names the subdictionary. The page and a form name object 5 as `/Shading`:
/// painted in one context by both, `/Sh0` is one shading converted once; painted with
/// another rendering intent in the form, the two contexts meet at the entry
/// (`transform.context`), the document bytes unchanged. The same entry named `/Pattern` by
/// the form and `/Shading` by the page (two edits of one place) refuses alike.
///
#[test]
fn shared_subdictionary_is_one_place() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {RED_BLUE} >>"
    );
    let make = |form: &'static [u8], form_resources: &str, entries: String| {
        doc(
            100,
            20,
            "/Shading 5 0 R /XObject << /F 6 0 R >>",
            b"/Sh0 sh /F Do",
            &[
                entries.into_bytes(),
                stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 20] /Resources \
                         << {form_resources} >>"
                    ),
                    form,
                ),
            ],
        )
    };
    let plain = format!("<< /Sh0 {shading} >>");
    let (report, d) = converted("one context", &|| {
        make(b"/Sh0 sh", "/Shading 5 0 R", plain.clone())
    });
    assert_eq!(report.shadings, 1, "{report}");
    assert_eq!(
        name(&at(&d, 5, &[b"Sh0"]), b"ColorSpace").as_deref(),
        Some(&b"DeviceCMYK"[..])
    );
    let both = format!(
        "<< /Sh0 << /PatternType 2 /Shading {shading} /ShadingType 2 /ColorSpace /DeviceRGB \
         /Coords [0 0 100 0] /Function {RED_BLUE} >> >>"
    );
    let cases = [
        (
            "two intents",
            make(b"/Perceptual ri /Sh0 sh", "/Shading 5 0 R", plain.clone()),
        ),
        (
            "pattern and shading",
            make(
                b"/Pattern cs /Sh0 scn 0 0 100 20 re f",
                "/Pattern 5 0 R",
                both,
            ),
        ),
    ];
    for (label, mut d) in cases {
        let before = saved(&d);
        let error = run(&mut d, &plan(), &Limits::default()).expect_err(label);
        assert_eq!(
            error.code,
            ifpdf_transform::code::CONTEXT,
            "{label}: {error}"
        );
        assert_eq!(saved(&d), before, "{label}");
    }
}

/// The compare counts against `Limits::work`: the same 200 paints of `/Sh0` pass a work
/// limit beside no other entry and exceed it beside 2 000 unpainted direct entries
/// (`pdf.limit`, the document bytes unchanged).
///
///
#[test]
fn direct_entry_scan_is_charged() {
    let make = |others: u32| {
        let mut entries = format!(
            "/Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function \
             {RED_BLUE} >>"
        );
        for i in 0..others {
            entries.push_str(&format!(
                " /U{i} << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 {} 0] /Function \
                 {RED_BLUE} >>",
                i + 1
            ));
        }
        doc(
            100,
            20,
            &format!("/Shading << {entries} >>"),
            "/Sh0 sh ".repeat(200).as_bytes(),
            &[],
        )
    };
    let mut limits = Limits::default();
    limits.work = 1_000_000;
    let mut alone = make(0);
    let report = run(&mut alone, &plan(), &limits).expect("no other entry");
    assert_eq!(report.shadings, 1, "{report}");
    let mut crowded = make(2_000);
    let before = saved(&crowded);
    let error = run(&mut crowded, &plan(), &limits).expect_err("2 000 other entries");
    assert_eq!(error.code, ifpdf_transform::code::LIMIT, "{error}");
    assert_eq!(saved(&crowded), before);
}

/// The cells of a mesh count at their size in memory, which is many times that of the data read and
/// of the data written, and so do both generations of a split. Every row is converted with the
/// default memory.
#[test]
fn mesh_cells_count_against_memory() {
    let outcome = |shading: &[u8], memory: Option<usize>| {
        let mut limits = Limits::default();
        limits.memory = memory.unwrap_or(limits.memory);
        let report = run(&mut mesh_doc(shading), &plan(), &limits);
        report.map(|report| report.mesh_splits).map_err(|e| e.code)
    };
    let refused = Err(ifpdf_transform::code::LIMIT.to_string());
    let mut rows = Vec::new();
    for kind in [4, 5, 6] {
        let dict = format!(
            "/ShadingType {kind} /ColorSpace /DeviceRGB /BitsPerCoordinate 1 /BitsPerComponent 1 \
             /BitsPerFlag 2 /VerticesPerRow 2 /Decode [0 1 0 1 0 1 0 1 0 1]"
        );
        let cells = stream(&dict, &vec![0; 129_030]);
        assert_eq!(outcome(&cells, None), Ok(0), "type {kind}");
        rows.push((kind, outcome(&cells, Some(2 << 20))));
    }
    // 400 triangles. Each split makes four of one, so the splits tell how many there were before
    // the last one. A written triangle is three vertices of a flag, two coordinates and 4 x 16 bits.
    let two = red_blue_mesh(4);
    let start = two.windows(7).position(|w| w == b"stream\n").expect("data") + 7;
    let data = two[start..start + 24].repeat(200);
    let dict = "/ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 \
                /BitsPerFlag 8 /Decode [0 100 0 100 0 1 0 1 0 1]";
    let mesh = stream(dict, &data);
    let splits = outcome(&mesh, None).expect("split");
    let (mut last, mut all) = (400, 400);
    while all < splits {
        last *= 4;
        all += last;
    }
    assert_eq!(all, splits);
    let written = 4 * last * 3 * 11;
    rows.push((0, outcome(&mesh, Some(written + written / 2))));
    assert!(rows.iter().all(|(_, made)| *made == refused), "{rows:?}");
}

/// The dictionaries that the conversion copies count: patterns with a heavy key.
#[test]
fn shading_dictionaries_count_against_memory() {
    const COUNT: usize = 100;
    let heavy = "0 ".repeat(10_000);
    let patterns: Vec<Vec<u8>> = (0..COUNT)
        .map(|_| {
            format!(
                "<< /PatternType 2 /Own [{heavy}] /Shading << /ShadingType 2 /ColorSpace /DeviceRGB \
                 /Coords [0 0 9 0] /Function {RED_BLUE} >> >>"
            )
            .into_bytes()
        })
        .collect();
    let names: String = (0..COUNT)
        .map(|i| format!("/P{i} {} 0 R ", 5 + i))
        .collect();
    let content: String = (0..COUNT)
        .map(|i| format!("/Pattern cs /P{i} scn 0 0 1 1 re f "))
        .collect();
    let outcome = |memory: usize| {
        let resources = format!("/Pattern << {names}>>");
        let mut doc = doc(9, 9, &resources, content.as_bytes(), &patterns);
        let mut limits = Limits::default();
        limits.memory = memory;
        let report = run(&mut doc, &plan(), &limits);
        report.map(|report| report.shadings).map_err(|e| e.code)
    };
    assert_eq!(outcome(Limits::default().memory), Ok(COUNT));
    assert_eq!(
        outcome(4 << 20),
        Err(ifpdf_transform::code::LIMIT.to_string())
    );
}

/// The bounds of a stitching function inside another are jumps of the whole function (ISO 32000-2,
/// 7.10.4): each is a bound of what is written, once, with its two colours beside it.
#[test]
fn bounds_of_nested_functions() {
    let flat = |c: &str| format!("<< /FunctionType 2 /Domain [0 1] /C0 [{c}] /C1 [{c}] /N 1 >>");
    let stitch = |domain: &str, bounds: &str, encode: &str, parts: &str| {
        format!(
            "<< /FunctionType 3 /Domain [{domain}] /Bounds [{bounds}] /Encode [{encode}] \
             /Functions [{parts}] >>"
        )
    };
    // One output that jumps from 1 to 0 at `inner`; `turned`: from 0 to 1.
    let jump = |inner: &str, turned: bool| {
        let (a, b) = if turned { ("0", "1") } else { ("1", "0") };
        stitch("0 1", inner, "0 1 0 1", &format!("{} {}", flat(a), flat(b)))
    };
    let shading = |domain: &str, function: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Domain [{domain}] \
             /Function {function} >>"
        )
    };
    let number = |v: &Object| match v {
        Object::Int(v) => *v as f32,
        Object::Real(v) => v.value() as f32,
        other => panic!("{other:?}"),
    };
    // The bounds written, and of each piece whether it has one colour alone.
    let written = |name: &str, shading: &str| -> (Vec<f32>, Vec<bool>) {
        let mut doc = painted(100, 20, shading, &[]);
        run(&mut doc, &plan(), &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let Some(Object::Dict(function)) = dict(&doc, 5).get(b"Function").cloned() else {
            panic!("{name}: no function");
        };
        let list = |key: &[u8]| match function.get(key) {
            Some(Object::Array(items)) => items.to_vec(),
            other => panic!("{name}: {other:?}"),
        };
        let parts = list(b"Functions");
        let pieces = parts.iter().map(|piece| {
            let num = piece.as_ref_id().expect("a stream").num;
            let data = decoded(&doc, num);
            let size = 4 * int(&dict(&doc, num), b"BitsPerSample").expect("bits") as usize / 8;
            data.chunks(size)
                .all(|sample| Some(sample) == data.get(..size))
        });
        let pieces = pieces.collect();
        (list(b"Bounds").iter().map(number).collect(), pieces)
    };
    // The jump of the second stands at 0.2 + 0.5 · 0.2.
    let second = format!("{} {} {}", flat("1"), jump("0.5", false), flat("0"));
    let second = stitch("0 1", "0.2 0.4", "0 1 0 1 0 1", &second);
    for (name, first) in [
        ("forward", stitch("0 1", "", "0 1", &jump("0.3", false))),
        ("backwards", stitch("0 1", "", "1 0", &jump("0.7", true))),
    ] {
        let found = written(
            name,
            &shading("0 1", &format!("[{first} {second} {}]", flat("0"))),
        );
        assert_eq!(found, (vec![0.2, 0.3, 0.4], vec![true; 4]), "{name}");
    }
    // A bound that falls on the end of the domain is none.
    let end = format!("{} {}", flat("1 0 0"), {
        let parts = format!("{} {}", flat("0 1 0"), flat("0 0 1"));
        stitch("0 1", "0.5", "0 1 0 1", &parts)
    });
    let end = stitch("0 0.3", "0.1", "0 1 0 0.5", &end);
    assert_eq!(written("end", &shading("0 0.3", &end)).0, [0.1]);

    // Each of six levels names the next ten times.
    let chain = |bounds: &str, encode: &str| {
        let mut levels: Vec<Vec<u8>> = (7..13)
            .map(|next| {
                let parts = format!("{next} 0 R ").repeat(10);
                stitch("0 1", bounds, &encode.repeat(10), &parts).into_bytes()
            })
            .collect();
        let parts = format!("{} {}", flat("1 0 0"), flat("0 0 1"));
        levels.push(stitch("0 1", "0.5", "0 1 0 1", &parts).into_bytes());
        levels
    };
    let limited = |levels: &[Vec<u8>]| {
        let mut doc = painted(100, 20, &shading("0 1", "6 0 R"), levels);
        let mut limits = Limits::default();
        limits.work = 100_000;
        let code = |error: ifpdf_transform::Error| error.code.to_string();
        run(&mut doc, &plan(), &limits).map(|_| ()).map_err(code)
    };
    let limit = Err(ifpdf_transform::code::LIMIT.to_string());
    // The bounds of a level are one number in `f32`, so ten to the power of six visits find few.
    let close: String = (1..10).map(|i| format!("0.500000000{i} ")).collect();
    assert_eq!(
        limited(&chain(&close, "0 1 ")),
        limit.clone(),
        "ten times six"
    );
    // Nine of the ten intervals of a level lie outside what enters it: nothing is gone through for them.
    let apart: String = (1..10).map(|i| format!("0.{i} ")).collect();
    assert_eq!(
        limited(&chain(&apart, "0 0.05 ")),
        Ok(()),
        "empty intervals"
    );

    // Each visit of one function counts all its numbers.
    let many = |length: usize| {
        let bounds: String = (1..length)
            .map(|i| format!("{} ", i as f64 / 1e4))
            .collect();
        let parts = format!("{} ", flat("1 0 0")).repeat(length);
        let long = stitch("0 1", &bounds, &"0 1 ".repeat(length), &parts);
        let outer = stitch(
            "0 1",
            &apart,
            &"0.00001 0.00002 ".repeat(10),
            &"7 0 R ".repeat(10),
        );
        vec![outer.into_bytes(), long.into_bytes()]
    };
    assert_eq!(limited(&many(10)), Ok(()), "a short function");
    assert_eq!(limited(&many(10_000)), limit, "a long function");
}
