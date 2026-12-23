//! Render of an edit (an edit by span). The own render — always; gs 10.08.0 — on macOS through
//! the `gsref` cache (`common::gs_ready`). The render of an overprint ('Over and under') is in
//! the product, `pdfe-overlay/tests/render.rs`.
//!
mod common;

use ifpdf_model::{Dict, EditOptions, Name, ObjId, Object, SaveOptions};

/// The overprint probe resources — objects 50–52 of each file (as in the product's overprint tests;
/// the span edit inputs are the same files).
const PROBE_OBJECTS: [(u32, &str); 3] = [
    (
        50,
        "<< /P [/Separation /PDFE#20Probe /DeviceCMYK 52 0 R] >>",
    ),
    (
        51,
        "<< /OP << /Type /ExtGState /OP true /op true /OPM 1 >> >>",
    ),
    (
        52,
        "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>",
    ),
];

/// A file: catalog 1, node 2, page 3 (the view — `page`), content 4, the probe objects and `extra`.
fn file(content: &str, page: &str, extra: &[(u32, String)]) -> Vec<u8> {
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R {page} /Resources << >> /Contents 4 0 R >>"),
        ),
        (4, stream(content)),
    ];
    objects.extend(PROBE_OBJECTS.iter().map(|(n, body)| (*n, body.to_string())));
    objects.extend(extra.iter().cloned());
    build(&objects)
}

fn stream(data: &str) -> String {
    format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len())
}

/// PDF 1.7 with an xref table from the object bodies by number.
fn build(objects: &[(u32, String)]) -> Vec<u8> {
    let mut sorted = objects.to_vec();
    sorted.sort_by_key(|(n, _)| *n);
    let size = sorted.last().map_or(1, |(n, _)| n + 1);
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![None; size as usize];
    for (n, body) in &sorted {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n").as_bytes());
    for offset in &offsets {
        match offset {
            Some(at) => out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes()),
            None => out.extend_from_slice(b"0000000000 65535 f \n"),
        }
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The own render of page 1 as a `gsref` raster.
fn own(bytes: &[u8]) -> gsref::Rendered {
    let doc = common::open(bytes);
    let page = doc.page(1).expect("page").expect("the page is readable");
    let rendered = ifpdf_render::render(&doc, &page, &common::gs_options(72)).expect("own render");
    common::to_gsref(&rendered.plates)
}

fn plane<'r>(rendered: &'r gsref::Rendered, name: &[u8]) -> Option<&'r gsref::Samples> {
    rendered
        .plates
        .iter()
        .find(|plane| plane.name == name)
        .map(|plane| &plane.ink)
}

fn values(samples: &gsref::Samples) -> Vec<u32> {
    match samples {
        gsref::Samples::U8(v) => v.iter().map(|&x| u32::from(x)).collect(),
        gsref::Samples::U16(v) => v.iter().map(|&x| u32::from(x)).collect(),
    }
}

/// The number of different samples (the output without rasters).
fn differ(a: &gsref::Samples, b: &gsref::Samples) -> usize {
    let (a, b) = (values(a), values(b));
    assert_eq!(a.len(), b.len(), "plate size");
    a.iter().zip(&b).filter(|(x, y)| x != y).count()
}

fn inked(samples: &gsref::Samples) -> usize {
    values(samples).iter().filter(|&&x| x > 0).count()
}

fn gs_recipe(device: gsref::Device) -> gsref::Recipe {
    let mut recipe = gsref::Recipe::new(device, 72);
    if device != gsref::Device::Png16m {
        recipe.profiles = Some(common::Set::Gsref.recipe());
    }
    recipe
}

/// The gs raster of page 1 (the `gsref` cache). The cache is one per process (its temporary folders
/// are numbered by the cache counter), gs — one process at a time.
fn gs(dir: &std::path::Path, name: &str, bytes: &[u8], device: gsref::Device) -> gsref::Rendered {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<gsref::Cache>> = std::sync::OnceLock::new();
    let cache = CACHE
        .get_or_init(|| std::sync::Mutex::new(common::cache()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let input = common::input(dir, name, bytes);
    // A gs complaint (an input class A — unclosed `q`, `BT`) does not change the raster.
    let (rendered, _complained) =
        gsref::reference(&cache, &input, 1, &gs_recipe(device)).expect("gs reference");
    rendered
}

/// Annotations (A4): a new annotation with `/AP` — gs `png16m` draws its appearance inside `/Rect`,
/// outside — the old picture.
#[test]
fn new_annotation_is_drawn_by_gs() {
    let input = build(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /Resources << >> \
             /Contents 4 0 R >>"
                .to_string(),
        ),
        (4, stream("0 0 1 0 k 0 0 20 20 re f")),
        (
            5,
            stream("1 0 0 rg 0 0 30 20 re f").replacen(
                "<<",
                "<< /Type /XObject /Subtype /Form /BBox [0 0 30 20] /Resources << >>",
                1,
            ),
        ),
    ]);
    let mut doc = common::open(&input);
    let mut ap = Dict::default();
    ap.insert(Name::new("N"), Object::Ref(ObjId::new(5, 0)));
    let mut annot = Dict::default();
    annot.insert(Name::new("Subtype"), Object::Name(Name::new("Square")));
    annot.insert(
        Name::new("Rect"),
        Object::Array([50, 40, 80, 60].map(Object::Int).to_vec()),
    );
    annot.insert(Name::new("F"), Object::Int(4));
    annot.insert(Name::new("AP"), Object::Dict(ap));
    let id = doc.add_annotation(1, annot).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    assert_eq!(
        page.dict().get(b"Annots"),
        Some(&Object::Array(vec![Object::Ref(id)]))
    );
    let output = doc.save(&SaveOptions::default()).unwrap().bytes.to_vec();
    // The own render: the annotation is drawn (printed annotations).
    let (before, after) = (own(&input), own(&output));
    let magenta = |r: &gsref::Rendered| plane(r, b"Magenta").map_or(0, inked);
    assert_eq!(magenta(&before), 0);
    assert!(magenta(&after) > 0, "own render: /AP of the new annotation");
    if !common::gs_ready("edit::new_annotation_is_drawn_by_gs") {
        return;
    }
    let temp = common::Temp::new("edit-annot");
    let rgb = |name: &str, bytes: &[u8]| {
        let rendered = gs(&temp.0, name, bytes, gsref::Device::Png16m);
        let planes = rendered.rgb.clone().expect("png16m — RGB");
        // The `gsref` channels are a colourant: 255 − the PNG value.
        let pixel = |x: u32, y: u32| -> [u32; 3] {
            let at = (y * rendered.width + x) as usize;
            [0, 1, 2].map(|c| 255 - values(&planes[c].ink)[at])
        };
        (
            rendered.width,
            rendered.height,
            pixel(65, 80 - 50),
            pixel(10, 80 - 10),
            pixel(30, 10),
        )
    };
    let (w0, h0, inside0, source0, blank0) = rgb("annot-in", &input);
    let (w1, h1, inside1, source1, blank1) = rgb("annot-out", &output);
    assert_eq!((w0, h0), (w1, h1));
    assert_eq!(inside0, [255, 255, 255], "input: empty under /Rect");
    assert_eq!(
        inside1,
        [255, 0, 0],
        "gs draws the /AP of the new annotation"
    );
    assert_eq!(
        (source0, blank0),
        (source1, blank1),
        "outside /Rect — the same picture"
    );
}

/// An edit by span (A4): replacing the colour operator `1 0 0 rg` → `0 0 0 1 k` gives the same
/// picture as a file built with the replacement at once; `f` → `n` — the object is gone, the rest
/// is the same.
#[test]
fn rewrite_renders_as_the_file_built_with_the_edit() {
    use ifpdf_content::edit::{Rewrite, Scope};
    use ifpdf_content::{Pos, Span, StreamRef};
    let source = "1 0 0 rg 10 10 40 40 re f 0 0 1 0 k 50 30 30 30 re f";
    let at = |offset: usize| Pos {
        stream: StreamRef::Contents {
            part: 0,
            id: ObjId::new(4, 0),
        },
        offset: offset as u64,
    };
    let page = "/MediaBox [0 0 100 80]";
    let edited = |edits: &[(usize, usize, &str)]| {
        let mut doc = common::open(&file(source, page, &[]));
        let mut rewrite = Rewrite::new();
        for (from, to, bytes) in edits {
            rewrite.replace(
                Scope::Object,
                Span {
                    from: at(*from),
                    to: at(*to),
                },
                bytes.as_bytes().to_vec(),
            );
        }
        rewrite.apply(&mut doc, &EditOptions::default()).unwrap();
        doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
    };
    let same = |a: &gsref::Rendered, b: &gsref::Rendered| {
        a.plates.len() == b.plates.len()
            && a.plates
                .iter()
                .zip(&b.plates)
                .all(|(x, y)| x.name == y.name && differ(&x.ink, &y.ink) == 0)
    };
    let color = edited(&[(0, 8, "0 0 0 1 k")]);
    let direct = file(&source.replacen("1 0 0 rg", "0 0 0 1 k", 1), page, &[]);
    assert!(same(&own(&color), &own(&direct)), "colour replacement");
    let f = source.find("re f").unwrap() + 3;
    let gone = edited(&[(f, f + 1, "n")]);
    let direct = file(&source.replacen("re f", "re n", 1), page, &[]);
    assert!(same(&own(&gone), &own(&direct)), "f → n");
    assert!(!same(&own(&gone), &own(&file(source, page, &[]))));
}
