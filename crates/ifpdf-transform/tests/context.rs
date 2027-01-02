//
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, Limits, Overprint, Plan, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";

fn plan(f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let mut target = ColorTarget::new(profile(P), sources);
    f(&mut target);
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

fn icc(rel: &str, n: u8) -> Vec<u8> {
    let bytes = profile(rel);
    [
        format!("<< /Length {} /N {n} >>\nstream\n", bytes.len()).as_bytes(),
        &bytes[..],
        b"\nendstream",
    ]
    .concat()
}

/// 1 — catalog, 2 — pages, a 'page, content' pair per element of `pages`, then
/// `rest` from number `3 + 2·pages.len()`.
fn document(catalog: &str, pages: &[(&str, &[u8])], rest: Vec<Vec<u8>>) -> Document {
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        format!(
            "<< /Type /Pages /Count {} /Kids [{}] >>",
            pages.len(),
            kids.join(" ")
        )
        .into_bytes(),
    ];
    for (i, (extra, content)) in pages.iter().enumerate() {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents {} 0 R {extra} >>",
                4 + 2 * i
            )
            .into_bytes(),
        );
        objects.push(stream("", content));
    }
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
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

/// The stream operators `num` as rows 'operands operator'.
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

fn refused(name: &str, mut doc: Document, plan: &Plan, code: &str) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error:?}");
    assert!(!error.places.is_empty(), "{name}: {error}");
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
}

/// The run ends, the stream `num`, which no print shows, stays as written and is named.
fn held(name: &str, mut doc: Document, plan: &Plan, num: u32) -> Document {
    let object = |doc: &Document| {
        let found = doc.get(ifpdf_model::ObjId { num, r#gen: 0 }).expect("get");
        format!("{:?}", found.expect("object").body)
    };
    let before = object(&doc);
    let report = run(&mut doc, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(object(&doc), before, "{name}");
    let place = format!("obj {num} 0");
    let named = |w: &ifpdf_transform::Warning| {
        w.message.starts_with("not converted in full") && w.places == [place.as_str()]
    };
    assert!(report.warnings.iter().any(named), "{name}: {report}");
    doc
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 10 10]";

/// A form without its own resources in two calls with different `/DefaultRGB` of the callers —
/// `transform.context`.
#[test]
fn callers_with_different_default_rgb() {
    let doc = document(
        "",
        &[
            (
                "/Resources << /XObject << /Fm0 7 0 R >> /ColorSpace << /DefaultRGB [/ICCBased 8 0 R] >> >>",
                b"/Fm0 Do",
            ),
            ("/Resources << /XObject << /Fm0 7 0 R >> >>", b"/Fm0 Do"),
        ],
        vec![stream(FORM, b"1 0 0 rg 0 0 5 5 re f"), icc(WIDE, 3)],
    );
    refused("default", doc, &plan(|_| {}), code::CONTEXT);
}

/// An appearance `/D` reachable from two pages with different `/DefaultRGB` is held.
#[test]
fn uncalled_form_with_different_default_rgb() {
    let doc = document(
        "",
        &[
            (
                "/Annots [9 0 R] /Resources << /ColorSpace << /DefaultRGB [/ICCBased 8 0 R] >> >>",
                b"",
            ),
            ("/Annots [9 0 R]", b""),
        ],
        vec![
            stream(FORM, b"1 0 0 rg 0 0 5 5 re f"),
            icc(WIDE, 3),
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /F 4 /AP << /D << /On 7 0 R >> >> >>".to_vec(),
        ],
    );
    held("uncalled", doc, &plan(|_| {}), 7);
}

/// A non-printing annotation appearance — converted with the initial state.
#[test]
fn non_printing_appearance_converted() {
    let mut doc = document(
        "",
        &[("/Annots [5 0 R]", b"")],
        vec![
            b"<< /Type /Annot /Subtype /Square /Rect [0 0 5 5] /F 0 /AP << /N 6 0 R >> >>".to_vec(),
            stream(FORM, b"1 0 0 rg 0 0 5 5 re f"),
        ],
    );
    let report = run(&mut doc, &plan(|_| {}), &Limits::default()).expect("run");
    assert_eq!(report.uncalled.non_printing, 1, "{report}");
    let lines = ops(&doc, 6);
    assert!(lines[0].ends_with(" k"), "{lines:?}");
}

/// A form whose `/BBox` has no height, which no pass enters, is converted with the caller's `ri`: the same numbers as the same
/// form called visibly at the same `ri`, and different from those at Relative.
#[test]
fn hidden_form_uses_caller_intent() {
    let numbers = |page: &[u8], height: u8| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 5 {height}]");
        let mut doc = document(
            "",
            &[("/Resources << /XObject << /Fm0 5 0 R >> >>", page)],
            vec![stream(&dict, b"0.2 0.6 0.9 rg 0 0 5 5 re f")],
        );
        run(&mut doc, &plan(|_| {}), &Limits::default()).expect("run");
        ops(&doc, 5)[0].clone()
    };
    let hidden = numbers(b"/Perceptual ri /Fm0 Do", 0);
    let visible = numbers(b"/Perceptual ri /Fm0 Do", 5);
    let relative = numbers(b"/RelativeColorimetric ri /Fm0 Do", 5);
    assert_eq!(hidden, visible);
    assert_ne!(hidden, relative);
}

const OPM: &str = "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> >>";

/// Overprint `OP`/`op` + `OPM 1` with a zero after conversion: `Visible` — the DeviceN of the
/// process colourants; `Gs` — conversion and `transform.opm_zero`. ICC = P has the zero rule in
/// the source too (ISO 32000-2, 8.6.5.7): neither.
fn overprint(name: &str, make: &dyn Fn() -> Document) {
    let zero = name != "ICC = P";
    let mut doc = make();
    let report =
        run(&mut doc, &plan(|_| {}), &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        report.devicen + report.devicen_settings > 0,
        zero,
        "{name}: {report}"
    );
    let mut doc = make();
    let report = run(
        &mut doc,
        &plan(|t| t.overprint = Overprint::Gs),
        &Limits::default(),
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        report.warnings.iter().any(|w| w.code == code::OPM_ZERO),
        zero,
        "{name}: {report}"
    );
}

#[test]
fn overprint_text_stencil_and_identity() {
    let font = "/Font << /F0 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let page = |extra: &str, content: &'static [u8]| {
        let resources = format!("/Resources << {OPM} {extra} >>");
        move || document("", &[(&resources, content)], vec![])
    };
    overprint(
        "text fill",
        &page(font, b"/GS0 gs 1 0 0 rg BT /F0 9 Tf 0 Tr 1 1 Td (A) Tj ET"),
    );
    overprint(
        "text stroke",
        &page(font, b"/GS0 gs 1 0 0 RG BT /F0 9 Tf 1 Tr 1 1 Td (A) Tj ET"),
    );
    overprint(
        "inline stencil",
        &page("", b"/GS0 gs 1 0 0 rg BI /W 1 /H 1 /IM true ID \x00 EI"),
    );
    let stencil = || {
        document(
            "",
            &[(
                &format!("/Resources << {OPM} /XObject << /Im0 5 0 R >> >>"),
                b"/GS0 gs 1 0 0 rg /Im0 Do",
            )],
            vec![stream(
                "/Type /XObject /Subtype /Image /ImageMask true /Width 1 /Height 1 \
                 /BitsPerComponent 1",
                b"\x00",
            )],
        )
    };
    overprint("stencil Do", &stencil);
    let identity = || {
        document(
            "",
            &[(
                &format!("/Resources << {OPM} /ColorSpace << /CS0 [/ICCBased 5 0 R] >> >>"),
                b"/GS0 gs /CS0 cs 0.0 0.5 0.5 0 sc 0 0 5 5 re f",
            )],
            vec![icc(P, 4)],
        )
    };
    overprint("ICC = P", &identity);
}

/// Two pages draw one content stream, and the named space or the `/Default…` differs between
/// them: what paints in numbers that stay is a result as any other, so the stream cannot serve
/// both; where the space is the same, it does.
#[test]
fn pages_that_share_a_stream_in_two_spaces() {
    let cal = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";
    let make = |pages: [&str; 2], content: &str| {
        let page = |entries: &str| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] /Contents 5 0 R \
                 /Resources << /ColorSpace << {entries} >> >> >>"
            )
            .into_bytes()
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
            page(pages[0]),
            page(pages[1]),
            stream("", content.as_bytes()),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let (named, default) = (format!("/C {cal}"), format!("/DefaultGray {cal}"));
    let mut kept = plan(|_| {});
    kept.keep_unconverted = true;
    for (one, two, content) in [
        (named.as_str(), "/C /DeviceGray", "/C cs 0 0 50 50 re f"),
        (default.as_str(), "", "0.5 g 0 0 50 50 re f"),
    ] {
        for pages in [[one, two], [two, one]] {
            refused(content, make(pages, content), &plan(|_| {}), code::CONTEXT);
            let mut doc = make(pages, content);
            let before = ops(&doc, 5);
            let report = run(&mut doc, &kept, &Limits::default()).expect(content);
            assert_eq!(ops(&doc, 5), before, "{content}: {report}");
        }
        let mut doc = make([one, one], content);
        run(&mut doc, &plan(|_| {}), &Limits::default()).expect(content);
    }
}
