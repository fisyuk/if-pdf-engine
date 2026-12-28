//! Conversion to gray and RGB — equality in the target group, writing of the stream,
//! non-interference, identity ICC = P, initial colour, `/Default*`, overprint, P, refusals.
//!
use std::sync::Arc;

use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::{Bytes, Document, Limits as OpenLimits, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, ColorTarget, Limits, Model, Overprint, Plan, Sources, code, run,
};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";
const PSO: &str = "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC";

/// A plan of the model `model` with P by default (sGrey-v4, sRGB) and the repository's `sources`.
fn plan(model: Model, f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        _ => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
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

/// The document: 1 — catalog, 2 — pages, 3 — a page with a group `/CS` of the model and the
/// resources `resources`, 4 — content, 5 — an unused form with a group (it switches on the render's
/// compositor: a page group acts only with it), then `rest` (6…).
fn doc(model: Model, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let space = match model {
        Model::Gray => "/DeviceGray",
        _ => "/DeviceRGB",
    };
    let group = format!("/Group << /S /Transparency /CS {space} >>");
    grouped(&group, resources, content, rest)
}

/// [`doc`] with the page's own `/Group` entry, or none.
fn grouped(group: &str, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Document {
    let resources = if resources.contains("/XObject << ") {
        resources.replacen("/XObject << ", "/XObject << /TG 5 0 R ", 1)
    } else {
        format!("/XObject << /TG 5 0 R >> {resources}")
    };
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
             {group} /Resources << {resources} >> >>"
        )
        .into_bytes(),
        stream("", content.as_bytes()),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency >>",
            b"",
        ),
    ];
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

fn ops(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(show).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// The output O plates of page 1: `Profiles` item 6 (the model slot is P, the output O).
fn plates(doc: &Document, plan: &Plan, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let target = plan.colors.as_ref().expect("colors");
    let s = &target.sources;
    let o: Arc<[u8]> = [&s.cmyk[..], &[0u8][..]].concat().into();
    let (gray, rgb) = match target.model {
        Model::Gray => (target.destination.clone(), s.rgb.clone()),
        _ => (s.gray.clone(), target.destination.clone()),
    };
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.bpc = target.bpc;
    options.profiles = ifpdf_render::Profiles::new(gray, rgb, s.cmyk.clone(), o);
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

/// The largest divergence of the source and conversion plates at 8 and 16 bits.
fn worst(make: &dyn Fn() -> Document, plan: &Plan) -> (u16, u16) {
    let mut out = (0, 0);
    for bits in [ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen] {
        let source = make();
        let mut converted = make();
        run(&mut converted, plan, &Limits::default()).expect("run");
        let a = plates(&source, plan, bits);
        let b = plates(&converted, plan, bits);
        assert_eq!(a.len(), b.len());
        let w = a
            .iter()
            .zip(&b)
            .flat_map(|(x, y)| x.iter().zip(y).map(|(u, v)| u.abs_diff(*v)))
            .max()
            .unwrap_or(0);
        if bits == ifpdf_render::Bits::Eight {
            out.0 = w;
        } else {
            out.1 = w;
        }
    }
    out
}

/// The kinds of item 2 on one page: operators, `cs` Device, ICC resources, Cal, Lab, CalCMYK.
fn kinds(model: Model) -> Document {
    let content = "0.2 0.6 0.9 rg 0 0 1 1 re f 0.1 0.2 0.3 0.4 k 1 0 1 1 re f \
        0.5 g 2 0 1 1 re f 0.3 0.4 0.5 RG 0 0 m 10 10 l S 0 0 0 1 K 10 0 m 0 10 l S \
        /DeviceRGB cs 3 0 1 1 re f 0.1 0.9 0.4 sc 4 0 1 1 re f \
        /DeviceCMYK cs 5 0 1 1 re f 0.6 0.1 0 0.2 sc 6 0 1 1 re f \
        /I3 cs 7 0 1 1 re f 0.2 0.6 0.9 sc 8 0 1 1 re f \
        /I4 cs 0 1 1 1 re f 0.1 0.2 0.3 0.4 sc 1 1 1 1 re f \
        /CC cs 2 1 1 1 re f 0.1 0.2 0.3 0.4 sc 3 1 1 1 re f \
        /CG cs 0.5 sc 4 1 1 1 re f /CR cs 0.2 0.6 0.9 sc 5 1 1 1 re f \
        /L cs 50 20 -30 sc 6 1 1 1 re f /I1 cs 0.3 sc 7 1 1 1 re f";
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    let resources = format!(
        "/ColorSpace << /I3 [/ICCBased 6 0 R] /I4 [/ICCBased 7 0 R] /I1 [/ICCBased 8 0 R] \
         /CC [/CalCMYK << {wp} >>] /CG [/CalGray << {wp} /Gamma 2.2 >>] \
         /CR [/CalRGB << {wp} /Gamma [2.2 2.2 2.2] >>] /L [/Lab << {wp} >>] >>"
    );
    doc(
        model,
        &resources,
        content,
        vec![icc(WIDE, 3), icc(PSO, 4), icc(SGREY, 1)],
    )
}

/// The `/ColorSpace` entries of page 1 as rows 'name value'.
fn spaces(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    page.resources()
        .entries(ifpdf_model::Category::ColorSpace)
        .expect("entries")
        .value
        .iter()
        .map(|(k, v)| {
            let value = v.object().map_or_else(|| "?".to_string(), show);
            format!("{} {value}", String::from_utf8_lossy(k.as_bytes()))
        })
        .collect()
}

/// 'Nothing but <model> left' in the page stream and the operand count of `sc`/`SC` by the
/// current space (§8.6.8): operators of a foreign model, a `cs` operand and a resource value —
/// only the model's space (for RGB also DeviceGray).
fn only_model(name: &str, doc: &Document, model: Model, form: Option<u32>) {
    let resources = match form {
        Some(_) => form_spaces(doc),
        None => spaces(doc),
    };
    let n = |space: &str| match space {
        "/DeviceGray" => Some(1),
        "/DeviceRGB" => Some(3),
        "/DeviceCMYK" => Some(4),
        _ => None,
    };
    let allowed = |space: &str| match model {
        Model::Gray => space == "/DeviceGray",
        _ => space == "/DeviceRGB" || space == "/DeviceGray",
    };
    let (mut fill, mut stroke) = (Some(1), Some(1));
    let lines = match form {
        Some(num) => operators(doc, OpTarget::Stream(ifpdf_model::ObjId { num, r#gen: 0 }))
            .expect("operators")
            .iter()
            .map(|r| {
                let mut parts: Vec<String> = r.operands.iter().map(show).collect();
                parts.push(String::from_utf8_lossy(&r.name).into_owned());
                parts.join(" ")
            })
            .collect(),
        None => ops(doc),
    };
    for line in lines {
        let parts: Vec<&str> = line.split(' ').collect();
        let (op, operands) = parts.split_last().expect("op");
        let forbidden: &[&str] = match model {
            Model::Gray => &["rg", "RG", "k", "K"],
            _ => &["k", "K"],
        };
        assert!(!forbidden.contains(op), "{name}: {line}");
        match *op {
            "cs" | "CS" => {
                let operand = operands.first().copied().unwrap_or("");
                let space = match n(operand) {
                    Some(_) => operand.to_string(),
                    None => resources
                        .iter()
                        .find_map(|r| r.strip_prefix(&format!("{} ", &operand[1..])))
                        .unwrap_or("?")
                        .to_string(),
                };
                assert!(allowed(&space), "{name}: {line} → {space}");
                if *op == "cs" {
                    fill = n(&space);
                } else {
                    stroke = n(&space);
                }
            }
            "sc" | "scn" => assert_eq!(Some(operands.len()), fill, "{name}: {line}"),
            "SC" | "SCN" => assert_eq!(Some(operands.len()), stroke, "{name}: {line}"),
            _ => {}
        }
    }
}

/// `/Default*` of all three models in the full region — in the form's resources (on a page they
/// would rewrite the `/CS` of its group: a group ≠ the target — a refusal): everything is
/// converted, the entries are removed.
fn defaults(model: Model) -> Document {
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    let content = "0.5 g 0 0 1 1 re f 0.2 0.6 0.9 rg 1 0 1 1 re f 0.1 0.2 0.3 0.4 k 2 0 1 1 re f \
        /DeviceGray cs 3 0 1 1 re f 0.3 sc 4 0 1 1 re f /DeviceRGB cs 5 0 1 1 re f \
        0.1 0.9 0.4 sc 6 0 1 1 re f /DeviceCMYK cs 7 0 1 1 re f 0.6 0.1 0 0.2 sc 8 0 1 1 re f";
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << /ColorSpace << \
             /DefaultGray [/CalGray << {wp} /Gamma 1.8 >>] /DefaultRGB [/ICCBased 7 0 R] \
             /DefaultCMYK [/ICCBased 8 0 R] >> >>"
        ),
        content.as_bytes(),
    );
    doc(
        model,
        "/XObject << /Fm 6 0 R >>",
        "/Fm Do",
        vec![form, icc(WIDE, 3), icc(PSO, 4)],
    )
}

/// The `/ColorSpace` entries of form 6 0 R as rows 'name value'.
fn form_spaces(doc: &Document) -> Vec<String> {
    let parsed = doc
        .get(ifpdf_model::ObjId { num: 6, r#gen: 0 })
        .expect("get")
        .expect("form");
    let ifpdf_model::Body::Stream(form) = &parsed.body else {
        panic!("form");
    };
    let resources = form
        .dict
        .get(b"Resources")
        .and_then(Object::as_dict)
        .expect("resources");
    let Some(spaces) = resources.get(b"ColorSpace").and_then(Object::as_dict) else {
        return Vec::new();
    };
    spaces
        .iter()
        .map(|(k, v)| format!("{} {}", String::from_utf8_lossy(k.as_bytes()), show(v)))
        .collect()
}

/// (a′) Equality in the target group, 8 and 16 bits, ±1; the stream — the target model only; the
/// initial colour (painting before `sc` after `/DeviceCMYK cs`, after an ICC N = 4 resource and ICC
/// = P). P = WideGamut at `Rgb`: `/I3` and the form's `/DefaultRGB` — ICC = P.
#[test]
fn equal_in_target_group() {
    for (model, p) in [(Model::Gray, SGREY), (Model::Rgb, SRGB), (Model::Rgb, WIDE)] {
        let plan = plan(model, |t| t.destination = profile(p));
        for (name, make) in [
            ("kinds", &kinds as &dyn Fn(Model) -> Document),
            ("defaults", &defaults),
        ] {
            let name = format!("{model:?} {p} {name}");
            let (eight, sixteen) = worst(&|| make(model), &plan);
            assert!(eight <= 1 && sixteen <= 1, "{name}: {eight} {sixteen}");
            let mut converted = make(model);
            run(&mut converted, &plan, &Limits::default()).expect("run");
            only_model(&name, &converted, model, None);
        }
        let mut converted = defaults(model);
        let report = run(&mut converted, &plan, &Limits::default()).expect("run");
        // `/DefaultRGB` = P: DeviceRGB under it is not converted (identity) — the entry is not
        // removed (item 8: only if all uses of the region are converted).
        let kept: Vec<String> = form_spaces(&converted);
        let want_kept = usize::from(p == WIDE);
        assert_eq!(report.defaults_removed, 3 - want_kept, "{model:?} {p}");
        assert_eq!(kept.len(), want_kept, "{model:?} {p}: {kept:?}");
        assert!(
            kept.iter().all(|k| k.starts_with("DefaultRGB ")),
            "{model:?} {p}: {kept:?}"
        );
        only_model("defaults form", &converted, model, Some(6));
    }
}

/// Non-interference: `Gray` — DeviceGray without `/DefaultGray`; `Rgb` — DeviceRGB without
/// `/DefaultRGB` and DeviceGray without `/DefaultGray` — byte for byte.
#[test]
fn untouched_without_defaults() {
    let gray = "0.5 g 0 0 1 1 re f /DeviceGray cs 0.3 sc 1 0 1 1 re f 0.2 G 0 0 m 5 5 l S";
    let rgb = "0.2 0.6 0.9 rg 0 0 1 1 re f /DeviceRGB CS 0.1 0.2 0.3 SC 0 0 m 5 5 l S \
        0.5 g 1 0 1 1 re f /DeviceGray cs 0.3 sc 2 0 1 1 re f";
    for (model, content) in [(Model::Gray, gray), (Model::Rgb, rgb)] {
        // The form of the fixture is called: it would be left out otherwise.
        let mut d = doc(model, "", &format!("{content} /TG Do"), vec![]);
        let before = saved(&d);
        run(&mut d, &plan(model, |_| {}), &Limits::default()).expect("run");
        assert_eq!(saved(&d), before, "{model:?}");
    }
}

/// R3: ICCBased = P → the target's Device space, the numbers are the same; with `override_embedded`
/// — if the model's `sources` = P. Plates (8 and 16 bits, ±1) — and painting before `sc` after `/P
/// cs` (the initial colour); P = WideGamut at `Rgb`.
#[test]
fn icc_equal_to_destination_is_identity() {
    for (model, rel, n, numbers) in [
        (Model::Gray, SGREY, 1, "0.3"),
        (Model::Rgb, SRGB, 3, "0.2 0.6 0.9"),
        (Model::Rgb, WIDE, 3, "0.2 0.6 0.9"),
    ] {
        for over in [false, true] {
            let content = format!("/P cs 0 0 1 1 re f {numbers} sc 1 0 1 1 re f");
            let make = || {
                doc(
                    model,
                    "/ColorSpace << /P [/ICCBased 6 0 R] >>",
                    &content,
                    vec![icc(rel, n)],
                )
            };
            let plan = plan(model, |t| {
                t.destination = profile(rel);
                t.override_embedded = over;
                if over {
                    match model {
                        Model::Gray => t.sources.gray = profile(rel),
                        _ => t.sources.rgb = profile(rel),
                    }
                }
            });
            let (eight, sixteen) = worst(&make, &plan);
            assert!(
                eight <= 1 && sixteen <= 1,
                "{model:?} {rel} {over}: {eight} {sixteen}"
            );
            let mut d = make();
            run(&mut d, &plan, &Limits::default()).expect("run");
            let device = if model == Model::Gray {
                "/DeviceGray"
            } else {
                "/DeviceRGB"
            };
            assert_eq!(
                spaces(&d),
                vec![format!("P {device}")],
                "{model:?} {rel} {over}"
            );
            let lines = ops(&d);
            assert!(
                lines.contains(&format!("{numbers} sc")),
                "{model:?} {rel} {over}: {lines:?}"
            );
        }
    }
}

/// R4: `/DefaultGray` ≠ P at `Gray`, `/DefaultRGB` ≠ P at `Rgb` in a partial region (part of the
/// Device uses are in a soft mask) — `transform.context`.
#[test]
fn own_default_in_partly_converted_area() {
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    for (model, default, set) in [
        (
            Model::Gray,
            format!("/DefaultGray [/CalGray << {wp} /Gamma 1.8 >>]"),
            "0.5 g",
        ),
        (
            Model::Rgb,
            "/DefaultRGB [/ICCBased 10 0 R]".to_string(),
            "0.2 0.6 0.9 rg",
        ),
    ] {
        // The region is the shared indirect resource dictionary 7 0 R of form 8 0 R and of the soft
        // mask group 9 0 R; the page has no `/Default*` (the page group is the target's).
        let objects = vec![
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 7 0 R",
                format!("{set} 0 0 5 5 re f").as_bytes(),
            ),
            format!("<< /ColorSpace << {default} >> >>").into_bytes(),
            b"<< >>".to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 7 0 R \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                format!("{set} 0 0 1 1 re f").as_bytes(),
            ),
            icc(WIDE, 3),
        ];
        let mut d = doc(
            model,
            "/XObject << /Fm 6 0 R >> /ExtGState << /GS0 << /SMask << /S /Luminosity \
             /G 9 0 R >> >> >>",
            "/GS0 gs /Fm Do",
            objects,
        );
        let error = run(&mut d, &plan(model, |_| {}), &Limits::default()).expect_err("context");
        assert_eq!(error.code, code::CONTEXT, "{model:?}: {error}");
    }
}

/// R7: `OP`/`op` + `OPM 1` and a zero after conversion — at `Visible` there is neither a refusal
/// nor `transform.opm_zero`, `ExtGState` byte for byte, no DeviceN in the stream.
#[test]
fn overprint_has_no_t5() {
    for model in [Model::Gray, Model::Rgb] {
        let mut d = doc(
            model,
            "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> >> \
             /ColorSpace << /I1 [/ICCBased 6 0 R] >>",
            "/GS0 gs 0 0 0 rg 0 0 1 1 re f /I1 cs 0 sc 1 0 1 1 re f",
            vec![icc(SGREY, 1)],
        );
        let plan = plan(model, |t| t.overprint = Overprint::Visible);
        let report = run(&mut d, &plan, &Limits::default()).expect("run");
        assert!(
            report.warnings.iter().all(|w| w.code != code::OPM_ZERO),
            "{model:?}"
        );
        let lines = ops(&d);
        assert!(
            lines.iter().any(|l| l.split(' ').any(|t| t == "0")),
            "{model:?}: {lines:?}"
        );
        assert!(!saved(&d).windows(7).any(|w| w == b"DeviceN"), "{model:?}");
        let text = String::from_utf8_lossy(&saved(&d)).into_owned();
        assert!(
            text.contains("/GS0 << /OP true /op true /OPM 1 >>"),
            "{model:?}"
        );
    }
}

fn with_class(rel: &str, class: &[u8; 4]) -> Arc<[u8]> {
    let mut bytes = profile(rel).to_vec();
    bytes[12..16].copy_from_slice(class);
    bytes.into()
}

/// R1: P of a foreign model, class `link`, a LUT `scnr` with `AToB0Tag` only —
/// `transform.destination`; a matrix `mntr` and its copy with class `scnr`, `spac` — accepted.
#[test]
fn destination_profile() {
    let lut: Arc<[u8]> = profile("ifpdf-transform/tests/data/s172_gray_lut_scnr.icc");
    for (model, p, ok) in [
        (Model::Gray, profile(ISO), false),
        (Model::Gray, profile(SRGB), false),
        (Model::Rgb, profile(SGREY), false),
        (Model::Gray, with_class(SGREY, b"link"), false),
        (Model::Gray, lut, false),
        (Model::Gray, profile(SGREY), true),
        (Model::Gray, with_class(SGREY, b"scnr"), true),
        (Model::Gray, with_class(SGREY, b"spac"), true),
        (Model::Rgb, with_class(SRGB, b"scnr"), true),
        (Model::Rgb, with_class(SRGB, b"spac"), true),
    ] {
        let mut d = doc(model, "", "0 0 0 1 k 0 0 1 1 re f", vec![]);
        let plan = plan(model, |t| t.destination = p.clone());
        let result = run(&mut d, &plan, &Limits::default());
        match result {
            Ok(_) => assert!(ok, "{model:?} {:?}", &p[12..20]),
            Err(e) => {
                assert!(!ok, "{model:?} {:?}: {e}", &p[12..20]);
                assert_eq!(e.code, code::DESTINATION, "{e}");
            }
        }
    }
    // `sources.<model>` fails to parse with a valid P — the error names the source, not
    // P.
    for (model, name) in [(Model::Gray, "sources.gray"), (Model::Rgb, "sources.rgb")] {
        let d = doc(model, "", "0 0 0 1 k 0 0 1 1 re f", vec![]);
        let plan = plan(model, |t| {
            let broken: Arc<[u8]> = vec![0u8; 200].into();
            match model {
                Model::Gray => t.sources.gray = broken,
                _ => t.sources.rgb = broken,
            }
        });
        refused(name, d, &plan, code::DESTINATION, name, None);
    }
}

const XMP_PDFX: &[u8] = b"<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'><rdf:Description xmlns:q='http://www.npes.org/pdfx/ns/id/' q:GTS_PDFXVersion='PDF/X-4'/></rdf:RDF></x:xmpmeta>";

/// `run` refuses with the code `code` with the word `kind` in the text and a place with the word
/// `place`; the saved bytes after a failed `run` are the old ones (like `refused` in
/// `tests/refusals.rs`); `place` = `None` — a plan refusal, no place.
fn refused(
    name: &str,
    mut doc: Document,
    plan: &Plan,
    code: &str,
    kind: &str,
    place: Option<&str>,
) {
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    assert!(error.message.contains(kind), "{name}: {error}");
    match place {
        Some(place) => assert!(
            error.places.iter().any(|p| p.contains(place)),
            "{name}: {error} {:?}",
            error.places
        ),
        None => assert!(error.places.is_empty(), "{name}: {:?}", error.places),
    }
    assert_eq!(saved(&doc), before, "{name}: the document is changed");
}

/// Refusals at `Gray` and `Rgb`: a group with `/CS` ≠ the target, an image, `Drop` with
/// `/GTS_PDFXVersion` — the same code, the same kind and the same place; the saved bytes after a
/// failed `run` are the old ones.
#[test]
fn p1a_refusals() {
    for model in [Model::Gray, Model::Rgb] {
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1 1] /Group << /S /Transparency /I true /CS /DeviceCMYK >>",
            b"0 0 1 1 re f",
        );
        let image = stream(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceCMYK",
            &[10, 20, 30, 40],
        );
        refused(
            &format!("{model:?} group"),
            doc(model, "/XObject << /F 6 0 R >>", "/F Do", vec![form]),
            &plan(model, |_| {}),
            code::GROUP_SPACE,
            "group /CS",
            Some("obj 6 0"),
        );
        refused(
            &format!("{model:?} image"),
            doc(model, "/XObject << /Im 6 0 R >>", "/Im Do", vec![image]),
            &plan(model, |_| {}),
            code::IMAGE_ENCODE,
            "image",
            Some("obj 4 0"),
        );
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (x) /DestOutputProfile 5 0 R >>] /Metadata 6 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R >>".to_vec(),
            stream("", b"0 0 0 1 k 0 0 1 1 re f"),
            icc(ISO, 4),
            stream("/Type /Metadata /Subtype /XML", XMP_PDFX),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        let d = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
        let plan = plan(model, |t| {
            t.output_intent = Some(ifpdf_transform::OutputIntentRule::Drop)
        });
        refused(
            &format!("{model:?} pdfx"),
            d,
            &plan,
            code::CLAIM,
            "PDF/X",
            Some("PDF/X-4 XMP"),
        );
    }
}

/// The colour operator in effect at every `f` and `S` of page 1.
fn painted(doc: &Document) -> Vec<String> {
    let mut current = [String::new(), String::new()];
    let mut out = Vec::new();
    for op in ops(doc) {
        match op.rsplit(' ').next().unwrap_or_default() {
            "g" | "rg" | "k" | "cs" | "sc" | "scn" => current[0] = op,
            "G" | "RG" | "K" | "CS" | "SC" | "SCN" => current[1] = op,
            "f" => out.push(current[0].clone()),
            "S" => out.push(current[1].clone()),
            _ => {}
        }
    }
    out
}

/// Under a `/DefaultGray` the RGB target writes `rg`/`RG`; the `/Default*` of the space written
/// goes, also from a pattern cell whose own content does not use that space.
///
///
///
#[test]
fn black_paint_at_gray_and_rgb() {
    let wp = "/WhitePoint [0.9642 1 0.8249]";
    let gray = ifpdf_color::transform_api::cal_profile_bytes(
        [0.9642, 1.0, 0.8249],
        [0.0; 3],
        &[1.0],
        None,
    );
    let content = "0.2 0.7 0.1 0.1 k 0 0 1 1 re f 0.2 0.7 0.1 0.1 K 0 0 m 5 5 l S \
        /I3 cs 0.5 0.1 0.1 sc 1 0 1 1 re f /L cs 40 40 20 sc 2 0 1 1 re f \
        0.99 g 3 0 1 1 re f /Sp cs 0.5 scn 4 0 1 1 re f /O gs 0 0 0 0.8 k 5 0 1 1 re f \
        /Pattern cs /T scn 6 0 1 1 re f";
    for model in [Model::Gray, Model::Rgb] {
        let mut plan = plan(model, |_| {});
        plan.black = Some(BlackPaint {
            text: true,
            vector: true,
            threshold_l: 90.0,
            threshold_c: 3.0,
            sources: Arc::new(ifpdf_color::Profiles::new(
                profile(SGREY),
                profile(SRGB),
                profile(ISO),
                profile(ISO),
            )),
        });
        // The cell paints with a space other than the one its black is written in.
        let (own, cell) = match model {
            Model::Gray => ("DefaultGray", "0 0 0 rg 0 0 1 1 re f"),
            _ => ("DefaultRGB", "0 g 0 0 1 1 re f"),
        };
        for default in [false, true] {
            let (page, defaults) = match default {
                true => (
                    "/DefaultGray [/ICCBased 8 0 R]",
                    "/DefaultGray [/ICCBased 8 0 R] /DefaultRGB [/ICCBased 6 0 R]",
                ),
                false => ("", ""),
            };
            let resources = format!(
                "/ColorSpace << {page} /I3 [/ICCBased 6 0 R] /L [/Lab << {wp} >>] \
                 /Sp [/Separation /Spot /DeviceCMYK 7 0 R] >> \
                 /ExtGState << /O << /op true /OP true /OPM 1 >> >> /Pattern << /T 9 0 R >>"
            );
            // No page group: a Device group under a converted /Default* is refused.
            let mut d = grouped(
                "",
                &resources,
                content,
                vec![
                    icc(WIDE, 3),
                    b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>"
                        .to_vec(),
                    stream("/N 1", &gray),
                    stream(
                        &format!(
                            "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 \
                             /YStep 1 /Resources << /ColorSpace << {defaults} >> >>"
                        ),
                        cell.as_bytes(),
                    ),
                ],
            );
            run(&mut d, &plan, &Limits::default()).expect("run");
            let want = match (model, default) {
                (Model::Rgb, true) => ["0 0 0 rg", "0 0 0 RG", "1 1 1 rg"],
                _ => ["0 g", "0 G", "1 g"],
            };
            let [fill, stroke, white] = want;
            assert_eq!(
                painted(&d),
                [fill, stroke, fill, fill, white, "0.5 scn", fill, "/T scn"],
                "{model:?} /DefaultGray {default}"
            );
            let cell = d
                .get(ifpdf_model::ObjId::new(9, 0))
                .expect("cell")
                .expect("cell");
            let ifpdf_model::Body::Stream(cell) = &cell.body else {
                panic!("the cell is a stream");
            };
            let left = cell
                .dict
                .get(b"Resources")
                .and_then(Object::as_dict)
                .and_then(|resources| resources.get(b"ColorSpace"))
                .and_then(Object::as_dict)
                .and_then(|spaces| spaces.get(own.as_bytes()));
            assert_eq!(left, None, "{model:?}: /{own} of the cell");
        }
    }
}
