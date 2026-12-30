//! Helpers of the `ifpdf-flatten` tests: synthetic data, parameters, independent output checks
//! (a′) and (b).
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_flatten::{Annotations, Color, Flatten, Limits, Report, Target};
use ifpdf_model::{Body, Bytes, Chain, Document, ObjId, Object, SaveOptions};

/// A document from object bodies: the catalog is object 1.
pub fn open(objects: &[Vec<u8>]) -> Document {
    Document::open(
        Bytes::from(document(objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("the synthetic opens")
}

/// One 100×100 page: catalog 1 (`catalog` — extra keys), tree 2, page 3 (`page` — extra keys),
/// content 4, then `rest` from number 5.
pub fn single(catalog: &str, page: &str, content: &str, rest: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(rest);
    objects
}

pub fn obj(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// A 40×40 form stream with resources `resources` and content `content`.
pub fn form(resources: &str, content: &str) -> Vec<u8> {
    stream_object(
        content.as_bytes(),
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 40 40] /Resources {resources}"),
    )
}

pub fn limits() -> Limits {
    Limits {
        content: ifpdf_content::Limits::default(),
        walk: 1 << 20,
        bytes: u64::MAX,
        pixels: u64::MAX,
    }
}

/// An ICC header with the CMYK data space (ICC.1 §7.2.6, bytes 16…20): for checking the call's
/// target, without a raster.
pub fn cmyk_profile() -> Arc<[u8]> {
    let mut header = vec![0u8; 128];
    header[16..20].copy_from_slice(b"CMYK");
    header.into()
}

/// The profiles of the `ifpdf-color` set and a second CMYK profile (not the built-in one) for 'K
/// stays K'.
pub const GRAY: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sGrey-v4.icc");
pub const RGB: &[u8] = include_bytes!("../../../ifpdf-color/profiles/sRGB.icc");
pub const COATED: &[u8] = include_bytes!("../../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");
pub const UNCOATED: &[u8] =
    include_bytes!("../../../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC");

/// Flattening parameters: 72 ppi, the set's profiles (P — the built-in CMYK), `Keep`, 8 components.
pub fn params() -> Flatten {
    Flatten {
        ppi: 72,
        color: Color {
            gray: Arc::from(GRAY),
            rgb: Arc::from(RGB),
            cmyk: Arc::from(COATED),
            target: Target::Cmyk,
            bpc: false,
            management: Default::default(),
        },
        annotations: Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    }
}

pub fn id(num: u32) -> ObjId {
    ObjId::new(num, 0)
}

/// Writing after flattening (T11) and reopening.
pub fn saved(doc: &Document) -> Document {
    let saved = doc
        .save(&SaveOptions {
            strip_unreachable: true,
            ..SaveOptions::default()
        })
        .expect("writing");
    Document::open(saved.bytes, &ifpdf_model::Limits::default()).expect("the output opens")
}

/// The plates of all pages by the default render (printed annotations are drawn).
pub fn plates(doc: &Document) -> Vec<ifpdf_render::Plates> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc
                .page(number)
                .expect("page")
                .expect("the page is readable");
            ifpdf_render::render(doc, &page, &ifpdf_render::Options::default())
                .expect("render")
                .plates
        })
        .collect()
}

/// The ISO 15930-4 §6.16 transparency keys and `/CA`, `/ca`, `/BM` of annotation dictionaries in
/// everything reachable from pages by any references (except the `/Group` of the page dictionary,
/// T2), a value by a reference too: independently of the crate's traversal — over all
/// dictionaries, without roles.
pub fn residual(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut stack: Vec<(String, Object)> = Vec::new();
    for number in 1..=doc.page_count() {
        let page = doc
            .page(number)
            .expect("page")
            .expect("the page is readable");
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
                let Some(parsed) = doc.get(target).expect("reading") else {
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
                    if let Some(value) = held(doc, dict.get(key))
                        && number(&value).is_some_and(|value| value != 1.0)
                    {
                        out.push(format!("{at}: /{}", String::from_utf8_lossy(key)));
                    }
                }
                if let Some(blend) = held(doc, dict.get(b"BM"))
                    && !matches!(blend.as_name(), Some(b"Normal" | b"Compatible"))
                {
                    out.push(format!("{at}: /BM"));
                }
                if let Some(mask) = held(doc, dict.get(b"SMask"))
                    && mask.as_name() != Some(b"None")
                {
                    out.push(format!("{at}: /SMask"));
                }
                // A meaning for a JPX image alone (ISO 32000-2, Table 87).
                if let Some(flag) = held(doc, dict.get(b"SMaskInData"))
                    && number(&flag) != Some(0.0)
                    && held(doc, dict.get(b"Filter")).is_some_and(|filter| jpx(doc, &filter))
                {
                    out.push(format!("{at}: /SMaskInData"));
                }
                if !page
                    && let Some(Object::Dict(group)) = held(doc, dict.get(b"Group"))
                    && held(doc, group.get(b"S"))
                        .as_ref()
                        .and_then(Object::as_name)
                        == Some(b"Transparency")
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

/// The value of a key at the end of its references, of a stream its dictionary; `None` — no key
/// (a `null`, an undefined object, a ring of references).
fn held(doc: &Document, value: Option<&Object>) -> Option<Object> {
    let object = match value? {
        Object::Ref(target) => {
            let Chain::End(end) = doc.follow(*target).expect("reading") else {
                return None;
            };
            match &doc.get(end).expect("reading")?.body {
                Body::Object(object) => object.clone(),
                Body::Stream(stream) => Object::Dict(stream.dict.clone()),
            }
        }
        value => value.clone(),
    };
    (object != Object::Null).then_some(object)
}

/// The last filter is `JPXDecode`.
fn jpx(doc: &Document, filter: &Object) -> bool {
    let last = match filter {
        Object::Array(items) => held(doc, items.last()),
        filter => Some(filter.clone()),
    };
    last.as_ref().and_then(Object::as_name) == Some(b"JPXDecode")
}

fn number(value: &Object) -> Option<f64> {
    match value {
        Object::Int(value) => Some(*value as f64),
        Object::Real(real) => Some(real.value()),
        _ => None,
    }
}

/// `pages[].transparency` of `ifpdf-info` by pages.
pub fn info_transparency(doc: &Document) -> Vec<Option<bool>> {
    let report = ifpdf_info::info(doc, &ifpdf_info::Limits::default()).expect("ifpdf-info");
    report
        .data
        .pages
        .iter()
        .map(|page| page.transparency)
        .collect()
}

/// Changed objects of the document.
pub fn changed(doc: &Document) -> BTreeSet<ObjId> {
    doc.store().changed().collect()
}

/// Flatten without pages to flatten and check the output: (a′) the render of the output = the
/// render of the source byte for byte; (b) there are no transparency keys, `ifpdf-info` — without
/// transparency; exactly the `neutralized` holders and the pages of removed annotations are changed
/// — other objects are untouched; the `neutralized` holders are in the output.
pub fn neutralized(objects: &[Vec<u8>]) -> (Report, Document) {
    let source = open(objects);
    let before = plates(&source);
    let mut doc = open(objects);
    let report = ifpdf_flatten::flatten(&mut doc, &params(), &limits()).expect("flattening");
    assert!(report.pages.is_empty(), "no pages to flatten");
    let mut expected: BTreeSet<ObjId> = report.neutralized.iter().map(|(id, _)| *id).collect();
    for dropped in &report.dropped_annotations {
        let page = doc
            .page(dropped.page as usize + 1)
            .expect("page")
            .expect("the page is readable");
        expected.insert(page.id().expect("indirect page"));
    }
    assert_eq!(
        changed(&doc),
        expected,
        "exactly the edited objects are changed"
    );
    let output = saved(&doc);
    for (holder, key) in &report.neutralized {
        assert!(
            output.get(*holder).expect("reading").is_some(),
            "holder {holder:?} ({key:?}) is in the output"
        );
    }
    assert_eq!(residual(&output), Vec::<String>::new(), "(b): no keys");
    // The flag exists and is 'no' — `None` (the flag is not defined) does not pass.
    //
    assert!(
        info_transparency(&output).iter().all(|t| *t == Some(false)),
        "(b): ifpdf-info without transparency: {:?}",
        info_transparency(&output)
    );
    assert_eq!(
        plates(&output),
        before,
        "(a′): the render is the same byte for byte"
    );
    (report, output)
}

/// The flattening refusal code.
pub fn refused(objects: &[Vec<u8>], flatten: &Flatten) -> ifpdf_flatten::Error {
    let mut doc = open(objects);
    let error = ifpdf_flatten::flatten(&mut doc, flatten, &limits()).expect_err("refusal");
    assert!(
        changed(&doc).is_empty(),
        "on a refusal the document is unchanged (T12)"
    );
    error
}

/// Flattening render parameters: page space (T3), annotations — with `Render` (P2, check (a)), the
/// flattening's `unavailable` sorted without repeats, profiles with `cmyk` = P (T8). Both sides of
/// (a) are rendered with them.
pub fn sweep(flatten: &Flatten) -> ifpdf_render::Options {
    let mut options = ifpdf_render::Options::new(flatten.ppi);
    options.page_space = true;
    options.annotations = if flatten.annotations == Annotations::Render {
        ifpdf_model::AnnotationChoice::Print
    } else {
        ifpdf_model::AnnotationChoice::None
    };
    let unavailable: BTreeSet<Vec<u8>> = flatten
        .unavailable
        .iter()
        .map(|name| name.as_bytes().to_vec())
        .collect();
    options.unavailable = unavailable.into_iter().collect();
    options.profiles = ifpdf_render::Profiles::new(
        flatten.color.gray.clone(),
        flatten.color.rgb.clone(),
        flatten.color.cmyk.clone(),
        flatten.color.cmyk.clone(),
    );
    options
}

/// The plates of all pages with parameters `options`.
pub fn plates_with(doc: &Document, options: &ifpdf_render::Options) -> Vec<ifpdf_render::Plates> {
    (1..=doc.page_count())
        .map(|number| {
            let page = doc
                .page(number)
                .expect("page")
                .expect("the page is readable");
            ifpdf_render::render(doc, &page, options)
                .expect("render")
                .plates
        })
        .collect()
}

/// (a): names, order and plate samples byte for byte, equivalents ±1 frac.
pub fn same_plates(before: &[ifpdf_render::Plates], after: &[ifpdf_render::Plates]) {
    assert_eq!(before.len(), after.len(), "pages");
    for (page, (b, a)) in before.iter().zip(after).enumerate() {
        assert_eq!(
            (b.width, b.height),
            (a.width, a.height),
            "page {page}: size"
        );
        let names = |p: &ifpdf_render::Plates| -> Vec<_> {
            p.planes.iter().map(|plane| plane.name.clone()).collect()
        };
        assert_eq!(names(b), names(a), "page {page}: names and order of plates");
        for (pb, pa) in b.planes.iter().zip(&a.planes) {
            assert!(
                pb.samples == pa.samples,
                "page {page}: samples of the plate {:?}",
                pb.name
            );
            let (eb, ea) = (
                pb.equivalent.expect("equiv."),
                pa.equivalent.expect("equiv."),
            );
            assert!(
                eb.iter().zip(ea).all(|(x, y)| x.abs_diff(y) <= 1),
                "page {page}: equivalent {:?}: {eb:?} and {ea:?}",
                pb.name
            );
        }
    }
}

/// The output raster images: the dictionary and the Flate-decoded data (without the predictor).
pub fn raster_images(doc: &Document, report: &Report) -> Vec<(ifpdf_model::Dict, Vec<u8>)> {
    use std::io::Read as _;
    report
        .images
        .iter()
        .map(|id| {
            let parsed = doc.get(*id).expect("reading").expect("the image is there");
            let Body::Stream(stream) = &parsed.body else {
                panic!("the image is a stream");
            };
            let mut raw = Vec::new();
            flate2::read::ZlibDecoder::new(&stream.data[..])
                .read_to_end(&mut raw)
                .expect("Flate");
            (stream.dict.clone(), raw)
        })
        .collect()
}

/// Flatten with pages to flatten and check the output: (a) on all pages, (b), untouched (only the
/// flattened pages, the `neutralized` holders and the pages of removed annotations are changed;
/// other input objects — byte for byte), the predictor (the filter byte of each row — 2), the input
/// version.
pub fn flattened(objects: &[Vec<u8>], flatten: &Flatten) -> (Report, Document) {
    flattened_with(objects, flatten, &[])
}

/// [`flattened`], where the objects `also` may change too: holders of the links of the annotations
/// painted into the raster (P4: catalog, field nodes, `/Popup` parents).
pub fn flattened_with(objects: &[Vec<u8>], flatten: &Flatten, also: &[u32]) -> (Report, Document) {
    let source = open(objects);
    let options = sweep(flatten);
    let before = plates_with(&source, &options);
    let mut doc = open(objects);
    let report = ifpdf_flatten::flatten(&mut doc, flatten, &limits()).expect("flattening");
    assert!(!report.pages.is_empty(), "there are flattened pages");
    let mut allowed: BTreeSet<ObjId> = report.neutralized.iter().map(|(id, _)| *id).collect();
    allowed.extend(also.iter().map(|num| id(*num)));
    for number in report
        .pages
        .iter()
        .map(|p| p.page)
        .chain(report.dropped_annotations.iter().map(|d| d.page))
    {
        let page = source
            .page(number as usize + 1)
            .expect("page")
            .expect("the page is readable");
        allowed.insert(page.id().expect("indirect page"));
    }
    let next = source.store().next_id();
    for id in changed(&doc) {
        assert!(
            allowed.contains(&id) || id.num >= next.num,
            "input object {id:?} changed"
        );
    }
    let output = saved(&doc);
    same_plates(&before, &plates_with(&output, &options));
    // P2, 'no double printing': there are no drawn annotations on the flattened output pages.
    if flatten.annotations == Annotations::Render {
        for page in &report.pages {
            let detection = ifpdf_flatten::detect(&output, page.page, &limits())
                .expect("detection of the output");
            assert!(
                detection.annotations.iter().all(|a| !a.drawn),
                "page {}: the painted annotation remained (double printing)",
                page.page
            );
        }
    }
    assert_eq!(residual(&output), Vec::<String>::new(), "(b): no keys");
    assert!(
        info_transparency(&output).iter().all(|t| *t == Some(false)),
        "(b): ifpdf-info without transparency: {:?}",
        info_transparency(&output)
    );
    for (page, (dict, raw)) in report.pages.iter().zip(raster_images(&output, &report)) {
        let parms = dict
            .get(b"DecodeParms")
            .and_then(Object::as_dict)
            .expect("parms");
        let int = |key: &[u8]| match parms.get(key) {
            Some(Object::Int(v)) => *v,
            other => panic!("{other:?}"),
        };
        let n = 4 + page.spots.len();
        assert_eq!(int(b"Predictor"), 15);
        assert_eq!(int(b"Colors"), n as i64);
        assert_eq!(int(b"Columns"), i64::from(page.width));
        let stride = page.width as usize * n + 1;
        assert_eq!(
            raw.len(),
            stride * page.height as usize,
            "length of samples"
        );
        assert!(
            raw.chunks(stride).all(|row| row[0] == 2),
            "filter byte is 2"
        );
    }
    let header = |bytes: &[u8]| bytes[..8].to_vec();
    let saved_bytes = doc
        .save(&SaveOptions {
            strip_unreachable: true,
            ..SaveOptions::default()
        })
        .expect("writing")
        .bytes;
    assert_eq!(
        header(&saved_bytes),
        header(&document(objects)),
        "the version is as in the input"
    );
    (report, output)
}
