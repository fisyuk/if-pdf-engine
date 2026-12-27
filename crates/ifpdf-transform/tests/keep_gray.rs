//! `gray: KOnly` in the document transform: an ICCBased N = 1 or CalGray space the render
//! replaces (`ifpdf_color::Converter::gray_replaced`) is written as `/DeviceGray` with the same
//! numbers. Relations: (1) the plates of `render(transform(doc, gray: KOnly), OFF)` equal those
//! of `render(transform(twin, OFF), OFF)`, the twin being the same page with the grey spaces
//! written by hand as DeviceGray; (2) method (a): they equal `render(doc, gray: KOnly)`; (3) no
//! ICC grey, CalGray or `/DefaultGray` left outside masks; (4) data, functions, tables and
//! operands byte for byte; (5) no `image_encode` needed. Profiles: P = ISO Coated v2, `<G>` the
//! grey γ 1.0 profile of CalGray, `<CGATS>` CMYK ≠ P.
//!
use std::sync::Arc;

use std::collections::BTreeSet;

use ifpdf_model::{Body, Bytes, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{
    Blend, ColorTarget, KeepBlack, KeepCmyk, KeepGray, KeepRgb, Limits, Model, Plan, Sources, code,
    run,
};

const ISO: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const SGREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const CGATS: &str = "ifpdf-color/tests/fixtures/CGATS001Compat-v2-micro.icc";

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

/// `<G>`: grey γ 1.0, D50 white, black [0 0 0] (as `keep_black.rs`).
fn g_profile() -> Vec<u8> {
    ifpdf_color::transform_api::cal_profile_bytes([0.9642, 1.0, 0.8249], [0.0; 3], &[1.0], None)
}

const KONLY: KeepBlack = KeepBlack {
    cmyk: KeepCmyk::Off,
    gray: KeepGray::KOnly,
    rgb: KeepRgb::Off,
};

fn plan(model: Model, keep_black: KeepBlack, f: impl FnOnce(&mut ColorTarget)) -> Plan {
    let sources = Sources::new(profile(SGREY), profile(SRGB), profile(ISO));
    let p = match model {
        Model::Gray => profile(SGREY),
        Model::Rgb => profile(SRGB),
        Model::Cmyk => profile(ISO),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
    target.keep_black = keep_black;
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

fn icc(bytes: &[u8], n: u8) -> Vec<u8> {
    stream(&format!("/N {n}"), bytes)
}

/// A page `0 0 width height` with `page` keys, resources, content and objects from 8;
/// objects 5–7 are `<G>`, sGrey and `<CGATS>`. Placeholders in every text but stream data:
/// `{G}`, `{S}`, `{C}` — the `<G>`, sGrey and CalGray γ 2.2 spaces (the twin writes
/// `/DeviceGray`), `{D}` — a `/DefaultGray <G>` entry (the twin writes none). `extras`: an RGB
/// and an ICC `<CGATS>` fill on top (they go as at `OFF`).
#[derive(Clone)]
struct Page {
    name: &'static str,
    width: u32,
    height: u32,
    page: String,
    cs: String,
    res: String,
    content: String,
    rest: Vec<Vec<u8>>,
    extras: bool,
}

const G_SPACE: &str = "[/ICCBased 5 0 R]";
const S_SPACE: &str = "[/ICCBased 6 0 R]";
const C_SPACE: &str = "[/CalGray << /WhitePoint [0.9505 1 1.089] /Gamma 2.2 >>]";

impl Page {
    fn new(name: &'static str, res: &str, content: &str) -> Page {
        let (cs, res) = match res.strip_prefix("/ColorSpace << ") {
            Some(rest) => match rest.split_once(" >>") {
                Some((cs, res)) => (cs.to_string(), res.to_string()),
                None => (String::new(), res.to_string()),
            },
            None => (String::new(), res.to_string()),
        };
        Page {
            name,
            width: 10,
            height: 10,
            page: String::new(),
            cs,
            res,
            content: content.into(),
            rest: Vec::new(),
            extras: false,
        }
    }

    fn with(mut self, f: impl FnOnce(&mut Page)) -> Page {
        f(&mut self);
        self
    }

    fn build(&self, twin: bool) -> Document {
        let put = |text: &str| {
            let (g, s, c, d) = if twin {
                ("/DeviceGray", "/DeviceGray", "/DeviceGray", String::new())
            } else {
                (G_SPACE, S_SPACE, C_SPACE, format!("/DefaultGray {G_SPACE}"))
            };
            text.replace("{G}", g)
                .replace("{S}", s)
                .replace("{C}", c)
                .replace("{D}", &d)
        };
        let (cs, content) = if self.extras {
            (
                format!("/CG [/ICCBased 7 0 R] {}", self.cs),
                format!(
                    "{} 0.2 0.4 0.6 rg 0 0 2 2 re f /CG cs 0.1 0.2 0.3 0.4 sc 2 0 2 2 re f",
                    self.content
                ),
            )
        } else {
            (self.cs.clone(), self.content.clone())
        };
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            put(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Contents 4 0 R {} \
                 /Resources << /ColorSpace << {cs} >> {} >> >>",
                self.width, self.height, self.page, self.res
            ))
            .into_bytes(),
            [
                put(&format!("<< /Length {} >>\nstream\n", content.len())).as_bytes(),
                content.as_bytes(),
                b"\nendstream",
            ]
            .concat(),
            icc(&g_profile(), 1),
            icc(&profile(SGREY), 1),
            icc(&profile(CGATS), 4),
        ];
        objects.extend(self.rest.iter().map(|object| {
            // Placeholders only in the text of a dictionary (no stream data replaced).
            match object.windows(6).position(|w| w == b"stream") {
                Some(at) => {
                    let head = String::from_utf8_lossy(&object[..at]).into_owned();
                    [put(&head).as_bytes(), &object[at..]].concat()
                }
                None => put(&String::from_utf8_lossy(object)).into_bytes(),
            }
        }));
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    }

    fn doc(&self) -> Document {
        self.build(false)
    }

    fn twin(&self) -> Document {
        self.build(true)
    }
}

/// Plates of page 1: the render on P with the profiles of `sources`, BPC of the target,
/// `keep_black` given; 8 bits (`eight`) or 16.
fn plates_in(doc: &Document, plan: &Plan, keep_black: KeepBlack, eight: bool) -> Vec<Vec<u16>> {
    try_plates(doc, plan, keep_black, eight).unwrap_or_else(|e| panic!("render: {e}"))
}

/// [`plates_in`]; `Err` — the render's refusal.
fn try_plates(
    doc: &Document,
    plan: &Plan,
    keep_black: KeepBlack,
    eight: bool,
) -> Result<Vec<Vec<u16>>, String> {
    let target = plan.colors.as_ref().expect("colors");
    let mut options = ifpdf_render::Options::new(72);
    options.bits = if eight {
        ifpdf_render::Bits::Eight
    } else {
        ifpdf_render::Bits::Sixteen
    };
    options.bpc = target.bpc;
    options.keep_black = keep_black;
    options.profiles = ifpdf_render::Profiles::new(
        target.sources.gray.clone(),
        target.sources.rgb.clone(),
        target.destination.clone(),
        target.destination.clone(),
    );
    let page = doc.page(1).expect("page").expect("page");
    let rendered = ifpdf_render::render(doc, &page, &options).map_err(|e| format!("{e:?}"))?;
    Ok(rendered
        .plates
        .planes
        .iter()
        .map(|plane| match &plane.samples {
            ifpdf_render::Samples::U8(s) => s.iter().map(|v| u16::from(*v)).collect(),
            ifpdf_render::Samples::U16(s) => s.clone(),
        })
        .collect())
}

fn plates(doc: &Document, plan: &Plan, keep_black: KeepBlack) -> Vec<Vec<u16>> {
    plates_in(doc, plan, keep_black, true)
}

/// The largest difference of two plate sets (`u16::MAX` when their shapes differ).
fn max_diff(a: &[Vec<u16>], b: &[Vec<u16>]) -> u16 {
    if a.len() != b.len() || a.iter().zip(b).any(|(x, y)| x.len() != y.len()) {
        return u16::MAX;
    }
    a.iter()
        .zip(b)
        .flat_map(|(x, y)| x.iter().zip(y).map(|(u, v)| u.abs_diff(*v)))
        .max()
        .unwrap_or(0)
}

/// The inputs of the class question: the render reads a replaced space as DeviceGray also
/// where the class of the space matters — overprint and blending over a cyan path inside
/// a page group, a type 4 mesh, an Indexed image with `/Interpolate`.
fn class_pages() -> Vec<Page> {
    let group = "/Group << /S /Transparency /CS /DeviceCMYK >>";
    let over = |name: &'static str, bm: &str| {
        Page::new(
            name,
            &format!(
                "/ColorSpace << /G {{G}} >> /ExtGState << /E << /op true /OP true /OPM 1 \
                 /ca 0.5 /CA 0.5 {bm} >> >>"
            ),
            "1 0 0 0 k 0 0 10 10 re f /E gs /G cs 0.5 sc 2 2 6 6 re f",
        )
        .with(|p| p.page = group.into())
    };
    let mesh: Vec<u8> = vec![0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
    vec![
        over("op OPM 1 ca 0.5 in a page group", ""),
        over("the same with Multiply", "/BM /Multiply"),
        Page::new("type 4 mesh", "/Shading << /Sh 8 0 R >>", "/Sh sh").with(|p| {
            p.rest.push(stream(
                "/ShadingType 4 /ColorSpace {G} /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /BitsPerFlag 8 /Decode [0 10 0 10 0 1]",
                &mesh,
            ));
        }),
        Page::new(
            "Indexed image with /Interpolate scaled up",
            "/XObject << /Im 8 0 R >>",
            "q 10 0 0 10 0 0 cm /Im Do Q",
        )
        .with(|p| {
            p.rest.push(stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 \
                 /ColorSpace [/Indexed {G} 1 <00FF>] /BitsPerComponent 8 /Interpolate true",
                &[0, 1],
            ));
        }),
    ]
}

/// Step 0, the class question: a replaced object keeps no class of its ICC or CalGray
/// space in the render — `render(doc, gray: KOnly)` equals `render(twin, OFF)` exactly on
/// these inputs, so method (a) covers them.
#[test]
fn render_reads_replaced_grey_as_device_gray() {
    let plan = plan(Model::Cmyk, KONLY, |_| {});
    let mut found = Vec::new();
    for page in class_pages() {
        let render = |doc: &Document, keep_black| {
            try_plates(doc, &plan, keep_black, true).map_err(|e| e.chars().take(90).collect())
        };
        let twin = render(&page.twin(), KeepBlack::OFF);
        let diff = |other: Result<Vec<Vec<u16>>, String>| match (&other, &twin) {
            (Ok(a), Ok(b)) => max_diff(a, b).to_string(),
            (Err(e), _) | (_, Err(e)) => format!("refused {e}"),
        };
        found.push(format!(
            "{}: max {} (OFF against the twin: {})",
            page.name,
            diff(render(&page.doc(), KONLY)),
            diff(render(&page.doc(), KeepBlack::OFF))
        ));
    }
    eprintln!("{found:#?}");
    assert!(found.iter().all(|f| f.contains(": max 0 ")), "{found:#?}");
}

fn saved(doc: &Document) -> Vec<u8> {
    doc.save(&SaveOptions::default())
        .expect("save")
        .bytes
        .to_vec()
}

const FONT: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// At the CMYK target, `Blend::Keep`.
fn inputs() -> Vec<Page> {
    let image = |space: &str, bits: u8, width: u32, data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height 1 /ColorSpace {space} \
                 /BitsPerComponent {bits}"
            ),
            data,
        )
    };
    let draw = "q 10 0 0 10 0 0 cm /Im Do Q";
    let tint = b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_vec();
    let tint2 = stream(
        "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
        b"{ add 0.5 mul 1 exch sub }",
    );
    let form = |group: &str| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency {group} >> \
                 /Resources << /ColorSpace << /G {{G}} >> >>"
            ),
            b"0 0 0 0.5 k 0 0 5 10 re f /G cs 0.5 sc 5 0 5 10 re f",
        )
    };
    let mesh: Vec<u8> = vec![0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
    vec![
        Page::new(
            "fill, stroke and text in <G> and sGrey",
            &format!("/ColorSpace << /G {{G}} /S {{S}} >> {FONT}"),
            "/G cs 0 sc 0 0 1 4 re f 0.5 sc 1 0 1 4 re f 1 sc 2 0 1 4 re f \
             /S cs 0 sc 3 0 1 4 re f 0.5 sc 4 0 1 4 re f 1 sc 5 0 1 4 re f \
             /G CS 0.5 SC 1 w 6.5 0.5 1 3 re S /S CS 0 SC 8.5 0.5 1 3 re S \
             BT /F1 8 Tf /G cs 0.5 sc 0 4 Td (H) Tj /S cs 0 sc 5 0 Td (H) Tj ET",
        ),
        Page::new(
            "PaintType 2 cell in [/Pattern <G>]",
            "/ColorSpace << /P [/Pattern {G}] >> /Pattern << /T 8 0 R >>",
            "/P cs 0.5 /T scn 0 0 10 10 re f",
        )
        .with(|p| {
            p.rest.push(stream(
                "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] \
                 /XStep 4 /YStep 4 /Resources << >>",
                b"0 0 2 2 re f",
            ))
        }),
        Page::new(
            "CalGray fill",
            "/ColorSpace << /C {C} >>",
            "/C cs 0.5 sc 0 0 10 10 re f",
        ),
        Page::new("image 8 bits", "/XObject << /Im 8 0 R >>", draw)
            .with(|p| p.rest.push(image("{G}", 8, 4, &[0, 128, 255, 64]))),
        Page::new(
            "inline image by resource name",
            "/ColorSpace << /GR {G} >>",
            "q 10 0 0 10 0 0 cm BI /W 2 /H 1 /CS /GR /BPC 8 ID AZ EI Q",
        ),
        Page::new("axial shading", "/Shading << /Sh 8 0 R >>", "/Sh sh").with(|p| {
            p.rest.push(
                b"<< /ShadingType 2 /ColorSpace {G} /Coords [0 0 10 0] /Function 9 0 R >>".to_vec(),
            );
            p.rest
                .push(b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_vec());
        }),
        Page::new("type 4 mesh", "/Shading << /Sh 8 0 R >>", "/Sh sh").with(|p| {
            p.rest.push(stream(
                "/ShadingType 4 /ColorSpace {G} /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /BitsPerFlag 8 /Decode [0 10 0 10 0 1]",
                &mesh,
            ))
        }),
        Page::new(
            "Indexed over <G>, fill and image",
            "/ColorSpace << /I [/Indexed {G} 2 <0080FF>] >> /XObject << /Im 8 0 R >>",
            "/I cs 1 sc 0 0 5 10 re f q 5 0 0 10 5 0 cm /Im Do Q",
        )
        .with(|p| {
            p.rest
                .push(image("[/Indexed {G} 2 <0080FF>]", 8, 3, &[0, 1, 2]))
        }),
        Page::new(
            "Separation, DeviceN and /Colorants over <G>",
            "/ColorSpace << /Sp [/Separation /Spot {G} 8 0 R] \
             /Dn [/DeviceN [/Spot /Spot2] {G} 9 0 R \
             << /Colorants << /Spot2 [/Separation /Spot2 {G} 8 0 R] >> >>] >>",
            "/Sp cs 0.5 sc 0 0 5 10 re f /Dn cs 0.3 0.6 sc 5 0 5 10 re f",
        )
        .with(|p| {
            p.rest.push(tint.clone());
            p.rest.push(tint2.clone());
        }),
        Page::new(
            "/DefaultGray <G> with 0.5 g and a DeviceGray image",
            "/ColorSpace << {D} >> /XObject << /Im 8 0 R >>",
            "0.5 g 0 0 5 10 re f q 5 0 0 10 5 0 cm /Im Do Q",
        )
        .with(|p| p.rest.push(image("/DeviceGray", 8, 2, &[0, 200]))),
        Page::new(
            "Keep form group /CS <G>",
            "/XObject << /F 8 0 R >>",
            "/F Do",
        )
        .with(|p| p.rest.push(form("/I true /CS {G}"))),
        Page::new("RGB form group", "/XObject << /F 8 0 R >>", "/F Do")
            .with(|p| p.rest.push(form("/I true /CS /DeviceRGB"))),
        Page::new(
            "non-isolated Keep form group /CS <G>",
            "/XObject << /F 8 0 R >>",
            "/F Do",
        )
        .with(|p| p.rest.push(form("/CS {G}"))),
        Page::new(
            "page group /CS <G>",
            "/ColorSpace << /G {G} >>",
            "/G cs 0.5 sc 0 0 10 10 re f 0 0 0 0.5 k 2 2 4 4 re f",
        )
        .with(|p| p.page = "/Group << /S /Transparency /CS {G} >>".into()),
        Page::new(
            "page group /CS /DeviceGray under /DefaultGray <G>",
            "/ColorSpace << {D} >>",
            "0.5 g 0 0 10 10 re f",
        )
        .with(|p| p.page = "/Group << /S /Transparency /CS /DeviceGray >>".into()),
    ]
}

/// 16 bits: an image of every value 0–65535, one sample per pixel of a 256 × 256 page.
fn image16() -> Page {
    let data: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_be_bytes).collect();
    Page::new(
        "image 16 bits, all values",
        "/XObject << /Im 8 0 R >>",
        "q 256 0 0 256 0 0 cm /Im Do Q",
    )
    .with(|p| {
        p.width = 256;
        p.height = 256;
        p.rest.push(stream(
            "/Type /XObject /Subtype /Image /Width 256 /Height 256 /ColorSpace {G} \
             /BitsPerComponent 16",
            &data,
        ));
    })
}

fn keep_plan(model: Model, keep_black: KeepBlack) -> Plan {
    plan(model, keep_black, |t| t.blend = Some(Blend::Keep))
}

fn transformed(doc: Document, plan: &Plan) -> Result<Document, String> {
    let mut doc = doc;
    run(&mut doc, plan, &Limits::default())
        .map(|_| doc)
        .map_err(|e| format!("{} {} {:?}", e.code, e.message, e.places))
}

/// Every object reachable from the catalog (references followed once).
fn reachable(doc: &Document) -> Vec<(Option<ObjId>, Body)> {
    let mut seen: BTreeSet<ObjId> = BTreeSet::new();
    let mut out = vec![(None, Body::Object(Object::Dict(doc.catalog().clone())))];
    let mut at = 0;
    while at < out.len() {
        let mut refs = Vec::new();
        let mut left: Vec<&Object> = match &out[at].1 {
            Body::Object(object) => vec![object],
            Body::Stream(stream) => stream.dict.iter().map(|(_, v)| v).collect(),
        };
        while let Some(object) = left.pop() {
            match object {
                Object::Ref(id) => refs.push(*id),
                Object::Array(items) => left.extend(items),
                Object::Dict(dict) => left.extend(dict.iter().map(|(_, v)| v)),
                _ => {}
            }
        }
        for id in refs {
            if seen.insert(id)
                && let Ok(Some(parsed)) = doc.get(id)
            {
                out.push((Some(id), parsed.body.clone()));
            }
        }
        at += 1;
    }
    out
}

/// Relation (3): no ICCBased N = 1, no CalGray, no `/DefaultGray` reachable.
fn grey_left(doc: &Document) -> Vec<String> {
    let mut found = Vec::new();
    for (id, body) in reachable(doc) {
        let mut left: Vec<Object> = match body {
            Body::Object(object) => vec![object],
            Body::Stream(stream) => vec![Object::Dict(stream.dict.clone())],
        };
        while let Some(object) = left.pop() {
            match object {
                Object::Array(items) => {
                    let family = items.first().and_then(Object::as_name).map(<[u8]>::to_vec);
                    let grey_icc = family.as_deref() == Some(b"ICCBased")
                        && items.get(1).and_then(Object::as_ref_id).is_some_and(|r| {
                            matches!(doc.get(r), Ok(Some(p)) if matches!(&p.body,
                                Body::Stream(s) if s.dict.get(b"N") == Some(&Object::Int(1))))
                        });
                    if grey_icc || family.as_deref() == Some(b"CalGray") {
                        found.push(format!("{id:?}: {family:?}"));
                    }
                    left.extend(items);
                }
                Object::Dict(dict) => {
                    if dict.get(b"DefaultGray").is_some() {
                        found.push(format!("{id:?}: /DefaultGray"));
                    }
                    left.extend(dict.iter().map(|(_, v)| v.clone()));
                }
                _ => {}
            }
        }
    }
    found
}

/// Relation (4): stream data (profiles aside; the content stream when `content`), strings
/// (Indexed lookups) and function dictionaries of the input are in the output unchanged.
fn data_kept(input: &Document, output: &Document, content: bool) -> Result<(), String> {
    let collect = |doc: &Document| {
        let mut streams = BTreeSet::new();
        let mut strings = BTreeSet::new();
        let mut functions = BTreeSet::new();
        for (id, body) in reachable(doc) {
            let mut left = match &body {
                Body::Stream(stream) => {
                    let profile = stream.dict.get(b"N").is_some();
                    let contents = id == Some(ObjId::new(4, 0));
                    if !profile && (content || !contents) {
                        streams.insert((id, stream.data.to_vec()));
                    }
                    if stream.dict.get(b"FunctionType").is_some() {
                        functions.insert(format!("{:?}", stream.dict));
                    }
                    vec![Object::Dict(stream.dict.clone())]
                }
                Body::Object(object) => vec![object.clone()],
            };
            while let Some(object) = left.pop() {
                match object {
                    Object::Str(text) => {
                        strings.insert(text.to_vec());
                    }
                    Object::Array(items) => left.extend(items),
                    Object::Dict(dict) => {
                        if dict.get(b"FunctionType").is_some() {
                            functions.insert(format!("{dict:?}"));
                        }
                        left.extend(dict.iter().map(|(_, v)| v.clone()));
                    }
                    _ => {}
                }
            }
        }
        (streams, strings, functions)
    };
    let (a, b) = (collect(input), collect(output));
    let missing = |name: &str, x: usize| Err(format!("{name}: {x} of the input changed"));
    match () {
        _ if !a.0.is_subset(&b.0) => missing("streams", a.0.difference(&b.0).count()),
        _ if !a.1.is_subset(&b.1) => missing("strings", a.1.difference(&b.1).count()),
        _ if !a.2.is_subset(&b.2) => missing("functions", a.2.difference(&b.2).count()),
        _ => Ok(()),
    }
}

/// Relations (1)–(5) on one page at `model`: `Err` with the failures.
fn relations(page: &Page, model: Model, eight: bool) -> Result<(), String> {
    let konly = keep_plan(model, KONLY);
    let off = keep_plan(model, KeepBlack::OFF);
    let mut failed = Vec::new();
    // (5): `image_encode` is `None` in both plans: a refusal fails here.
    let out = transformed(page.doc(), &konly).map_err(|e| format!("{}: {e}", page.name))?;
    let twin = transformed(page.twin(), &off).map_err(|e| format!("{} twin: {e}", page.name))?;
    // The render goes on P (CMYK) at every model: both sides alike.
    let render = keep_plan(Model::Cmyk, KeepBlack::OFF);
    let got = plates_in(&out, &render, KeepBlack::OFF, eight);
    let d1 = max_diff(&got, &plates_in(&twin, &render, KeepBlack::OFF, eight));
    if d1 != 0 {
        failed.push(format!("(1) max {d1}"));
    }
    if model == Model::Cmyk {
        let d2 = max_diff(&got, &plates_in(&page.doc(), &konly, KONLY, eight));
        let tolerance = match (page.extras, eight) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => 257,
        };
        // A page group `/CS` not equal to the output composes the page, so the extras
        // convert into the page group, `<G>` in the source and DeviceGray in the output:
        // (2) must not hold.
        let c9 = page.extras && page.page.contains("/Group");
        if c9 && d2 <= tolerance {
            failed.push(format!(
                "(2) C9 max {d2}: the page group did not compose the extras"
            ));
        } else if !c9 && d2 > tolerance {
            failed.push(format!("(2) max {d2}"));
        }
    }
    let left = grey_left(&out);
    if !left.is_empty() {
        failed.push(format!("(3) {left:?}"));
    }
    if let Err(e) = data_kept(&page.doc(), &out, !page.extras) {
        failed.push(format!("(4) {e}"));
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "{} (extras {}): {}",
            page.name,
            page.extras,
            failed.join("; ")
        )),
    }
}

/// The inputs at the CMYK target, alone and with an RGB and an ICC `<CGATS>` fill;
/// 8 bits, and 16 bits on the 16-bit image (the transform of the twin at `OFF` is the
/// hand-written expectation).
///
///
#[test]
fn replaced_grey_written_as_device_gray() {
    let mut failed = Vec::new();
    for page in inputs() {
        for extras in [false, true] {
            let page = page.clone().with(|p| p.extras = extras);
            if let Err(e) = relations(&page, Model::Cmyk, true) {
                failed.push(e);
            }
        }
    }
    let page = image16();
    for eight in [true, false] {
        if let Err(e) = relations(&page, Model::Cmyk, eight) {
            failed.push(format!("{e} (8 bits: {eight})"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The answer of the transform: the saved output or the refusal (code, message, places).
type Outcome = Result<Vec<u8>, (String, String, Vec<String>)>;

fn outcome(doc: Document, plan: &Plan) -> Outcome {
    let mut doc = doc;
    let before = saved(&doc);
    match run(&mut doc, plan, &Limits::default()) {
        Ok(_) => Ok(saved(&doc)),
        Err(e) => {
            assert_eq!(saved(&doc), before, "refused, but the document changed");
            Err((e.code.to_string(), e.message, e.places))
        }
    }
}

/// A space the render does not replace goes as at `OFF` (decision 1): ICCBased N = 1 with
/// `/Range [0 2]`, a grey profile that does not load, CalGray with a refused `/WhitePoint`.
#[test]
fn not_replaced_as_off() {
    let pages = [
        Page::new(
            "/Range [0 2]",
            "/ColorSpace << /R [/ICCBased 8 0 R] >>",
            "/R cs 0.5 sc 0 0 10 10 re f",
        )
        .with(|p| p.rest.push(stream("/N 1 /Range [0 2]", &g_profile()))),
        Page::new(
            "broken profile",
            "/ColorSpace << /R [/ICCBased 8 0 R] >>",
            "/R cs 0.5 sc 0 0 10 10 re f",
        )
        .with(|p| p.rest.push(stream("/N 1", b"not a profile"))),
        Page::new(
            "CalGray /WhitePoint refused",
            "/ColorSpace << /R [/CalGray << /WhitePoint [0.9505 1] >>] >>",
            "/R cs 0.5 sc 0 0 10 10 re f",
        ),
    ];
    for page in pages {
        let off = outcome(page.doc(), &keep_plan(Model::Cmyk, KeepBlack::OFF));
        let mode = outcome(page.doc(), &keep_plan(Model::Cmyk, KONLY));
        assert!(
            mode == off,
            "{}: {:?} / {:?}",
            page.name,
            mode.err(),
            off.err()
        );
    }
}

/// A soft mask painting `<G>` through the `/ColorSpace` dictionary the page paints with: the
/// mask keeps its objects (the dictionary is copied for the page, `Report::copies`), the
/// plates by relation (1); also with a `/DefaultGray <G>` in that dictionary: the page's copy
/// loses it, the mask's dictionary keeps it (only the mask reads it, as at `OFF`).
#[test]
fn soft_mask_keeps_its_objects() {
    let make = |twin: bool, default: bool| {
        let page_cs = if twin {
            "<< /G /DeviceGray >>".to_string()
        } else {
            "9 0 R".to_string()
        };
        let shared = if default {
            format!("<< /G {G_SPACE} /DefaultGray {G_SPACE} >>")
        } else {
            format!("<< /G {G_SPACE} >>")
        };
        let (page_paint, mask_paint) = if default {
            ("0.5 g", "0.7 g")
        } else {
            ("/G cs 0.5 sc", "/G cs 0.7 sc")
        };
        let content = format!("/GS gs {page_paint} 0 0 10 10 re f");
        let mask = format!("{mask_paint} 0 0 6 10 re f");
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
                 /Resources << /ColorSpace {page_cs} /ExtGState << /GS << /SMask << \
                 /Type /Mask /S /Luminosity /G 8 0 R >> >> >> >> >>"
            )
            .into_bytes(),
            stream("", content.as_bytes()),
            icc(&g_profile(), 1),
            icc(&profile(SGREY), 1),
            icc(&profile(CGATS), 4),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency /CS /DeviceGray >> /Resources << /ColorSpace 9 0 R >>",
                mask.as_bytes(),
            ),
            shared.into_bytes(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let konly = keep_plan(Model::Cmyk, KONLY);
    let off = keep_plan(Model::Cmyk, KeepBlack::OFF);
    for default in [false, true] {
        let mut out = make(false, default);
        let report = run(&mut out, &konly, &Limits::default()).expect("mask");
        assert!(report.copies >= 1, "{report:?}");
        for id in [8, 9] {
            let id = ObjId::new(id, 0);
            let body = |doc: &Document| doc.get(id).expect("get").map(|p| p.body.clone());
            assert!(body(&out) == body(&make(false, default)), "{id:?} changed");
        }
        let twin = transformed(make(true, default), &off).expect("twin");
        let d1 = max_diff(
            &plates(&out, &off, KeepBlack::OFF),
            &plates(&twin, &off, KeepBlack::OFF),
        );
        assert_eq!(d1, 0, "relation (1), /DefaultGray {default}");
    }
}

/// Groups (decision 4): a `<G>` page group without a blend rule — the `group_space` refusal
/// of `OFF`; under `Replace` a `/CS <G>` form group — its `/CS` as at `OFF`, its content by
/// relations (1), (3), (4).
#[test]
fn groups_as_decided() {
    let form = inputs()
        .into_iter()
        .find(|p| p.name.starts_with("Keep form"))
        .expect("page");
    let with =
        |blend: Option<Blend>, keep_black| plan(Model::Cmyk, keep_black, |t| t.blend = blend);
    let group = inputs()
        .into_iter()
        .find(|p| p.name.starts_with("page group /CS <G>"))
        .expect("page");
    let (mode, off) = (
        outcome(group.doc(), &with(None, KONLY)),
        outcome(group.doc(), &with(None, KeepBlack::OFF)),
    );
    assert!(
        off.as_ref().is_err_and(|e| e.0 == code::GROUP_SPACE) && mode == off,
        "Blend::None: {:?} / {:?}",
        mode.err(),
        off.err()
    );
    let replace = Some(Blend::Replace);
    let out = transformed(form.doc(), &with(replace, KONLY)).expect("Replace");
    let at_off = transformed(form.doc(), &with(replace, KeepBlack::OFF)).expect("Replace OFF");
    let cs = |doc: &Document| {
        let form = doc.get(ObjId::new(8, 0)).expect("get").expect("form");
        match &form.body {
            Body::Stream(s) => s
                .dict
                .get(b"Group")
                .and_then(|g| g.as_dict())
                .and_then(|g| g.get(b"CS"))
                .cloned(),
            Body::Object(_) => None,
        }
    };
    assert_eq!(cs(&out), cs(&at_off), "Replace: group /CS");
    let twin = transformed(form.twin(), &with(replace, KeepBlack::OFF)).expect("twin");
    let plan = with(replace, KeepBlack::OFF);
    assert_eq!(
        max_diff(
            &plates(&out, &plan, KeepBlack::OFF),
            &plates(&twin, &plan, KeepBlack::OFF)
        ),
        0,
        "Replace: relation (1)"
    );
    assert!(grey_left(&out).is_empty(), "Replace: relation (3)");
    data_kept(&form.doc(), &out, true).expect("Replace: relation (4)");
}

/// A replaced `/DefaultGray` that only a soft mask's own resources see, the page painting
/// DeviceCMYK: no converted object reads it, so the outcome
/// is that of `OFF` (decisions 1, 5). Seen by the page and by a mask form without
/// `/Resources` (it reads the page's): the area reads it two ways, `transform.context`
/// (decision 3), where `OFF` converts.
#[test]
fn default_gray_seen_where_kept() {
    let make = |page_res: &str, content: &str, group: &str, paint: &str| {
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R \
                 /Resources << {page_res} >> >>"
            )
            .into_bytes(),
            stream("", content.as_bytes()),
            icc(&g_profile(), 1),
            stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                     /Group << /S /Transparency {group} >> \
                     /Resources << /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> >>"
                ),
                paint.as_bytes(),
            ),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let cases = [(
        "soft mask",
        Blend::Keep,
        "/ExtGState << /GS << /SMask << /Type /Mask /S /Luminosity /G 6 0 R >> >> >>",
        "/GS gs 0 0 0 1 k 0 0 10 10 re f",
        "/CS /DeviceGray",
        "0.7 g 0 0 6 10 re f",
    )];
    let mut failed = Vec::new();
    for (name, blend, res, content, group, paint) in cases {
        let with = |keep_black| plan(Model::Cmyk, keep_black, |t| t.blend = Some(blend));
        let off = outcome(make(res, content, group, paint), &with(KeepBlack::OFF));
        let mode = outcome(make(res, content, group, paint), &with(KONLY));
        if off.is_err() || mode != off {
            failed.push(format!(
                "{name}: mode {:?}, OFF {:?}",
                mode.err(),
                off.err()
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    let shared = || {
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << \
              /ColorSpace << /DefaultGray [/ICCBased 5 0 R] >> /ExtGState << /GS << /SMask << \
              /Type /Mask /S /Luminosity /G 6 0 R >> >> >> >> >>"
                .to_vec(),
            stream("", b"/GS gs 0.5 g 0 0 10 10 re f"),
            icc(&g_profile(), 1),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency /CS /DeviceGray >>",
                b"0.7 g 0 0 6 10 re f",
            ),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    let off = outcome(shared(), &keep_plan(Model::Cmyk, KeepBlack::OFF));
    let refused = outcome(shared(), &keep_plan(Model::Cmyk, KONLY)).expect_err("shared");
    assert!(off.is_ok(), "OFF: {:?}", off.err());
    assert_eq!(
        (refused.0.as_str(), refused.1.as_str()),
        (
            code::CONTEXT,
            "/DefaultGray under gray: KOnly in a partly converted area"
        )
    );
}

/// A `/K0 /DeviceGray` entry under a replaced `/DefaultGray <G>`: nothing to rewrite, so it
/// is not counted (decision 2 counts replacements); the `/DefaultGray` goes.
#[test]
fn device_gray_entry_not_counted() {
    let page = Page::new(
        "/K0 /DeviceGray under /DefaultGray <G>",
        "/ColorSpace << /K0 /DeviceGray {D} >>",
        "/K0 cs 0.5 sc 0 0 10 10 re f",
    );
    let mut out = page.doc();
    let report = run(&mut out, &keep_plan(Model::Cmyk, KONLY), &Limits::default()).expect("run");
    assert_eq!(
        (report.resources, report.defaults_removed),
        (0, 1),
        "{report:?}"
    );
}

/// Overprint (decision 2): `<G>` 0.5 and 0 under `/op true /OPM 1` over cyan — the content
/// stream unchanged (no DeviceN wrap, no new operator, no zero-tone refusal: DeviceGray is not
/// DeviceCMYK, §8.6.7) under both overprint rules; relation (1).
#[test]
fn overprint_as_no() {
    let page = Page::new(
        "overprint",
        "/ColorSpace << /G {G} >> /ExtGState << /E << /op true /OP true /OPM 1 >> >>",
        "1 0 0 0 k 0 0 10 10 re f /E gs /G cs 0.5 sc 2 2 6 6 re f 0 sc 4 4 2 2 re f",
    );
    for rule in [
        ifpdf_transform::Overprint::Visible,
        ifpdf_transform::Overprint::Gs,
    ] {
        let konly = plan(Model::Cmyk, KONLY, |t| t.overprint = rule);
        let off = plan(Model::Cmyk, KeepBlack::OFF, |t| t.overprint = rule);
        let out = transformed(page.doc(), &konly).expect("mode");
        data_kept(&page.doc(), &out, true).unwrap_or_else(|e| panic!("{rule:?}: {e}"));
        let twin = transformed(page.twin(), &off).expect("twin");
        assert_eq!(
            max_diff(
                &plates(&out, &off, KeepBlack::OFF),
                &plates(&twin, &off, KeepBlack::OFF)
            ),
            0,
            "{rule:?}: relation (1)"
        );
    }
}

//
//
#[test]
fn gray_and_rgb_models() {
    let mut failed = Vec::new();
    for model in [Model::Gray, Model::Rgb] {
        for page in inputs() {
            let kinds = [
                "fill",
                "CalGray",
                "image",
                "axial",
                "type 4",
                "/DefaultGray",
                "PaintType",
                "Indexed",
                "Separation",
            ];
            if !kinds.iter().any(|p| page.name.starts_with(p)) {
                continue;
            }
            if let Err(e) = relations(&page, model, true) {
                failed.push(format!("{model:?} {e}"));
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// `override_embedded` with `gray: KOnly` (decision 5): replaced first, relation (1) on a
/// `<G>` 0.5 fill and image.
#[test]
fn override_embedded_replaced_first() {
    let page = Page::new(
        "fill and image",
        "/ColorSpace << /G {G} >> /XObject << /Im 8 0 R >>",
        "/G cs 0.5 sc 0 0 5 10 re f q 5 0 0 10 5 0 cm /Im Do Q",
    )
    .with(|p| {
        p.rest.push(stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {G} \
             /BitsPerComponent 8",
            &[0, 128],
        ))
    });
    let konly = plan(Model::Cmyk, KONLY, |t| t.override_embedded = true);
    let off = plan(Model::Cmyk, KeepBlack::OFF, |t| t.override_embedded = true);
    let out = transformed(page.doc(), &konly).expect("mode");
    let twin = transformed(page.twin(), &off).expect("twin");
    assert_eq!(
        max_diff(
            &plates(&out, &off, KeepBlack::OFF),
            &plates(&twin, &off, KeepBlack::OFF)
        ),
        0
    );
}

/// `gray: KOnly` with the black paint: black goes first, so `/G cs 0.8 sc` is judged in its own
/// space (γ 1.0: L* 91.7, white) and not as the DeviceGray it becomes (sGrey: below 90, black).
///
#[test]
fn black_with_gray_konly() {
    let mut plan = keep_plan(Model::Cmyk, KONLY);
    plan.black = Some(ifpdf_transform::BlackPaint {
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
    let page = Page::new(
        "black",
        "/ColorSpace << /G {G} >>",
        "/G cs 0.8 sc 0 0 2 10 re f 0 0 0 rg 2 0 2 10 re f",
    );
    let out = transformed(page.doc(), &plan).expect("black");
    let page = out.page(1).expect("page").expect("page");
    let ops = ifpdf_content::edit::operators(&out, ifpdf_content::edit::OpTarget::Page(&page))
        .expect("operators");
    let mut last = None;
    let mut painted = Vec::new();
    for op in &ops {
        match op.name.as_slice() {
            b"g" => last = op.operands.first().and_then(Object::as_int),
            b"rg" | b"k" | b"cs" | b"sc" | b"scn" => last = None,
            b"f" => painted.push(last),
            _ => {}
        }
    }
    assert_eq!(painted, [Some(1), Some(0)]);
}

/// `gray: KOnly` with the inks step: relation (1), the twin with the same inks plan at `OFF`.
/// `/A`, `/B` have a replaced grey alternate, `/U` too and nothing paints with it. At the RGB
/// target such a spot is refused.
#[test]
fn inks_with_gray_konly() {
    let inks = |model, keep_black| {
        let mut plan = keep_plan(model, keep_black);
        plan.inks = Some(ifpdf_transform::InksConvert {
            inks: vec!["*".to_string()],
            ..Default::default()
        });
        plan
    };
    let gray = b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.2] /N 1 >>".to_vec();
    let page = Page::new(
        "inks",
        "/ColorSpace << /A [/Separation /SpotA {G} 8 0 R] /B [/DeviceN [/SpotB] {S} 8 0 R] \
         /C [/Separation /SpotC /DeviceCMYK 9 0 R] /G {G} /U [/Separation /SpotU {G} 10 0 R] >>",
        "/A cs 0.5 scn 0 0 2 10 re f /B cs 0.25 scn 2 0 2 10 re f /C cs 0.5 scn 4 0 2 10 re f \
         /G cs 0.5 sc 6 0 2 10 re f",
    )
    .with(|p| {
        p.rest = vec![
            gray.clone(),
            b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>".to_vec(),
            gray.clone(),
        ];
    });
    let off = inks(Model::Cmyk, KeepBlack::OFF);
    let out = transformed(page.doc(), &inks(Model::Cmyk, KONLY)).expect("inks");
    let twin = transformed(page.twin(), &off).expect("twin");
    assert_eq!(
        max_diff(
            &plates(&out, &off, KeepBlack::OFF),
            &plates(&twin, &off, KeepBlack::OFF)
        ),
        0,
        "relation (1)"
    );

    let page = Page::new(
        "inks at RGB",
        "/ColorSpace << /A [/Separation /SpotA {G} 8 0 R] >>",
        "/A cs 0.5 scn 0 0 2 10 re f",
    )
    .with(|p| p.rest.push(gray));
    let refused = outcome(page.doc(), &inks(Model::Rgb, KONLY)).expect_err("refused");
    assert_eq!(
        (refused.0.as_str(), refused.1.as_str()),
        (code::NOT_READY, "inks alternate not on destination")
    );
}

/// `gray: KOnly` with `cmyk: Pure` together: method (a) on the RGB and ICC grey synthetic of
/// Ch3a.
#[test]
fn combinations() {
    let both = KeepBlack {
        cmyk: KeepCmyk::Pure,
        ..KONLY
    };
    let synthetic = Page::new(
        "rgb and icc grey",
        "/ColorSpace << /G {G} >>",
        "0 0 0 rg 0 0 2 10 re f 0.001 0 0 rg 2 0 2 10 re f /G cs 0 sc 4 0 2 10 re f \
         0.5 sc 6 0 2 10 re f 0 0 0 RG 1 w 8.5 1 1 8 re S",
    );
    let plan = keep_plan(Model::Cmyk, both);
    let out = transformed(synthetic.doc(), &plan).expect("Pure and KOnly");
    let d = max_diff(
        &plates(&out, &plan, KeepBlack::OFF),
        &plates(&synthetic.doc(), &plan, both),
    );
    assert!(d <= 1, "method (a): max {d}");
}

//
fn two_pages() -> Vec<u8> {
    let g = G_SPACE;
    let content1 = "/G cs 0.5 sc 0 0 1 10 re f /S cs 0.5 sc 1 0 1 10 re f /C cs 0.5 sc 2 0 1 10 re f \
         /I cs 1 sc 3 0 1 10 re f /Sp cs 0.5 sc 4 0 1 10 re f /Dn cs 0.3 0.6 sc 5 0 1 10 re f \
         /P cs 0.5 /T scn 6 0 1 10 re f /G CS 0.5 SC 7.5 1 1 8 re S \
         BT /F1 8 Tf /G cs 0.5 sc 0 2 Td (H) Tj ET q 1 0 0 1 8 0 cm /Im Do Q \
         q 1 0 0 1 9 0 cm /Ix Do Q q 1 0 0 1 9 5 cm BI /W 2 /H 1 /CS /GR /BPC 8 ID AZ EI Q \
         0.2 0.4 0.6 rg 0 8 2 2 re f /CG cs 0.1 0.2 0.3 0.4 sc 2 8 2 2 re f";
    let content2 = "0.5 g 0 0 2 10 re f q 2 0 0 10 2 0 cm /Im Do Q /Sh sh /Me sh /F Do";
    let mesh: Vec<u8> = vec![0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 2 /Kids [3 0 R 10 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 4 0 R /Resources << \
             /ColorSpace << /G {g} /S [/ICCBased 6 0 R] /C {C_SPACE} /I [/Indexed {g} 2 <0080FF>] \
             /Sp [/Separation /Spot {g} 16 0 R] /Dn [/DeviceN [/Spot /Spot2] {g} 17 0 R \
             << /Colorants << /Spot2 [/Separation /Spot2 {g} 16 0 R] >> >>] /P [/Pattern {g}] \
             /GR {g} /CG [/ICCBased 7 0 R] >> /Pattern << /T 8 0 R >> \
             /XObject << /Im 9 0 R /Ix 15 0 R >> {FONT} >> >>"
        )
        .into_bytes(),
        stream("", content1.as_bytes()),
        icc(&g_profile(), 1),
        icc(&profile(SGREY), 1),
        icc(&profile(CGATS), 4),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 4 4] \
             /XStep 4 /YStep 4 /Resources << >>",
            b"0 0 2 2 re f",
        ),
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace {g} /BitsPerComponent 8"
            ),
            &[0, 128],
        ),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] /Contents 11 0 R /Resources << \
             /ColorSpace << /DefaultGray {g} >> /Shading << /Sh 12 0 R /Me 14 0 R >> \
             /XObject << /Im 18 0 R /F 19 0 R >> >> >>"
        )
        .into_bytes(),
        stream("", content2.as_bytes()),
        format!("<< /ShadingType 2 /ColorSpace {g} /Coords [0 0 10 0] /Function 13 0 R >>")
            .into_bytes(),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_vec(),
        stream(
            &format!(
                "/ShadingType 4 /ColorSpace {g} /BitsPerCoordinate 8 /BitsPerComponent 8 \
                 /BitsPerFlag 8 /Decode [0 10 0 10 0 1]"
            ),
            &mesh,
        ),
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 3 /Height 1 \
                 /ColorSpace [/Indexed {g} 2 <0080FF>] /BitsPerComponent 8"
            ),
            &[0, 1, 2],
        ),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>".to_vec(),
        stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1]",
            b"{ add 0.5 mul 1 exch sub }",
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[0, 200],
        ),
        stream(
            &format!(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10] \
                 /Group << /S /Transparency /I true /CS {g} >> /Resources << /ColorSpace << /G {g} >> >>"
            ),
            b"0 0 0 0.5 k 5 0 2 10 re f /G cs 0.5 sc 7 0 2 10 re f",
        ),
    ];
    let bytes = ifpdf_cos::testing::document(&objects);
    let mut doc = Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open");
    run(&mut doc, &keep_plan(Model::Cmyk, KONLY), &Limits::default()).expect("two pages");
    saved(&doc)
}

/// FNV-1a, 64 bits.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Principle 5: the output of the two-page input is the same in a second process.
#[test]
fn deterministic_output() {
    let hash = fnv(&two_pages());
    if std::env::var_os("PDFE_KEEP_GRAY_CHILD").is_some() {
        println!("keep_gray hash={hash:016x}");
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().expect("exe"))
        .args([
            "--exact",
            "deterministic_output",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env("PDFE_KEEP_GRAY_CHILD", "1")
        .output()
        .expect("child");
    let text = String::from_utf8_lossy(&child.stdout);
    let line = format!("keep_gray hash={hash:016x}");
    assert!(text.contains(&line), "child: {text}");
}
