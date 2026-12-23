//! Shared part of the `ifpdf-text-paths` tests: the `cases.txt` synthetics, the pages of a case,
//! the `ifpdf-render` plates and the 'edge shift' relation E(r).
#![allow(dead_code)]

use std::path::PathBuf;

use ifpdf_model::{Body, Bytes, Dict, Document, Limits, Name, ObjId, Object, Put};
use ifpdf_render::{Options, Samples, render};

/// Plate: name, 8-bit samples, width, height.
pub type Plate = (String, Vec<u8>, usize, usize);

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Case of `cases.txt`: name, first page (from 1), number of pages.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub first: usize,
    pub pages: usize,
}

/// Cases in the order of lines of `cases.txt` (pages in a row, as the fixture script writes them).
pub fn cases() -> Vec<Case> {
    let text = std::fs::read_to_string(fixture("cases.txt")).unwrap();
    let mut first = 1;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(4, '|');
        let name = parts.next().unwrap().to_string();
        let pages: usize = parts.next().unwrap().parse().unwrap();
        out.push(Case { name, first, pages });
        first += pages;
    }
    out
}

pub fn case(name: &str) -> Case {
    cases().into_iter().find(|c| c.name == name).unwrap()
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

/// Document `file` with only the pages of the case `name` (`Document::remove_pages`: the objects of
/// the other pages stay unreachable in the input). The catalog `/AcroForm` holds the widget of the
/// case `annot-shared` (the `/D` appearance with text is an unexecuted holder, R7): in the other
/// cases it is removed, otherwise the font of this widget would stay reachable in their output.
///
pub fn only(file: &str, name: &str) -> Document {
    only_many(file, &[name])
}

/// As [`only`], the pages of several cases (in the order of the pages of the input).
pub fn only_many(file: &str, names: &[&str]) -> Document {
    let bytes = std::fs::read(fixture(file)).unwrap();
    let mut doc = open(&bytes);
    let keep: Vec<std::ops::Range<usize>> = names
        .iter()
        .map(|n| {
            let c = case(n);
            c.first..c.first + c.pages
        })
        .collect();
    let drop: Vec<usize> = (1..=doc.page_count())
        .filter(|n| !keep.iter().any(|k| k.contains(n)))
        .collect();
    if !drop.is_empty() {
        doc.remove_pages(&drop).unwrap();
    }
    if !names.contains(&"annot-shared") && doc.catalog().contains_key(b"AcroForm") {
        edit_catalog(&mut doc, |d| {
            d.remove(b"AcroForm");
        });
    }
    doc
}

/// Catalog number.
pub fn root(doc: &Document) -> ObjId {
    doc.store()
        .trailer()
        .get(b"Root")
        .unwrap()
        .as_ref_id()
        .unwrap()
}

/// Edit of the catalog dictionary in one transaction.
pub fn edit_catalog(doc: &mut Document, f: impl FnOnce(&mut Dict)) {
    let root = root(doc);
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(d)) = put {
                f(d);
            }
            Ok(())
        })
    })
    .unwrap();
}

/// The synthetics layer `L1` is switched on: `/OCProperties /D /OFF` is an empty array.
pub fn layer_on(doc: &mut Document) {
    edit_catalog(doc, |d| {
        let Some(Object::Dict(oc)) = d.get(b"OCProperties") else {
            panic!("no /OCProperties");
        };
        let mut oc = oc.clone();
        let Some(Object::Dict(dd)) = oc.get(b"D") else {
            panic!("no /D");
        };
        let mut dd = dd.clone();
        dd.insert(Name::new("OFF"), Object::Array(Vec::new()));
        oc.insert(Name::new("D"), Object::Dict(dd));
        d.insert(Name::new("OCProperties"), Object::Dict(oc));
    });
}

/// Live objects of the document: the numbers of the file index (`Direct`, `Packed`) and the new
/// ones.
pub fn live(doc: &Document) -> Vec<ObjId> {
    let mut out = std::collections::BTreeSet::new();
    if let Some(file) = doc.store().file() {
        for (n, e) in &file.index().entries {
            match e {
                ifpdf_cos::Entry::Direct { r#gen, .. } => {
                    out.insert(ObjId::new(*n, *r#gen));
                }
                ifpdf_cos::Entry::Packed { .. } => {
                    out.insert(ObjId::new(*n, 0));
                }
                _ => {}
            }
        }
    }
    out.into_iter()
        .filter(|id| doc.get(*id).ok().flatten().is_some())
        .collect()
}

/// References of a value.
pub fn refs(o: &Object, out: &mut Vec<ObjId>) {
    match o {
        Object::Ref(r) => out.push(*r),
        Object::Array(a) => a.iter().for_each(|v| refs(v, out)),
        Object::Dict(d) => d.iter().for_each(|(_, v)| refs(v, out)),
        _ => {}
    }
}

/// Reachable from the trailer (`/Root`, `/Info`).
pub fn reachable(doc: &Document) -> std::collections::BTreeSet<ObjId> {
    let mut seen = std::collections::BTreeSet::new();
    let mut stack = Vec::new();
    for key in [&b"Root"[..], b"Info"] {
        if let Some(v) = doc.store().trailer().get(key) {
            refs(v, &mut stack);
        }
    }
    while let Some(id) = stack.pop() {
        let Ok(Some(p)) = doc.get(id) else { continue };
        if !seen.insert(id) {
            continue;
        }
        match &p.body {
            Body::Object(o) => refs(o, &mut stack),
            Body::Stream(s) => s.dict.iter().for_each(|(_, v)| refs(v, &mut stack)),
        }
    }
    seen
}

/// Dictionary of an object (a dictionary or a stream dictionary).
pub fn dict(doc: &Document, id: ObjId) -> Dict {
    match &doc.get(id).unwrap().unwrap().body {
        Body::Object(Object::Dict(d)) => d.clone(),
        Body::Stream(s) => s.dict.clone(),
        Body::Object(o) => panic!("not a dictionary: {o:?}"),
    }
}

/// Font objects: `/Type /Font` dictionaries, `/FontDescriptor`, program streams (`/FontFile*` in
/// the descriptors).
pub fn font_objects(doc: &Document) -> usize {
    live(doc)
        .into_iter()
        .filter(|id| match &doc.get(*id).unwrap().unwrap().body {
            Body::Object(Object::Dict(d)) => matches!(
                d.get(b"Type").and_then(Object::as_name),
                Some(b"Font" | b"FontDescriptor")
            ),
            Body::Stream(s) => {
                s.dict.contains_key(b"Length1")
                    || matches!(
                        s.dict.get(b"Subtype").and_then(Object::as_name),
                        Some(b"Type1C" | b"CIDFontType0C" | b"OpenType")
                    )
            }
            _ => false,
        })
        .count()
}

/// Operators of a stream (names).
pub fn ops(doc: &Document, id: ObjId) -> Vec<Vec<u8>> {
    ifpdf_content::edit::operators(doc, ifpdf_content::edit::OpTarget::Stream(id))
        .unwrap()
        .into_iter()
        .map(|o| o.name)
        .collect()
}

/// Decompressed data of a stream.
pub fn data(doc: &Document, id: ObjId) -> Vec<u8> {
    let Body::Stream(s) = &doc.get(id).unwrap().unwrap().body else {
        panic!("not a stream");
    };
    let mut out = Vec::new();
    let mut work = ifpdf_model::filter::Work::new(1 << 28);
    doc.decode(s, 1 << 28, &mut work, |b| out.extend_from_slice(b))
        .unwrap();
    out
}

/// Content streams: the `/Contents` parts of the pages and the streams of forms and pattern cells.
pub fn content_streams(doc: &Document) -> Vec<ObjId> {
    let mut out = Vec::new();
    for id in live(doc) {
        let Body::Stream(s) = &doc.get(id).unwrap().unwrap().body else {
            continue;
        };
        let form = s.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form");
        let pattern = s.dict.get(b"PatternType").is_some();
        if form || pattern {
            out.push(id);
        }
    }
    for n in 1..=doc.page_count() {
        let page = dict(doc, doc.page(n).unwrap().unwrap().id().unwrap());
        let mut r = Vec::new();
        if let Some(c) = page.get(b"Contents") {
            refs(c, &mut r);
        }
        out.extend(r);
    }
    out
}

/// Plates of the page `page`: name, 8-bit samples, width, height.
pub fn plates(doc: &Document, page: usize, ppi: u32) -> Vec<Plate> {
    try_plates(doc, page, ppi).unwrap()
}

/// As [`plates`]; a render refusal (`NotReady`, for example R9 tiles) is given as text.
pub fn try_plates(doc: &Document, page: usize, ppi: u32) -> Result<Vec<Plate>, String> {
    let page = doc.page(page).unwrap().unwrap();
    let mut options = Options::default();
    options.ppi = ppi;
    let rendered = render(doc, &page, &options).map_err(|e| format!("{e:?}"))?;
    let (w, h) = (
        rendered.plates.width as usize,
        rendered.plates.height as usize,
    );
    Ok(rendered
        .plates
        .planes
        .iter()
        .map(|plane| {
            let Samples::U8(samples) = &plane.samples else {
                panic!("not 8 bit");
            };
            (
                String::from_utf8_lossy(plane.name.as_bytes()).into_owned(),
                samples.clone(),
                w,
                h,
            )
        })
        .collect())
}

/// 'Edge shift': the number of differing samples and the largest Chebyshev distance to a sample of
/// the same value in the other raster (0 means equal; not found within 8 gives 99).
///
pub fn shift(a: &[u8], b: &[u8], w: usize, h: usize) -> (usize, u32) {
    let (w, h) = (w as i64, h as i64);
    let at = |x: i64, y: i64| (y * w + x) as usize;
    let mut count = 0;
    let mut far = 0;
    for y in 0..h {
        for x in 0..w {
            let p = at(x, y);
            if a[p] == b[p] {
                continue;
            }
            count += 1;
            let reach = |from: &[u8], value: u8| {
                (1..=8)
                    .find(|r: &i64| {
                        (-r..=*r).any(|dy| {
                            (-r..=*r).any(|dx| {
                                let (nx, ny) = (x + dx, y + dy);
                                nx >= 0 && ny >= 0 && nx < w && ny < h && from[at(nx, ny)] == value
                            })
                        })
                    })
                    .unwrap_or(99)
            };
            far = far.max(reach(b, a[p]).max(reach(a, b[p])) as u32);
        }
    }
    (count, far)
}

/// E over all plates of two pages: the largest distance and the number of differing samples; the
/// sets of plates must agree.
pub fn edge(a: &Document, pa: usize, b: &Document, pb: usize, ppi: u32) -> (u32, usize) {
    try_edge(a, pa, b, pb, ppi).unwrap()
}

/// As [`edge`]; a render refusal is given as text.
pub fn try_edge(
    a: &Document,
    pa: usize,
    b: &Document,
    pb: usize,
    ppi: u32,
) -> Result<(u32, usize), String> {
    let x = try_plates(a, pa, ppi)?;
    let y = try_plates(b, pb, ppi)?;
    let names = |p: &[Plate]| p.iter().map(|(n, ..)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&x), names(&y), "plate sets");
    let mut far = 0;
    let mut count = 0;
    for ((_, sa, w, h), (_, sb, ..)) in x.iter().zip(&y) {
        let (c, f) = shift(sa, sb, *w, *h);
        far = far.max(f);
        count += c;
    }
    Ok((far, count))
}

/// Painted samples on all plates (not 0).
pub fn ink(doc: &Document, page: usize, ppi: u32) -> usize {
    plates(doc, page, ppi)
        .iter()
        .map(|(_, s, ..)| s.iter().filter(|v| **v != 0).count())
        .sum()
}
