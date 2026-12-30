//! The flatten step in `run`. Synthetic 72 ppi, the raster test (check 2) — also 150. P —
//! `ISOcoated_v2_bas.ICC`; 'colour' — CMYK on P with `bpc: true` (as the gs mode), 'flatten' —
//! `Flatten` of the gs mode (T17: `Render`, 32 components).
use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_color::{Intent, Profiles};
use ifpdf_content::edit::annots::{Annotations as AnnotationPlan, Purpose, Types};
use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Annotations, Color, Flatten, Target};
use ifpdf_model::{Body, Bytes, Dict, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    BlackPaint, Blend, ColorTarget, Limits, Model, Plan, Report, Sources, code, run,
};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

fn p() -> Arc<[u8]> {
    profile("ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
}

fn sources() -> Sources {
    Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        p(),
    )
}

/// Colour: CMYK on P, BPC as in the gs mode.
fn colors() -> ColorTarget {
    let mut target = ColorTarget::new(p(), sources());
    target.bpc = true;
    target
}

/// Flatten of the gs mode (T17) at `ppi`.
fn flatten_at(ppi: u32) -> Flatten {
    let sources = sources();
    Flatten {
        ppi,
        color: Color {
            gray: sources.gray,
            rgb: sources.rgb,
            cmyk: p(),
            target: Target::Cmyk,
            bpc: false,
            management: Default::default(),
        },
        annotations: Annotations::Render,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 32,
    }
}

fn plan(colors: Option<ColorTarget>, flatten: Option<Flatten>) -> Plan {
    let mut plan = Plan::default();
    plan.colors = colors;
    plan.flatten = flatten;
    plan
}

fn obj(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(Bytes::from(document(objects)), &OpenLimits::default()).expect("open")
}

/// The write after flatten (T11).
fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions {
        strip_unreachable: true,
        ..SaveOptions::default()
    })
    .expect("save")
    .bytes
    .to_vec()
}

fn reopened(doc: &Document) -> Document {
    Document::open(Bytes::from(saved(doc)), &OpenLimits::default()).expect("reopen")
}

fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// A `/G` state with `ca 0.5` — object 5 in [`page_doc`].
const ALPHA: &str = "<< /Type /ExtGState /ca 0.5 /CA 0.5 >>";
/// A process colour, then a transparent rectangle.
const PAINT: &str = "0.2 0.4 0 0 k 0 0 100 100 re f /G gs 1 0 0 rg 10 10 50 50 re f";
/// Opaque content.
const OPAQUE: &str = "0.2 0.4 0 0 k 0 0 100 100 re f";

/// One page 100×100: catalog 1, tree 2, page 3 (`page` — extra keys;
/// `/Resources` — `/ExtGState << /G 5 0 R >>` and `resources`), content 4, `ALPHA` — 5,
/// `rest` — from 6.
fn page_doc(page: &str, resources: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /ExtGState << /G 5 0 R >> {resources} >> {page} >>"
        )
        .into_bytes(),
        stream_object(content.as_bytes(), ""),
        obj(ALPHA),
    ];
    objects.extend(rest);
    objects
}

/// A spot colourant `/SA` under transparency (a DeviceN raster).
fn spot_doc() -> Vec<Vec<u8>> {
    page_doc(
        "",
        "/ColorSpace << /SA 6 0 R >>",
        "0.2 0.4 0 0 k 0 0 100 100 re f /G gs /SA cs 1 scn 10 10 50 50 re f",
        vec![obj(
            "[/Separation /SpotA /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
             /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>]",
        )],
    )
}

/// Painted printing marks on a flattenable page (`Render`, P2).
fn markup_doc() -> Vec<Vec<u8>> {
    page_doc(
        "/Annots [6 0 R]",
        "",
        PAINT,
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 7 0 R >> >>"),
            stream_object(
                b"0 0 1 0 k 0 0 20 20 re f",
                "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
            ),
        ],
    )
}

/// Neutralization only: `/G` in the resources does not paint.
fn neutral_doc() -> Vec<Vec<u8>> {
    page_doc("", "", OPAQUE, Vec::new())
}

/// A flattenable page with `/PieceInfo` without `/LastModified`.
fn piece_doc() -> Vec<Vec<u8>> {
    page_doc(
        "/PieceInfo << /App << /LastModified (D:20200101000000Z) /Private 1 >> >>",
        "",
        PAINT,
        Vec::new(),
    )
}

fn ok(objects: &[Vec<u8>], plan: &Plan) -> (Report, Document) {
    let mut doc = open(objects);
    let report = run(&mut doc, plan, &Limits::default()).expect("run");
    (report, doc)
}

/// A `run` refusal; the document after the refusal is byte for byte the old one.
fn refused(objects: &[Vec<u8>], plan: &Plan) -> ifpdf_transform::Error {
    let mut doc = open(objects);
    let before = saved(&doc);
    let error = run(&mut doc, plan, &Limits::default()).expect_err("refusal");
    assert_eq!(saved(&doc), before, "{error}: the document is as before");
    error
}

fn parsed(doc: &Document, id: ObjId) -> Body {
    doc.get(id)
        .expect("read")
        .expect("the object exists")
        .body
        .clone()
}

fn page_dict(doc: &Document, number: usize) -> Dict {
    doc.page(number)
        .expect("page")
        .expect("the page reads")
        .dict()
        .clone()
}

/// A value with resolved references (a stream — the dictionary and the data).
fn resolved(doc: &Document, value: &Object, depth: usize) -> String {
    assert!(depth < 32, "depth");
    match value {
        Object::Ref(target) => match parsed(doc, *target) {
            Body::Object(object) => resolved(doc, &object, depth + 1),
            Body::Stream(stream) => format!(
                "stream {} {:?}",
                resolved(doc, &Object::Dict(stream.dict.clone()), depth + 1),
                &stream.data[..]
            ),
        },
        Object::Dict(dict) => {
            let items: Vec<String> = dict
                .iter()
                .map(|(key, value)| {
                    format!(
                        "/{} {}",
                        String::from_utf8_lossy(key.as_bytes()),
                        resolved(doc, value, depth + 1)
                    )
                })
                .collect();
            format!("<< {} >>", items.join(" "))
        }
        Object::Array(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|item| resolved(doc, item, depth + 1))
                .collect();
            format!("[{}]", items.join(" "))
        }
        other => format!("{other:?}"),
    }
}

/// The data of the page's `/Contents` streams in order.
fn contents(doc: &Document, number: usize) -> Vec<Vec<u8>> {
    let refs = match page_dict(doc, number).get(b"Contents") {
        Some(Object::Ref(target)) => vec![*target],
        Some(Object::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Object::Ref(target) => Some(*target),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    refs.into_iter()
        .map(|target| match parsed(doc, target) {
            Body::Stream(stream) => stream.data.to_vec(),
            Body::Object(_) => panic!("the content is a stream"),
        })
        .collect()
}

/// The flatten raster images: the dictionary with resolved references and the stream data.
fn rasters(doc: &Document, report: &Report) -> Vec<(String, Vec<u8>)> {
    report
        .flatten
        .as_ref()
        .expect("Report::flatten")
        .images
        .iter()
        .map(|image| match parsed(doc, *image) {
            Body::Stream(stream) => (
                resolved(doc, &Object::Dict(stream.dict.clone()), 0),
                stream.data.to_vec(),
            ),
            Body::Object(_) => panic!("the image is a stream"),
        })
        .collect()
}

/// The transparency keys of ISO 15930-4 §6.16 and `/CA`, `/ca`, `/BM` of annotation dictionaries in
/// everything reachable from the pages (except the `/Group` of the page dictionary, T2): a copy of
/// `tests/common::residual` of `ifpdf-flatten`.
fn residual(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut stack: Vec<(String, Object)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = doc.page(number).expect("page").expect("the page reads");
        stack.push((format!("стр. {number}"), Object::Dict(page.dict().clone())));
        stack.push((
            format!("resources of page {number}"),
            Object::Dict(page.resources().dict().clone()),
        ));
    }
    while let Some((at, object)) = stack.pop() {
        match object {
            Object::Ref(target) => {
                if !seen.insert(target) {
                    continue;
                }
                let Some(parsed) = doc.get(target).expect("read") else {
                    continue;
                };
                let place = format!("{} {}", target.num, target.r#gen);
                match &parsed.body {
                    Body::Object(object) => stack.push((place, object.clone())),
                    Body::Stream(stream) => stack.push((place, Object::Dict(stream.dict.clone()))),
                }
            }
            Object::Dict(dict) => {
                let page = dict.get(b"Type").and_then(Object::as_name) == Some(b"Page");
                for key in [&b"CA"[..], b"ca"] {
                    if let Some(value) = dict.get(key)
                        && number(value).is_some_and(|value| value != 1.0)
                    {
                        out.push(format!("{at}: /{}", String::from_utf8_lossy(key)));
                    }
                }
                if let Some(blend) = dict.get(b"BM")
                    && !matches!(blend.as_name(), Some(b"Normal" | b"Compatible"))
                {
                    out.push(format!("{at}: /BM"));
                }
                if let Some(mask) = dict.get(b"SMask")
                    && mask.as_name() != Some(b"None")
                {
                    out.push(format!("{at}: /SMask"));
                }
                if let Some(flag) = dict.get(b"SMaskInData")
                    && number(flag) != Some(0.0)
                {
                    out.push(format!("{at}: /SMaskInData"));
                }
                if !page
                    && let Some(group) = dict.get(b"Group")
                    && group_transparency(doc, group)
                {
                    out.push(format!("{at}: /Group /S /Transparency"));
                }
                for (_, value) in dict.iter() {
                    stack.push((at.clone(), value.clone()));
                }
            }
            Object::Array(items) => {
                for item in items {
                    stack.push((at.clone(), item));
                }
            }
            _ => {}
        }
    }
    out.sort();
    out
}

fn group_transparency(doc: &Document, group: &Object) -> bool {
    let dict = match group {
        Object::Dict(dict) => dict.clone(),
        Object::Ref(target) => match doc.get(*target).expect("read").as_deref() {
            Some(parsed) => match &parsed.body {
                Body::Object(Object::Dict(dict)) => dict.clone(),
                _ => return false,
            },
            None => return false,
        },
        _ => return false,
    };
    dict.get(b"S").and_then(Object::as_name) == Some(b"Transparency")
}

fn number(value: &Object) -> Option<f64> {
    match value {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// Check 1: `run` with flatten only is byte for byte equal to `flatten`; a flattenable page with
/// `/PieceInfo` gets `/LastModified` (ISO 32000-2 §7.7.3.3, Table 31).
#[test]
fn run_with_flatten_alone_is_flatten() {
    let flatten = flatten_at(72);
    for (name, objects) in [
        ("spot", spot_doc()),
        ("markup", markup_doc()),
        ("neutral", neutral_doc()),
        ("piece", piece_doc()),
    ] {
        let (report, doc) = ok(&objects, &plan(None, Some(flatten.clone())));
        let mut alone = open(&objects);
        let expected = ifpdf_flatten::flatten(
            &mut alone,
            &flatten,
            &ifpdf_flatten::Limits::for_ppi(flatten.ppi),
        )
        .expect("flatten");
        assert_eq!(report.flatten.as_ref(), Some(&expected), "{name}");
        assert_eq!(saved(&doc), saved(&alone), "{name}");
    }
    let (_, doc) = ok(&piece_doc(), &plan(None, Some(flatten)));
    assert!(
        page_dict(&reopened(&doc), 1).get(b"LastModified").is_some(),
        "/LastModified of a flattenable page with /PieceInfo"
    );
}

/// Two pages: a shared indirect `/Resources` (a residual `/G`, a `/ColorSpace` with ICCBased,
/// a form), page 1 is flattened, page 2 is RGB with no transparency.
fn two_pages() -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources 5 0 R >>",
        ),
        obj(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 7 0 R /Resources 5 0 R >>",
        ),
        obj(
            "<< /ExtGState << /G 8 0 R >> /ColorSpace << /CS0 [/ICCBased 9 0 R] >> \
             /XObject << /Fm 10 0 R >> >>",
        ),
        stream_object(b"/G gs 1 0 0 rg 10 10 50 50 re f /Fm Do", ""),
        stream_object(
            b"0 0 1 rg 20 20 30 30 re f /CS0 cs 0 1 0 sc 0 0 10 10 re f /Fm Do",
            "",
        ),
        obj(ALPHA),
        stream_object(&sources().rgb, "/N 3"),
        stream_object(
            b"0 1 0 rg 0 0 10 10 re f",
            "/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources << >>",
        ),
    ]
}

/// Check 2: Colour and flatten: the raster as `flatten` makes it of the converted document, no
/// residual keys, page 2 and the form as with colour alone, page 1 — the raster only, no copies
/// of its content.
#[test]
fn colors_and_flatten() {
    let objects = two_pages();
    let (color_report, color_only) = ok(&objects, &plan(Some(colors()), None));
    assert!(
        color_report.resources > 0,
        "the colour is written by the /ColorSpace entry"
    );
    for ppi in [72, 150] {
        let flatten = flatten_at(ppi);
        let (report, doc) = ok(&objects, &plan(Some(colors()), Some(flatten.clone())));
        let (_, mut flat_only) = ok(&objects, &plan(Some(colors()), None));
        let flat_report = run(
            &mut flat_only,
            &plan(None, Some(flatten)),
            &Limits::default(),
        )
        .expect("flatten");
        let flat = report.flatten.as_ref().expect("Report::flatten");
        assert_eq!(flat.pages.len(), 1, "{ppi}");
        assert_eq!(flat.pages[0].page, 0);
        // (a)
        assert_eq!(
            rasters(&doc, &report),
            rasters(&flat_only, &flat_report),
            "{ppi}"
        );
        // (b)
        assert_eq!(residual(&doc), Vec::<String>::new(), "{ppi}");
        assert_eq!(residual(&reopened(&doc)), Vec::<String>::new(), "{ppi}");
        // (v)
        assert_eq!(contents(&doc, 2), contents(&color_only, 2), "{ppi}");
        assert_eq!(parsed(&doc, id(10)), parsed(&color_only, id(10)), "{ppi}");
        // (g)
        let page = page_dict(&doc, 1);
        assert!(page.get(b"Group").is_none());
        let resources = match page.get(b"Resources") {
            Some(Object::Dict(dict)) => dict.clone(),
            other => panic!("direct /Resources: {other:?}"),
        };
        let keys: Vec<&[u8]> = resources.iter().map(|(key, _)| key.as_bytes()).collect();
        assert_eq!(keys, vec![&b"XObject"[..]]);
        let images: Vec<Object> = match resources.get(b"XObject") {
            Some(Object::Dict(dict)) => dict.iter().map(|(_, value)| value.clone()).collect(),
            other => panic!("/XObject: {other:?}"),
        };
        assert_eq!(images, vec![Object::Ref(flat.images[0])]);
        assert!(matches!(page.get(b"Contents"), Some(Object::Ref(_))));
        assert_eq!(contents(&doc, 1), contents(&flat_only, 1), "{ppi}");
        // (d)
        let out = reopened(&doc);
        let gone = [
            b"/G gs 1 0 0 rg 10 10 50 50 re f /Fm Do".to_vec(),
            contents(&color_only, 1).concat(),
        ];
        for num in 1..out.store().next_id().num {
            if let Some(parsed) = out.get(id(num)).expect("read")
                && let Body::Stream(stream) = &parsed.body
            {
                assert!(
                    !gone.contains(&stream.data.to_vec()),
                    "{ppi}: a copy of the content of page 1 — object {num}"
                );
            }
        }
    }
}

/// Seven boxes of 20 × 20 pt in a row.
const BOXES: &str = "0 0 0 rg 0 0 20 20 re f 0 0 0 1 k 20 0 20 20 re f 0 g 40 0 20 20 re f \
    /K cs 0 0 0 1 sc 60 0 20 20 re f /R cs 0.8 0.3 0.2 sc 80 0 20 20 re f \
    0.3 0.5 0.1 0.2 k 100 0 20 20 re f 0.5 g 120 0 20 20 re f";

/// The process plates of page `number` at the centres of [`BOXES`], 72 ppi (1 pixel is 1 pt).
fn centres(doc: &Document, number: usize) -> Vec<Vec<u8>> {
    let sources = sources();
    let mut options = ifpdf_render::Options::new(72);
    options.bpc = true;
    options.profiles = ifpdf_render::Profiles::new(sources.gray, sources.rgb, p(), p());
    let page = doc.page(number).expect("page").expect("the page reads");
    let plates = ifpdf_render::render(doc, &page, &options)
        .expect("render")
        .plates;
    (0..7)
        .map(|index| {
            plates
                .planes
                .iter()
                .map(|plane| match &plane.samples {
                    ifpdf_render::Samples::U8(samples) => samples[10 * 160 + 20 * index + 10],
                    ifpdf_render::Samples::U16(_) => panic!("8 bits"),
                })
                .collect()
        })
        .collect()
}

/// A page the raster replaces has the colours of the same marks left as vector. Page 1 has a
/// painted transparent mark and a `/DeviceRGB` page group, page 2 neither.
#[test]
fn raster_equals_vector() {
    let page = |contents: u32, group: &str| {
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 20] /Contents {contents} 0 R \
             /Resources << /ColorSpace << /R [/ICCBased 7 0 R] /K [/ICCBased 8 0 R] >> \
             /ExtGState << /G0 << /ca 0.5 >> >> >> {group} >>"
        ))
    };
    let mark = format!("{BOXES} /G0 gs 0 0 0 0 k 158 0 2 2 re f");
    let objects = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        page(5, "/Group << /S /Transparency /CS /DeviceRGB >>"),
        page(6, ""),
        stream_object(mark.as_bytes(), ""),
        stream_object(BOXES.as_bytes(), ""),
        stream_object(&profile("ifpdf-color/profiles/sRGB.icc"), "/N 3"),
        stream_object(
            &profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"),
            "/N 4",
        ),
    ];
    let mut target = colors();
    target.blend = Some(Blend::Replace);
    let (report, doc) = ok(&objects, &plan(Some(target), Some(flatten_at(72))));
    let pages: Vec<u32> = report
        .flatten
        .expect("Report::flatten")
        .pages
        .iter()
        .map(|page| page.page)
        .collect();
    assert_eq!(pages, [0]);
    let (raster, vector) = (centres(&doc, 1), centres(&doc, 2));
    for (index, (a, b)) in raster.iter().zip(&vector).enumerate() {
        assert!(
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1),
            "box {index}: raster {a:?}, vector {b:?}"
        );
    }
}

/// Two pages with their own resources and the group `group1` / `group2`: page 1 is flattened.
fn grouped(group1: &str, group2: &str) -> Vec<Vec<u8>> {
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 5 0 R \
             /Resources << /ExtGState << /G 7 0 R >> >> /Group {group1} >>"
        )
        .into_bytes(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R \
             /Resources << >> /Group {group2} >>"
        )
        .into_bytes(),
        stream_object(b"/G gs 1 0 0 rg 10 10 50 50 re f", ""),
        stream_object(b"0 0 1 rg 20 20 30 30 re f", ""),
        obj(ALPHA),
    ]
}

const GROUP_CMYK: &str = "<< /S /Transparency /CS /DeviceCMYK >>";

/// Check 3: The page group: removed from a flattenable page, for a non-flattenable one — as with
/// colour alone; the RGB group of a flattenable page waits for the caller's choice of `blend`, as
/// without flatten.
#[test]
fn page_group() {
    let objects = grouped(GROUP_CMYK, GROUP_CMYK);
    let (_, color_only) = ok(&objects, &plan(Some(colors()), None));
    let (_, doc) = ok(&objects, &plan(Some(colors()), Some(flatten_at(72))));
    assert!(page_dict(&doc, 1).get(b"Group").is_none());
    let group = |doc: &Document| {
        resolved(
            doc,
            page_dict(doc, 2).get(b"Group").expect("/Group of page 2"),
            0,
        )
    };
    assert_eq!(group(&doc), group(&color_only));

    let objects = grouped("<< /S /Transparency /CS /DeviceRGB >>", GROUP_CMYK);
    let error = refused(&objects, &plan(Some(colors()), Some(flatten_at(72))));
    assert_eq!(error.code, code::GROUP_SPACE, "{error}");
    assert!(error.places.contains(&"page 1".to_string()), "{error:?}");
    let mut target = colors();
    target.blend = Some(Blend::Replace);
    let (_, doc) = ok(&objects, &plan(Some(target), Some(flatten_at(72))));
    assert!(page_dict(&doc, 1).get(b"Group").is_none());
    assert_eq!(parsed(&doc, id(6)), parsed(&color_only, id(6)));
    assert_ne!(parsed(&doc, id(6)), parsed(&open(&objects), id(6)));
}

/// A flattenable page with a painted annotation: the appearance is RGB and ICCBased `/CS0`; `own` —
/// the appearance has its own `/Resources`, otherwise `/CS0` is from the page resources.
fn kept(own: bool) -> Vec<Vec<u8>> {
    let view = b"1 0 0 rg 0 0 10 10 re f /CS0 cs 0 1 0 sc 0 0 5 5 re f";
    let (page_space, view_dict) = if own {
        (
            "",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20] \
             /Resources << /ColorSpace << /CS0 [/ICCBased 8 0 R] >> >>",
        )
    } else {
        (
            "/ColorSpace << /CS0 [/ICCBased 8 0 R] >>",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
        )
    };
    page_doc(
        "/Annots [6 0 R]",
        page_space,
        PAINT,
        vec![
            obj("<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 /AP << /N 7 0 R >> >>"),
            stream_object(view, view_dict),
            stream_object(&sources().rgb, "/N 3"),
        ],
    )
}

/// Check 4: `Keep` on a flattenable page: the appearance as with colour alone, the annotation
/// stays; the appearance names without its own `/Resources` in the new page `/Resources` — the same
/// values.
#[test]
fn kept_annotation_on_flattened_page() {
    let mut flatten = flatten_at(72);
    flatten.annotations = Annotations::Keep;
    for own in [true, false] {
        let objects = kept(own);
        let color_alone = run(
            &mut open(&objects),
            &plan(Some(colors()), None),
            &Limits::default(),
        );
        let Ok(_) = color_alone else {
            let error = refused(&objects, &plan(Some(colors()), Some(flatten.clone())));
            assert_eq!(
                Err(error),
                color_alone,
                "{own}: a refusal as for one colour"
            );
            continue;
        };
        let (_, color_only) = ok(&objects, &plan(Some(colors()), None));
        let (report, doc) = ok(&objects, &plan(Some(colors()), Some(flatten.clone())));
        assert_eq!(report.flatten.as_ref().map(|f| f.pages.len()), Some(1));
        assert_eq!(parsed(&doc, id(7)), parsed(&color_only, id(7)), "{own}");
        assert_eq!(
            page_dict(&doc, 1).get(b"Annots"),
            Some(&Object::Array(vec![Object::Ref(id(6))]))
        );
        if !own {
            let space = |doc: &Document| {
                let page = doc.page(1).expect("page").expect("the page reads");
                let resources = page.resources().dict().clone();
                let spaces = resources.get(b"ColorSpace").expect("/ColorSpace").clone();
                let spaces = match spaces {
                    Object::Ref(target) => match parsed(doc, target) {
                        Body::Object(Object::Dict(dict)) => dict,
                        other => panic!("{other:?}"),
                    },
                    Object::Dict(dict) => dict,
                    other => panic!("{other:?}"),
                };
                resolved(doc, spaces.get(b"CS0").expect("/CS0"), 0)
            };
            assert_eq!(space(&doc), space(&color_only));
        }
    }
}

fn black() -> BlackPaint {
    let sources = sources();
    BlackPaint {
        text: true,
        vector: true,
        threshold_l: 90.0,
        threshold_c: 3.0,
        sources: Arc::new(Profiles::new(sources.gray, sources.rgb, p(), p())),
    }
}

/// Annotations: keep the subtypes `keep`, remove the rest (no stamping).
fn annotations(keep: Types) -> AnnotationPlan {
    AnnotationPlan {
        keep,
        stamp: Types::None,
        purpose: Purpose::Print,
    }
}

/// The page of [`piece_doc`] with a Separation and a DeviceN, both over DeviceCMYK, beside the
/// transparent mark: a partial inks scope takes the first and leaves the second.
fn inks_doc() -> Vec<Vec<u8>> {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>";
    page_doc(
        "",
        &format!(
            "/ColorSpace << /SA [/Separation /SpotA /DeviceCMYK {tint}] \
             /NB [/DeviceN [/SpotB] /DeviceCMYK {tint}] >>"
        ),
        "/SA cs 1 scn 0 0 30 100 re f /NB cs 1 scn 30 0 30 100 re f \
         /G gs 1 0 0 rg 10 10 50 50 re f",
        Vec::new(),
    )
}

fn all_spots() -> ifpdf_inks::Convert {
    ifpdf_inks::Convert {
        inks: vec!["*".to_string()],
        ..Default::default()
    }
}

/// `run` equals two calls, `run` without `flatten` and `ifpdf_flatten::flatten`: the saved
/// bytes and `Report::flatten`. The plans differ by the code of the steps before the
/// flattening: colours, black within them, inks within them, black alone, inks alone.
#[test]
fn run_is_two_calls() {
    let mut target = colors();
    target.intent = Some(Intent::Perceptual);
    target.override_embedded = true;
    target.keep_black.cmyk = ifpdf_color::KeepCmyk::Pure;
    let fields = plan(Some(target), None);
    let mut with_black = plan(Some(colors()), None);
    with_black.black = Some(black());
    let mut with_inks = plan(Some(colors()), None);
    with_inks.inks = Some(all_spots());
    with_inks.inks_scope.device_n = false;
    let mut black_alone = Plan::default();
    black_alone.black = Some(black());
    let mut inks_alone = Plan::default();
    inks_alone.inks = Some(all_spots());
    for (name, objects, plan) in [
        ("fields", piece_doc(), fields),
        ("black", piece_doc(), with_black),
        ("inks", inks_doc(), with_inks),
        ("black alone", piece_doc(), black_alone),
        ("inks alone", inks_doc(), inks_alone),
    ] {
        let flatten = flatten_at(72);
        let (_, mut apart) = ok(&objects, &plan);
        let expected = ifpdf_flatten::flatten(
            &mut apart,
            &flatten,
            &ifpdf_flatten::Limits::for_ppi(flatten.ppi),
        )
        .expect("flatten");
        assert_eq!(expected.pages.len(), 1, "{name}");
        let mut together = plan;
        together.flatten = Some(flatten);
        let (report, doc) = ok(&objects, &together);
        assert_eq!(report.flatten, Some(expected), "{name}");
        assert_eq!(saved(&doc), saved(&apart), "{name}");
    }
}

/// Two pages, page 1 transparent, and an `/AcroForm` with `/NeedAppearances true`, whose text field
/// with an RGB `/DA` has its widget on page `widget`.
fn field_doc(widget: u32) -> Vec<Vec<u8>> {
    let page = |number: u32, contents: u32| {
        let annots = if number == widget {
            "/Annots [8 0 R]"
        } else {
            ""
        };
        obj(&format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} 0 R \
             /Resources << {} >> {annots} >>",
            if number == 1 {
                "/ExtGState << /G 7 0 R >>"
            } else {
                ""
            }
        ))
    };
    vec![
        obj("<< /Type /Catalog /Pages 2 0 R \
             /AcroForm << /Fields [8 0 R] /NeedAppearances true >> >>"),
        obj("<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>"),
        page(1, 5),
        page(2, 6),
        stream_object(PAINT.as_bytes(), ""),
        stream_object(OPAQUE.as_bytes(), ""),
        obj(ALPHA),
        obj(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (a) /Rect [10 10 30 30] /F 4 \
             /DA (/Helv 12 Tf 0 0 1 rg) /AP << /N 9 0 R >> >>",
        ),
        stream_object(
            b"1 0 0 rg 0 0 20 20 re f",
            "/Type /XObject /Subtype /Form /BBox [0 0 20 20]",
        ),
    ]
}

/// `/NeedAppearances true` is judged after the flattening: gone with `/AcroForm` when the raster
/// takes the only widget, refused as without `flatten` when the widget's page stays.
#[test]
fn need_appearances_waits_for_flatten() {
    let plan_of = |flatten| plan(Some(colors()), flatten);
    let (report, doc) = ok(&field_doc(1), &plan_of(Some(flatten_at(72))));
    assert!(report.flatten.expect("Report::flatten").acroform_removed);
    assert!(doc.catalog().get(b"AcroForm").is_none());

    let alone = refused(&field_doc(2), &plan_of(None));
    assert!(alone.message.contains("/NeedAppearances"), "{alone}");
    let error = refused(&field_doc(2), &plan_of(Some(flatten_at(72))));
    assert_eq!(error, alone);
}

/// Check 5: Refusals of the R4 (2), (3) combinations: the code, the document is the old one. (5) —
/// no refusal: the annotation step is written first and the flattening sees its document. The
/// former (1), (4), (6) work: [`run_is_two_calls`].
#[test]
fn combinations_are_refused() {
    let flat = page_doc("", "", PAINT, Vec::new());
    let neutral = neutral_doc();
    let flatten = flatten_at(72);

    // (5): remove an annotation — the step is non-empty, and the raster of the page is the one of
    // the document without the annotation; keep all — the step is empty.
    let mut drop_all = plan(None, Some(flatten.clone()));
    drop_all.annotations = Some(annotations(Types::None));
    let mut keep_all = plan(None, Some(flatten.clone()));
    keep_all.annotations = Some(annotations(Types::All));
    let (report, together) = ok(&markup_doc(), &drop_all);
    assert!(!report.flatten.expect("Report::flatten").pages.is_empty());
    let mut only = Plan::default();
    only.annotations = drop_all.annotations.clone();
    let (_, mut apart) = ok(&markup_doc(), &only);
    let then = plan(None, Some(flatten.clone()));
    run(&mut apart, &then, &Limits::default()).expect("run");
    assert_eq!(contents(&together, 1), contents(&apart, 1));
    assert_eq!(
        page_dict(&together, 1).get(b"Annots"),
        page_dict(&apart, 1).get(b"Annots")
    );
    let (report, _) = ok(&markup_doc(), &keep_all);
    let annotated = report.annotations.expect("Report::annotations");
    assert!(annotated.dropped.is_empty(), "{annotated:?}");
    assert!(!report.flatten.expect("Report::flatten").pages.is_empty());
    let neutral_annotated = page_doc(
        "/Annots [6 0 R]",
        "",
        OPAQUE,
        vec![obj(
            "<< /Type /Annot /Subtype /Square /Rect [10 10 30 30] /F 4 >>",
        )],
    );
    let (report, _) = ok(&neutral_annotated, &drop_all);
    let annotated = report.annotations.expect("Report::annotations");
    assert_eq!(
        annotated.dropped.values().sum::<usize>(),
        1,
        "{annotated:?}"
    );
    let flatten_report = report.flatten.expect("Report::flatten");
    assert!(
        flatten_report.pages.is_empty() && !flatten_report.neutralized.is_empty(),
        "annotations"
    );

    // (2)
    let mut target = ColorTarget::new(profile("ifpdf-color/profiles/sGrey-v4.icc"), sources());
    target.model = Model::Gray;
    target.bpc = true;
    for objects in [&flat, &neutral] {
        // The raster is in the space the conversion writes.
        let error = refused(objects, &plan(Some(target.clone()), Some(flatten.clone())));
        assert_eq!(error.code, code::DESTINATION, "{error}");
        assert!(error.message.contains("target"), "{error}");
    }

    // (3)
    let other = profile("ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");
    for key in ["cmyk", "gray", "rgb"] {
        let mut flatten = flatten.clone();
        match key {
            "cmyk" => flatten.color.cmyk = other.clone(),
            "gray" => flatten.color.gray = sources().rgb,
            _ => flatten.color.rgb = sources().gray,
        }
        for objects in [&flat, &neutral] {
            let error = refused(objects, &plan(Some(colors()), Some(flatten.clone())));
            assert_eq!(error.code, code::DESTINATION, "{key}: {error}");
        }
    }
}

/// Check 6: A flatten error reaches `run` with the code and the place. The text is as in flatten
/// itself, once; page causes that differ from the text — through `; page N: …`.
///
#[test]
fn flatten_error_reaches_run() {
    let mut flatten = flatten_at(72);
    flatten.max_channels = 4;
    let error = refused(&spot_doc(), &plan(None, Some(flatten.clone())));
    assert_eq!(error.code, ifpdf_flatten::error::SPOTS, "{error}");
    assert!(error.places.contains(&"page 1".to_string()), "{error:?}");

    let limits = ifpdf_flatten::Limits::for_ppi(flatten.ppi);
    let direct = ifpdf_flatten::flatten(&mut open(&spot_doc()), &flatten, &limits)
        .expect_err("flattening refusal");
    assert_eq!(error.code, direct.code, "{error}");
    assert_eq!(
        error.message.matches(direct.text.as_str()).count(),
        1,
        "{error}"
    );
    for (page, reason) in &direct.pages {
        if *reason != direct.text {
            let part = format!("; page {}: {reason}", u64::from(*page) + 1);
            assert!(error.message.contains(&part), "{error}");
        }
    }

    // The refusal comes after the write of the colours (an RGB fill) and takes it back.
    let mut objects = spot_doc();
    objects[3] = stream_object(
        b"1 0 0 rg 0 0 5 5 re f /G gs /SA cs 1 scn 9 9 50 50 re f",
        "",
    );
    let error = refused(&objects, &plan(Some(colors()), Some(flatten)));
    assert_eq!(error.code, ifpdf_flatten::error::SPOTS, "{error}");
}

/// Check 7: `Report::flatten` and the `strip_unreachable` flag.
#[test]
fn report_of_flatten() {
    let flat = page_doc("", "", PAINT, Vec::new());
    let (report, doc) = ok(&flat, &plan(Some(colors()), Some(flatten_at(72))));
    let flatten = report.flatten.as_ref().expect("Report::flatten");
    assert_eq!(flatten.pages.len(), 1);
    assert_eq!(flatten.pages[0].page, 0);
    assert_eq!(flatten.images.len(), 1);
    assert!(matches!(parsed(&doc, flatten.images[0]), Body::Stream(_)));
    let shown = report.to_string();
    let line = format!(
        "flatten pages={} neutralized={} dropped_annotations={} images={}",
        flatten.pages.len(),
        flatten.neutralized.len(),
        flatten.dropped_annotations.len(),
        flatten.images.len()
    );
    assert!(shown.contains(&line), "{shown}");
    assert_eq!(report.removed_refs, 0);
    assert!(report.strip_unreachable());

    let opaque = vec![
        obj("<< /Type /Catalog /Pages 2 0 R >>"),
        obj("<< /Type /Pages /Count 1 /Kids [3 0 R] >>"),
        obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>"),
        stream_object(b"1 0 0 rg 0 0 10 10 re f", ""),
    ];
    let (report, _) = ok(&opaque, &plan(Some(colors()), Some(flatten_at(72))));
    assert_eq!(report.flatten, Some(ifpdf_flatten::Report::default()));
    assert!(!report.strip_unreachable());
    let (report, _) = ok(&flat, &plan(Some(colors()), None));
    assert_eq!(report.flatten, None);
    assert!(!report.to_string().contains("flatten pages="), "{report}");
}
