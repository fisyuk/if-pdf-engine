//! `BlackPaint` — the class (T7), thresholds (T8), the write (T9), the edit and return of colour
//! (T10), non-interference, context.
//!
//!
use std::sync::Arc;

use ifpdf_color::Profiles;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{BlackPaint, ColorTarget, Limits, Plan, Sources, code, run};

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

/// A CMYK profile ≠ P: ISOcoated with another intent in the header (v2, no ID — comparison by
/// bytes).
fn other_cmyk() -> Arc<[u8]> {
    let mut bytes = coated().to_vec();
    bytes[67] ^= 1;
    bytes.into()
}

fn black(text: bool, vector: bool, l: f64, c: f64) -> BlackPaint {
    BlackPaint {
        text,
        vector,
        threshold_l: l,
        threshold_c: c,
        sources: Arc::new(Profiles::new(gray(), srgb(), coated(), coated())),
    }
}

fn plan(text: bool, vector: bool) -> Plan {
    let mut plan = Plan::default();
    plan.black = Some(black(text, vector, 90.0, 3.0));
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

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// 1 — catalog, 2 — pages, 3 — page (`resources` — the content of the resource dictionary;
/// without its own `/Font`, `FONT` is added to it), 4… — parts of the content, then `rest`
/// (numbers after the parts).
fn doc(resources: &str, parts: &[&[u8]], rest: Vec<Vec<u8>>) -> Document {
    doc_with("", "", resources, parts, rest)
}

/// As [`doc`], with the catalog entries `catalog` and the page entries `page`.
fn doc_with(
    catalog: &str,
    page: &str,
    resources: &str,
    parts: &[&[u8]],
    rest: Vec<Vec<u8>>,
) -> Document {
    let contents: Vec<String> = (0..parts.len()).map(|i| format!("{} 0 R", 4 + i)).collect();
    let font = if resources.contains("/Font") {
        ""
    } else {
        FONT
    };
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [{}] /Resources << {font} {resources} >> {page} >>",
            contents.join(" ")
        )
        .into_bytes(),
    ];
    objects.extend(parts.iter().map(|p| stream("", p)));
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

fn show(object: &Object) -> String {
    match object {
        Object::Int(i) => i.to_string(),
        Object::Real(r) => format!("{}", r.value()),
        Object::Name(n) => format!("/{}", String::from_utf8_lossy(n.as_bytes())),
        Object::Str(s) => format!("({})", String::from_utf8_lossy(s)),
        other => format!("{other:?}"),
    }
}

fn lines(doc: &Document, target: Option<u32>) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    let target = match target {
        Some(num) => OpTarget::Stream(ObjId { num, r#gen: 0 }),
        None => OpTarget::Page(&page),
    };
    operators(doc, target)
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

/// The run and the operators of the page.
fn after(plan: &Plan, resources: &str, parts: &[&[u8]], rest: Vec<Vec<u8>>) -> Vec<String> {
    let mut doc = doc(resources, parts, rest);
    run(&mut doc, plan, &Limits::default()).expect("run");
    lines(&doc, None)
}

fn split(text: &str) -> Vec<String> {
    text.split(" | ").map(str::to_string).collect()
}

/// Text of the colour `color` (DeviceRGB or DeviceCMYK): the written colour before `Tj`.
fn text_mark(plan: &Plan, color: &str) -> String {
    let content = format!("{color} BT /F1 12 Tf 10 10 Td (a) Tj ET");
    let ops = after(plan, "", &[content.as_bytes()], vec![]);
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    ops[at - 1].clone()
}

#[test]
fn thresholds_on_independent_constants() {
    // Neutral sRGB at L* 90 ± 0.05; a*, b* ± 3 ± 0.05; a* −3.2; 237/242/236; ISOcoated K.
    let p = plan(true, false);
    for (color, expected) in [
        ("0.886999 0.886999 0.886999 rg", "0 g"),
        ("0.888113 0.888113 0.888113 rg", "1 g"),
        ("0.919966 0.950637 0.942931 rg", "1 g"),
        ("0.919158 0.950881 0.942916 rg", "0 g"),
        ("0.966522 0.93611 0.944015 rg", "1 g"),
        ("0.967285 0.935866 0.94403 rg", "0 g"),
        ("0.935515 0.943999 0.965774 rg", "1 g"),
        ("0.935241 0.944015 0.966537 rg", "0 g"),
        ("0.951095 0.942931 0.921141 rg", "1 g"),
        ("0.951354 0.942916 0.920394 rg", "0 g"),
        ("0.917952 0.951232 0.942885 rg", "0 g"),
        ("0.929412 0.94902 0.92549 rg", "1 g"),
        ("0 0 0 0.155 k", "1 g"),
        ("0 0 0 0.156 k", "0 g"),
    ] {
        assert_eq!(text_mark(&p, color), expected, "{color}");
    }
    let mut p50 = Plan::default();
    p50.black = Some(black(true, false, 50.0, 20.0));
    assert_eq!(text_mark(&p50, "0.465835 0.465835 0.465835 rg"), "0 g");
    assert_eq!(text_mark(&p50, "0.466812 0.466812 0.466812 rg"), "1 g");
}

#[test]
fn thresholds_out_of_range() {
    // §6, §7: L ≤ 0 — gray whites, saturated blacks; C = 200 — all whites; L 101, C −1 — all
    // blacks.
    let colors = [
        "1 g",
        "0.9 0.9 0.9 rg",
        "0.5 g",
        "0 g",
        "1 0 0 rg",
        "0 0 1 rg",
    ];
    for (l, c, expected) in [
        (-1.0, 3.0, ["1 g", "1 g", "1 g", "1 g", "0 g", "0 g"]),
        (0.0, 3.0, ["1 g", "1 g", "1 g", "1 g", "0 g", "0 g"]),
        (-1.0, 200.0, ["1 g"; 6]),
        (101.0, 3.0, ["0 g"; 6]),
        (90.0, -1.0, ["0 g"; 6]),
    ] {
        let mut p = Plan::default();
        p.black = Some(black(true, false, l, c));
        for (color, want) in colors.iter().zip(expected) {
            assert_eq!(text_mark(&p, color), want, "L {l} C {c} {color}");
        }
    }
}

#[test]
fn non_finite_threshold_refused() {
    for (l, c) in [(f64::NAN, 3.0), (90.0, f64::INFINITY)] {
        let mut doc = doc("", &[b"0.5 g BT /F1 12 Tf (a) Tj ET"], vec![]);
        let before = saved(&doc);
        let mut p = Plan::default();
        p.black = Some(black(true, false, l, c));
        let error = run(&mut doc, &p, &Limits::default()).expect_err("refused");
        assert_eq!(error.code, code::BLACK_THRESHOLD);
        assert_eq!(saved(&doc), before);
    }
}

#[test]
fn restore_after_text() {
    // 't-after': a path after text of the same colour — the old colour.
    let ops = after(
        &plan(true, false),
        "",
        &[b"0.8 0 0 rg BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split("0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0.8 0 0 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn restore_after_path_and_two_shows() {
    // 'v-text-after' and 't-inside'.
    let ops = after(
        &plan(false, true),
        "",
        &[b"0.8 0 0 rg 0 0 5 5 re f BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    assert_eq!(
        ops,
        split("0.8 0 0 rg | 0 g | 0 0 5 5 re | f | BT | /F1 12 Tf | 0.8 0 0 rg | (a) Tj | ET")
    );
    let ops = after(
        &plan(true, false),
        "",
        &[b"BT /F1 12 Tf 0.8 0 0 rg (a) Tj 0.95 0.95 0.95 rg (b) Tj ET"],
        vec![],
    );
    assert_eq!(
        ops,
        split("BT | /F1 12 Tf | 0.8 0 0 rg | 0 g | (a) Tj | 0.95 0.95 0.95 rg | 1 g | (b) Tj | ET")
    );
}

fn icc(bytes: &[u8], n: u8) -> Vec<u8> {
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        bytes,
        b"\nendstream",
    ]
    .concat()
}

#[test]
fn late_sc_restores_space() {
    // `sc` without `cs` after a series: the return by a copy of `cs` and the value.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc BT /F1 12 Tf (a) Tj ET 0.7 0 0 sc 0 0 5 5 re f"],
        vec![icc(&srgb(), 3)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f"
        )
    );
    // `cs` inside `q … Q` has no effect after `Q` (decision 4): the return is the `cs` before `q`.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] /CS1 [/ICCBased 6 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc q /CS1 cs 0.3 sc Q BT /F1 12 Tf (a) Tj ET 0.7 0 0 sc 0 0 5 5 re f"],
        vec![icc(&srgb(), 3), icc(&gray(), 1)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | q | /CS1 cs | 0.3 sc | Q | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f"
        )
    );
}

#[test]
fn restore_takes_effective_color_after_q() {
    // Decision 4: the effective colour by state, not the textually last operator.
    let ops = after(
        &plan(true, false),
        "",
        &[b"0.8 0 0 rg q 0 1 0 rg Q BT /F1 12 Tf (x) Tj ET 10 10 50 50 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split(
            "0.8 0 0 rg | q | 0 1 0 rg | Q | BT | /F1 12 Tf | 0 g | (x) Tj | ET | 0.8 0 0 rg | 10 10 50 50 re | f"
        )
    );
}

#[test]
fn series_ended_inside_q_resumes_after_q() {
    // A series begun outside `q` and ended inside (painting outside the class, `rg`, `sc`) acts
    // again after `Q` — the return goes before the next path.
    for (content, want) in [
        (
            "0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 0 0 5 5 re f Q 10 10 5 5 re f",
            "0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (x) Tj | ET | q | 0.8 0 0 rg | 0 0 5 5 re | f | Q | 0.8 0 0 rg | 10 10 5 5 re | f",
        ),
        (
            "0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 0 1 0 rg Q 10 10 5 5 re f",
            "0.8 0 0 rg | BT | /F1 12 Tf | 0 g | (x) Tj | ET | q | 0 1 0 rg | Q | 0.8 0 0 rg | 10 10 5 5 re | f",
        ),
    ] {
        let ops = after(&plan(true, false), "", &[content.as_bytes()], vec![]);
        assert_eq!(ops, split(want), "{content}");
    }
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /CS0 [/ICCBased 5 0 R] >>",
        &[b"/CS0 cs 0.5 0 0 sc BT /F1 12 Tf (a) Tj ET q 0.7 0 0 sc 0 0 5 5 re f Q 10 10 5 5 re f"],
        vec![icc(&srgb(), 3)],
    );
    assert_eq!(
        ops,
        split(
            "/CS0 cs | 0.5 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | q | /CS0 cs | 0.5 0 0 sc | 0.7 0 0 sc | 0 0 5 5 re | f | Q | /CS0 cs | 0.5 0 0 sc | 10 10 5 5 re | f"
        )
    );
}

#[test]
fn restore_before_stencil_only() {
    // T10: the former fill colour is needed by a stencil mask (inline and XObject), not by another
    // image: there is no return before it.
    let resources = "/XObject << /Im0 5 0 R /Mk0 6 0 R >>";
    let rest = || {
        vec![
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8",
                b"x",
            ),
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
                b"x",
            ),
        ]
    };
    for (body, restores) in [
        ("BI /W 1 /H 1 /CS /G /BPC 8 ID x EI", 0),
        ("/Im0 Do", 0),
        ("BI /W 1 /H 1 /IM true /BPC 1 ID x EI", 1),
        ("/Mk0 Do", 1),
    ] {
        let content = format!("0.8 0 0 rg BT /F1 12 Tf (x) Tj ET q 5 0 0 5 0 0 cm {body} Q");
        let ops = after(&plan(true, false), resources, &[content.as_bytes()], rest());
        let n = ops.iter().filter(|l| *l == "0.8 0 0 rg").count();
        assert_eq!(n, 1 + restores, "{body}: {ops:?}");
    }
}

/// The new colour of a fill stands at the start of its path, so a stencil or a form inside the path
/// would take it; no series is open there. The page goes through `on_paint` and `on_operator`, the
/// form nothing calls through `walk`. A gray image takes no fill colour.
///
#[test]
fn stencil_or_form_inside_a_path_refuses_vector() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1";
    let objects = || {
        vec![
            stream(
                &format!("{image} /ImageMask true /BitsPerComponent 1"),
                b"x",
            ),
            stream(
                &format!("{image} /ColorSpace /DeviceGray /BitsPerComponent 8"),
                b"x",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                b"0 0 9 9 re f",
            ),
        ]
    };
    for (operator, runs) in [
        ("BI /W 1 /H 1 /IM true /BPC 1 ID x EI", false),
        ("BI /W 1 /H 1 /CS /G /BPC 8 ID x EI", true),
        ("/Mk Do", false),
        ("/Im Do", true),
        ("/Fm Do", false),
    ] {
        let content = format!("0.05 0.05 0.05 rg 10 10 50 50 re {operator} f");
        let names = "/XObject << /Mk 5 0 R /Im 6 0 R /Fm 7 0 R /Fm0 8 0 R >>";
        let mut uncalled = objects();
        uncalled.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {names} >>"),
            content.as_bytes(),
        ));
        for (place, mut doc) in [
            ("page", doc(names, &[content.as_bytes()], objects())),
            ("form", doc(names, &[b"q Q"], uncalled)),
        ] {
            match run(&mut doc, &plan(false, true), &Limits::default()) {
                Ok(_) => assert!(runs, "{place}, {operator}: not refused"),
                Err(error) => assert!(
                    !runs && error.code == code::CONTEXT,
                    "{place}, {operator}: {error:?}"
                ),
            }
        }
    }
}

/// `EI` glued to `Q` after coded data ends the image, so the fill between it and the next image is
/// not taken for image data: both fills are black, `Q` is still there.
#[test]
fn a_fill_after_an_image_ended_by_a_glued_operator_is_black() {
    let image = |end: &str| {
        let data = b"x\x01\x01\x01\x00\xfe\xffa\x00b\x00b";
        [
            &b"BI /W 1 /H 1 /CS /G /BPC 8 /F /Fl ID "[..],
            data,
            end.as_bytes(),
        ]
        .concat()
    };
    let fill = b" 0.05 0.05 0.05 rg 10 10 50 50 re f ";
    let content = [&b"q "[..], &image("EIQ"), fill, &image("EI"), fill].concat();
    let mut doc = doc("", &[&content], vec![]);
    run(&mut doc, &plan(false, true), &Limits::default()).expect("run");
    let page = doc.page(1).unwrap().unwrap();
    let names: Vec<_> = operators(&doc, OpTarget::Page(&page))
        .unwrap()
        .into_iter()
        .map(|op| String::from_utf8(op.name).unwrap())
        .collect();
    let paints: Vec<_> = names.iter().filter(|name| *name != "re").collect();
    assert_eq!(paints.iter().filter(|name| **name == "f").count(), 2);
    assert_eq!(names.iter().filter(|name| *name == "Q").count(), 1);
    // The colour each fill is painted with stands before its path.
    let shown = lines(&doc, None).join(" | ");
    assert_eq!(
        shown.matches("0 g | 10 10 50 50 re | f").count(),
        2,
        "{shown}"
    );
}

#[test]
fn restore_across_contents_parts() {
    // T10, M5: the parts of `/Contents` are one stream; the return by a copy in the second part.
    let mut doc = doc(
        "/ColorSpace << /CS0 [/ICCBased 6 0 R] >>",
        &[
            b"/CS0 cs 0.5 0 0 sc",
            b"BT /F1 12 Tf (a) Tj ET 10 10 50 50 re f",
        ],
        vec![icc(&srgb(), 3)],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(lines(&doc, Some(4)), split("/CS0 cs | 0.5 0 0 sc"));
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CS0 cs | 0.5 0 0 sc | 10 10 50 50 re | f")
    );
}

#[test]
fn outside_class_untouched() {
    // Indexed, Separation, a stencil mask image, a path at `vector: false`: byte for byte.
    let resources = "/ColorSpace << /I0 [/Indexed /DeviceRGB 1 <000000FFFFFF>] /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    for content in [
        &b"/I0 cs 0 sc BT /F1 12 Tf (a) Tj ET"[..],
        b"/S0 cs 1 sc BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
        b"0.2 g q 5 0 0 5 0 0 cm BI /W 1 /H 1 /IM true /BPC 1 ID \x00 EI Q",
        b"0.2 g 0 0 5 5 re f",
    ] {
        let mut doc = doc(resources, &[content], vec![]);
        let before = saved(&doc);
        let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
        assert_eq!(saved(&doc), before, "{}", String::from_utf8_lossy(content));
        assert_eq!(report.black.streams, 0);
    }
}

#[test]
fn cal_spaces_in_class() {
    // T7: CalRGB and CalGray — the class; gamma 2.2, white D65, as in the measurement of §1 (gs —
    // `0 g`).
    let resources = "/ColorSpace << /CR [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] /CW [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] /CG [/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>] >>";
    for (color, want) in [
        ("/CR cs 0.8 0 0 sc", "0 g"),
        ("/CW cs 0.8 0 0 sc", "0 g"),
        ("/CG cs 0.5 sc", "0 g"),
        ("/CR cs 1 1 1 sc", "1 g"),
        ("/CG cs 1 sc", "1 g"),
    ] {
        let content = format!("{color} BT /F1 12 Tf (a) Tj ET");
        let ops = after(&plan(true, false), resources, &[content.as_bytes()], vec![]);
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], want, "{color}: {ops:?}");
    }
    // A path after text — the old Cal colour.
    let ops = after(
        &plan(true, false),
        resources,
        &[b"/CR cs 0.8 0 0 sc BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f"],
        vec![],
    );
    assert_eq!(
        ops,
        split(
            "/CR cs | 0.8 0 0 sc | BT | /F1 12 Tf | 0 g | (a) Tj | ET | /CR cs | 0.8 0 0 sc | 0 0 5 5 re | f"
        )
    );
    // T11, streams without calls — the same class: unused resource forms (6, 9; in 9
    // `/DefaultRGB` = CalRGB), the `/D` appearance (8); the selected `/N` (7) — a called path.
    let form = |colors: &str, color: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} {colors} >>"
            ),
            format!("{color} BT /F1 12 Tf (a) Tj ET").as_bytes(),
        )
    };
    let default_rgb = "/ColorSpace << /DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>] >>";
    let mut doc = doc_with(
        "",
        "/Annots [5 0 R]",
        &format!("{resources} /XObject << /U 6 0 R /V 9 0 R >>"),
        &[b"q Q"],
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AP << /N 7 0 R /D 8 0 R >> >>".to_vec(),
            form(resources, "/CR cs 0.8 0 0 sc"),
            form(resources, "/CG cs 0.5 sc"),
            form(resources, "/CR cs 0.8 0 0 sc"),
            form(default_rgb, "0.8 0 0 rg"),
        ],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    for num in [6, 7, 8, 9] {
        let ops = lines(&doc, Some(num));
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], "0 g", "obj {num}: {ops:?}");
    }
}

#[test]
fn overprint_mode_one_keeps_device_cmyk() {
    // T9 item 1 (decision 20): under OPM 1 black is DeviceCMYK; under OPM 0 — `0 g`.
    let gs =
        "/ExtGState << /O1 << /OP true /op true /OPM 1 >> /O0 << /OP true /op true /OPM 0 >> >>";
    for (gs_name, color, want) in [
        ("O1", "0 0 0 1 k", "0 0 0 1 k"),
        ("O1", "0.8 0 0 0 k", "0 0 0 1 k"),
        ("O1", "0 0 0 0.02 k", "0 0 0 0 k"),
        ("O1", "0.8 0 0 rg", "0 g"),
        ("O0", "0 0 0 1 k", "0 g"),
    ] {
        let content = format!("/{gs_name} gs {color} BT /F1 12 Tf (a) Tj ET");
        let ops = after(&plan(true, false), gs, &[content.as_bytes()], vec![]);
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], want, "{gs_name} {color}");
    }
    // `sources.cmyk` ≠ P (S3): no refusal, the entry is the same.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        gs,
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    // The same with a conversion, `sources.cmyk` of the conversion ≠ P: no refusal, DeviceCMYK on
    // P.
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), other_cmyk()),
    ));
    let ops = after(
        &p,
        gs,
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 0 0 1 k", "{ops:?}");
    // `/DefaultCMYK` ≠ P under OPM 1 — `0 g`, no refusal (a departure from the letter of T9 item
    // 1): the non-zero mode applies to DeviceCMYK and to an implicitly converted space (ISO 32000-2
    // §8.6.7), while a substituted ICC ≠ P is not implicitly converted (§8.6.5.7) and knocks out
    // anyway.
    let ops = after(
        &plan(true, false),
        &format!("{gs} /ColorSpace << /DefaultCMYK [/ICCBased 5 0 R] >>"),
        &[b"/O1 gs 0 0 0 1 k BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&other_cmyk(), 4)],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 g", "{ops:?}");
}

/// Without conversion the black is written in the model of the output profile: under `/OPM
/// 1` DeviceCMYK is of a CMYK one alone (ISO 32000-2 8.6.7).
#[test]
fn black_is_written_in_the_model_of_the_output_profile() {
    let gs = "/ExtGState << /O1 << /OP true /op true /OPM 1 >> >>";
    for (output, want) in [(srgb(), "0 g"), (gray(), "0 g"), (coated(), "0 0 0 1 k")] {
        let mut p = Plan::default();
        p.black = Some(BlackPaint {
            sources: Arc::new(Profiles::new(gray(), srgb(), coated(), output)),
            ..black(true, false, 90.0, 3.0)
        });
        let content = b"/O1 gs 0 0 0 0.5 k BT /F1 12 Tf (a) Tj ET";
        let ops = after(&p, gs, &[content], vec![]);
        let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
        assert_eq!(ops[at - 1], want, "{ops:?}");
    }
}

#[test]
fn default_gray_writes_device_cmyk() {
    // T9 item 2: under `/DefaultGray` — DeviceCMYK; together with `/DefaultCMYK` ≠ P — a refusal.
    let ops = after(
        &plan(true, false),
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1)],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    // `sources.cmyk` ≠ P: the same, no refusal.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1)],
    );
    assert!(ops.contains(&"0 0 0 1 k".to_string()), "{ops:?}");
    let mut doc = doc(
        "/ColorSpace << /DefaultGray [/ICCBased 5 0 R] /DefaultCMYK [/ICCBased 6 0 R] >>",
        &[b"0.5 0 0 rg BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&gray(), 1), icc(&other_cmyk(), 4)],
    );
    let before = saved(&doc);
    let error = run(&mut doc, &plan(true, false), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT);
    assert_eq!(saved(&doc), before);
}

#[test]
fn form_inherited_color_context() {
    // A form with inherited RGB from two places: one value — an edit; RGB and a spot colourant — a
    // refusal.
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
    );
    let resources = "/XObject << /X 5 0 R >> /ColorSpace << /S0 [/Separation /Spot /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>";
    let mut same = doc(
        resources,
        &[b"0.8 0 0 rg /X Do q 1 0 0 1 10 0 cm /X Do Q"],
        vec![form.clone()],
    );
    run(&mut same, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&same, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0.8 0 0 rg | 0 0 5 5 re | f")
    );
    let mut mixed = doc(
        resources,
        &[b"0.8 0 0 rg /X Do /S0 cs 1 sc /X Do"],
        vec![form],
    );
    let before = saved(&mixed);
    let error = run(&mut mixed, &plan(true, false), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT);
    assert_eq!(saved(&mixed), before);
}

#[test]
fn black_text_with_conversion_restores_converted() {
    // Decision 3: with a conversion the return is by writing the conversion (no `rg` in the
    // output).
    let mut p = plan(true, false);
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), coated()),
    ));
    let ops = after(
        &p,
        "",
        &[b"0.8 0 0 rg BT /F1 12 Tf (x) Tj ET 10 10 50 50 re f"],
        vec![],
    );
    assert!(!ops.iter().any(|l| l.ends_with(" rg")), "{ops:?}");
    let k: Vec<&String> = ops.iter().filter(|l| l.ends_with(" k")).collect();
    assert_eq!(k.len(), 2, "{ops:?}");
    assert_eq!(k[0], k[1]);
    assert!(ops.contains(&"0 g".to_string()), "{ops:?}");
}

/// The initial colour of a bare `cs` of the caller comes back as the conversion writes it there.
/// The name of the caller's space is not known in the form: its numbers alone.
#[test]
fn restore_of_an_initial_colour_is_converted() {
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f",
    );
    for (set, named) in [("/DeviceRGB cs", false), ("/S0 cs", true)] {
        let converted = |black: bool| {
            let mut p = plan(black, false);
            if !black {
                p.black = None;
            }
            p.colors = Some(ColorTarget::new(
                coated(),
                Sources::new(gray(), srgb(), coated()),
            ));
            let mut doc = doc(
                "/XObject << /X 5 0 R >> /ColorSpace << /S0 /DeviceRGB >>",
                &[format!("{set} /X Do").as_bytes()],
                vec![form.clone()],
            );
            run(&mut doc, &p, &Limits::default()).expect(set);
            doc
        };
        let page = lines(&converted(false), None);
        let back = lines(&converted(true), Some(5));
        let end = back.len() - 2;
        assert_eq!(back[..5], split("BT | /F1 12 Tf | 0 g | (a) Tj | ET"));
        if named {
            let numbers = page[1].strip_suffix(" sc").expect("the insertion");
            assert_eq!(back[5..end], [format!("{numbers} k")], "{set}");
        } else {
            assert_eq!(back[5..end], page[..2], "{set}");
        }
    }
}

#[test]
fn deterministic_and_untouched_streams() {
    // A stream with no objects of the class — byte for byte; two runs — the same bytes.
    let make = || {
        doc(
            "",
            &[b"0.8 0 0 rg BT /F1 12 Tf (a) Tj ET", b"0 0 5 5 re W n"],
            vec![],
        )
    };
    let mut a = make();
    let mut b = make();
    run(&mut a, &plan(true, true), &Limits::default()).expect("run");
    run(&mut b, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(saved(&a), saved(&b));
    assert_eq!(lines(&a, Some(5)), split("0 0 5 5 re | W | n"));
}

#[test]
fn type3_untouched() {
    // T11: Type 3 glyphs are not blackened (`U`, §1), nor is showing with a Type 3 font itself.
    // One `/Font` dictionary per page: with two `/Font` keys the T3 font was not found, and
    // the test passed even without the step edit (rollback 6 was green).
    let t3 = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> /T3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 5 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >>";
    let glyph = stream("", b"1000 0 d0 0 0 1000 1000 re f");
    let mut doc = doc(t3, &[b"0.8 0 0 rg BT /T3 12 Tf (a) Tj ET"], vec![glyph]);
    let before = saved(&doc);
    let report = run(&mut doc, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(saved(&doc), before);
    assert_eq!(report.black.text, (0, 0));
}

#[test]
fn soft_mask_group_untouched() {
    // T11, decision of 2026-12-01: a soft mask group is not edited.
    let mask = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {FONT} >>"
        ),
        b"0.8 0 0 rg 0 0 50 50 re f BT /F1 12 Tf (a) Tj ET",
    );
    let mut doc = doc(
        "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        &[b"/M gs 0.5 0 0 rg 0 0 5 5 re f"],
        vec![mask],
    );
    run(&mut doc, &plan(true, true), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("0.8 0 0 rg | 0 0 50 50 re | f | BT | /F1 12 Tf | (a) Tj | ET")
    );
    assert_eq!(
        lines(&doc, None),
        split("/M gs | 0.5 0 0 rg | 0 g | 0 0 5 5 re | f")
    );
}

#[test]
fn icc_equal_to_destination_under_overprint() {
    // T9 item 1: ICCBased = P (the output profile of `sources`, not `sources.cmyk`) under OPM 1 —
    // DeviceCMYK.
    let mut p = Plan::default();
    p.black = Some(BlackPaint {
        sources: Arc::new(Profiles::new(gray(), srgb(), other_cmyk(), coated())),
        ..black(true, false, 90.0, 3.0)
    });
    let ops = after(
        &p,
        "/ExtGState << /O1 << /OP true /op true /OPM 1 >> >> /ColorSpace << /P [/ICCBased 5 0 R] >>",
        &[b"/O1 gs /P cs 0 0 0 1 sc BT /F1 12 Tf (a) Tj ET"],
        vec![icc(&coated(), 4)],
    );
    let at = ops.iter().position(|l| l.ends_with("Tj")).expect("Tj");
    assert_eq!(ops[at - 1], "0 0 0 1 k", "{ops:?}");
}

/// A page of `n` repeats of `unit` (a bomb).
fn repeated(unit: &str, n: usize) -> Document {
    doc("", &[unit.repeat(n).as_bytes()], vec![])
}

#[test]
fn bomb_many_texts_linear() {
    // A bomb: 10⁵ text objects, each with a path of the former colour after `ET`. For each
    // text — one `0 g` insertion and one return: an output of 10 operators per repeat.
    let n = 100_000;
    let unit = "0.8 0 0 rg BT /F1 12 Tf 10 10 Td (a) Tj ET 0 0 1 1 re f ";
    let mut doc = repeated(unit, n);
    let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(report.black.text, (n, 0));
    let ops = lines(&doc, None);
    assert_eq!(ops.len(), 10 * n);
    assert_eq!(ops.iter().filter(|l| *l == "0 g").count(), n);
    assert_eq!(ops.iter().filter(|l| *l == "0.8 0 0 rg").count(), 2 * n);

    // A work limit below the pass — `pdf.limit`, the document is the old one.
    let mut doc = repeated(unit, n);
    let before = saved(&doc);
    let mut limits = Limits::default();
    limits.work = n as u64;
    let error = run(&mut doc, &plan(true, false), &limits).expect_err("limit");
    assert_eq!(error.code, code::LIMIT, "{error}");
    assert_eq!(saved(&doc), before);
}

#[test]
fn bomb_nested_forms_end_with_error() {
    // Forms in forms deeper than the interpreter's region limit (1 024): an error, not a panic;
    // the document is the old one.
    let depth = 1100;
    let mut rest = Vec::new();
    for i in 0..depth {
        let (resources, data) = if i + 1 < depth {
            (
                format!("/Resources << {FONT} /XObject << /F {} 0 R >> >>", 6 + i),
                "0.8 0 0 rg BT /F1 12 Tf (a) Tj ET /F Do",
            )
        } else {
            (
                format!("/Resources << {FONT} >>"),
                "0.8 0 0 rg 0 0 1 1 re f",
            )
        };
        rest.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {resources}"),
            data.as_bytes(),
        ));
    }
    let mut doc = doc("/XObject << /F 5 0 R >>", &[b"/F Do"], rest);
    let before = saved(&doc);
    let result = run(&mut doc, &plan(true, true), &Limits::default());
    assert!(result.is_err(), "{result:?}");
    assert_eq!(saved(&doc), before);
}

/// The plates of page 1 on P (`coated`) with the `black` profiles (8 or 16 bits).
fn plates(doc: &Document, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.profiles = ifpdf_render::Profiles::new(gray(), srgb(), coated(), coated());
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).expect("render");
    rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect()
}

/// 'Principle' (v): the step output plates equal the plates of a PDF where the class colour is
/// written by hand (`expected`), ±0 at 8 and 16 bits; the source is painted differently (the case
/// is not empty).
fn same_plates(
    name: &str,
    plan: &Plan,
    input: &dyn Fn() -> Document,
    expected: &dyn Fn() -> Document,
) {
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let mut done = input();
        run(&mut done, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = plates(&expected(), bits);
        assert_eq!(plates(&done, bits), want, "{name} {bits:?}");
        assert_ne!(
            plates(&input(), bits),
            want,
            "{name} {bits:?}: the case is empty"
        );
    }
}

/// A page with forms: the page `resources`, `content`, `rest` from number 5.
fn page(resources: &str, content: &str, rest: &[(&str, &str)]) -> Document {
    let rest = rest.iter().map(|(d, s)| stream(d, s.as_bytes())).collect();
    doc(resources, &[content.as_bytes()], rest)
}

#[test]
fn plates_text_and_vector_classes() {
    // §1, §2: text and path in Gray, RGB, CMYK, ICCBased; white by the threshold on a black
    // background.
    let bg = "0 0 0 1 k 0 0 100 100 re f ";
    let cases: [(&str, Plan, String, String); 6] = [
        (
            "text rgb, path after",
            plan(true, false),
            "0.8 0 0 rg BT /F1 40 Tf 5 30 Td (H) Tj ET 0 0 30 20 re f".into(),
            "0 g BT /F1 40 Tf 5 30 Td (H) Tj ET 0.8 0 0 rg 0 0 30 20 re f".into(),
        ),
        (
            "vector cmyk fill and stroke",
            plan(false, true),
            "0.1 0.2 0.3 0.4 k 0.2 0.3 0.1 0 K 6 w 10 10 50 50 re B".into(),
            "0 g 0 G 6 w 10 10 50 50 re B".into(),
        ),
        (
            "text light gray to white",
            plan(true, false),
            format!("{bg}0.95 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
            format!("{bg}1 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
        ),
        (
            "text Tr 4-6 with clip",
            plan(true, false),
            "BT /F1 40 Tf 6 Tr 4 w 5 30 Td 0.8 0 0 rg 0 0 1 RG (H) Tj 4 Tr (I) Tj 5 Tr (J) Tj ET 0.5 0.5 0.5 rg 0 0 100 100 re f".into(),
            "BT /F1 40 Tf 6 Tr 4 w 5 30 Td 0 g 0 G (H) Tj 4 Tr (I) Tj 5 Tr (J) Tj ET 0.5 0.5 0.5 rg 0 0 100 100 re f".into(),
        ),
        (
            "text ' \" TJ",
            plan(true, false),
            "0.2 0.4 0.9 rg BT /F1 20 Tf 30 TL 5 70 Td (a) Tj (b) ' 2 1 (c) \" [(H) -300 (I)] TJ ET".into(),
            "0 g BT /F1 20 Tf 30 TL 5 70 Td (a) Tj (b) ' 2 1 (c) \" [(H) -300 (I)] TJ ET".into(),
        ),
        (
            "icc gray vector",
            plan(false, true),
            "/G cs 0.3 sc 10 10 50 50 re f".into(),
            "0 g 10 10 50 50 re f".into(),
        ),
    ];
    for (name, plan, input, expected) in &cases {
        let resources = "/ColorSpace << /G [/ICCBased 5 0 R] >>";
        let make = |content: &str| {
            let content = content.to_string();
            move || doc(resources, &[content.as_bytes()], vec![icc(&gray(), 1)])
        };
        same_plates(name, plan, &make(input), &make(expected));
    }
}

#[test]
fn plates_pattern_forms_annotation() {
    // Step 0: a pattern cell with a colour, nested forms (the caller's colour), an annotation
    // appearance.
    let pattern = |cell: &'static str| {
        move || {
            page(
                "/Pattern << /P 5 0 R >>",
                "/Pattern cs /P scn 0 0 100 100 re f",
                &[(
                    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
                    cell,
                )],
            )
        }
    };
    same_plates(
        "pattern cell",
        &plan(false, true),
        &pattern("0.8 0 0 rg 0 0 5 5 re f"),
        &pattern("0 g 0 0 5 5 re f"),
    );
    let forms = |inner: &'static str| {
        move || {
            page(
                "/XObject << /F 5 0 R >>",
                "/F Do",
                &[
                    (
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /G 6 0 R >> >>",
                        "0.8 0 0 rg /G Do 60 60 30 30 re f",
                    ),
                    (
                        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
                        inner,
                    ),
                ],
            )
        }
    };
    same_plates(
        "nested forms",
        &plan(true, false),
        &forms("BT /F1 40 Tf 5 30 Td (H) Tj ET"),
        &forms("0 g BT /F1 40 Tf 5 30 Td (H) Tj ET"),
    );
    let annotation = |view: &'static str| {
        move || {
            let objects = vec![
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
                b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << >> /Annots [5 0 R] >>".to_vec(),
                stream("", b""),
                b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 6 0 R >> >>".to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                    view.as_bytes(),
                ),
            ];
            let bytes = ifpdf_cos::testing::document(&objects);
            Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
        }
    };
    same_plates(
        "annotation view",
        &plan(false, true),
        &annotation("0 0.5 0 rg 10 10 50 50 re f"),
        &annotation("0 g 10 10 50 50 re f"),
    );
}

#[test]
fn plates_overprint_over_cmyk_image() {
    // Overprint with a DeviceCMYK image background (C, M): DeviceCMYK text and path under OPM 1 —
    // `0 0 0 1 k`, the cyan and magenta plates of the background under them stay.
    let make = |color: &'static str| {
        move || {
            page(
                "/XObject << /I 5 0 R >> /ExtGState << /O << /OP true /op true /OPM 1 >> >>",
                &format!(
                    "q 100 0 0 100 0 0 cm /I Do Q /O gs {color} 10 10 50 50 re f BT /F1 40 Tf 5 70 Td (H) Tj ET"
                ),
                &[(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceCMYK /BitsPerComponent 8",
                    "\u{40}\u{60}\u{00}\u{00}",
                )],
            )
        }
    };
    same_plates(
        "overprint over image",
        &plan(true, true),
        &make("0 0 0 0.7 k"),
        &make("0 0 0 1 k"),
    );
}

/// A form with text and a path in the colour `color` (an annotation appearance or a resource form).
fn colored_form(color: &str) -> Vec<u8> {
    stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} >>"),
        format!("{color} BT /F1 12 Tf (a) Tj ET 0 0 5 5 re f").as_bytes(),
    )
}

#[test]
fn uncalled_streams_blackened() {
    // T11: streams without calls — the appearance of a non-printing annotation (8), an unselected
    // `/N` (10), `/D` (11), an unused resource form (7) — are painted with the initial state, like
    // the selected printing appearance (9), which the interpreter executes.
    let mut doc = doc_with(
        "",
        "/Annots [5 0 R 6 0 R]",
        "/XObject << /U 7 0 R >>",
        &[b"0.5 g 0 0 5 5 re f"],
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 0 /AP << /N 8 0 R >> >>".to_vec(),
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 10 10] /F 4 /AS /On /AP << /N << /On 9 0 R /Off 10 0 R >> /D 11 0 R >> >>".to_vec(),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
            colored_form("0 0 1 rg"),
        ],
    );
    let report = run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    let expected =
        split("0 0 1 rg | BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 0 1 rg | 0 0 5 5 re | f");
    for num in [7, 8, 9, 10, 11] {
        assert_eq!(lines(&doc, Some(num)), expected, "obj {num}");
    }
    assert_eq!(lines(&doc, None), split("0.5 g | 0 0 5 5 re | f"));
    assert_eq!(report.black.text, (5, 0));
}

#[test]
fn uncalled_initial_state_and_nested_form() {
    // The initial state of §8.4.1 (DeviceGray 0): text with no colour set — black with no
    // return insertion by synthesis of `0 g`; a nested form — with the caller's colour.
    let inner = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} >>"),
        b"BT /F1 12 Tf (b) Tj ET 0 0 5 5 re f",
    );
    let outer = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << {FONT} /XObject << /I 6 0 R >> >>"
        ),
        b"BT /F1 12 Tf (a) Tj ET 0 1 0 rg /I Do",
    );
    let mut doc = doc("/XObject << /U 5 0 R >>", &[b"q Q"], vec![outer, inner]);
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 1 0 rg | /I Do")
    );
    assert_eq!(
        lines(&doc, Some(6)),
        split("BT | /F1 12 Tf | 0 g | (b) Tj | ET | 0 1 0 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn hidden_form_takes_caller_color() {
    // A form under `Do` whose `/BBox` has no height was not executed: a walk with the caller's
    // colour, the return — synthesis of its `rg`.
    let mut form = colored_form("");
    let at = form.windows(6).position(|w| w == b"10 10]").expect("bbox");
    form.splice(at..at + 5, b"10 0 ".iter().copied());
    let mut doc = doc_with(
        "",
        "",
        "/XObject << /X 5 0 R >>",
        &[b"0 0 1 rg /X Do"],
        vec![form],
    );
    run(&mut doc, &plan(true, false), &Limits::default()).expect("run");
    assert_eq!(
        lines(&doc, Some(5)),
        split("BT | /F1 12 Tf | 0 g | (a) Tj | ET | 0 0 1 rg | 0 0 5 5 re | f")
    );
}

#[test]
fn uncalled_with_conversion_restores_converted() {
    // With a conversion: the return in a stream without calls — by writing the conversion of its
    // operator.
    let mut p = plan(true, false);
    p.colors = Some(ColorTarget::new(
        coated(),
        Sources::new(gray(), srgb(), coated()),
    ));
    let mut doc = doc_with(
        "",
        "/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D << /On 5 0 R >> >> >>]",
        "",
        &[b"q Q"],
        vec![colored_form("0.8 0 0 rg")],
    );
    run(&mut doc, &p, &Limits::default()).expect("run");
    let ops = lines(&doc, Some(5));
    assert!(!ops.iter().any(|l| l.ends_with(" rg")), "{ops:?}");
    assert_eq!(ops[3], "0 g", "{ops:?}");
    assert_eq!(ops[6], ops[0], "{ops:?}");
    assert!(ops[0].ends_with(" k"), "{ops:?}");
}

/// A form that no page enters, called in white and in near black of two spaces: no one text serves
/// both calls, in either order of them.
#[test]
fn a_form_not_entered_keeps_its_space_apart() {
    for order in ["/I cs /F Do /L cs /F Do", "/L cs /F Do /I cs /F Do"] {
        let mut doc = doc(
            "/ColorSpace << /I [/ICCBased 5 0 R] /L [/Lab << /WhitePoint [0.9642 1 0.8249] >>] >> \
             /XObject << /F 6 0 R >>",
            &[order.as_bytes()],
            vec![
                icc(&srgb(), 3),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 50 50] \
                     /Resources << /XObject << /H 7 0 R >> >>",
                    b"1 1 1 sc /H Do",
                ),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 0 0] /Resources << >>",
                    b"0 0 5 5 re f",
                ),
            ],
        );
        let error = run(&mut doc, &plan(false, true), &Limits::default()).expect_err(order);
        assert!(
            error.message.contains("different black edits across calls"),
            "{order}: {error}"
        );
    }
}

/// An operator takes its last operands (`ifpdf-content` reads them so): one too many before them
/// changes nothing.
#[test]
fn an_operand_too_many_is_passed_over() {
    let of = |more: &str, content: &str| {
        let form =
            format!("/Type /XObject /Subtype /Form /BBox [0 0 50 50] /Resources << {FONT} >>");
        let mut doc = doc(
            "/XObject << /U 5 0 R >>",
            &[b"0.5 g 0 0 5 5 re f"],
            vec![stream(&form, content.replace('@', more).as_bytes())],
        );
        let report = run(&mut doc, &plan(true, true), &Limits::default()).expect("run");
        let lines = lines(&doc, Some(5)).join("\n").replace("9 ", "");
        (lines, report.black.text, report.black.vector)
    };
    for content in [
        "@0 0 0.1 rg 0 0 5 5 re f",
        "0 0 0.1 rg 1 0 0 RG @1 Tr BT /F1 12 Tf (a) Tj ET",
    ] {
        assert_eq!(of("9 ", content), of("", content), "{content}");
    }
}

/// Forms from object 5 on, the first named by a page that does not call it, under `work` (`None`:
/// the default): the fills made black.
fn not_called(content: &str, forms: Vec<Vec<u8>>, work: Option<u64>) -> Result<usize, String> {
    let mut doc = doc("/XObject << /X 5 0 R >>", &[content.as_bytes()], forms);
    let mut limits = Limits::default();
    limits.work = work.unwrap_or(limits.work);
    let report = run(&mut doc, &plan(true, true), &limits).map_err(|e| e.to_string())?;
    assert_eq!((report.black.text, report.black.vector.1), ((0, 0), 0));
    Ok(report.black.vector.0)
}

fn calling(names: &str, content: &str) -> Vec<u8> {
    let names = if names.is_empty() {
        String::new()
    } else {
        format!("/XObject << {names} >>")
    };
    let dict =
        format!("/Type /XObject /Subtype /Form /BBox [0 0 9 9] /Resources << {FONT} {names} >>");
    stream(&dict, content.as_bytes())
}

/// A chain of forms that each call the next twice is walked once for each state, and its edits
/// count as often as they are called.
#[test]
fn a_form_is_walked_once_for_each_state() {
    let chain = |length: usize, last: Vec<u8>| -> Vec<Vec<u8>> {
        let call = |i| calling(&format!("/F {} 0 R", 6 + i), "0.1 g /F Do 0.05 g /F Do");
        (0..length - 1).map(call).chain([last]).collect()
    };
    let paint = "0.02 g 0 0 1 1 re f";
    let mut named = chain(12, calling("/Z 17 0 R", paint));
    named.push(calling("", paint));
    // Eleven forms call twice; the named form is walked once.
    assert_eq!(not_called("", named, Some(2_000)), Ok((1 << 11) + 1));
    let deep = chain(65, calling("", paint));
    assert_eq!(not_called("", deep, Some(10_000)), Ok(usize::MAX));
}

/// The depth is that of the calls: a chain met before is refused below others where it does not
/// fit, a form that is only named begins a chain of its own, and a form that calls itself ends.
///
#[test]
fn a_repeat_has_its_depth() {
    // Objects 5 to 34 call the next, the last of them `after`; 35 to 74 are the chain of 40.
    let file = |first: &str, after: &str, content: &str| -> Vec<Vec<u8>> {
        let mut forms = vec![calling(first, "/A Do /F Do")];
        forms.extend((1..29).map(|i| calling(&format!("/F {} 0 R", 6 + i), "0 g /F Do")));
        forms.push(calling(after, content));
        forms.extend((0..39).map(|i| calling(&format!("/F {} 0 R", 36 + i), "0 g /F Do")));
        forms.push(calling("", "0.02 g 0 0 1 1 re f"));
        forms
    };
    let called = file("/A 35 0 R /F 6 0 R", "/F 35 0 R", "0 g /F Do");
    let error = not_called("", called, None).expect_err("70 levels");
    assert!(error.contains("form nesting at obj "), "{error}");
    // The form called twice only names the chain, which is then walked once, where it is first met.
    let mut named = file("/A 35 0 R /F 6 0 R", "/F 35 0 R", "0 g /F Do");
    named[30] = calling("/F 36 0 R", "0 g");
    assert_eq!(not_called("", named, None), Ok(1));
    let own = calling("/F 5 0 R", "0.1 g /F Do");
    let error = not_called("", vec![own], None).expect_err("itself");
    assert!(error.contains("form nesting"), "{error}");
}

/// What is decoded for each state, and the numbers of a colour for each call, count.
#[test]
fn decoding_and_colours_count_in_black() {
    let limit = |name: &str, made: Result<usize, String>| {
        let error = made.expect_err(name);
        assert!(error.contains("work limit exceeded"), "{name}: {error}");
    };
    let states: String = (0..100).map(|i| format!("0.{i:03} g /F Do ")).collect();
    let blanks = calling("", &" ".repeat(1 << 20));
    limit(
        "blanks",
        not_called(
            "",
            vec![calling("/F 6 0 R", &states), blanks],
            Some(100_000),
        ),
    );
    let names: String = (0..1_000).map(|i| format!("/N{i} ")).collect();
    let space = format!(
        "/ColorSpace << /C [/DeviceN [{names}] /DeviceGray << /FunctionType 4 /Domain [{}] \
         /Range [0 1] /Length 0 >>] >>",
        "0 1 ".repeat(1_000)
    );
    let empty = stream("/Type /XObject /Subtype /Form /BBox [0 0 0 0]", b"");
    let content = format!("/C cs {}", "/X Do ".repeat(1_000));
    let mut doc = doc(
        &format!("{space} /XObject << /X 5 0 R >>"),
        &[content.as_bytes()],
        vec![empty],
    );
    let mut limits = Limits::default();
    limits.work = 100_000;
    let made = run(&mut doc, &plan(true, true), &limits);
    limit("colours", made.map(|_| 0).map_err(|e| e.to_string()));
}

/// A stream cut inside its last token is told as that, whatever its operators are.
#[test]
fn a_cut_stream_is_told_alone() {
    let of = |content: &str| not_called("", vec![calling("", content)], None);
    let refused = "0 0 1 1 re BI /W 1 /H 1 /IM true ID \0 EI f";
    let whole = of(refused).expect_err("a stencil inside a path");
    assert!(whole.contains("inside a path"), "{whole}");
    let cut = of(&format!("{refused} (a"));
    assert_eq!(cut, of("(a"));
    assert!(cut.is_err());
}

/// The black paint counts the objects that its spaces keep in memory, each once.
#[test]
fn a_space_counts_the_object_that_holds_it() {
    const COUNT: usize = 40;
    let cal = "/CalRGB << /WhitePoint [0.9642 1 0.8249] >>";
    let idle = " 0".repeat(5_000);
    let names = |of: &dyn Fn(usize) -> String| -> String {
        (0..COUNT).map(|i| format!("/C{i} {} ", of(i))).collect()
    };
    let content: String = (0..COUNT)
        .map(|i| format!("/C{i} cs 0 0 1 1 re f "))
        .collect();
    let painted = |rest: Vec<Vec<u8>>| {
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 9 9] \
                    /Resources << /ColorSpace 6 0 R >>";
        let mut objects = vec![stream(form, content.as_bytes())];
        objects.extend(rest);
        let mut doc = doc("/XObject << /X 5 0 R >>", &[b""], objects);
        let mut limits = Limits::default();
        limits.memory = 4 << 20;
        let report = run(&mut doc, &plan(false, true), &limits).map_err(|e| e.message)?;
        Ok::<_, String>(report.black.vector.0)
    };
    let direct = names(&|_| format!("[{cal}]"));
    let one = format!("<< {direct} /Idle [{idle}] >>").into_bytes();
    assert_eq!(painted(vec![one]), Ok(COUNT), "one object holds them all");
    let mut apart = vec![format!("<< {} >>", names(&|i| format!("{} 0 R", 7 + i))).into_bytes()];
    apart.extend((0..COUNT).map(|_| format!("[{cal} {idle}]").into_bytes()));
    assert_eq!(painted(apart), Err("memory limit exceeded".to_string()));
}
