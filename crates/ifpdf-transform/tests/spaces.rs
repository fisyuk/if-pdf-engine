//! Indexed and `[/Pattern base]` — the space object is edited, the tint and index operators are
//! not; equality of plates ('Principle' (a)), the table against lcms
//! (`tests/data/s152_consts.txt`, `p1b_idx_srgb`), identity ICC = P, non-interference, context
//! (T9), `/DefaultRGB` of the base, an object shared with a mask.
//!
//! Catches: a converted colour space whose plates differ from the source, an edit outside the
//! space object, a tint function not reused; axes: space kind (Indexed, Pattern base,
//! Separation, DeviceN) — the conversion path of each.
use std::sync::Arc;

use ifpdf_color::quant::{path_c, unit};
use ifpdf_content::edit::{OpTarget, operators, resolve};
use ifpdf_model::{
    Body, Bytes, Dict, Document, Limits as OpenLimits, Name, ObjId, Object, SaveOptions,
};
use ifpdf_transform::{ColorTarget, Limits, Model, Plan, Report, Sources, code, run};

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";

fn plan() -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let mut plan = Plan::default();
    plan.colors = Some(ColorTarget::new(profile(P), sources));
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
    stream(&format!("/N {n}"), &profile(rel))
}

/// Objects 1…: 1 — catalog, 2 — pages, 3 — page (`page` — extra keys),
/// 4 — content, then `rest` from number 5.
fn doc(page: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R {page} >>")
            .into_bytes(),
        stream("", content),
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

fn object(doc: &Document, num: u32) -> Object {
    resolve(doc, &Object::Ref(ObjId { num, r#gen: 0 }))
        .expect("resolve")
        .expect("object")
}

/// The `/ColorSpace` entry of the page resources (a reference — as is).
fn entry(doc: &Document, name: &[u8]) -> Object {
    let page = object(doc, 3);
    let resources = page
        .as_dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(Object::as_dict)
        .expect("Resources");
    let spaces = resources
        .get(b"ColorSpace")
        .and_then(Object::as_dict)
        .expect("ColorSpace");
    spaces.get(name).cloned().expect("entry")
}

/// The page operators — the lexeme bytes without blanks in stream order.
fn ops(doc: &Document) -> Vec<String> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .map(|r| {
            let mut parts: Vec<String> = r.operands.iter().map(|o| format!("{o:?}")).collect();
            parts.push(String::from_utf8_lossy(&r.name).into_owned());
            parts.join(" ")
        })
        .collect()
}

/// The plates of page 1: the render on P with the `sources` profiles.
fn plates(doc: &Document, plan: &Plan, bits: ifpdf_render::Bits) -> Vec<Vec<u16>> {
    let target = plan.colors.as_ref().expect("colors");
    let mut options = ifpdf_render::Options::new(72);
    options.bits = bits;
    options.bpc = target.bpc;
    options.profiles = ifpdf_render::Profiles::new(
        target.sources.gray.clone(),
        target.sources.rgb.clone(),
        target.destination.clone(),
        target.destination.clone(),
    );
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

/// Conversion of `make()`: plate equality ±1 at `bits`, 'non-CMYK left' by its own walk — 0.
fn converted(name: &str, make: &dyn Fn() -> Document, bits: &[ifpdf_render::Bits]) -> Report {
    let plan = plan();
    let mut after = make();
    let report =
        run(&mut after, &plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    for bits in bits {
        let a = plates(&make(), &plan, *bits);
        let b = plates(&after, &plan, *bits);
        assert_eq!(a.len(), b.len(), "{name}");
        for (plane, (x, y)) in a.iter().zip(&b).enumerate() {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                assert!(
                    u.abs_diff(*v) <= 1,
                    "{name} {bits:?} plane {plane} sample {i}: {u} vs {v}"
                );
            }
        }
    }
    let leftover = not_cmyk(&after);
    assert!(leftover.is_empty(), "{name}: {leftover:?}");
    report
}

/// Non-CMYK spaces in the `/ColorSpace` entries of the page and in nested arrays (the base,
/// references dereferenced): by its own walk, not by engine code.
fn not_cmyk(doc: &Document) -> Vec<String> {
    fn walk(doc: &Document, object: &Object, depth: usize, out: &mut Vec<String>) {
        if depth > 8 {
            return;
        }
        match object {
            Object::Ref(_) => {
                if let Ok(Some(resolved)) = resolve(doc, object)
                    && !matches!(resolved, Object::Str(_))
                {
                    walk(doc, &resolved, depth + 1, out);
                }
            }
            Object::Name(n) => {
                let n = n.as_bytes();
                if matches!(
                    n,
                    b"DeviceRGB" | b"ICCBased" | b"Lab" | b"CalRGB" | b"CalGray" | b"RGB"
                ) {
                    out.push(String::from_utf8_lossy(n).into_owned());
                }
            }
            Object::Array(items) => items.iter().for_each(|i| walk(doc, i, depth + 1, out)),
            // DeviceN attributes: `/Colorants`, `/Process`.
            Object::Dict(dict) => dict.iter().for_each(|(_, v)| walk(doc, v, depth + 1, out)),
            _ => {}
        }
    }
    let page = object(doc, 3);
    let mut out = Vec::new();
    if let Some(spaces) = page
        .as_dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"ColorSpace"))
        .and_then(Object::as_dict)
    {
        for (_, value) in spaces.iter() {
            walk(doc, value, 0, &mut out);
        }
    }
    out
}

/// Inputs `p1b_idx_srgb` (the entry bytes) and CMYK 16 bits from lcms.
fn idx_constants() -> Vec<([u8; 3], [u16; 4])> {
    include_str!("data/s152_consts.txt")
        .lines()
        .filter(|l| l.starts_with("p1b_idx_srgb\t"))
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let numbers = |s: &str| -> Vec<u16> {
                s.split(' ')
                    .map(|t| t.parse::<u16>().expect("number"))
                    .collect()
            };
            let i = numbers(fields[1]);
            let o = numbers(fields[2]);
            (
                [i[0] as u8, i[1] as u8, i[2] as u8],
                [o[0], o[1], o[2], o[3]],
            )
        })
        .collect()
}

/// Indexed over DeviceRGB with constant entries: each entry — its own band.
fn indexed_doc(entry: &str, extra: Vec<Vec<u8>>) -> Document {
    let rows = idx_constants();
    let mut content = String::from("/CS0 cs ");
    for i in 0..rows.len() {
        content.push_str(&format!("{i} sc {i} 0 1 8 re f "));
    }
    doc(
        &format!("/Resources << /ColorSpace << /CS0 {entry} >> >>"),
        content.as_bytes(),
        extra,
    )
}

fn rgb_table() -> String {
    idx_constants()
        .iter()
        .map(|(i, _)| format!("{:02X}{:02X}{:02X}", i[0], i[1], i[2]))
        .collect()
}

/// Indexed over sRGB: equal plates (8 bits), operators byte for byte, the base `/DeviceCMYK`,
/// the table — ±1 at 8 bits against lcms by the render's reading (path C).
#[test]
fn indexed_over_rgb() {
    let hival = idx_constants().len() - 1;
    let space = format!("[/Indexed /DeviceRGB {hival} <{}>]", rgb_table());
    let make = || indexed_doc(&space, vec![]);
    let report = converted("Indexed", &make, &[ifpdf_render::Bits::Eight]);
    assert_eq!(report.indexed_spaces, 1);
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_eq!(ops(&after), ops(&make()), "index operators do not change");
    let Object::Array(items) = entry(&after, b"CS0") else {
        panic!("array");
    };
    assert_eq!(items[1], Object::Name(Name::new(&b"DeviceCMYK"[..])));
    let Object::Str(table) = &items[3] else {
        panic!("a table as a string");
    };
    assert_eq!(table.len(), (hival + 1) * 4);
    // ±1 at 8 bits: the engine's byte against the byte nearest to the lcms plate by the render's
    // reading.
    let read = |b: u8| path_c(unit(f32::from(b) / 255.0));
    for ((input, lcms), bytes) in idx_constants().iter().zip(table.chunks(4)) {
        for (b, cv) in bytes.iter().zip(lcms) {
            let want = (0..=255u8)
                .min_by_key(|x| read(*x).abs_diff(path_c(*cv)))
                .expect("byte");
            assert!(
                b.abs_diff(want) <= 1,
                "{input:?}: byte {b}, by lcms {want} (lcms {cv})"
            );
        }
    }
}

/// An indirect Indexed array — in place under the same number, the resource entry — the old
/// reference; the table stream — a removed reference.
#[test]
fn indexed_indirect_in_place() {
    let hival = idx_constants().len() - 1;
    let table = rgb_table();
    let bytes: Vec<u8> = (0..table.len() / 2)
        .map(|i| u8::from_str_radix(&table[2 * i..2 * i + 2], 16).expect("hex"))
        .collect();
    let make = || {
        indexed_doc(
            "5 0 R",
            vec![
                format!("[/Indexed /DeviceRGB {hival} 6 0 R]").into_bytes(),
                stream("", &bytes),
            ],
        )
    };
    let report = converted("Indexed indirect", &make, &[ifpdf_render::Bits::Eight]);
    assert_eq!(report.indexed_spaces, 1);
    assert_eq!(report.removed_refs, 1, "the table stream");
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_eq!(
        entry(&after, b"CS0"),
        Object::Ref(ObjId { num: 5, r#gen: 0 })
    );
    let Object::Array(items) = object(&after, 5) else {
        panic!("array");
    };
    assert_eq!(items[1], Object::Name(Name::new(&b"DeviceCMYK"[..])));
    assert!(matches!(items[3], Object::Str(_)));
}

/// An ICC base = P — `/DeviceCMYK`, the table byte for byte (T3); a DeviceCMYK base — the document
/// is the old one.
#[test]
fn indexed_identity_and_untouched() {
    let make = || {
        indexed_doc(
            "[/Indexed [/ICCBased 5 0 R] 1 <00FF0080 FF000000>]",
            vec![icc(P, 4)],
        )
    };
    let mut after = make();
    let report = run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.indexed_spaces, 1);
    let Object::Array(items) = entry(&after, b"CS0") else {
        panic!("array");
    };
    assert_eq!(items[1], Object::Name(Name::new(&b"DeviceCMYK"[..])));
    assert_eq!(items[3], Object::Str(vec![0, 255, 0, 128, 255, 0, 0, 0]));
    assert!(not_cmyk(&after).is_empty());

    let make = || indexed_doc("[/Indexed /DeviceCMYK 1 <00FF0080 FF000000>]", vec![]);
    let mut after = make();
    let report = run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_eq!(report, Report::default());
    assert_eq!(saved(&after), saved(&make()));
}

fn pattern_cell() -> Vec<u8> {
    stream(
        "/Type /Pattern /PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1 1] \
         /XStep 1 /YStep 1 /Resources << >>",
        b"0 0 1 1 re f",
    )
}

/// `[/Pattern /DeviceRGB]`: the plates are equal at 8 and 16 bits; `scn` — four numbers and a
/// pattern name; the base — `/DeviceCMYK`. `[/Pattern Indexed]` — Indexed is edited, the index
/// `scn` is the old one.
#[test]
fn pattern_with_base() {
    let make = || {
        doc(
            "/Resources << /ColorSpace << /CS0 [/Pattern /DeviceRGB] >> /Pattern << /P#30 5 0 R >> >>",
            b"/CS0 cs 0.9 0.2 0.1 /P#30 scn 0 0 8 8 re f",
            vec![pattern_cell()],
        )
    };
    let report = converted(
        "Pattern RGB",
        &make,
        &[ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen],
    );
    assert_eq!((report.pattern_spaces, report.operators), (1, 1));
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    let page = after.page(1).expect("page").expect("page");
    let records = operators(&after, OpTarget::Page(&page)).expect("operators");
    let scn = records.iter().find(|r| r.name == b"scn").expect("scn");
    assert_eq!(scn.operands.len(), 5, "{:?}", scn.operands);
    assert_eq!(scn.operands[4], Object::Name(Name::new(&b"P0"[..])));
    assert_eq!(
        entry(&after, b"CS0"),
        Object::Array(vec![
            Object::Name(Name::new(&b"Pattern"[..])),
            Object::Name(Name::new(&b"DeviceCMYK"[..]))
        ])
    );

    let make = || {
        doc(
            "/Resources << /ColorSpace << /CS0 [/Pattern [/Indexed /DeviceRGB 1 <FF0000 0080FF>]] >> \
             /Pattern << /P0 5 0 R >> >>",
            b"/CS0 cs 1 /P0 scn 0 0 8 8 re f",
            vec![pattern_cell()],
        )
    };
    let report = converted("Pattern Indexed", &make, &[ifpdf_render::Bits::Eight]);
    assert_eq!((report.pattern_spaces, report.indexed_spaces), (1, 1));
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_eq!(ops(&after), ops(&make()));
}

/// A form with Indexed, called with different `ri`, — `transform.context`; with the same — one
/// table.
#[test]
fn indexed_context_by_intent() {
    let make = |content: &[u8]| {
        doc(
            "/Resources << /XObject << /Fm0 5 0 R >> >>",
            content,
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Resources << /ColorSpace \
                 << /CS0 [/Indexed /DeviceRGB 0 <20C040>] >> >>",
                b"/CS0 cs 0 sc 0 0 8 8 re f",
            )],
        )
    };
    let mut differ = make(b"/Perceptual ri /Fm0 Do /RelativeColorimetric ri /Fm0 Do");
    let before = saved(&differ);
    let error = run(&mut differ, &plan(), &Limits::default()).expect_err("context");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert!(error.message.contains("Indexed"), "{error}");
    assert_eq!(saved(&differ), before);

    let mut same = make(b"/Perceptual ri /Fm0 Do /Perceptual ri /Fm0 Do");
    let report = run(&mut same, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.indexed_spaces, 1);
}

/// A Device base of Indexed takes the region's `/DefaultRGB` (§8.6.5.6): the plates are equal, the
/// entry `/DefaultRGB` is removed (T2).
#[test]
fn indexed_base_under_default_rgb() {
    let make = || {
        doc(
            "/Resources << /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] \
             /CS0 [/Indexed /DeviceRGB 1 <FF0000 0080FF>] >> >>",
            b"/CS0 cs 0 sc 0 0 4 8 re f 1 sc 4 0 4 8 re f",
            vec![icc(WIDE, 3)],
        )
    };
    let report = converted("Indexed /DefaultRGB", &make, &[ifpdf_render::Bits::Eight]);
    assert_eq!((report.indexed_spaces, report.defaults_removed), (1, 1));
}

/// An indirect Indexed or Separation object shared by a soft mask and the page: the page's
/// entry points at the copy 7, written in the model; the object 5 and the mask form 6 stay
/// untouched. The Separation copy is 8: new tint functions are numbered first.
///
#[test]
fn spaces_shared_with_soft_mask_copied() {
    for (name, space, tone, num) in [
        ("Indexed", "[/Indexed /DeviceRGB 0 <FF8000>]", "0", 7),
        ("Separation", SPOT_RGB, "1", 8),
    ] {
        let mut shared = doc(
            "/Resources << /ColorSpace << /CS0 5 0 R >> /ExtGState << /G0 << /SMask << /S \
             /Luminosity /G 6 0 R >> >> >> >>",
            format!("/G0 gs /CS0 cs {tone} sc 0 0 8 8 re f").as_bytes(),
            vec![
                space.as_bytes().to_vec(),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency \
                     /CS /DeviceGray >> /Resources << /ColorSpace << /M0 5 0 R >> >>",
                    format!("/M0 cs {tone} sc 0 0 8 8 re f").as_bytes(),
                ),
            ],
        );
        let report = run(&mut shared, &plan(), &Limits::default()).expect(name);
        let changed: Vec<u32> = shared.store().changed().map(|id| id.num).collect();
        assert!(
            !changed.contains(&5) && !changed.contains(&6),
            "{name}: {changed:?}"
        );
        let page = shared.page(1).expect("page").expect("page");
        let cs0 = page
            .dict()
            .get(b"Resources")
            .and_then(Object::as_dict)
            .and_then(|r| r.get(b"ColorSpace"))
            .and_then(Object::as_dict)
            .and_then(|c| c.get(b"CS0"))
            .cloned();
        assert_eq!(cs0, Some(Object::Ref(ObjId { num, r#gen: 0 })), "{name}");
        let copy = resolve(&shared, &Object::Ref(ObjId { num, r#gen: 0 }))
            .expect("copy")
            .expect("copy");
        let Object::Array(items) = copy else {
            panic!("{name}: copy is not an array");
        };
        let base = items.get(if name == "Indexed" { 1 } else { 2 }).cloned();
        assert_eq!(
            base,
            Some(Object::Name(Name::new(&b"DeviceCMYK"[..]))),
            "{name}"
        );
        assert_eq!(report.copy_kinds.get("color space"), Some(&1), "{name}");
    }
}

/// A Separation object that a soft mask reaches through the `/ColorSpace` of its shading, of a
/// pattern's shading or of its image, or deep inside a space it looks up, and the page through a
/// resource, through the image 8 alone or through the `/Colorants` 9 of a DeviceN: the mask
/// keeps the object 5, the page gets a copy over the Device space of the target. In place, the
/// tint of the mask, and so its luminosity, would change with the alternate.
#[test]
fn space_of_a_mask_shading_or_image_copied() {
    let cmyk = "/DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
    let rgb = "/DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0.9 0.2 0.1] /N 1 >>";
    let shading = "/ShadingType 2 /ColorSpace 5 0 R /Coords [0 0 8 0] /Function << /FunctionType 2 \
                   /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>";
    let image = |samples: &[u8]| {
        stream(
            "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace \
             5 0 R",
            samples,
        )
    };
    for (model, source, target) in [
        (Model::Rgb, cmyk, "DeviceRGB"),
        (Model::Cmyk, rgb, "DeviceCMYK"),
    ] {
        let masks = [
            (
                "/Shading << /S0 7 0 R >>",
                "/S0 sh",
                format!("<< {shading} >>").into_bytes(),
            ),
            (
                "/Pattern << /P0 << /PatternType 2 /Shading 7 0 R >> >>",
                "/Pattern cs /P0 scn 0 0 8 8 re f",
                format!("<< {shading} >>").into_bytes(),
            ),
            (
                "/XObject << /I0 7 0 R >>",
                "8 0 0 8 0 0 cm /I0 Do",
                image(&[0, 128]),
            ),
            (
                "/ColorSpace << /M0 7 0 R >>",
                "/M0 cs 1 sc 0 0 8 8 re f",
                format!("[/DeviceN [/Spot] {source} << /Colorants << /Spot 5 0 R >> >>]")
                    .into_bytes(),
            ),
        ];
        // The path from the page resources to the space, by keys and array indices.
        let own = [
            (
                "/ColorSpace << /CS0 5 0 R >>".to_owned(),
                "/CS0 cs 1 sc 0 0 8 8 re f",
                vec![],
                "ColorSpace CS0",
            ),
            (
                "/XObject << /I1 8 0 R >>".to_owned(),
                "8 0 0 8 0 0 cm /I1 Do",
                vec![image(&[255, 128])],
                "XObject I1 ColorSpace",
            ),
            (
                format!("/ColorSpace << /CS0 [/DeviceN [/Spot] {source} 8 0 R] >>"),
                "/CS0 cs 1 sc 0 0 8 8 re f",
                vec![
                    b"<< /Colorants 9 0 R >>".to_vec(),
                    b"<< /Spot 5 0 R >>".to_vec(),
                ],
                "ColorSpace CS0 4 Colorants Spot",
            ),
        ];
        for (resources, content, painted) in &masks {
            for (seen, paint, held, path) in &own {
                let name = format!("{target}: {resources}, {seen}");
                let mut rest = vec![
                    format!("[/Separation /Spot {source}]").into_bytes(),
                    stream(
                        &format!(
                            "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S \
                             /Transparency /CS /DeviceCMYK >> /Resources << {resources} >>"
                        ),
                        content.as_bytes(),
                    ),
                    painted.clone(),
                ];
                rest.extend(held.iter().cloned());
                let mut shared = doc(
                    &format!(
                        "/Resources << {seen} /ExtGState << /G0 << /SMask << /S /Luminosity \
                         /G 6 0 R >> >> >> >>"
                    ),
                    format!("/G0 gs {paint}").as_bytes(),
                    rest,
                );
                let report = run(&mut shared, &plan_for(model), &Limits::default())
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                let changed: Vec<u32> = shared.store().changed().map(|id| id.num).collect();
                assert!(
                    !changed.iter().any(|id| (5..=7).contains(id)),
                    "{name}: {changed:?}"
                );
                assert_eq!(report.copy_kinds.get("color space"), Some(&1), "{name}");
                let page = shared.page(1).expect("page").expect("page");
                let mut at = page.dict().get(b"Resources").cloned().expect("resources");
                for key in path.split(' ') {
                    let stored = match &at {
                        Object::Ref(id) => shared.get(*id).expect("get"),
                        _ => None,
                    };
                    let value = match stored.as_deref().map(|parsed| &parsed.body) {
                        Some(Body::Stream(stream)) => &Object::Dict(stream.dict.clone()),
                        Some(Body::Object(object)) => object,
                        None => &at,
                    };
                    at = match value {
                        Object::Dict(dict) => dict.get(key.as_bytes()).cloned(),
                        Object::Array(items) => {
                            items.get(key.parse::<usize>().expect("index")).cloned()
                        }
                        _ => None,
                    }
                    .unwrap_or_else(|| panic!("{name}: no {key}"));
                }
                assert_ne!(at, Object::Ref(ObjId { num: 5, r#gen: 0 }), "{name}");
                let Some(Object::Array(items)) = resolve(&shared, &at).expect("resolve") else {
                    panic!("{name}: the space of the page is not an array");
                };
                assert_eq!(
                    items.get(2),
                    Some(&Object::Name(Name::new(target.as_bytes()))),
                    "{name}"
                );
            }
        }
    }
}

/// `[/Pattern /DeviceRGB]` under `/DefaultRGB`: the base takes it (§8.6.5.6), the plates are equal,
/// the entry is removed (T2).
#[test]
fn pattern_base_under_default_rgb() {
    let make = || {
        doc(
            "/Resources << /ColorSpace << /DefaultRGB [/ICCBased 5 0 R] \
             /CS0 [/Pattern /DeviceRGB] >> /Pattern << /P0 6 0 R >> >>",
            b"/CS0 cs 0.1 0.7 0.3 /P0 scn 0 0 8 8 re f",
            vec![icc(WIDE, 3), pattern_cell()],
        )
    };
    let report = converted(
        "Pattern /DefaultRGB",
        &make,
        &[ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen],
    );
    assert_eq!((report.pattern_spaces, report.defaults_removed), (1, 1));
}

/// Overprint (§8.6.7: `OPM` — only with the current DeviceCMYK): Indexed and a pattern with a base
/// under `OP` + `OPM 1`, a zero tint after conversion; the plates are equal.
#[test]
fn overprint_mode_with_zero_tone() {
    let gs = "/ExtGState << /GS0 << /OP true /op true /OPM 1 >> >>";
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS0 [/Indexed /DeviceRGB 0 <FF0000>] >> {gs} >>"
            ),
            b"0 0 0 1 k 0 0 8 8 re f /GS0 gs /CS0 cs 0 sc 0 0 8 8 re f",
            vec![],
        )
    };
    converted("Indexed OPM", &make, &[ifpdf_render::Bits::Eight]);
    let make = || {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS0 [/Pattern /DeviceRGB] >> \
                 /Pattern << /P0 5 0 R >> {gs} >>"
            ),
            b"0 0 0 1 k 0 0 8 8 re f /GS0 gs /CS0 cs 1 0 0 /P0 scn 0 0 8 8 re f",
            vec![pattern_cell()],
        )
    };
    converted(
        "Pattern OPM",
        &make,
        &[ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen],
    );
}

/// DeviceN attributes: a `/Colorants` entry of an NChannel — as Separation (an indirect one — in
/// place, one shared with a Separation resource — one new function), `/Process` ICC = P →
/// `/DeviceCMYK`; its own DeviceCMYK alternate and function — byte for byte; 'non-CMYK left' — 0.
///
#[test]
fn device_n_attributes() {
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>";
    let page = format!(
        "/Resources << /ColorSpace << /CS0 [/DeviceN [/Spot] /DeviceCMYK {tint} << /Subtype \
         /NChannel /Colorants << /Spot 6 0 R >> /Process << /ColorSpace [/ICCBased 5 0 R] \
         /Components [/Cyan /Magenta /Yellow /Black] >> >>] /CS1 6 0 R >> >>"
    );
    let make = || {
        doc(
            &page,
            b"/CS0 cs 1 sc 0 0 4 4 re f /CS1 cs 0.5 sc 4 4 4 4 re f",
            vec![
                icc(P, 4),
                b"[/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] \
                   /C1 [0.8 0.2 0.1] /N 1 >>]"
                    .to_vec(),
            ],
        )
    };
    let report = converted("device_n_attributes", &make, &[ifpdf_render::Bits::Eight]);
    assert_eq!(report.colorants, 1, "{report}");
    assert_eq!(report.device_n_spaces, 1, "{report}");
    assert_eq!(report.functions.values().sum::<usize>(), 1, "{report}");
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    let Object::Array(items) = entry(&after, b"CS0") else {
        panic!("array");
    };
    let Object::Array(before) = entry(&make(), b"CS0") else {
        panic!("array");
    };
    assert_eq!(items[..4], before[..4]);
    let process = items[4]
        .as_dict()
        .and_then(|d| d.get(b"Process"))
        .and_then(Object::as_dict)
        .and_then(|d| d.get(b"ColorSpace"))
        .cloned();
    assert_eq!(process, Some(Object::Name(Name::new(&b"DeviceCMYK"[..]))));
    let Object::Array(spot) = object(&after, 6) else {
        panic!("array");
    };
    assert_eq!(spot[2], Object::Name(Name::new(&b"DeviceCMYK"[..])));
    assert!(matches!(spot[3], Object::Ref(_)), "{spot:?}");
    assert_eq!(
        entry(&after, b"CS1"),
        Object::Ref(ObjId { num: 6, r#gen: 0 })
    );
}

// ---- Step 2: Separation and DeviceN ----

/// A DeviceRGB alternate of type 2 `C1 [0 0.5 1]`.
const SPOT_RGB: &str = "[/Separation /Spot /DeviceRGB << /FunctionType 2 /Domain [0 1] \
                        /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>]";

/// A type 4 function of n inputs → RGB: n = 1 — gray, n = 2 — (a, b, (a + b)/2), n ≥ 3 — the first
/// three inputs.
fn tint_fn(n: usize) -> Vec<u8> {
    let domain = "0 1 ".repeat(n);
    let body = match n {
        1 => "dup dup ".into(),
        2 => "2 copy add 0.5 mul ".into(),
        _ => "pop ".repeat(n - 3),
    };
    stream(
        &format!("/FunctionType 4 /Domain [{domain}] /Range [0 1 0 1 0 1]"),
        format!("{{ {body}}}").as_bytes(),
    )
}

/// A DeviceN of n colourants with a DeviceRGB alternate and the function `5 0 R`.
fn device_n(n: usize) -> String {
    let names: Vec<String> = (0..n).map(|i| format!("/C{i}")).collect();
    format!("[/DeviceN [{}] /DeviceRGB 5 0 R]", names.join(" "))
}

/// A Separation or DeviceN array in an object (and in the base of Indexed or of a pattern),
/// references dereferenced.
fn tint_space(doc: &Document, object: &Object) -> Option<Vec<Object>> {
    let object = match object {
        Object::Ref(_) => resolve(doc, object).ok().flatten()?,
        other => other.clone(),
    };
    let Object::Array(items) = object else {
        return None;
    };
    if matches!(
        items.first().and_then(Object::as_name),
        Some(b"Separation" | b"DeviceN")
    ) {
        return Some(items);
    }
    items.iter().find_map(|i| tint_space(doc, i))
}

/// A refusal: the code, the place, the saved bytes after a failed `run` — the old ones.
fn refused(name: &str, make: &dyn Fn() -> Document, limits: &Limits, code: &str, kind: &str) {
    refused_by(name, make, &plan(), limits, code, kind);
}

/// [`refused`] with the plan `plan`.
fn refused_by(
    name: &str,
    make: &dyn Fn() -> Document,
    plan: &Plan,
    limits: &Limits,
    code: &str,
    kind: &str,
) {
    let mut after = make();
    let error = run(&mut after, plan, limits).expect_err(name);
    assert_eq!(error.code, code, "{name}: {error}");
    if code != code::LIMIT {
        assert!(!error.places.is_empty(), "{name}: {error}");
    }
    assert!(error.to_string().contains(kind), "{name}: {error}");
    assert_eq!(saved(&after), saved(&make()), "{name}");
}

/// Separation (an ICC sRGB, DeviceRGB, Lab alternate), DeviceN n = 2, Indexed and a pattern over
/// Separation: the plates are equal, 'non-CMYK left' — 0, the tint operators and the Indexed
/// table byte for byte; the alternate — `/DeviceCMYK`, the function — new, by reference, Flate.
///
#[test]
fn tints_converted() {
    let tones: &[u8] = b"/CS0 cs 0.3 sc 0 0 4 8 re f 1 sc 4 0 4 8 re f";
    let lab = "[/Separation /Spot [/Lab << /WhitePoint [0.9642 1 0.8249] >>] << /FunctionType 2 \
               /Domain [0 1] /C0 [100 0 0] /C1 [50 60 -20] /N 1 >>]";
    type Case = (
        &'static str,
        String,
        &'static [u8],
        Vec<Vec<u8>>,
        &'static str,
    );
    let cases: Vec<Case> = vec![
        (
            "Separation ICC sRGB",
            "[/Separation /Spot [/ICCBased 5 0 R] << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] \
             /C1 [0 0.5 1] /N 1 >>]"
                .into(),
            tones,
            vec![icc("ifpdf-color/profiles/sRGB.icc", 3)],
            "",
        ),
        ("Separation DeviceRGB", SPOT_RGB.into(), tones, vec![], ""),
        ("Separation Lab", lab.into(), tones, vec![], ""),
        (
            "DeviceN n = 2",
            device_n(2),
            b"/CS0 cs 0.2 0.9 sc 0 0 4 8 re f 1 0.5 sc 4 0 4 8 re f",
            vec![tint_fn(2)],
            "",
        ),
        (
            "Indexed over Separation",
            format!("[/Indexed {SPOT_RGB} 1 <30E0>]"),
            b"/CS0 cs 0 sc 0 0 4 8 re f 1 sc 4 0 4 8 re f",
            vec![],
            "",
        ),
        (
            "узор над Separation",
            format!("[/Pattern {SPOT_RGB}]"),
            b"/CS0 cs 0.7 /P0 scn 0 0 8 8 re f",
            vec![pattern_cell()],
            " /Pattern << /P0 5 0 R >>",
        ),
    ];
    for (name, space, content, rest, extra) in cases {
        let page = format!("/Resources << /ColorSpace << /CS0 {space} >>{extra} >>");
        let make = || doc(&page, content, rest.clone());
        let bits: &[ifpdf_render::Bits] = if extra.is_empty() {
            &[ifpdf_render::Bits::Eight]
        } else {
            &[ifpdf_render::Bits::Eight, ifpdf_render::Bits::Sixteen]
        };
        let report = converted(name, &make, bits);
        assert_eq!(
            report.functions.values().sum::<usize>(),
            1,
            "{name}: {report}"
        );
        let mut after = make();
        run(&mut after, &plan(), &Limits::default()).expect("run");
        assert_eq!(ops(&after), ops(&make()), "{name}");
        let items = tint_space(&after, &entry(&after, b"CS0")).expect(name);
        assert_eq!(
            items[2].as_name(),
            Some(&b"DeviceCMYK"[..]),
            "{name}: {items:?}"
        );
        assert!(matches!(items[3], Object::Ref(_)), "{name}: {items:?}");
        // The new function — a stream with `/Filter /FlateDecode`.
        //
        if let Object::Ref(id) = &items[3] {
            let parsed = after.get(*id).expect("get").expect(name);
            let ifpdf_model::Body::Stream(function) = &parsed.body else {
                panic!("{name}: the function is not a stream");
            };
            assert_eq!(
                function.dict.get(b"Filter").and_then(Object::as_name),
                Some(&b"FlateDecode"[..]),
                "{name}"
            );
            // The predictor — with no constructs newer than PDF 1.3: `BitsPerComponent` 1, 2, 4, 8
            // (16 — since PDF 1.5, ISO 32000-2, Table 8); transform does not change the header
            // (rd9).
            if let Some(Object::Dict(parms)) = function.dict.get(b"DecodeParms") {
                let bits = parms.get(b"BitsPerComponent");
                assert!(
                    matches!(bits, None | Some(Object::Int(1 | 2 | 4 | 8))),
                    "{name}: {parms:?}"
                );
            }
        }
        if let (Object::Array(a), Object::Array(b)) =
            (entry(&after, b"CS0"), entry(&make(), b"CS0"))
            && a[0].as_name() == Some(&b"Indexed"[..])
        {
            assert_eq!((&a[2], &a[3]), (&b[2], &b[3]), "{name}: the table");
        }
    }
}

/// A type 2 pattern holding a DeviceRGB shading directly, in a direct `/Pattern` entry:
/// refused before; now the entry's shading is converted in place (`/ColorSpace
/// /DeviceCMYK`, new `/Function`), its other keys and the pattern's keys byte for byte.
///
#[test]
fn pattern_shading_rgb_converted() {
    let page = "/Resources << /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                /ColorSpace /DeviceRGB /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain \
                [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >> >>";
    let make = || doc(page, b"/Pattern cs /P0 scn 0 0 8 8 re f", vec![]);
    let mut after = make();
    let report = run(&mut after, &plan(), &Limits::default()).expect("a type 2 pattern DeviceRGB");
    assert_eq!(report.shadings, 1, "{report}");
    let (before, after) = (pattern_entry(&make()), pattern_entry(&after));
    let shading = |d: &Dict| d.get(b"Shading").and_then(Object::as_dict).cloned();
    let (Some(old), Some(new)) = (shading(&before), shading(&after)) else {
        panic!("{after:?}");
    };
    assert_eq!(
        new.get(b"ColorSpace").and_then(Object::as_name),
        Some(&b"DeviceCMYK"[..])
    );
    assert_ne!(new.get(b"Function"), old.get(b"Function"));
    assert_eq!(new.get(b"Coords"), old.get(b"Coords"));
    assert_eq!(new.get(b"ShadingType"), old.get(b"ShadingType"));
    assert_eq!(after.get(b"PatternType"), before.get(b"PatternType"));
}

/// The direct `/Pattern` entry `/P0` of page 1's resources.
fn pattern_entry(doc: &Document) -> Dict {
    object(doc, 3)
        .as_dict()
        .and_then(|d| d.get(b"Resources"))
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"Pattern"))
        .and_then(Object::as_dict)
        .and_then(|p| p.get(b"P0"))
        .and_then(Object::as_dict)
        .cloned()
        .expect("/P0")
}

/// A plan of the model `model`: P — sGrey-v4 for gray, sRGB for RGB.
fn plan_for(model: Model) -> Plan {
    let sources = Sources::new(
        profile("ifpdf-color/profiles/sGrey-v4.icc"),
        profile("ifpdf-color/profiles/sRGB.icc"),
        profile(P),
    );
    let p = match model {
        Model::Gray => profile("ifpdf-color/profiles/sGrey-v4.icc"),
        Model::Rgb => profile("ifpdf-color/profiles/sRGB.icc"),
        _ => profile(P),
    };
    let mut target = ColorTarget::new(p, sources);
    target.model = model;
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

/// The Device space of the target `model`.
fn device(model: Model) -> &'static str {
    match model {
        Model::Gray => "DeviceGray",
        Model::Rgb => "DeviceRGB",
        _ => "DeviceCMYK",
    }
}

/// The Device names and the families of CIE spaces under `object`, references dereferenced, by its
/// own walk.
fn space_names(doc: &Document, object: &Object, out: &mut Vec<String>) {
    match object {
        Object::Ref(_) => {
            // `None`: a stream (a function), no space in it.
            if let Some(resolved) = resolve(doc, object).expect("resolve") {
                space_names(doc, &resolved, out);
            }
        }
        Object::Name(name) => {
            let name = String::from_utf8_lossy(name.as_bytes()).into_owned();
            let cie = ["ICCBased", "Lab", "CalRGB", "CalGray"].contains(&name.as_str());
            if (name.starts_with("Device") && name != "DeviceN") || cie {
                out.push(name);
            }
        }
        Object::Array(items) => items.iter().for_each(|i| space_names(doc, i, out)),
        Object::Dict(dict) => dict.iter().for_each(|(_, v)| space_names(doc, v, out)),
        _ => {}
    }
}

/// The numbers of an array or of the operands.
fn numbers(items: &[Object]) -> Vec<f64> {
    items
        .iter()
        .filter_map(|item| match item {
            Object::Int(i) => Some(*i as f64),
            Object::Real(r) => Some(r.value()),
            _ => None,
        })
        .collect()
}

/// The operands of the last operator of the page whose name is one of `names`.
fn operands(doc: &Document, names: &[&str]) -> Vec<Object> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .rfind(|r| names.contains(&String::from_utf8_lossy(&r.name).as_ref()))
        .expect("operator")
        .operands
        .to_vec()
}

/// The tint function of the Separation or DeviceN `space` with `tone` in each input.
fn tinted(doc: &Document, space: &[Object], tone: f32) -> Vec<f64> {
    let function = tint_function(doc, space);
    outputs_at(&function, &vec![tone; function.inputs()])
}

/// The tint function of a Separation or DeviceN array.
fn tint_function(doc: &Document, space: &[Object]) -> ifpdf_color::function::Function {
    use ifpdf_color::function::{Function, Node, Reader};
    let limits = ifpdf_color::Limits::default();
    let mut work = ifpdf_model::filter::Work::new(1 << 24);
    let node = match &space[3] {
        Object::Ref(id) => Node::Value(doc.value(*id).expect("value").expect("function")),
        direct => Node::Object(direct.clone()),
    };
    let mut reader = Reader {
        doc,
        limits: &limits,
        work: &mut work,
        reading: ifpdf_color::Reading::Gs,
    };
    let Ok(Ok(function)) = Function::parse(&mut reader, node) else {
        panic!("function");
    };
    function
}

fn outputs_at(function: &ifpdf_color::function::Function, place: &[f32]) -> Vec<f64> {
    let mut out = vec![0f32; function.outputs()];
    assert!(
        function
            .eval(place, &mut out, ifpdf_color::Reading::Gs)
            .is_ok()
    );
    out.iter().map(|v| f64::from(*v)).collect()
}

/// The items of the array `object`.
fn items_of(object: &Object) -> Vec<Object> {
    let Object::Array(items) = object else {
        panic!("not an array: {object:?}");
    };
    items.clone()
}

/// `a` and `b` have the same length and differ by no more than `by` in each number.
fn close(what: &str, a: &[f64], b: &[f64], by: f64) {
    assert_eq!(a.len(), b.len(), "{what}: {a:?} and {b:?}");
    for (x, y) in a.iter().zip(b) {
        assert!((x - y).abs() <= by, "{what}: {a:?} and {b:?}");
    }
}

/// At gray and RGB each composite kind converts — Indexed, a pattern base, Separation, DeviceN, a
/// `/Colorants` entry of a DeviceN over the target's own space, a shading of a type 2 pattern. In
/// the written tree only the target's Device space is left; the table, the pattern operands and the
/// tint function give the numbers that the plain colour of the base gets when it is converted
/// alone.
///
/// At RGB also a base and an alternate ICC = P: the Device name, the table and the function as they
/// were (the road without a conversion).
#[test]
fn composite_kinds_convert_for_gray_and_rgb() {
    // One colour in each kind: components 0.2, 0.4, 0.6, 0.8 as operands, as table bytes, and as
    // the tint function at 0.5.
    let color = ["0.2", "0.4", "0.6", "0.8"];
    let bytes = ["33", "66", "99", "CC"];
    let (c0, c1) = (["0.1", "0.2", "0.5", "0.7"], ["0.3", "0.6", "0.7", "0.9"]);
    for (model, base, n, op) in [
        (Model::Gray, "/DeviceRGB", 3, "rg"),
        (Model::Rgb, "/DeviceCMYK", 4, "k"),
    ] {
        let own = device(model);
        let count = if model == Model::Gray { 1 } else { 3 };
        let plan = plan_for(model);
        let mut plain = doc(
            "",
            format!("{} {op} 0 0 8 8 re f", color[..n].join(" ")).as_bytes(),
            vec![],
        );
        run(&mut plain, &plan, &Limits::default()).expect("plain");
        let want = numbers(&operands(&plain, &["g", "rg"]));
        assert_eq!(want.len(), count);

        let f = format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
            c0[..n].join(" "),
            c1[..n].join(" ")
        );
        let own_f = format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{0}] /C1 [{0}] /N 1 >>",
            vec!["0.5"; count].join(" ")
        );
        let tone = "/CS0 cs 0.5 sc 0 0 8 8 re f".to_string();
        let cases: [(&str, String, String); 5] = [
            (
                "Indexed",
                format!(
                    "[/Indexed {base} 1 <{}{}>]",
                    "00".repeat(n),
                    bytes[..n].concat()
                ),
                "/CS0 cs 1 sc 0 0 8 8 re f".to_string(),
            ),
            (
                "Pattern base",
                format!("[/Pattern {base}]"),
                format!("/CS0 cs {} /P0 scn 0 0 8 8 re f", color[..n].join(" ")),
            ),
            (
                "Separation",
                format!("[/Separation /Spot {base} {f}]"),
                tone.clone(),
            ),
            (
                "DeviceN",
                format!("[/DeviceN [/Spot] {base} {f}]"),
                tone.clone(),
            ),
            (
                "DeviceN /Colorants entry",
                format!(
                    "[/DeviceN [/Spot] /{own} {own_f} << /Colorants << /Spot [/Separation /Spot \
                     {base} {f}] >> >>]"
                ),
                tone.clone(),
            ),
        ];
        for (kind, space, content) in cases {
            let what = format!("{model:?} {kind}");
            let page =
                format!("/Resources << /ColorSpace << /CS0 {space} >> /Pattern << /P0 5 0 R >> >>");
            let mut after = doc(&page, content.as_bytes(), vec![pattern_cell()]);
            run(&mut after, &plan, &Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
            let written = entry(&after, b"CS0");
            let mut names = Vec::new();
            space_names(&after, &written, &mut names);
            names.dedup();
            assert_eq!(names, [own], "{what}: {written:?}");
            let items = items_of(&written);
            match kind {
                "Indexed" => {
                    let Object::Str(table) = &items[3] else {
                        panic!("{what}: {items:?}");
                    };
                    assert_eq!(table.len(), 2 * count, "{what}");
                    let got: Vec<f64> = table[count..]
                        .iter()
                        .map(|b| f64::from(*b) / 255.0)
                        .collect();
                    close(&what, &got, &want, 0.51 / 255.0);
                }
                "Pattern base" => {
                    let operands = operands(&after, &["scn"]);
                    assert_eq!(operands.len(), count + 1, "{what}");
                    assert_eq!(numbers(&operands), want, "{what}");
                }
                "DeviceN /Colorants entry" => {
                    let spot = items[4]
                        .as_dict()
                        .and_then(|d| d.get(b"Colorants")?.as_dict()?.get(b"Spot"))
                        .map(items_of)
                        .expect("Spot");
                    close(&what, &tinted(&after, &spot, 0.5), &want, 0.002);
                    close(&what, &tinted(&after, &items, 0.5), &vec![0.5; count], 1e-6);
                }
                _ => close(&what, &tinted(&after, &items, 0.5), &want, 0.002),
            }
        }
        // The shading of a direct pattern entry converts into the model's space.
        let page = format!(
            "/Resources << /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
             /ColorSpace {base} /Coords [0 0 1 0] /Function {f} >> >> >> >>"
        );
        let mut after = doc(&page, b"/Pattern cs /P0 scn 0 0 8 8 re f", vec![]);
        let report = run(&mut after, &plan, &Limits::default()).expect("shading");
        assert_eq!(report.shadings, 1, "{model:?}: {report}");
        let shading = pattern_entry(&after);
        let space = shading
            .get(b"Shading")
            .and_then(|s| s.as_dict()?.get(b"ColorSpace")?.as_name());
        assert_eq!(space, Some(own.as_bytes()), "{model:?}");
    }

    let make = || {
        doc(
            "/Resources << /ColorSpace << /CS0 [/Indexed [/ICCBased 5 0 R] 1 <000000336699>] /CS1 \
             [/Separation /Spot [/ICCBased 5 0 R] 6 0 R] >> >>",
            b"/CS0 cs 1 sc 0 0 4 4 re f /CS1 cs 0.5 sc 0 0 8 8 re f",
            vec![
                icc("ifpdf-color/profiles/sRGB.icc", 3),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>".to_vec(),
            ],
        )
    };
    let mut after = make();
    run(&mut after, &plan_for(Model::Rgb), &Limits::default()).expect("ICC = P");
    for (name, at) in [(&b"CS0"[..], 1), (b"CS1", 2)] {
        let mut want = items_of(&entry(&make(), name));
        want[at] = Object::Name(Name::new(&b"DeviceRGB"[..]));
        assert_eq!(entry(&after, name), Object::Array(want));
    }
    assert_eq!(object(&after, 6), object(&make(), 6));
}

/// The sampled tint function of a DeviceN of 7 inks (7⁷ samples) is read back, and at a node of its
/// grid gives the gray that the alternate's colour gets when it is converted alone.
#[test]
fn large_tint_table_is_read_back() {
    let plan = plan_for(Model::Gray);
    let mut plain = doc("", b"0.5 0.5 0.5 rg 0 0 8 8 re f", vec![]);
    run(&mut plain, &plan, &Limits::default()).expect("plain");
    let page = format!("/Resources << /ColorSpace << /CS0 {} >> >>", device_n(7));
    let content = b"/CS0 cs 0.5 0.5 0.5 0.5 0.5 0.5 0.5 sc 0 0 8 8 re f";
    let mut after = doc(&page, content, vec![tint_fn(7)]);
    run(&mut after, &plan, &Limits::default()).expect("DeviceN");
    let space = items_of(&entry(&after, b"CS0"));
    let want = numbers(&operands(&plain, &["g"]));
    close("7 inks", &tinted(&after, &space, 0.5), &want, 0.002);

    // Six inks at CMYK. A row of the first input alone would make too many rows for a reader that
    // allows 64 KiB over the samples.
    let plan = crate::plan();
    let mut plain = doc("", b"1 1 1 rg 0 0 8 8 re f", vec![]);
    run(&mut plain, &plan, &Limits::default()).expect("plain, CMYK");
    let page = format!("/Resources << /ColorSpace << /CS0 {} >> >>", device_n(6));
    let content = b"/CS0 cs 1 1 1 1 1 1 sc 0 0 8 8 re f";
    let tint = stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1]",
        b"{ mul 5 1 roll mul 3 1 roll mul }",
    );
    let mut after = doc(&page, content, vec![tint]);
    let report = run(&mut after, &plan, &Limits::default()).expect("DeviceN of six");
    let size = report.functions.keys().next().expect("a table");
    let nodes: u32 = size.iter().product();
    assert!(nodes / size[0] > 1 << 16, "too few rows to tell: {report}");
    let space = items_of(&entry(&after, b"CS0"));
    let want = numbers(&operands(&plain, &["k"]));
    close("6 inks", &tinted(&after, &space, 1.0), &want, 0.002);
    let Object::Ref(function) = &space[3] else {
        panic!("not a reference: {space:?}");
    };
    let function = after.value(*function).expect("value").expect("function");
    let parms = &function.stream().expect("stream").dict;
    let columns = parms
        .get(b"DecodeParms")
        .and_then(Object::as_dict)
        .and_then(|parms| parms.get(b"Columns"))
        .and_then(Object::as_int)
        .expect("Columns");
    assert!(i64::from(nodes) <= columns << 16, "{columns}: {report}");
}

/// Each input has its own number of nodes and keeps its place. Three inks over DeviceCMYK, one
/// strong, one with the factor 0.05, one curved; at 200 places the written table read by
/// `ifpdf-color` gives the colour converted directly, within half an 8-bit step.
#[test]
fn tint_sizes_per_input() {
    let tint = "{ dup mul 0.3 mul 3 1 roll 0.05 mul exch 0.7 mul 0 }";
    let make = |content: &[u8]| {
        doc(
            "/Resources << /ColorSpace << /CS0 [/DeviceN [/Strong /Weak /Curved] /DeviceCMYK \
             5 0 R] >> >>",
            content,
            vec![stream(
                "/FunctionType 4 /Domain [0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                tint.as_bytes(),
            )],
        )
    };
    let plan = plan_for(Model::Rgb);
    let mut after = make(b"/CS0 cs 1 1 1 sc 0 0 8 8 re f");
    let report = run(&mut after, &plan, &Limits::default()).expect("run");
    let size = report.functions.keys().next().expect("a table").clone();
    assert!(size[0] != size[1] && size[1] != size[2], "{size:?}");
    assert!(report.warnings.is_empty(), "{report}");
    let written = tint_function(&after, &items_of(&entry(&after, b"CS0")));
    let source = tint_function(&make(b""), &items_of(&entry(&make(b""), b"CS0")));
    let places: Vec<[f32; 3]> = (0..200u32)
        .map(|i| [i * 37 % 199, i * 53 % 197, i * 71 % 193].map(|v| v as f32 / 199.0))
        .collect();
    let content: String = places
        .iter()
        .map(|place| {
            let c = outputs_at(&source, place);
            format!("{} {} {} {} k 0 0 1 1 re f ", c[0], c[1], c[2], c[3])
        })
        .collect();
    let mut direct = doc("", content.as_bytes(), vec![]);
    run(&mut direct, &plan, &Limits::default()).expect("direct");
    let page = direct.page(1).expect("page").expect("page");
    let direct: Vec<f64> = operators(&direct, OpTarget::Page(&page))
        .expect("operators")
        .iter()
        .filter(|r| &r.name[..] == b"rg")
        .flat_map(|r| numbers(&r.operands))
        .collect();
    assert_eq!(direct.len(), 600);
    for (place, want) in places.iter().zip(direct.chunks(3)) {
        let what = format!("{size:?} at {place:?}");
        // 128 of 65,535, and the five decimals of the operands.
        close(&what, &outputs_at(&written, place), want, 0.001_97);
    }
}

/// One thread and four give the same bytes, the same report and the same refusal. Two inks that 8
/// nodes do not hold, over DeviceCMYK (workers convert) and over Lab (the calling thread alone), an
/// RGB image of 300 × 300, and a function that fails in some places only.
#[test]
fn threads_do_not_change_the_output() {
    let square = "/FunctionType 4 /Domain [0 1 0 1]";
    let tint =
        |range: &str, body: &str| stream(&format!("{square} /Range [{range}]"), body.as_bytes());
    let pixels: Vec<u8> = (0..300u32 * 300)
        .flat_map(|i| [i % 251, i / 300 % 241, i * 7 % 239].map(|v| v as u8))
        .collect();
    let make = |over: &str, function: Vec<u8>| {
        doc(
            &format!(
                "/Resources << /ColorSpace << /CS0 [/DeviceN [/A /B] {over} 5 0 R] >> /XObject << \
                 /Im 6 0 R >> >>"
            ),
            b"/CS0 cs 1 0.5 sc 0 0 8 8 re f /Im Do",
            vec![
                function,
                stream(
                    "/Type /XObject /Subtype /Image /Width 300 /Height 300 /BitsPerComponent 8 \
                     /ColorSpace [/ICCBased 7 0 R]",
                    &pixels,
                ),
                icc("ifpdf-color/src/group/WideGamutCompat-v4.icc", 3),
            ],
        )
    };
    let lab = "[/Lab << /WhitePoint [0.9642 1 0.8249] /Range [-100 100 -100 100] >>]";
    let cmyk = "0 1 0 1 0 1 0 1";
    let cases = [
        (
            "CMYK",
            "/DeviceCMYK",
            tint(cmyk, "{ dup mul exch dup mul 0.3 0 }"),
        ),
        (
            "Lab",
            lab,
            tint(
                "0 100 -100 100 -100 100",
                "{ dup mul 90 mul 100 exch sub exch dup mul 80 mul dup neg }",
            ),
        ),
        (
            "fault",
            "/DeviceCMYK",
            tint(
                cmyk,
                "{ dup 0.9 gt { pop pop pop } if dup mul exch dup mul 0.3 0 }",
            ),
        ),
    ];
    let mut plan = plan_for(Model::Rgb);
    plan.colors.as_mut().expect("colors").image_encode = Some(ifpdf_transform::ImageEncode::Flate);
    let run_on = |make: &dyn Fn() -> Document, threads: usize| {
        let mut limits = Limits::default();
        limits.threads = threads;
        let mut after = make();
        let result = run(&mut after, &plan, &limits)
            .map(|report| format!("{report}"))
            .map_err(|error| error.to_string());
        (result, saved(&after))
    };
    for (name, over, function) in cases {
        let make = || make(over, function.clone());
        let one = run_on(&make, 1);
        assert_eq!(one.0.is_err(), name == "fault", "{name}: {:?}", one.0);
        if let Ok(report) = &one.0 {
            assert!(!report.contains("functions=[8x8"), "{name}: {report}");
        }
        assert!(one == run_on(&make, 4), "{name}: {:?}", run_on(&make, 4).0);
    }
}

/// A `/Process` in DeviceCMYK is removed and the space is written as a DeviceN — over an alternate
/// that converts, and over the target's own one, whose alternate and function stay; a `/Process` in
/// the target's Device space stays; one in ICC = P gets the Device name. `/MixingHints` stay in
/// each.
///
/// The second row is a space whose numbers stay: it is not a reason to refuse a soft mask that
/// paints with it as the inherited colour, a form of no height that starts with `scn` in it, a
/// `/DefaultRGB` on another page beside a `/Colorants` entry over DeviceRGB.
#[test]
fn process_of_another_space_is_removed() {
    let cmyk = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>";
    let rgb = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [1 0.4 0] /N 1 >>";
    let hints = "/MixingHints << /Solidities << /Spot 0.5 >> >>";
    let names = |space: &str| match space {
        "/DeviceCMYK" => "[/Cyan /Magenta /Yellow /Black]",
        _ => "[/Red /Green /Blue]",
    };
    let name = |text: &str| Some(Object::Name(Name::new(text.as_bytes())));
    for (what, alternate, tint, process, written) in [
        ("converts", "/DeviceCMYK", cmyk, "/DeviceCMYK", None),
        ("own alternate", "/DeviceRGB", rgb, "/DeviceCMYK", None),
        (
            "own process",
            "/DeviceCMYK",
            cmyk,
            "/DeviceRGB",
            name("DeviceRGB"),
        ),
        (
            "ICC = P",
            "/DeviceCMYK",
            cmyk,
            "[/ICCBased 5 0 R]",
            name("DeviceRGB"),
        ),
    ] {
        let resources = |space: &str| format!("/Resources << /ColorSpace << {space} >> >>");
        let space = format!(
            "/CS0 [/DeviceN [/Spot] {alternate} 6 0 R << /Subtype /NChannel {hints} /Process << \
             /ColorSpace {process} /Components {} >> /Colorants << /Spot [/Separation /Spot \
             {alternate} 6 0 R] >> >>]",
            names(process)
        );
        let own = what == "own alternate";
        let (page, content) = if own {
            (
                format!(
                    "/Resources << /ColorSpace << {space} >> /ExtGState << /GS1 << /SMask << /S \
                     /Luminosity /G 7 0 R >> >> /GS0 << /SMask /None >> >> /XObject << /Fm0 8 0 R \
                     >> >>"
                ),
                "/CS0 cs 0.5 scn /GS1 gs 0 0 4 4 re f /GS0 gs /Fm0 Do 4 4 4 4 re f",
            )
        } else {
            (resources(&space), "/CS0 cs 0.5 scn 0 0 8 8 re f")
        };
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            format!(
                "<< /Type /Pages /Count {} /Kids [3 0 R{}] /MediaBox [0 0 8 8] >>",
                1 + usize::from(own),
                if own { " 10 0 R" } else { "" }
            )
            .into_bytes(),
            format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
            stream("", content.as_bytes()),
            icc("ifpdf-color/profiles/sRGB.icc", 3),
            tint.as_bytes().to_vec(),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency /CS \
                 /DeviceGray >>",
                b"0 0 4 4 re f",
            ),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 0]",
                b"0.7 scn 0 0 3 3 re f",
            ),
            b"null".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /Contents 11 0 R {} >>",
                resources(
                    "/DefaultRGB [/CalRGB << /WhitePoint [0.9505 1 1.089] /Gamma [2.2 2.2 2.2] >>]"
                )
            )
            .into_bytes(),
            stream("", b"0.2 0.4 0.6 rg 0 0 8 8 re f"),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        let make =
            || Document::open(Bytes::from(bytes.clone()), &OpenLimits::default()).expect("open");
        let mut after = make();
        run(&mut after, &plan_for(Model::Rgb), &Limits::default())
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let array = |doc: &Document| items_of(&entry(doc, b"CS0"));
        let (new, old) = (array(&after), array(&make()));
        assert_eq!(new[2], Object::Name(Name::new(&b"DeviceRGB"[..])), "{what}");
        assert_eq!(new[3] == old[3], own, "{what}");
        if own {
            assert_eq!(object(&after, 6), object(&make(), 6));
        }
        let of =
            |space: &[Object], key: &[u8]| space[4].as_dict().and_then(|d| d.get(key)).cloned();
        let process = of(&new, b"Process");
        let space = |p: Option<Object>| p.and_then(|p| p.as_dict()?.get(b"ColorSpace").cloned());
        assert_eq!(process.is_some(), written.is_some(), "{what}");
        assert_eq!(space(process), written, "{what}");
        let subtype = if written.is_some() {
            "NChannel"
        } else {
            "DeviceN"
        };
        assert_eq!(of(&new, b"Subtype"), name(subtype), "{what}");
        assert_eq!(of(&new, b"MixingHints"), of(&old, b"MixingHints"), "{what}");
        let mut left = Vec::new();
        space_names(&after, &Object::Array(new), &mut left);
        left.dedup();
        assert_eq!(left, ["DeviceRGB"], "{what}");
    }

    // At CMYK; an NChannel whose `/Process` in another CMYK profile names one of its components
    // gets a line.
    let two = "[/Cyan /Spot]";
    let ink = "<< /FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Length 11 >>\nstream\n\
               { 0 exch 0}\nendstream";
    for (what, names, alternate, tint, process, line) in [
        (
            "over DeviceCMYK",
            "[/Spot]",
            "/DeviceCMYK",
            cmyk,
            "/DeviceRGB",
            0,
        ),
        (
            "over DeviceRGB",
            "[/Spot]",
            "/DeviceRGB",
            rgb,
            "/DeviceRGB",
            0,
        ),
        ("ICC ≠ P", two, "/DeviceCMYK", ink, "[/ICCBased 5 0 R]", 1),
        (
            "ICC = P at CMYK",
            two,
            "/DeviceCMYK",
            ink,
            "[/ICCBased 7 0 R]",
            0,
        ),
    ] {
        let components = if process == "/DeviceRGB" {
            "[/Red /Green /Blue]"
        } else {
            "[/Cyan /Magenta /Yellow /Black]"
        };
        let numbers = if names == two { "0.5 0.5" } else { "0.5" };
        let make = || {
            doc(
                &format!(
                    "/Resources << /ColorSpace << /CS0 [/DeviceN {names} {alternate} 6 0 R << \
                     /Subtype /NChannel {hints} /Process << /ColorSpace {process} /Components \
                     {components} >> >>] >> >>"
                ),
                format!("/CS0 cs {numbers} scn 0 0 8 8 re f").as_bytes(),
                vec![
                    icc(
                        "ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC",
                        4,
                    ),
                    tint.as_bytes().to_vec(),
                    icc(P, 4),
                ],
            )
        };
        let mut after = make();
        let report =
            run(&mut after, &plan(), &Limits::default()).unwrap_or_else(|e| panic!("{what}: {e}"));
        let (new, old) = (
            items_of(&entry(&after, b"CS0")),
            items_of(&entry(&make(), b"CS0")),
        );
        assert_eq!(new[1], old[1], "{what}");
        assert_eq!(
            new[2],
            Object::Name(Name::new(&b"DeviceCMYK"[..])),
            "{what}"
        );
        assert_eq!(new[3] == old[3], alternate == "/DeviceCMYK", "{what}");
        let of = |key: &[u8]| new[4].as_dict().and_then(|d| d.get(key)).cloned();
        let stays = what.contains("= P");
        assert_eq!(of(b"Process").is_some(), stays, "{what}");
        let subtype = if stays { "NChannel" } else { "DeviceN" };
        assert_eq!(of(b"Subtype"), name(subtype), "{what}");
        assert!(of(b"MixingHints").is_some(), "{what}");
        let lines: Vec<_> = (report.warnings.iter())
            .filter(|warning| warning.code == code::GS_READING)
            .collect();
        assert_eq!(lines.len(), line, "{what}: {report}");
        for line in lines {
            assert!(line.message.contains("[/Cyan /Spot]"), "{}", line.message);
            assert!(
                line.message.contains("tint of /Cyan is"),
                "{}",
                line.message
            );
            assert_eq!(line.places, ["obj 3 0 /ColorSpace /CS0"]);
        }
    }
}

/// `override_embedded` at RGB with `sources.rgb` ≠ P. An Indexed table over an ICCBased of
/// three components holds the numbers that operands of the same base get: both go through the
/// link of `sources.rgb` to P. Catches the table copied under the name DeviceRGB.
#[test]
fn indexed_over_icc_overridden_at_rgb() {
    let mut plan = plan_for(Model::Rgb);
    let target = plan.colors.as_mut().expect("colors");
    target.destination = profile(WIDE);
    target.override_embedded = true;
    let mut after = doc(
        "/Resources << /ColorSpace << /CS0 [/Indexed [/ICCBased 5 0 R] 1 <000000336699>] /CS1 \
         [/ICCBased 5 0 R] >> >>",
        b"/CS0 cs 1 sc 0 0 4 4 re f /CS1 cs 0.2 0.4 0.6 scn 0 0 8 8 re f",
        vec![icc("ifpdf-color/profiles/sRGB.icc", 3)],
    );
    run(&mut after, &plan, &Limits::default()).expect("run");
    let want = numbers(&operands(&after, &["scn"]));
    let written = entry(&after, b"CS0");
    let items = items_of(&written);
    let Object::Str(table) = &items[3] else {
        panic!("{items:?}");
    };
    let got: Vec<f64> = table[3..].iter().map(|b| f64::from(*b) / 255.0).collect();
    close("table", &got, &want, 0.51 / 255.0);
    assert!(
        (want[0] - 0.2).abs() > 0.02,
        "the link changes the numbers: {want:?}"
    );
}

/// Identity (T3): an ICC alternate = P — `/DeviceCMYK`, the function is the old one (the same
/// reference, the object byte for byte). Non-interference (T2, T4): a DeviceGray and a DeviceCMYK
/// alternate without `/Default*` — the document is the old one.
#[test]
fn tint_identity_and_untouched() {
    let make = || {
        doc(
            "/Resources << /ColorSpace << /CS0 [/Separation /Spot [/ICCBased 5 0 R] 6 0 R] >> >>",
            b"/CS0 cs 0.4 sc 0 0 8 8 re f",
            vec![
                icc(P, 4),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0.1 0.9 0 0.2] /N 1 >>"
                    .to_vec(),
            ],
        )
    };
    let mut after = make();
    let report = run(&mut after, &plan(), &Limits::default()).expect("run");
    assert!(report.functions.is_empty(), "{report}");
    let Object::Array(items) = entry(&after, b"CS0") else {
        panic!("array");
    };
    assert_eq!(items[2], Object::Name(Name::new(&b"DeviceCMYK"[..])));
    assert_eq!(items[3], Object::Ref(ObjId { num: 6, r#gen: 0 }));
    assert_eq!(object(&after, 6), object(&make(), 6));
    assert!(not_cmyk(&after).is_empty());

    for alternate in [
        "/DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1 >>",
        "/DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0] /N 1 >>",
    ] {
        let page =
            format!("/Resources << /ColorSpace << /CS0 [/Separation /Spot {alternate}] >> >>");
        let make = || doc(&page, b"/CS0 cs 0.5 sc 0 0 8 8 re f", vec![]);
        let mut after = make();
        let report = run(&mut after, &plan(), &Limits::default()).expect("run");
        assert_eq!(report, Report::default(), "{alternate}");
        assert_eq!(saved(&after), saved(&make()), "{alternate}");
    }
}

/// Context: a form with Separation (an RGB alternate), called with different `ri`, —
/// `transform.context`; with the same — one function; a form without its own resources on two
/// pages with different `/DefaultRGB` — `transform.context`.
#[test]
fn tint_context() {
    let make = |content: &'static [u8]| {
        move || {
            doc(
                "/Resources << /XObject << /Fm0 5 0 R >> >>",
                content,
                vec![stream(
                    &format!(
                        "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Resources << /ColorSpace \
                         << /CS0 {SPOT_RGB} >> >>"
                    ),
                    b"/CS0 cs 1 sc 0 0 8 8 re f",
                )],
            )
        }
    };
    refused(
        "ri",
        &make(b"/Perceptual ri /Fm0 Do /RelativeColorimetric ri /Fm0 Do"),
        &Limits::default(),
        code::CONTEXT,
        "",
    );
    let mut same = make(b"/Perceptual ri /Fm0 Do /Perceptual ri /Fm0 Do")();
    let report = run(&mut same, &plan(), &Limits::default()).expect("run");
    assert_eq!(report.functions.values().sum::<usize>(), 1, "{report}");

    let two_pages = || {
        let objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 5 0 R /Resources \
               << /XObject << /Fm0 6 0 R >> /ColorSpace << /DefaultRGB [/ICCBased 7 0 R] \
               /CS0 8 0 R >> >> >>"
                .to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 5 0 R /Resources \
               << /XObject << /Fm0 6 0 R >> /ColorSpace << /CS0 8 0 R >> >> >>"
                .to_vec(),
            stream("", b"/Fm0 Do"),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8]",
                b"/CS0 cs 1 sc 0 0 8 8 re f",
            ),
            icc(WIDE, 3),
            SPOT_RGB.as_bytes().to_vec(),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    refused(
        "/DefaultRGB",
        &two_pages,
        &Limits::default(),
        code::CONTEXT,
        "",
    );
}

/// Overprint (§8.6.7: `OPM` — only with the current DeviceCMYK): a Separation with an RGB alternate
/// under `OP` + `OPM 1`, a zero K from the alternate's conversion; the plates are equal.
#[test]
fn tint_overprint_mode() {
    let make = || {
        doc(
            "/Resources << /ColorSpace << /CS0 [/Separation /Spot /DeviceRGB << /FunctionType 2 \
             /Domain [0 1] /C0 [1 1 1] /C1 [1 0 0] /N 1 >>] >> /ExtGState << /GS0 << /OP true \
             /op true /OPM 1 >> >> >>",
            b"0 0 0 1 k 0 0 8 8 re f /GS0 gs /CS0 cs 1 sc 0 0 8 8 re f",
            vec![],
        )
    };
    converted("Separation OPM", &make, &[ifpdf_render::Bits::Eight]);
}

/// Refusals: an image, `BI`, a shading with a composite space (now
/// they convert: only the space changes, plates ±1); an object shared with a mask; a stream without
/// calls; n > 20 — `transform.not_ready` with a place, the document is the old one. `Model::Gray`
/// is not in the basis.
#[test]
fn tint_refusals() {
    type Case = (
        &'static str,
        String,
        &'static [u8],
        Vec<Vec<u8>>,
        &'static str,
    );
    let cases: Vec<Case> = vec![
        (
            "изображение",
            "/XObject << /Im0 5 0 R >>".into(),
            b"/Im0 Do",
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace {SPOT_RGB} \
                     /BitsPerComponent 8"
                ),
                b"\x80",
            )],
            "image",
        ),
        (
            "BI",
            format!("/ColorSpace << /CS0 {SPOT_RGB} >>"),
            b"BI /W 1 /H 1 /CS /CS0 /BPC 8 ID \x80\nEI",
            vec![],
            "image",
        ),
        (
            "шейдинг",
            format!(
                "/Shading << /Sh0 << /ShadingType 2 /ColorSpace {SPOT_RGB} /Coords [0 0 1 0] \
                 /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>"
            ),
            b"/Sh0 sh",
            vec![],
            "shading",
        ),
        (
            "узор типа 2",
            format!(
                "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace \
                 {SPOT_RGB} /Coords [0 0 1 0] /Function << /FunctionType 2 /Domain [0 1] \
                 /C0 [0] /C1 [1] /N 1 >> >> >> >>"
            ),
            b"/Pattern cs /P0 scn 0 0 8 8 re f",
            vec![],
            "shading",
        ),
        (
            "изображение Indexed",
            "/XObject << /Im0 5 0 R >>".into(),
            b"/Im0 Do",
            vec![stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace [/Indexed \
                 /DeviceRGB 0 <FF8000>] /BitsPerComponent 8",
                b"\x00",
            )],
            "image",
        ),
        (
            "поток без вызовов",
            "/Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 1 1] /F 4 /AP << /D << /On 5 0 R >> >> >>]"
                .into(),
            b"0 0 0 1 k 0 0 8 8 re f",
            vec![stream(
                &format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Resources << /ColorSpace \
                     << /CS0 {SPOT_RGB} >> >>"
                ),
                b"/CS0 cs 1 sc 0 0 8 8 re f",
            )],
            "",
        ),
        (
            "n = 21",
            format!("/ColorSpace << /CS0 {} >>", device_n(21)),
            b"/CS0 cs 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 sc 0 0 8 8 re f",
            vec![tint_fn(21)],
            "DeviceN with more than 20 components",
        ),
    ];
    for (name, resources, content, rest, kind) in cases {
        let page = match resources.starts_with("/Annots") {
            true => resources,
            false => format!("/Resources << {resources} >>"),
        };
        let make = || doc(&page, content, rest.clone());
        if matches!(name, "шейдинг" | "узор типа 2") {
            // A Separation shading written in a resource entry changes only its space;
            // plates ±1.
            let report = converted(name, &make, &[ifpdf_render::Bits::Eight]);
            assert_eq!(
                (report.shadings, report.shading_spaces),
                (0, 1),
                "{name}: {report}"
            );
            continue;
        }
        if matches!(name, "изображение" | "изображение Indexed" | "BI") {
            // A Separation or Indexed image changes only its space, the data stays byte for
            // byte; plates ±1. Inline (step 1.2): the resource follows, the content stream
            // stays byte for byte.
            let report = converted(name, &make, &[ifpdf_render::Bits::Eight]);
            assert_eq!(
                (report.images, report.image_spaces),
                (0, 1),
                "{name}: {report}"
            );
            let mut after = make();
            run(&mut after, &plan(), &Limits::default()).expect(name);
            let num = if name == "BI" { 4 } else { 5 };
            let data = |d: &Document| {
                let id = ObjId { num, r#gen: 0 };
                let value = d.value(id).expect("value").expect("object");
                value.stream().expect("stream").data.to_vec()
            };
            assert_eq!(data(&after), data(&make()), "{name}");
            continue;
        }
        if name == "поток без вызовов" {
            // No print shows it: it stops no run and is converted (D2).
            let mut after = make();
            let report = run(&mut after, &plan(), &Limits::default()).expect(name);
            let form = |doc: &Document| {
                let form = doc.get(ObjId { num: 5, r#gen: 0 }).expect("get");
                format!("{:?}", form.expect("form").body)
            };
            assert_ne!(form(&after), form(&make()), "{name}");
            assert_eq!(report.uncalled_kept, 0, "{name}: {report}");
            continue;
        }
        refused(name, &make, &Limits::default(), code::NOT_READY, kind);
    }
}

/// n = 7: no sizes under 2²⁰ nodes hold the bound — `transform.sampled` with a place; n = 20 (2²⁰
/// nodes) under a small `Limits::work` and a function under a small `Limits::memory` — `pdf.limit` before the write (item 8).
#[test]
fn tint_sampled_and_limits() {
    let make = || {
        doc(
            &format!("/Resources << /ColorSpace << /CS0 {} >> >>", device_n(7)),
            b"/CS0 cs 0.1 0.2 0.3 0.4 0.5 0.6 0.7 sc 0 0 8 8 re f",
            vec![tint_fn(7)],
        )
    };
    let mut after = make();
    let report = run(&mut after, &plan(), &Limits::default()).expect("run");
    let sizes: Vec<_> = report.functions.keys().collect();
    assert!(matches!(&sizes[..], [size] if size.len() == 7), "{report}");
    let warning = report
        .warnings
        .iter()
        .find(|w| w.code == code::SAMPLED)
        .unwrap_or_else(|| panic!("{report}"));
    assert!(!warning.places.is_empty(), "{report}");

    let n20 = || {
        let zeros = "0 ".repeat(20);
        doc(
            &format!("/Resources << /ColorSpace << /CS0 {} >> >>", device_n(20)),
            format!("/CS0 cs {zeros}sc 0 0 8 8 re f").as_bytes(),
            vec![tint_fn(20)],
        )
    };
    let mut small = Limits::default();
    small.work = 100_000;
    refused("n = 20, work", &n20, &small, code::LIMIT, "");
    let spot = || {
        doc(
            &format!("/Resources << /ColorSpace << /CS0 {SPOT_RGB} >> >>"),
            b"/CS0 cs 1 sc 0 0 8 8 re f",
            vec![],
        )
    };
    let mut small = Limits::default();
    small.memory = 1_000;
    refused("memory", &spot, &small, code::LIMIT, "");
}

/// `Limits::memory` — during the pass: 200 DeviceN n = 2 with a function that no sizes hold (a
/// sample near the ceiling of 2²⁰ nodes — up to 8 MiB), at a memory limit of 16 MiB stop by the
/// memory limit earlier than by the work limit of ten functions.
#[test]
fn tint_memory_in_pass() {
    let make = || {
        let mut resources = String::from("/Resources << /ColorSpace <<");
        let mut content = String::new();
        let mut rest = Vec::new();
        for i in 0..200 {
            resources.push_str(&format!(
                " /D{i} [/DeviceN [/A /B] /DeviceRGB {} 0 R]",
                5 + i
            ));
            content.push_str(&format!("/D{i} cs 0.5 0.7 sc 0 0 1 1 re f "));
            rest.push(stream(
                "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
                format!("{{ add {} mul sin 1 add 0.5 mul dup dup }}", 77_777 + i).as_bytes(),
            ));
        }
        resources.push_str(" >> >>");
        doc(&resources, content.as_bytes(), rest)
    };
    // The colours of one function at most: 48 lines of 385 for each input, 4,096 points, and the
    // three grids of the ceiling.
    let per: u64 = 2 * 48 * 385 + 4096 + (3 << 20);
    let mut limits = Limits::default();
    limits.memory = 16 << 20;
    limits.work = per * 10;
    refused("память по ходу", &make, &limits, code::LIMIT, "memory");
}

/// A `/Colorants` entry with a non-convertible alternate (DeviceGray) and the same function as for
/// a Separation with an ICC gray alternate stays as it is (T4); the Separation is converted.
///
#[test]
fn colorants_keep_untranslated_alternate() {
    let page = "/Resources << /ColorSpace << /CS0 [/DeviceN [/Spot] /DeviceRGB << /FunctionType 2 \
                /Domain [0 1] /C0 [1 1 1] /C1 [0 0 0] /N 1 >> << /Subtype /NChannel /Colorants \
                << /Spot [/Separation /Spot /DeviceGray 6 0 R] >> >>] /CS1 [/Separation /Spot \
                [/ICCBased 5 0 R] 6 0 R] >> >>";
    let make = || {
        doc(
            page,
            b"/CS0 cs 1 sc 0 0 4 4 re f /CS1 cs 0.5 sc 4 4 4 4 re f",
            vec![
                icc("ifpdf-color/profiles/sGrey-v4.icc", 1),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.3] /N 1 >>".to_vec(),
            ],
        )
    };
    let colorant = |d: &Document| {
        let Object::Array(items) = entry(d, b"CS0") else {
            panic!("CS0");
        };
        items[4]
            .as_dict()
            .and_then(|d| d.get(b"Colorants"))
            .and_then(Object::as_dict)
            .and_then(|d| d.get(b"Spot"))
            .cloned()
    };
    let mut after = make();
    run(&mut after, &plan(), &Limits::default()).expect("run");
    assert_ne!(
        entry(&after, b"CS1"),
        entry(&make(), b"CS1"),
        "CS1 is converted"
    );
    assert_eq!(colorant(&after), colorant(&make()));
}

/// Bombs: 10⁴ Separation with one function — indirect and direct — one new function; 40
/// DeviceN n = 2 after conversion are rendered at the default `ifpdf_color::Limits`.
///
///
/// Count: 1 000 Separation, not 10⁴. 'One new function' holds at any count, so a missing
/// reuse fails at 1 000 as at 10⁴; a reuse by a quadratic search over the spaces seen stays
/// visible at 1 000 (5 · 10⁵ comparisons per form).
#[test]
fn tint_bombs() {
    for function in [
        "6 0 R",
        "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>",
    ] {
        let n = 1_000;
        let mut resources = String::from("/Resources << /ColorSpace <<");
        let mut content = String::new();
        for i in 0..n {
            resources.push_str(&format!(" /C{i} [/Separation /S{i} /DeviceRGB {function}]"));
            content.push_str(&format!("/C{i} cs 1 sc "));
        }
        resources.push_str(" >> >>");
        content.push_str("0 0 8 8 re f");
        let mut d = doc(
            &resources,
            content.as_bytes(),
            vec![
                b"null".to_vec(),
                b"<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0.5 1] /N 1 >>".to_vec(),
            ],
        );
        let report = run(&mut d, &plan(), &Limits::default()).expect("1 000 Separation");
        assert_eq!(
            report.functions.values().sum::<usize>(),
            1,
            "{function}: {report}"
        );
    }

    let mut resources = String::from("/Resources << /ColorSpace <<");
    let mut content = String::new();
    let mut rest = Vec::new();
    for i in 0..40 {
        // The colourant names are shared: the render's colourant limit (64) is not what the test is
        // about.
        resources.push_str(&format!(
            " /D{i} [/DeviceN [/A /B] /DeviceRGB {} 0 R]",
            5 + i
        ));
        content.push_str(&format!(
            "/D{i} cs 0.5 0.7 sc {} {} 1 1 re f ",
            i % 8,
            i / 8
        ));
        rest.push(stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1]",
            format!(
                "{{ exch {:.4} mul exch 2 copy add 0.5 mul }}",
                f64::from(i + 1) / 41.0
            )
            .as_bytes(),
        ));
    }
    resources.push_str(" >> >>");
    let mut d = doc(&resources, content.as_bytes(), rest);
    let report = run(&mut d, &plan(), &Limits::default()).expect("40 DeviceN");
    println!("40 DeviceN n = 2: m {:?}", report.functions);
    assert_eq!(report.functions.values().sum::<usize>(), 40, "{report}");
    let planes = plates(&d, &plan(), ifpdf_render::Bits::Eight);
    // CMYK and the colourants A, B by their own plates.
    assert_eq!(planes.len(), 6);
}

/// A document for determinism: Separation, DeviceN n = 2, Indexed over Separation.
fn p1b_outcome() -> String {
    let mut d = doc(
        &format!(
            "/Resources << /ColorSpace << /CS0 {SPOT_RGB} /CS1 {} /CS2 [/Indexed {SPOT_RGB} 1 \
             <30E0>] >> >>",
            device_n(2)
        ),
        b"/CS0 cs 0.3 sc 0 0 2 8 re f /CS1 cs 0.2 0.9 sc 2 0 2 8 re f /CS2 cs 1 sc 4 0 4 8 re f",
        vec![tint_fn(2)],
    );
    let report = run(&mut d, &plan(), &Limits::default()).expect("run");
    let bytes = saved(&d);
    let fnv = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{report}\nbytes {} {fnv:016x}", bytes.len())
}

#[test]
fn p1b_deterministic_child() {
    if std::env::var_os("S152_P1B_CHILD").is_some() {
        println!("ИТОГ<<{}>>ИТОГ", p1b_outcome());
    }
}

/// The same input and plan — the same bytes and `Report` in two processes (principle 5).
#[test]
fn p1b_deterministic_in_two_processes() {
    let exe = std::env::current_exe().expect("test");
    let out = std::process::Command::new(exe)
        .args([
            "p1b_deterministic_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("S152_P1B_CHILD", "1")
        .output()
        .expect("the second process");
    let text = String::from_utf8_lossy(&out.stdout);
    let theirs = text
        .split("ИТОГ<<")
        .nth(1)
        .and_then(|t| t.split(">>ИТОГ").next())
        .expect("the result of the second process");
    assert_eq!(theirs, p1b_outcome());
}

/// What `value` holds, with the references followed.
fn deep(doc: &Document, value: &Object) -> String {
    match value {
        Object::Ref(id) => match &doc.get(*id).expect("get").expect("object").body {
            Body::Object(object) => deep(doc, object),
            Body::Stream(stream) => {
                format!(
                    "{} {:?}",
                    deep(doc, &Object::Dict(stream.dict.clone())),
                    &stream.data[..]
                )
            }
        },
        Object::Array(items) => items.iter().map(|v| deep(doc, v) + " ").collect(),
        Object::Dict(dict) => (dict.iter())
            .map(|(key, v)| format!("{key:?} {} ", deep(doc, v)))
            .collect(),
        other => format!("{other:?}"),
    }
}

/// A font written in the `/Font` of a page has resources of its own; what they name as the page
/// does is another thing. The page and the glyph look as before, and each dictionary gets what it
/// gets in the same file with the font in an object of its own.
#[test]
fn resources_of_a_font_written_in_the_page() {
    let shading = |color: &str, end: &str| {
        format!(
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 8 0] /Extend [true true] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [{color}] /C1 [{end}] /N 1 >> >>"
        )
    };
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 8 8] /FontMatrix [1 0 0 1 0 0] \
         /FirstChar 97 /LastChar 97 /Widths [8] /Encoding << /Differences [97 /a] >> \
         /CharProcs << /a 7 0 R >> /Resources << /ColorSpace << /C [/ICCBased 6 0 R] >> \
         /Shading << /S {} >> >> >>",
        shading("0 0 1", "0 0.2 1")
    );
    let make = |direct: bool| {
        let named = if direct { font.as_str() } else { "8 0 R" };
        doc(
            &format!(
                "/Resources << /ColorSpace << /C [/ICCBased 5 0 R] >> /Shading << /S {} >> \
                 /Font << /T {named} >> >>",
                shading("1 0 0", "1 0.2 0")
            ),
            b"/C cs 1 0 0 sc 0 0 4 2 re f q 0 2 4 2 re W n /S sh Q \
              BT /T 1 Tf 1 0 0 1 0 4 Tm (a) Tj ET",
            vec![
                icc("ifpdf-color/profiles/sRGB.icc", 3),
                icc(WIDE, 3),
                stream(
                    "",
                    b"8 0 d0 /C cs 1 0 0 sc 0 0 4 2 re f q 0 2 4 2 re W n /S sh Q",
                ),
                font.clone().into_bytes(),
            ],
        )
    };
    let after = [false, true].map(|direct| {
        converted(
            &format!("direct {direct}"),
            &|| make(direct),
            &[ifpdf_render::Bits::Eight],
        );
        let mut doc = make(direct);
        run(&mut doc, &plan(), &Limits::default()).expect("run");
        let at = |object: &Object, path: &[&str]| {
            path.iter().fold(object.clone(), |object, key| {
                let object = resolve(&doc, &object).expect("resolve").expect("object");
                object
                    .as_dict()
                    .and_then(|d| d.get(key.as_bytes()))
                    .expect(key)
                    .clone()
            })
        };
        let page = at(&object(&doc, 3), &["Resources"]);
        let font = at(&page, &["Font", "T", "Resources"]);
        [&page, &font].map(|dict| {
            [["ColorSpace", "C"], ["Shading", "S"]].map(|path| deep(&doc, &at(dict, &path)))
        })
    });
    let [apart, direct] = after;
    assert_eq!(direct, apart);
    assert_ne!(direct[0], direct[1]);
}

/// `9 /I cs` selects `/I`, as the interpreter reads it, for the conversion and for the spot colour
/// step.
#[test]
fn a_space_after_an_operand_too_many() {
    let of = |space: &str, content: &str, inks: bool, more: &str| {
        let mut plan = plan();
        if inks {
            plan.inks = Some(ifpdf_inks::Convert {
                inks: vec!["*".to_string()],
                ..Default::default()
            });
        }
        let mut doc = doc(
            &format!("/Resources << /ColorSpace << /I {space} >> >>"),
            format!("{more}{content} 0 0 8 8 re f").as_bytes(),
            vec![icc("ifpdf-color/profiles/sRGB.icc", 3)],
        );
        run(&mut doc, &plan, &Limits::default()).expect("run");
        plates(&doc, &plan, ifpdf_render::Bits::Eight)
    };
    for (space, content, inks) in [
        ("[/ICCBased 5 0 R]", "/I cs 1 0 0 sc", false),
        (SPOT_RGB, "/I cs 1 scn", true),
    ] {
        let [with, without] = ["9 ", ""].map(|more| of(space, content, inks, more));
        assert!(with == without, "{content}");
    }
}
