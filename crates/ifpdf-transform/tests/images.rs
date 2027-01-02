//! Images in translatable spaces: plates ±1 against the source render with `Flate`,
//! `/Decode` folded, 1–16 bits, `/Intent`, Gray and RGB targets, masks untouched,
//! refusals and bombs; step 1.2: inline images.
//!

use std::sync::Arc;

use ifpdf_color::quant::unit;
use ifpdf_content::edit::{OpTarget, operators};
use ifpdf_model::filter::Work;
use ifpdf_model::{Bytes, Dict, Document, Limits as OpenLimits, ObjId, Object, SaveOptions};
use ifpdf_transform::{ColorTarget, ImageEncode, Limits, Model, Plan, Report, Sources, code, run};

//
#[allow(dead_code)]
#[path = "common/delta_e.rs"]
mod delta_e;

fn profile(rel: &str) -> Arc<[u8]> {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .into()
}

const P: &str = "ifpdf-color/profiles/ISOcoated_v2_bas.ICC";
const GREY: &str = "ifpdf-color/profiles/sGrey-v4.icc";
const SRGB: &str = "ifpdf-color/profiles/sRGB.icc";
const WIDE: &str = "ifpdf-color/src/group/WideGamutCompat-v4.icc";

/// Plan of `model` with `Flate` (CMYK on P; Gray on sGrey; RGB on sRGB).
fn plan_for(model: Model) -> Plan {
    let sources = Sources::new(profile(GREY), profile(SRGB), profile(P));
    let destination = match model {
        Model::Gray => GREY,
        Model::Rgb => SRGB,
        _ => P,
    };
    let mut target = ColorTarget::new(profile(destination), sources);
    target.model = model;
    target.image_encode = Some(ImageEncode::Flate);
    let mut plan = Plan::default();
    plan.colors = Some(target);
    plan
}

fn plan() -> Plan {
    plan_for(Model::Cmyk)
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    [
        format!("<< /Length {} {dict} >>\nstream\n", data.len()).as_bytes(),
        data,
        b"\nendstream",
    ]
    .concat()
}

/// Objects 1…: catalog, pages, page (`resources`), content, then `rest` from 5.
fn doc(resources: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents 4 0 R /Resources << \
             {resources} >> >>"
        )
        .into_bytes(),
        stream("", content),
    ];
    objects.extend(rest);
    let bytes = ifpdf_cos::testing::document(&objects);
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// One image `5 0 R` as `/Im0` over the page.
fn one(dict: &str, data: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![stream(
        &format!("/Type /XObject /Subtype /Image {dict}"),
        data,
    )];
    objects.extend(rest);
    doc(
        "/XObject << /Im0 5 0 R >>",
        b"q 8 0 0 8 0 0 cm /Im0 Do Q",
        objects,
    )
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

/// Dictionary and decoded data of stream `num`.
fn image(doc: &Document, num: u32) -> (Dict, Vec<u8>) {
    let value = doc
        .value(ObjId { num, r#gen: 0 })
        .expect("value")
        .expect("object");
    let stream = value.stream().expect("stream");
    let mut out = Vec::new();
    let mut work = Work::new(1 << 30);
    doc.decode(stream, 1 << 30, &mut work, |b| out.extend_from_slice(b))
        .expect("decode");
    (stream.dict.clone(), out)
}

/// Plates of page 1 rendered on P with the plan's sources.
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

/// `run` of `plan`: plates ±1 against the source render at 8 bits; two runs give the same
/// bytes (principle 5).
fn converted(name: &str, make: &dyn Fn() -> Document, plan: &Plan) -> (Report, Document) {
    let mut after = make();
    let report =
        run(&mut after, plan, &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
    // Design 'Principle' (a): ±1 at 8 bits.
    for bits in [ifpdf_render::Bits::Eight] {
        let a = plates(&make(), plan, bits);
        let b = plates(&after, plan, bits);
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
    let mut again = make();
    run(&mut again, plan, &Limits::default()).expect(name);
    assert_eq!(saved(&again), saved(&after), "{name}: two runs");
    (report, reopened(&after))
}

fn name(dict: &Dict, key: &[u8]) -> Option<Vec<u8>> {
    dict.get(key).and_then(Object::as_name).map(<[u8]>::to_vec)
}

/// DeviceRGB at 1, 2, 4, 8, 16 bits, `/Decode [1 0 …]`, Lab and ICCBased RGB ≠ sources:
/// data converted, `/ColorSpace /DeviceCMYK`, no `/Decode`, Flate, 16 bits only from 16.
#[test]
fn converted_plates() {
    let lab = "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-128 127 -128 127] >>]";
    let cases: Vec<(&str, String, Vec<u8>)> = vec![
        (
            "RGB 8",
            "/Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB".into(),
            vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 30, 140, 200],
        ),
        (
            "RGB 16",
            "/Width 2 /Height 1 /BitsPerComponent 16 /ColorSpace /DeviceRGB".into(),
            vec![
                0xff, 0xff, 0, 0, 0x80, 0, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc,
            ],
        ),
        (
            "RGB 1",
            "/Width 8 /Height 1 /BitsPerComponent 1 /ColorSpace /DeviceRGB".into(),
            vec![0b1011_0010, 0b0101_1100, 0b1110_0011],
        ),
        (
            "RGB 2",
            "/Width 4 /Height 1 /BitsPerComponent 2 /ColorSpace /DeviceRGB".into(),
            vec![0b1101_0011, 0b0110_1001, 0b1000_0111],
        ),
        (
            "RGB 4",
            "/Width 2 /Height 1 /BitsPerComponent 4 /ColorSpace /DeviceRGB".into(),
            vec![0xf3, 0x9a, 0x05],
        ),
        (
            "Decode",
            "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB \
             /Decode [1 0 1 0 1 0]"
                .into(),
            vec![255, 0, 0, 30, 140, 200],
        ),
        (
            "Lab",
            format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace {lab}"),
            vec![128, 128, 128, 200, 30, 220],
        ),
        (
            "ICC",
            "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace [/ICCBased 6 0 R]".into(),
            vec![250, 20, 10, 40, 220, 90],
        ),
    ];
    let plan = plan();
    for (label, dict, data) in &cases {
        let rest = if *label == "ICC" {
            vec![stream("/N 3", &profile(WIDE))]
        } else {
            vec![]
        };
        let make = || one(dict, data, rest.clone());
        let (report, after) = converted(label, &make, &plan);
        assert_eq!(
            (report.images, report.image_spaces),
            (1, 0),
            "{label}: {report}"
        );
        let (dict, _) = image(&after, 5);
        assert_eq!(
            name(&dict, b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..]),
            "{label}"
        );
        assert!(dict.get(b"Decode").is_none(), "{label}");
        assert_eq!(
            name(&dict, b"Filter").as_deref(),
            Some(&b"FlateDecode"[..]),
            "{label}"
        );
        let bits = if *label == "RGB 16" { 16 } else { 8 };
        assert_eq!(
            dict.get(b"BitsPerComponent").and_then(Object::as_int),
            Some(bits),
            "{label}"
        );
    }
}

/// T7: the image's `/Intent` decides, not the current intent; the same intent set by `ri`
/// gives the same data, another intent other data.
#[test]
fn image_intent() {
    let data = [0u8, 0, 255, 0, 255, 0, 255, 0, 255];
    let make = |intent: &str, ri: &str| {
        let dict =
            format!("/Width 3 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB {intent}");
        let content = format!("q {ri} 8 0 0 8 0 0 cm /Im0 Do Q");
        doc(
            "/XObject << /Im0 5 0 R >>",
            content.as_bytes(),
            vec![stream(
                &format!("/Type /XObject /Subtype /Image {dict}"),
                &data,
            )],
        )
    };
    let out = |d: Document| {
        let mut d = d;
        run(&mut d, &plan(), &Limits::default()).expect("run");
        image(&reopened(&d), 5).1
    };
    let own = out(make("/Intent /Saturation", "/RelativeColorimetric ri"));
    let by_ri = out(make("", "/Saturation ri"));
    let relative = out(make("", ""));
    assert_eq!(own, by_ri);
    assert_ne!(own, relative);
}

/// Gray and RGB targets: a 16-bit image sample reads as the group value the vector path
/// writes for the same colour (`g`, `rg` operands).
#[test]
fn gray_and_rgb_targets() {
    let full = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|s| s.to_be_bytes()).collect() };
    type Case = (
        Model,
        &'static str,
        Vec<u8>,
        &'static str,
        &'static [u8],
        usize,
    );
    let cases: Vec<Case> = vec![
        (
            Model::Gray,
            "/DeviceRGB",
            full(&[65535, 0, 0, 0, 65535, 0, 0, 0, 65535]),
            "g",
            b"1 0 0 rg 0 0 1 1 re f 0 1 0 rg 0 0 1 1 re f 0 0 1 rg 0 0 1 1 re f",
            1,
        ),
        (
            Model::Rgb,
            "/DeviceCMYK",
            full(&[65535, 0, 0, 0, 0, 65535, 0, 0, 0, 0, 65535, 0]),
            "rg",
            b"1 0 0 0 k 0 0 1 1 re f 0 1 0 0 k 0 0 1 1 re f 0 0 1 0 k 0 0 1 1 re f",
            3,
        ),
    ];
    for (model, space, data, op, vector, n) in cases {
        let dict = format!(
            "/Type /XObject /Subtype /Image /Width 3 /Height 1 /BitsPerComponent 16 \
             /ColorSpace {space}"
        );
        let content = [vector, b" q 8 0 0 8 0 0 cm /Im0 Do Q"].concat();
        let mut d = doc(
            "/XObject << /Im0 5 0 R >>",
            &content,
            vec![stream(&dict, &data)],
        );
        run(&mut d, &plan_for(model), &Limits::default()).expect("run");
        let d = reopened(&d);
        let (dict, samples) = image(&d, 5);
        let device = if model == Model::Gray {
            "DeviceGray"
        } else {
            "DeviceRGB"
        };
        assert_eq!(
            name(&dict, b"ColorSpace").as_deref(),
            Some(device.as_bytes())
        );
        assert_eq!(
            dict.get(b"BitsPerComponent").and_then(Object::as_int),
            Some(16)
        );
        let from_image: Vec<u16> = samples
            .chunks(2)
            .map(|b| unit((f64::from(u16::from_be_bytes([b[0], b[1]])) / 65535.0) as f32))
            .collect();
        let page = d.page(1).expect("page").expect("page");
        let from_vector: Vec<u16> = operators(&d, OpTarget::Page(&page))
            .expect("operators")
            .iter()
            .filter(|r| r.name == op.as_bytes())
            .flat_map(|r| r.operands.clone())
            .map(|o| match o {
                Object::Int(i) => unit(i as f32),
                Object::Real(r) => unit(r.value() as f32),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(from_vector.len(), 3 * n, "{model:?}");
        assert_eq!(from_image, from_vector, "{model:?}");
    }
}

/// `/SMask` and its bytes stay; the image converts.
#[test]
fn soft_mask_untouched() {
    let make = || {
        one(
            "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 6 0 R",
            &[255, 0, 0, 0, 0, 255],
            vec![stream(
                "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                 /ColorSpace /DeviceGray",
                &[255, 128],
            )],
        )
    };
    let (report, after) = converted("SMask", &make, &plan());
    assert_eq!(report.images, 1);
    let before = make();
    assert_eq!(image(&after, 6), image(&before, 6));
    let (dict, _) = image(&after, 5);
    assert_eq!(
        dict.get(b"SMask"),
        Some(&Object::Ref(ObjId { num: 6, r#gen: 0 }))
    );
}

/// Refusals: `run` fails with `code` naming `kind`, the document bytes unchanged.
fn refused(label: &str, mut d: Document, plan: &Plan, code: &str, kind: &str) {
    let before = saved(&d);
    let error = run(&mut d, plan, &Limits::default()).expect_err(label);
    assert_eq!(error.code, code, "{label}: {error}");
    assert!(error.message.contains(kind), "{label}: {error}");
    assert_eq!(saved(&d), before, "{label}");
}

/// An unfiltered DeviceRGB 2 × 1 image of 5 bytes, LF before `endstream`; the render completes it
/// with that LF (rule T, drawn as gs), the conversion still refuses it rather than re-encode the
/// LF into the written file as a sample. Catches the image-site `drawn` check missing.
///
#[test]
fn s196_short_image_completed_before_endstream_is_refused() {
    refused(
        "5 of 6 bytes, LF before endstream",
        one(
            "/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
            &[1, 2, 3, 4, 5],
            vec![],
        ),
        &plan(),
        code::NOT_READY,
        "image data shorter than its size",
    );
}

/// What a decoder repairs reaches the user. A DCT scan cut inside is written as gs draws it, with
/// one line at the image; the whole one has none. A CCITT row that `/DamagedRowsBeforeError` lets a
/// reader repair is refused by name.
#[test]
fn notes_of_a_decoder() {
    let path = format!(
        "{}/../ifpdf-render/tests/fixtures/dct_rgb_restart_444.jpg",
        env!("CARGO_MANIFEST_DIR")
    );
    let jpg = std::fs::read(path).expect("fixture");
    let frame = jpg
        .windows(2)
        .position(|w| w == [0xff, 0xc0])
        .expect("SOF0");
    let size = |at: usize| u16::from_be_bytes([jpg[frame + at], jpg[frame + at + 1]]);
    let dict = format!(
        "/Width {} /Height {} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode",
        size(7),
        size(5)
    );
    let cut = &jpg[..jpg.len() * 6 / 10];
    for (label, data, lines) in [("whole", &jpg[..], 0), ("cut", cut, 1)] {
        let (report, _) = converted(label, &|| one(&dict, data, vec![]), &plan());
        let repairs = report.warnings.iter().filter(|w| w.code == code::GS_REPAIR);
        assert_eq!(repairs.count(), lines, "{label}: {report}");
        assert_eq!(report.warnings.is_empty(), lines == 0, "{label}: {report}");
        for line in &report.warnings {
            assert_eq!(line.places, ["obj 5 0"], "{label}: {report}");
        }
    }
    let path = format!(
        "{}/../ifpdf-image/tests/fixtures/M6.damaged3.ccitt",
        env!("CARGO_MANIFEST_DIR")
    );
    refused(
        "damaged row",
        one(
            "/Width 32 /Height 8 /BitsPerComponent 1 /ColorSpace [/CalGray << /WhitePoint \
             [0.9505 1 1.089] >>] /Filter /CCITTFaxDecode /DecodeParms << /K 0 /EndOfLine true \
             /DamagedRowsBeforeError 3 /Columns 32 >>",
            &std::fs::read(path).expect("fixture"),
            vec![],
        ),
        &plan(),
        code::NOT_READY,
        "CCITT: damaged row with /DamagedRowsBeforeError",
    );
}

/// T5, rule I: an unfiltered RGB inline image of W·H = 12 bytes whose first `EI` comes after 3;
/// the render reads `abc EI defgh` as its data (rule I), the conversion refuses rather than
/// re-encode those bytes, operator bytes included, as samples. Catches the `Image::past_ei` check
/// missing, or its message calling the data short (they can be longer than W·H).
///
#[test]
fn s196_inline_read_past_ei_is_refused() {
    refused(
        "inline read past EI",
        doc(
            "",
            b"q 10 0 0 10 0 0 cm BI /W 2 /H 2 /CS /RGB /BPC 8 ID abc EI defgh Q 0 0 1 rg 20 0 4 4 re f",
            vec![],
        ),
        &plan(),
        code::NOT_READY,
        "inline image without a filter: its data are not W·H bytes before EI",
    );
}

/// The data of an inline image end one part of `/Contents` and its `EI` starts the next (Table 31).
/// To convert it is to replace a span of two streams: refused; an image the plan leaves as it is
/// goes through. Catches both offsets stored as places of the stream of `BI`, and a valid page
/// refused though nothing in it changes.
#[test]
fn inline_in_two_parts_is_refused_only_when_converted() {
    let two = |space: &str, data: &[u8]| {
        let head = format!("q 8 0 0 8 0 0 cm BI /W 2 /H 1 /CS {space} /BPC 8 ID ");
        let objects = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] /Contents [4 0 R 5 0 R] >>".to_vec(),
            stream("", &[head.as_bytes(), data].concat()),
            stream("", b"EI Q"),
        ];
        let bytes = ifpdf_cos::testing::document(&objects);
        Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
    };
    refused(
        "converted",
        two("/RGB", &[1, 2, 3, 4, 5, 6]),
        &plan(),
        code::NOT_READY,
        "inline image lies in two parts of /Contents",
    );
    run(&mut two("/G", &[1, 2]), &plan(), &Limits::default()).expect("left as it is");
}

#[test]
fn refusals() {
    let rgb = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB";
    let mut none = plan();
    if let Some(target) = none.colors.as_mut() {
        target.image_encode = None;
    }
    refused(
        "no image_encode",
        one(rgb, &[1, 2, 3], vec![]),
        &none,
        code::IMAGE_ENCODE,
        "image",
    );
    refused(
        "two contexts",
        doc(
            "/XObject << /Im0 5 0 R >>",
            b"/Perceptual ri /Im0 Do /RelativeColorimetric ri /Im0 Do",
            vec![stream(
                &format!("/Type /XObject /Subtype /Image {rgb}"),
                &[1, 2, 3],
            )],
        ),
        &plan(),
        code::CONTEXT,
        "image in different contexts",
    );
    // An image the page and a soft mask both paint: copy 7 converted for the page, the
    // image 5 and the mask form 6 untouched.
    let make_shared = || {
        doc(
            "/XObject << /Im0 5 0 R >> /ExtGState << /G0 << /SMask << /S /Luminosity /G 6 0 R \
         >> >> >>",
            b"/G0 gs /Im0 Do",
            vec![
                stream(&format!("/Type /XObject /Subtype /Image {rgb}"), &[1, 2, 3]),
                stream(
                    "/Type /XObject /Subtype /Form /BBox [0 0 8 8] /Group << /S /Transparency \
                 /CS /DeviceGray >> /Resources << /XObject << /Im0 5 0 R >> >>",
                    b"/Im0 Do",
                ),
            ],
        )
    };
    // Plates ±1 against the source render and two runs giving the same bytes.
    converted("image shared with mask", &make_shared, &plan());
    let mut shared = make_shared();
    let report = run(&mut shared, &plan(), &Limits::default()).expect("image shared with mask");
    let changed: Vec<u32> = shared.store().changed().map(|id| id.num).collect();
    assert!(
        !changed.contains(&5) && !changed.contains(&6),
        "{changed:?}"
    );
    let page = shared.page(1).expect("page").expect("page");
    let im0 = page
        .dict()
        .get(b"Resources")
        .and_then(Object::as_dict)
        .and_then(|r| r.get(b"XObject"))
        .and_then(Object::as_dict)
        .and_then(|x| x.get(b"Im0"))
        .cloned();
    assert_eq!(im0, Some(Object::Ref(ObjId { num: 7, r#gen: 0 })));
    let (dict, data) = image(&shared, 7);
    assert_eq!(name(&dict, b"ColorSpace"), Some(b"DeviceCMYK".to_vec()));
    assert_eq!(data.len(), 4);
    assert_eq!(image(&shared, 5).1, vec![1, 2, 3]);
    assert_eq!((report.images, report.copies), (1, 1));
    refused(
        "bomb",
        one(
            "/Width 65536 /Height 32768 /BitsPerComponent 8 /ColorSpace /DeviceRGB",
            &[0; 16],
            vec![],
        ),
        &plan(),
        code::LIMIT,
        "",
    );
    // JPX bomb: an RGB codestream whose SIZ claims one 60000 × 60000 tile (SIZ field
    // order: ISO/IEC 15444-1 Annex A.5.1, Lsiz Rsiz Xsiz Ysiz XOsiz YOsiz XTsiz YTsiz). The
    // decoder's memory for it, 32-bit planes of 3 components (`ifpdf-image` `Limits`,
    // `codec_memory`), is above the limit; the refusal names that need.
    let mut jpx = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2").to_vec();
    let siz = jpx
        .windows(4)
        .position(|w| w == [0xFF, 0x4F, 0xFF, 0x51])
        .expect("SIZ")
        + 2;
    let size = |at: usize| {
        let mut be = [0u8; 4];
        be.copy_from_slice(&jpx[siz + at..siz + at + 4]);
        u32::from_be_bytes(be)
    };
    let (w, h) = (size(6), size(10));
    for field in [6, 10, 22, 26] {
        jpx[siz + field..siz + field + 4].copy_from_slice(&60000u32.to_be_bytes());
    }
    // The JP2 image header box agrees (ISO/IEC 15444-1 Annex I.5.3.1: HEIGHT, WIDTH).
    let ihdr = jpx.windows(4).position(|w| w == b"ihdr").expect("ihdr") + 4;
    for field in [0, 4] {
        jpx[ihdr + field..ihdr + field + 4].copy_from_slice(&60000u32.to_be_bytes());
    }
    refused(
        "JPX bomb",
        one(
            &format!("/Width {w} /Height {h} /ColorSpace /DeviceRGB /Filter /JPXDecode"),
            &jpx,
            vec![],
        ),
        &plan(),
        code::LIMIT,
        &format!("need {}", 60000u64 * 60000 * 3 * 4),
    );
    // Step 1.2: inline colour key (decision 1), inline image in two contexts.
    refused(
        "inline color key",
        doc(
            "",
            b"BI /W 1 /H 1 /CS /RGB /BPC 8 /Mask [0 10 0 10 0 10] ID \x01\x02\x03\nEI",
            vec![],
        ),
        &plan(),
        code::COLOR_KEY,
        "inline image with color key",
    );
    refused(
        "inline bomb",
        doc(
            "",
            b"BI /W 65536 /H 32768 /CS /RGB /BPC 8 /F /AHx ID 00>\nEI",
            vec![],
        ),
        &plan(),
        code::LIMIT,
        "",
    );
    refused(
        "inline two contexts",
        doc(
            "/XObject << /Fm0 5 0 R >>",
            b"/Perceptual ri /Fm0 Do /RelativeColorimetric ri /Fm0 Do",
            vec![stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 8 8]",
                b"q 8 0 0 8 0 0 cm BI /W 1 /H 1 /CS /RGB /BPC 8 ID \x01\x02\x03\nEI Q",
            )],
        ),
        &plan(),
        code::CONTEXT,
        "inline image in different contexts",
    );
    // Broken input (engine principle 7): image data the decoder cannot read is a named
    // refusal, the document stays as it was. As on the gate pages web:200, 201 (PNG bytes
    // in a `DCTDecode` stream) and web:205 (an unknown filter).
    //
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0";
    for (label, filter, data) in [
        ("PNG in DCTDecode", "/Filter /DCTDecode", &png[..]),
        ("unknown filter", "/Filter /XXXDecode", &[1u8, 2, 3][..]),
    ] {
        refused(
            label,
            one(&format!("{rgb} {filter}"), data, vec![]),
            &plan(),
            code::NOT_READY,
            "image data unreadable",
        );
    }
}

/// T16, step 1.3: a colour key on a converted image becomes a 1-bit `/Mask` image mask,
/// 1 where every source sample before `/Decode` lies in its key range (§8.9.6.4, 8.9.6.2);
/// plates ±1 at 8 bits.
#[test]
fn color_key_mask() {
    let key = [(0u8, 10u8), (0, 10), (0, 10)];
    let samples: [[u8; 3]; 10] = [
        [255, 0, 0],
        [5, 5, 5],
        [0, 255, 0],
        [10, 0, 10],
        [11, 0, 0],
        [0, 0, 0],
        [30, 140, 200],
        [10, 10, 10],
        [0, 11, 0],
        [9, 9, 9],
    ];
    let ranges: Vec<String> = key.iter().map(|(a, b)| format!("{a} {b}")).collect();
    let make = || {
        one(
            &format!(
                "/Width 10 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Decode [1 0 1 \
                 0 1 0] /Mask [{}]",
                ranges.join(" ")
            ),
            samples.as_flattened(),
            vec![],
        )
    };
    let (report, after) = converted("color key", &make, &plan());
    assert_eq!(report.images, 1, "{report}");
    let (dict, _) = image(&after, 5);
    let Some(Object::Ref(id)) = dict.get(b"Mask") else {
        panic!("{dict:?}")
    };
    let (mask, rows) = image(&after, id.num);
    assert_eq!(mask.get(b"ImageMask"), Some(&Object::Bool(true)));
    assert_eq!(mask.get(b"Width"), Some(&Object::Int(10)));
    assert_eq!(mask.get(b"Height"), Some(&Object::Int(1)));
    let mut expected = vec![0u8; 2];
    for (x, sample) in samples.iter().enumerate() {
        let hidden = sample
            .iter()
            .zip(&key)
            .all(|(v, (lo, hi))| (lo..=hi).contains(&v));
        if hidden {
            expected[x / 8] |= 0x80 >> (x % 8);
        }
    }
    assert_eq!(rows, expected);
}

/// T12, step 1.3: an image pre-blended with the soft mask's `/Matte` (§11.6.5.2,
/// c′ = m + α(c − m)): plates ±1 at 8 bits against the source render, the mask data and
/// other keys byte for byte, `/Matte` the converted m (4 numbers in [0, 1]).
#[test]
fn matte_converted() {
    let colors: [[f64; 3]; 4] = [
        [200.0, 40.0, 40.0],
        [30.0, 140.0, 200.0],
        [10.0, 200.0, 10.0],
        [90.0, 90.0, 160.0],
    ];
    let alphas: [u8; 4] = [255, 128, 0, 64];
    let m = [1.0f64, 1.0, 1.0];
    let mut data = Vec::new();
    for (c, a) in colors.iter().zip(alphas) {
        let a = f64::from(a) / 255.0;
        for (c, m) in c.iter().zip(m) {
            let pre = m + a * (c / 255.0 - m);
            data.push((pre * 255.0).round() as u8);
        }
    }
    let mask = "/Type /XObject /Subtype /Image /Width 4 /Height 1 /BitsPerComponent 8 \
                /ColorSpace /DeviceGray /Matte [1 1 1]";
    let make = || {
        one(
            "/Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 6 0 R",
            &data,
            vec![stream(mask, &alphas)],
        )
    };
    let (report, after) = converted("Matte", &make, &plan());
    assert_eq!(report.images, 1, "{report}");
    let (before_dict, before_data) = image(&make(), 6);
    let (dict, rows) = image(&after, 6);
    assert_eq!(rows, before_data, "mask data byte for byte");
    for (key, value) in before_dict.iter() {
        if key.as_bytes() != b"Matte" {
            assert_eq!(dict.get(key.as_bytes()), Some(value), "{key:?}");
        }
    }
    let Some(Object::Array(matte)) = dict.get(b"Matte") else {
        panic!("{dict:?}")
    };
    assert_eq!(matte.len(), 4, "{matte:?}");
}

/// A `/Matte` holding a non-number reads as absent (ISO 32000-2 Table 144), as the render reads
/// it: the image is converted as the same image without `/Matte`, the mask stays byte for byte,
/// and a `pdf.content` warning at the mask names the table.
#[test]
fn matte_not_numbers_reads_as_absent() {
    let data: Vec<u8> = (0..12u8).map(|v| v * 20).collect();
    let alphas: [u8; 4] = [255, 128, 0, 64];
    let make = |matte: &str| {
        let mask = format!(
            "/Type /XObject /Subtype /Image /Width 4 /Height 1 /BitsPerComponent 8 \
             /ColorSpace /DeviceGray{matte}"
        );
        let data = data.clone();
        move || {
            one(
                "/Width 4 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 6 0 R",
                &data,
                vec![stream(&mask, &alphas)],
            )
        }
    };
    let bad = make(" /Matte [/a 0 0]");
    let (report, after) = converted("Matte [/a 0 0]", &bad, &plan());
    let (_, plain) = converted("no Matte", &make(""), &plan());
    assert_eq!(image(&after, 5).1, image(&plain, 5).1, "as without /Matte");
    assert_eq!(image(&after, 6), image(&bad(), 6), "the mask byte for byte");
    let notes: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.code == "pdf.content")
        .map(|w| (w.message.contains("Table 144"), w.places.clone()))
        .collect();
    assert_eq!(notes, [(true, vec!["obj 6 0".to_string()])], "{report}");
}

/// A soft mask behind two references is the mask of the image: its `/Matte` is converted with the
/// image, as behind one, and refused where an image that is not converted shares the mask. Catches
/// a `/Matte` left in RGB beside a CMYK image, which the renderer refuses, and one converted under
/// an image that still needs the old one.
#[test]
fn matte_behind_a_chain() {
    let data = [180, 60, 60, 90, 180, 220];
    let mask = "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8 \
                /ColorSpace /DeviceGray /Matte [1 1 1]";
    let of = |smask: &str| {
        let keys =
            format!("/Width 2 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask {smask}");
        let make = || {
            let rest = vec![stream(mask, &[200, 128]), b"6 0 R".to_vec()];
            one(&keys, &data, rest)
        };
        let (_, after) = converted(smask, &make, &plan());
        (image(&after, 5).1, image(&after, 6))
    };
    let direct = of("6 0 R");
    assert!(matches!(direct.1.0.get(b"Matte"), Some(Object::Array(m)) if m.len() == 4));
    assert_eq!(of("7 0 R"), direct);

    for smask in ["6 0 R", "7 0 R"] {
        let sharing = |space: &str, data: &[u8]| {
            let head = "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 8";
            stream(&format!("{head} /ColorSpace /{space} /SMask {smask}"), data)
        };
        let shared = doc(
            "/XObject << /Im0 5 0 R /Im1 8 0 R >>",
            b"/Im0 Do /Im1 Do",
            vec![
                sharing("DeviceRGB", &data),
                stream(mask, &[200, 128]),
                b"6 0 R".to_vec(),
                sharing("DeviceCMYK", &[9; 8]),
            ],
        );
        refused(smask, shared, &plan(), code::MATTE, "shared with an image");
    }
}

/// `/SMaskInData` by a reference is the direct one, and has a meaning for a JPX alone (ISO
/// 32000-2, Table 87). Catches a JPX converted without its alpha and a word, and an image of
/// another filter refused for a key that says nothing there.
#[test]
fn smask_in_data_by_a_reference_and_outside_jpx() {
    let jpx = "/Width 96 /Height 64 /ColorSpace /DeviceRGB /Filter /JPXDecode /SMaskInData";
    for (label, value) in [
        ("direct", "1"),
        ("one", "6 0 R"),
        ("two", "7 0 R"),
        ("real", "1.0"),
    ] {
        let rest = vec![b"1".to_vec(), b"6 0 R".to_vec()];
        refused(
            label,
            one(&format!("{jpx} {value}"), JPX16, rest),
            &plan(),
            "transform.not_ready",
            "JPX with SMaskInData",
        );
    }
    let raw = "/Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB";
    let make = |key: &str| one(&format!("{raw} {key}"), &[200, 40, 40], vec![b"1".to_vec()]);
    let (_, plain) = converted("no key", &|| make(""), &plan());
    for (key, kept) in [
        ("/SMaskInData 1", Object::Int(1)),
        (
            "/SMaskInData 6 0 R",
            Object::Ref(ObjId { num: 6, r#gen: 0 }),
        ),
    ] {
        let (_, after) = converted(key, &|| make(key), &plan());
        let (dict, data) = image(&after, 5);
        assert_eq!(dict.get(b"SMaskInData"), Some(&kept), "{key}");
        assert_eq!(data, image(&plain, 5).1, "{key}");
    }
}

/// [`doc`] with the header `%PDF-2.0` (same length, offsets kept).
fn doc_v2(resources: &str, content: &[u8], rest: Vec<Vec<u8>>) -> Document {
    let mut bytes = saved(&doc(resources, content, rest));
    let at = bytes
        .windows(8)
        .position(|w| w.starts_with(b"%PDF-1."))
        .expect("header");
    bytes.splice(at..at + 8, b"%PDF-2.0".iter().copied());
    Document::open(Bytes::from(bytes), &OpenLimits::default()).expect("open")
}

/// Operators of page 1: name, operands, inline image dictionary.
fn page_ops(doc: &Document) -> Vec<(Vec<u8>, Vec<Object>, Option<Dict>)> {
    let page = doc.page(1).expect("page").expect("page");
    operators(doc, OpTarget::Page(&page))
        .expect("operators")
        .into_iter()
        .map(|r| (r.name, r.operands, r.inline.and_then(|i| i.dict)))
        .collect()
}

/// Data of the single inline image of content stream 4: bytes after `ID ` up to `\nEI`.
fn inline_data(doc: &Document) -> Vec<u8> {
    let (_, content) = image(doc, 4);
    let from = content.windows(4).position(|w| w == b" ID ").expect("ID") + 4;
    let to = content.windows(3).rposition(|w| w == b"\nEI").expect("EI");
    content.get(from..to).expect("data").to_vec()
}

/// Step 1.2, decision 1: inline images. Converted data (PDF 2.0 with `/L`, `/D`, `/DP`;
/// PDF 1.7 without `/L`; a resource-name `/CS`): plates ±1, `/CS /CMYK` (the resource name
/// kept, the resource written `/DeviceCMYK`), `/F /Fl`, no `/D`, `/DP` only as the new
/// filter's, `/L` = new data length where the source had it, other keys and every other
/// operator unchanged. An Indexed array over RGB: the new table under `/CMYK`, data kept.
#[test]
fn inline_images() {
    let ahx = b"/F [/AHx] /DP [null] /D [1 0 1 0 1 0] /I false";
    let image = |extra: &[u8], cs: &[u8], data: &[u8]| {
        [
            &b"0 0 0 0.5 k 0 0 8 8 re f q 8 0 0 8 0 0 cm BI /W 2 /H 1 /CS "[..],
            cs,
            b" /BPC 8 ",
            extra,
            b" ID ",
            data,
            b"\nEI Q 0 0 0 1 k 0 0 1 1 re f",
        ]
        .concat()
    };
    let hex = b"00FFFF FF00FF>";
    let with_l = [&ahx[..], b" /L 14"].concat();
    type Make = Box<dyn Fn() -> Document>;
    let cases: Vec<(&str, Make)> = vec![
        (
            "PDF 2.0 /L /D /DP",
            Box::new(move || doc_v2("", &image(&with_l, b"/RGB", hex), vec![])),
        ),
        (
            "PDF 1.7 without /L",
            Box::new(move || doc("", &image(ahx, b"/RGB", hex), vec![])),
        ),
        (
            "resource /CS",
            Box::new(move || {
                doc(
                    "/ColorSpace << /CS0 [/CalRGB << /WhitePoint [0.9505 1 1.089] >>] >>",
                    &image(b"", b"/CS0", b"\xff\x00\x00\x00\x80\xff"),
                    vec![],
                )
            }),
        ),
        (
            "Indexed",
            Box::new(move || {
                doc(
                    "",
                    &image(b"", b"[/I /RGB 1 <FF000000FF80>]", b"\x00\x01"),
                    vec![],
                )
            }),
        ),
    ];
    for (label, make) in &cases {
        let (report, after) = converted(label, make.as_ref(), &plan());
        let indexed = *label == "Indexed";
        assert_eq!(
            (report.images, report.image_spaces),
            if indexed { (0, 1) } else { (1, 0) },
            "{label}: {report}"
        );
        let a = page_ops(&make());
        let b = page_ops(&after);
        assert_eq!(a.len(), b.len(), "{label}");
        let bi = a.iter().position(|(n, ..)| n == b"BI").expect("BI");
        // Every operator but `BI` byte for byte (rollback 4: a partial rewrite).
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            if i != bi {
                assert_eq!(x, y, "{label}: operator {i}");
            }
        }
        let old = a[bi].2.as_ref().expect("old dict");
        let new = b[bi].2.as_ref().expect("new dict");
        let data = inline_data(&after);
        let cs = new.get(b"CS").expect("CS");
        if indexed {
            assert_eq!(data, b"\x00\x01", "{label}: data kept");
            let Object::Array(items) = cs else {
                panic!("{label}: {cs:?}")
            };
            assert_eq!(items.get(1).and_then(Object::as_name), Some(&b"CMYK"[..]));
            assert_eq!(items.get(2), Some(&Object::Int(1)), "{label}");
            for key in [&b"W"[..], b"H", b"BPC"] {
                assert_eq!(new.get(key), old.get(key), "{label}");
            }
            continue;
        }
        let resource = *label == "resource /CS";
        let expected_cs: &[u8] = if resource { b"CS0" } else { b"CMYK" };
        assert_eq!(cs.as_name(), Some(expected_cs), "{label}");
        if resource {
            let page = after.page(1).expect("page").expect("page");
            let res = page.dict().get(b"Resources").and_then(Object::as_dict);
            let entry = res
                .and_then(|r| r.get(b"ColorSpace"))
                .and_then(Object::as_dict)
                .and_then(|d| d.get(b"CS0"));
            assert_eq!(
                entry.and_then(Object::as_name),
                Some(&b"DeviceCMYK"[..]),
                "{label}"
            );
        }
        assert_eq!(name(new, b"F"), Some(b"Fl".to_vec()), "{label}");
        assert!(new.get(b"D").is_none(), "{label}: /D removed");
        assert!(
            new.get(b"DP").is_none_or(|dp| dp.as_dict().is_some()),
            "{label}: /DP {:?}",
            new.get(b"DP")
        );
        assert_eq!(new.get(b"BPC"), Some(&Object::Int(8)), "{label}");
        let length = new.get(b"L").and_then(Object::as_int);
        if old.get(b"L").is_some() {
            assert_eq!(length, i64::try_from(data.len()).ok(), "{label}: /L");
        } else {
            assert_eq!(length, None, "{label}: no /L outside PDF 2.0");
        }
        for key in [&b"W"[..], b"H", b"I"] {
            assert_eq!(new.get(key), old.get(key), "{label}: /{key:?}");
        }
    }
}

const JPX12: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/cmyk8_53.jp2");
const JPX16: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");

/// JPX without `/ColorSpace` (decision 1): the source is the codestream's own colour as the
/// renderer reads it. `colr` 12 at the RGB target is converted as the same codestream with
/// `/ColorSpace /DeviceCMYK` (same data, `/DeviceRGB`, Flate, 8 bits); at the CMYK target
/// DeviceCMYK stays and the file is unchanged.
#[test]
fn jpx_own_color() {
    let make = || one("/Width 40 /Height 30 /Filter /JPXDecode", JPX12, vec![]);
    let rgb = plan_for(Model::Rgb);
    let mut own = make();
    let report = run(&mut own, &rgb, &Limits::default()).expect("JPX colr 12");
    assert_eq!(report.images, 1, "{report}");
    let mut declared = one(
        "/Width 40 /Height 30 /ColorSpace /DeviceCMYK /Filter /JPXDecode",
        JPX12,
        vec![],
    );
    run(&mut declared, &rgb, &Limits::default()).expect("JPX /DeviceCMYK");
    let (dict, data) = image(&reopened(&own), 5);
    let (dict2, data2) = image(&reopened(&declared), 5);
    assert_eq!(data, data2, "JPX colr 12 vs /DeviceCMYK");
    assert_eq!(data.len(), 40 * 30 * 3);
    for key in [&b"ColorSpace"[..], b"Filter", b"BitsPerComponent"] {
        assert_eq!(
            dict.get(key),
            dict2.get(key),
            "{}",
            String::from_utf8_lossy(key)
        );
    }
    assert_eq!(
        name(&dict, b"ColorSpace").as_deref(),
        Some(&b"DeviceRGB"[..])
    );
    let mut again = make();
    run(&mut again, &rgb, &Limits::default()).expect("JPX colr 12 again");
    assert_eq!(saved(&again), saved(&own), "two runs");
    let mut same = make();
    run(&mut same, &plan(), &Limits::default()).expect("JPX colr 12 at CMYK");
    assert_eq!(saved(&same), saved(&make()), "JPX colr 12 at CMYK");
}

/// The entries of a dictionary without their order.
fn entries(dict: &Dict) -> std::collections::BTreeMap<Vec<u8>, Object> {
    let entry =
        |(key, value): (&ifpdf_model::Name, &Object)| (key.as_bytes().to_vec(), value.clone());
    dict.iter().map(entry).collect()
}

/// An image with abbreviated keys gives the dictionary of the same image with the full names:
/// converted, and with its space alone written anew.
#[test]
fn abbreviations_go_with_the_full_names() {
    let data = b"102030405060708090a0b0c0>";
    let base = "/Width 2 /Height 2 /Filter /ASCIIHexDecode";
    let icc = stream("/N 3", &profile(SRGB));
    for (name, space) in [("converted", "/DeviceCMYK"), ("space", "[/ICCBased 6 0 R]")] {
        let bits = if space == "/DeviceCMYK" { 4 } else { 8 };
        let parms = "[null]";
        let run_on = |keys: String| {
            let mut doc = one(&format!("{base} {keys}"), data, vec![icc.clone()]);
            run(&mut doc, &plan_for(Model::Rgb), &Limits::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            image(&reopened(&doc), 5).0
        };
        let decode = if bits == 4 {
            "[1 0 1 0 1 0 1 0]"
        } else {
            "[1 0 1 0 1 0]"
        };
        let full = run_on(format!(
            "/ColorSpace {space} /BitsPerComponent {bits} /DecodeParms {parms} /Decode {decode}"
        ));
        assert_eq!(
            full.get(b"ColorSpace").and_then(Object::as_name),
            Some(&b"DeviceRGB"[..]),
            "{name}"
        );
        let short = if bits == 4 {
            run_on(format!("/CS {space} /BPC {bits} /DP {parms} /D {decode}"))
        } else {
            // Only the space is written: the other keys are as in the file.
            run_on(format!(
                "/CS {space} /BitsPerComponent {bits} /DecodeParms {parms} /Decode {decode}"
            ))
        };
        assert_eq!(entries(&short), entries(&full), "{name}");
    }
}

/// A JPX without `/ColorSpace` gives the samples of the same data with the space of its `colr` box
/// written out: sRGB (16) and the gray of the sRGB curve (17) as ICCBased. sYCC (18) is no space
/// of a file: at the RGB target its samples are those of the data read under `/DeviceRGB`, taken
/// from Y, Cb, Cr to RGB (IEC 61966-2-1, Amendment 1, Annex F).
#[test]
fn jpx_space_by_its_data() {
    let icc = |n: u8, profile: &[u8]| stream(&format!("/N {n}"), profile);
    let gray: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    let srgb = icc(3, ifpdf_color::builtin_rgb_profile());
    let curve = icc(1, ifpdf_color::builtin_gray_profile());
    for (name, size, data, profile) in [
        ("sRGB", "/Width 96 /Height 64", JPX16, srgb),
        ("gray", "/Width 37 /Height 23", gray, curve),
    ] {
        let run_on = |space: &str| {
            let dict = format!("{size} {space} /Filter /JPXDecode");
            let mut doc = one(&dict, data, vec![profile.clone()]);
            run(&mut doc, &plan(), &Limits::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            image(&reopened(&doc), 5)
        };
        let own = run_on("");
        let written = run_on("/ColorSpace [/ICCBased 6 0 R]");
        assert_eq!(entries(&own.0), entries(&written.0), "{name}");
        assert!(own.1 == written.1, "{name}: samples");
        assert_eq!(
            own.0.get(b"ColorSpace").and_then(Object::as_name),
            Some(&b"DeviceCMYK"[..]),
            "{name}"
        );
    }

    let ycc: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/sub420.jp2");
    let make = |space: &str| {
        one(
            &format!("/Width 16 /Height 8 {space} /Filter /JPXDecode"),
            ycc,
            vec![],
        )
    };
    let mut own = make("");
    run(&mut own, &plan_for(Model::Rgb), &Limits::default()).expect("sYCC");
    let (_, rgb) = image(&reopened(&own), 5);
    // The coded components: what a reader takes from the same data under `/DeviceRGB`.
    let declared = make("/ColorSpace /DeviceRGB");
    let page = declared.page(1).expect("page").expect("page");
    let value = declared.value(ObjId::new(5, 0)).expect("value");
    let interpreter = ifpdf_content::Interpreter::new(&declared, Default::default());
    let read = interpreter.expect("interpreter").value;
    let read = read.image(&page, &value.expect("object")).expect("image");
    let limits = ifpdf_image::Limits {
        image_bytes: 1 << 20,
        codec_memory: 1 << 24,
    };
    let mut work = Work::new(1 << 24);
    let mut coded = Vec::new();
    ifpdf_image::open(&declared, &read, None, &limits, &mut work)
        .expect("open")
        .rows(&mut work, |_, row| {
            coded.extend_from_slice(row);
            ifpdf_content::Flow::Continue
        })
        .expect("rows");
    assert_eq!(rgb.len(), coded.len());
    let pixels = (rgb.as_chunks::<3>().0.iter())
        .zip(coded.as_chunks::<3>().0)
        .enumerate();
    for (at, (rgb, ycc)) in pixels {
        let [y, cb, cr] = ycc.map(f64::from);
        let (cb, cr) = (cb - 128.0, cr - 128.0);
        let want = [
            y + 1.402 * cr,
            y - 0.344136 * cb - 0.714136 * cr,
            y + 1.772 * cb,
        ];
        for (got, want) in rgb.iter().zip(want) {
            let want = want.clamp(0.0, 255.0);
            assert!(
                (f64::from(*got) - want).abs() <= 2.0,
                "pixel {at}: {got} for {want}"
            );
        }
    }
}

/// The length of the profiles of [`gray_jpx`].
const PROFILE: usize = 256 << 10;

/// A gray JPX with the gray profile made longer after its last tag; `last` tells the profiles apart.
fn gray_jpx(last: u8) -> Vec<u8> {
    let gray: &[u8] = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2");
    let find = |name: &[u8]| {
        let found = gray.windows(4).position(|w| w == name);
        found.expect("box") - 4
    };
    let (header, color, code) = (find(b"jp2h"), find(b"colr"), find(b"jp2c"));

    let mut profile = ifpdf_color::builtin_gray_profile().to_vec();
    profile.resize(PROFILE, 0);
    profile[..4].copy_from_slice(&(PROFILE as u32).to_be_bytes());
    profile[PROFILE - 1] = last;
    let be = |length: usize| (length as u32).to_be_bytes();
    let colr = [&be(11 + PROFILE)[..], b"colr\x02\0\0", &profile].concat();
    let length = color - header + colr.len();
    [
        &gray[..header],
        &be(length),
        &gray[header + 4..color],
        &colr,
        &gray[code..],
    ]
    .concat()
}

/// JPX images with profiles of their own (`colr` of method 2; ISO 15444-1, I.5.3.3): the profiles
/// the pass keeps count against the memory, each once.
#[test]
fn jpx_profiles_count_against_memory() {
    const COUNT: usize = 8;
    let run_on = |distinct: bool, memory: usize| {
        let dict = "/Type /XObject /Subtype /Image /Width 37 /Height 23 /Filter /JPXDecode";
        let last = |i: usize| if distinct { i as u8 } else { 0 };
        let images = (0..COUNT)
            .map(|i| stream(dict, &gray_jpx(last(i))))
            .collect();
        let names: String = (0..COUNT)
            .map(|i| format!("/I{i} {} 0 R ", 5 + i))
            .collect();
        let content: String = (0..COUNT).map(|i| format!("/I{i} Do ")).collect();
        let resources = format!("/XObject << {names}>>");
        let mut doc = doc(&resources, content.as_bytes(), images);
        let mut limits = Limits::default();
        limits.memory = memory;
        let report = run(&mut doc, &plan(), &limits);
        report.map(|report| report.images).map_err(|e| e.code)
    };
    // Room for the reading of one image and for five of the eight profiles.
    let memory = 5 * PROFILE + PROFILE / 2;
    assert_eq!(run_on(true, Limits::default().memory), Ok(COUNT));
    assert_eq!(run_on(false, memory), Ok(COUNT));
    assert_eq!(run_on(true, memory), Err(code::LIMIT.to_string()));
}

/// T12 `/Matte` beyond 8-bit Flate masks: a soft mask written with `DCTDecode` (its decoded
/// samples drive the premultiplication) and a 16-bit parent (written at 16 bits with
/// `Flate`): plates ±1 against the source render, the mask's data and keys unchanged except
/// `/Matte`, which gets the four components of the target.
#[test]
fn matte_mask_kinds() {
    // Two 8 × 8 blocks of constant alpha: DCT keeps them within a step.
    let alpha: Vec<u8> = (0..128usize)
        .map(|i| if i % 16 < 8 { 255 } else { 96 })
        .collect();
    let color = |i: usize| -> [f64; 3] {
        if i % 16 < 8 {
            [0.8, 0.2, 0.1]
        } else {
            [0.1, 0.5, 0.9]
        }
    };
    // Premultiplied against `/Matte [1 1 1]`: m + a (c − m).
    let pre = |i: usize, a: u8| color(i).map(|c| 1.0 + f64::from(a) / 255.0 * (c - 1.0));
    let dct = ifpdf_image::encode::encode(
        &ifpdf_image::encode::Encode::Dct(ifpdf_image::encode::Dct {
            scale: 20,
            sampling: ifpdf_image::encode::Subsampling::S444,
            transform: None,
        }),
        &ifpdf_image::encode::Shape {
            width: 16,
            height: 8,
            components: 1,
            bits: 8,
            rgb: false,
        },
        &alpha,
        &ifpdf_image::Limits::default(),
    )
    .expect("DCT mask");
    let eight: Vec<u8> = alpha
        .iter()
        .enumerate()
        .flat_map(|(i, a)| pre(i, *a).map(|v| (v * 255.0).round() as u8))
        .collect();
    let sixteen: Vec<u8> = alpha
        .iter()
        .enumerate()
        .flat_map(|(i, a)| pre(i, *a).map(|v| ((v * 65535.0).round() as u16).to_be_bytes()))
        .flatten()
        .collect();
    let mask = "/Type /XObject /Subtype /Image /Width 16 /Height 8 /BitsPerComponent 8 \
                /ColorSpace /DeviceGray /Matte [1 1 1]";
    // Label, parent bits, parent data, mask dictionary, mask data.
    type Case<'a> = (&'a str, u8, &'a [u8], String, &'a [u8]);
    let cases: [Case; 2] = [
        (
            "DCT mask",
            8,
            &eight,
            format!("{mask} /Filter /DCTDecode"),
            &dct.data,
        ),
        ("16-bit parent", 16, &sixteen, mask.to_string(), &alpha),
    ];
    for (label, bits, parent, mask_dict, mask_data) in cases {
        let make = || {
            one(
                &format!(
                    "/Width 16 /Height 8 /BitsPerComponent {bits} /ColorSpace /DeviceRGB \
                     /SMask 6 0 R"
                ),
                parent,
                vec![stream(&mask_dict, mask_data)],
            )
        };
        let (report, after) = converted(label, &make, &plan());
        assert_eq!(report.images, 1, "{label}: {report}");
        let (parent_dict, _) = image(&after, 5);
        assert_eq!(
            parent_dict.get(b"BitsPerComponent"),
            Some(&Object::Int(i64::from(bits))),
            "{label}"
        );
        let (before_dict, before_data) = image(&make(), 6);
        let (dict, data) = image(&after, 6);
        assert_eq!(data, before_data, "{label}: mask data");
        for (key, value) in before_dict.iter() {
            if key.as_bytes() != b"Matte" {
                assert_eq!(dict.get(key.as_bytes()), Some(value), "{label}: {key:?}");
            }
        }
        let Some(Object::Array(matte)) = dict.get(b"Matte") else {
            panic!("{label}: {dict:?}")
        };
        assert_eq!(matte.len(), 4, "{label}: {matte:?}");
    }
}

/// The image analogue of «a profile linear in CMYK: ±1» (brief «Checks», shadings): P is
/// `tests/data/s152_cmyk_linear.icc`, the image space an `ICCBased` copy of it with other
/// bytes, so the conversion is the identity on CMY with K = 0: the written samples equal
/// the source samples, ±1 at 8 bits (principle (a)); at 16 bits within 4/65535, which moves
/// a* or b* of this profile by at most 255 · 4 / 65535 = 0.016 (ΔE76 under 0.03), inside
/// principle (b)'s ΔE00 0.1 (lcms 16-bit pipelines are not exact to 2/65535 here: 58981 is
/// written 58978).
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
    let cmy: Vec<[u16; 3]> = vec![
        [0, 0, 0],
        [65535, 65535, 65535],
        [6553, 58981, 13107],
        [52428, 6553, 39321],
        [21627, 32768, 50462],
        [257, 65278, 32896],
    ];
    for bits in [8u32, 16] {
        let data: Vec<u8> = cmy
            .iter()
            .flat_map(|p| p.iter().copied().chain([0]))
            .flat_map(|v| {
                if bits == 8 {
                    vec![(v / 257) as u8]
                } else {
                    v.to_be_bytes().to_vec()
                }
            })
            .collect();
        let dict = format!(
            "/Width {} /Height 1 /BitsPerComponent {bits} /ColorSpace [/ICCBased 6 0 R]",
            cmy.len()
        );
        let make = || one(&dict, &data, vec![stream("/N 4", &copy)]);
        let (report, after) = converted(&format!("linear {bits}"), &make, &plan);
        assert_eq!(report.images, 1, "{bits}: {report}");
        let (written, samples) = image(&after, 5);
        assert_eq!(
            name(&written, b"ColorSpace").as_deref(),
            Some(&b"DeviceCMYK"[..])
        );
        assert_eq!(samples.len(), data.len(), "{bits}");
        let read = |b: &[u8]| -> Vec<u16> {
            if bits == 8 {
                b.iter().map(|v| u16::from(*v)).collect()
            } else {
                b.chunks(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect()
            }
        };
        let tolerance = if bits == 8 { 1 } else { 4 };
        for (i, (s, w)) in read(&data).iter().zip(read(&samples)).enumerate() {
            assert!(
                s.abs_diff(w) <= tolerance,
                "{bits} bits sample {i}: {s} vs {w}"
            );
        }
    }
}

/// Lab D50 of written 16-bit values of `model` through its P (Relative, no BPC).
fn lab_of(model: Model, values: &[u16]) -> [f64; 3] {
    if model == Model::Cmyk {
        return delta_e::lab([values[0], values[1], values[2], values[3]]);
    }
    let limits = ifpdf_icc::Limits::default();
    let (bytes, from) = if model == Model::Gray {
        (profile(GREY), ifpdf_icc::Model::Gray)
    } else {
        (profile(SRGB), ifpdf_icc::Model::Rgb)
    };
    let p = ifpdf_icc::Profile::from_bytes(&bytes, &limits).expect("P");
    let options = ifpdf_icc::Options {
        black_point_compensation: false,
        ..ifpdf_icc::Options::default()
    };
    let to_lab = ifpdf_icc::Transform::new(
        &p,
        from,
        &ifpdf_icc::Profile::lab_d50(),
        ifpdf_icc::Model::Lab,
        &options,
        &limits,
    )
    .expect("→ Lab");
    let mut out = [0u16; 3];
    to_lab.apply(values, &mut out).expect("apply");
    let [l, a, b] = out.map(f64::from);
    [
        l * 100.0 / 65535.0,
        a * 255.0 / 65535.0 - 128.0,
        b * 255.0 / 65535.0 - 128.0,
    ]
}

/// Brief 'Checks', images: lcms constants (lcms 2 in floating point, no optimization, no BPC)
/// against the written samples, not a render. Intents 0–3 by the image's `/Intent` (T7), 1/2/4/8/16
/// bits, `/Decode [1 0 1 0 1 0]`; CMYK on P, Gray (sGrey) and RGB (sRGB, an `ICCBased` sGrey
/// source) targets. Tolerance: ±1 at 8 bits (principle (a)); at 16 bits 2/65535 or ΔE00 ≤ 0.1
/// through the target's P (principle (b), as `consts.rs`).
///
#[test]
fn image_constants() {
    type Pixel = (Vec<u32>, Vec<f64>);
    let mut modes: std::collections::BTreeMap<String, (u32, Vec<Pixel>)> = Default::default();
    for line in include_str!("data/s152_image_consts.txt").lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let raw = f[2].split(' ').map(|t| t.parse().expect("raw")).collect();
        let out = f[3].split(' ').map(|t| t.parse().expect("out")).collect();
        let entry = modes
            .entry(f[0].to_string())
            .or_insert((f[1].parse().expect("bits"), Vec::new()));
        entry.1.push((raw, out));
    }
    assert_eq!(modes.len(), 21, "modes of the script");
    let intents = [
        "Perceptual",
        "RelativeColorimetric",
        "Saturation",
        "AbsoluteColorimetric",
    ];
    for (mode, (bits, pixels)) in &modes {
        let parts: Vec<&str> = mode.split('_').collect();
        let model = match parts[0] {
            "k" => Model::Cmyk,
            "g" => Model::Gray,
            _ => Model::Rgb,
        };
        let (space, n, rest) = match parts[1] {
            "rgb" => ("/DeviceRGB", 3, vec![]),
            "cmyk" => ("/DeviceCMYK", 4, vec![]),
            _ => ("[/ICCBased 6 0 R]", 1, vec![stream("/N 1", &profile(GREY))]),
        };
        let intent = intents[usize::from(parts[2].as_bytes()[1] - b'0')];
        let decode = if parts[3] == "decode" {
            "/Decode [1 0 1 0 1 0]"
        } else {
            ""
        };
        let mut data = Vec::new();
        let (mut acc, mut used) = (0u32, 0u32);
        for (raw, _) in pixels {
            assert_eq!(raw.len(), n, "{mode}");
            for s in raw {
                match bits {
                    16 => data.extend_from_slice(&(*s as u16).to_be_bytes()),
                    8 => data.push(*s as u8),
                    _ => {
                        acc = (acc << bits) | s;
                        used += bits;
                        if used == 8 {
                            data.push(acc as u8);
                            (acc, used) = (0, 0);
                        }
                    }
                }
            }
        }
        if used > 0 {
            data.push((acc << (8 - used)) as u8);
        }
        let dict = format!(
            "/Width {} /Height 1 /BitsPerComponent {bits} /ColorSpace {space} /Intent /{intent} \
             {decode}",
            pixels.len()
        );
        let mut d = one(&dict, &data, rest);
        run(&mut d, &plan_for(model), &Limits::default()).unwrap_or_else(|e| panic!("{mode}: {e}"));
        let (written, samples) = image(&reopened(&d), 5);
        let out_bits = if *bits == 16 { 16 } else { 8 };
        assert_eq!(
            written.get(b"BitsPerComponent").and_then(Object::as_int),
            Some(out_bits),
            "{mode}"
        );
        let values: Vec<u16> = if out_bits == 16 {
            samples
                .chunks(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect()
        } else {
            samples.iter().map(|v| u16::from(*v)).collect()
        };
        let m = match model {
            Model::Gray => 1,
            Model::Rgb => 3,
            _ => 4,
        };
        assert_eq!(values.len(), pixels.len() * m, "{mode}");
        let mut far = Vec::new();
        for ((raw, want), got) in pixels.iter().zip(values.chunks(m)) {
            if out_bits == 8 {
                let want: Vec<u16> = want.iter().map(|f| (f * 255.0).round() as u16).collect();
                if want.iter().zip(got).any(|(w, g)| w.abs_diff(*g) > 1) {
                    far.push(format!("{raw:?}: written {got:?}, lcms {want:?}"));
                }
            } else {
                let want: Vec<u16> = want.iter().map(|f| (f * 65535.0).round() as u16).collect();
                let close = want.iter().zip(got).all(|(w, g)| w.abs_diff(*g) <= 2);
                let de = delta_e::de00(lab_of(model, got), lab_of(model, &want));
                if !close && de > 0.1 {
                    far.push(format!(
                        "{raw:?}: written {got:?}, lcms {want:?}, ΔE00 {de:.3}"
                    ));
                }
            }
        }
        assert!(far.is_empty(), "{mode}: {far:#?}");
    }
}

/// An ICCBased `/Range` that is not the profile's clamps the colours of the space, not the samples of
/// an image in it, in a converted file as in the render (ISO 32000-2 8.6.5.5, Table 65). Below
/// `PIXELS` of `images.rs` the calling thread converts the image, from it on the workers.
#[test]
fn icc_range_clamps_tints_not_samples() {
    const HALF: &str = "/N 3 /Range [0 0.5 0 0.5 0 0.5]";
    for (width, height) in [(16usize, 4usize), (256, 130)] {
        let data: Vec<u8> = (0..width * height * 3).map(|i| (i * 31) as u8).collect();
        let dict = format!(
            "/Width {width} /Height {height} /BitsPerComponent 8 /ColorSpace [/ICCBased 6 0 R]"
        );
        let samples = |icc: &str| {
            let mut d = one(&dict, &data, vec![stream(icc, &profile(WIDE))]);
            run(&mut d, &plan(), &Limits::default()).expect("run");
            image(&reopened(&d), 5).1
        };
        assert_eq!(samples(HALF), samples("/N 3"), "{width} x {height}");
    }
    // The tint function of a Separation over the space: the table with the clamp is that of the
    // function which stops at 0.5 itself.
    let table = |icc: &str, code: &[u8]| {
        let mut d = doc(
            "/ColorSpace << /S 5 0 R >>",
            b"/S cs 1 scn 0 0 8 8 re f",
            vec![
                b"[/Separation /Spot [/ICCBased 6 0 R] 7 0 R]".to_vec(),
                stream(icc, &profile(WIDE)),
                stream("/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]", code),
            ],
        );
        run(&mut d, &plan(), &Limits::default()).expect("run");
        let after = reopened(&d);
        let space = after.value(ObjId { num: 5, r#gen: 0 });
        let space = space.expect("value").expect("the space");
        let Some(Object::Array(space)) = space.object() else {
            panic!("the space is no array");
        };
        let Object::Ref(function) = space[3] else {
            panic!("no function by reference");
        };
        image(&after, function.num).1
    };
    assert_eq!(
        table(HALF, b"{ dup dup }"),
        table("/N 3", b"{ dup 0.5 gt { pop 0.5 } if dup dup }")
    );
}

/// The profile of a JPX is read at its first draw: 100 draws end as they do with the default
/// work. Under `gray: KOnly` another function asks for the kind of the space.
#[test]
fn jpx_profile_is_read_once() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 37 /Height 23 /Filter /JPXDecode",
        &gray_jpx(0),
    );
    let content = "/I Do ".repeat(100);
    for gray in [ifpdf_color::KeepGray::Off, ifpdf_color::KeepGray::KOnly] {
        let mut plan = plan();
        if let Some(target) = plan.colors.as_mut() {
            target.keep_black.gray = gray;
        }
        let outcome = |work: u64| {
            let mut doc = doc(
                "/XObject << /I 5 0 R >>",
                content.as_bytes(),
                vec![image.clone()],
            );
            let mut limits = Limits::default();
            limits.work = work;
            let report = run(&mut doc, &plan, &limits);
            report.map(|report| report.images).map_err(|e| e.code)
        };
        assert_eq!(
            outcome(100_000),
            outcome(Limits::default().work),
            "{gray:?}"
        );
    }
}

/// One inline image under two intents, in two forms, one of them called twice: the refusal
/// names the place in each, in their order.
#[test]
fn inline_contexts_name_their_places() {
    let form = |data: &[u8]| {
        let own = "/Type /XObject /Subtype /Form /BBox [0 0 8 8]";
        stream(
            own,
            &[b"BI /W 1 /H 1 /CS /RGB /BPC 8 ID ", data, b"\nEI"].concat(),
        )
    };
    let mut doc = doc(
        "/XObject << /A 5 0 R /B 6 0 R >>",
        b"/Perceptual ri /B Do /A Do /A Do /RelativeColorimetric ri /B Do /A Do",
        vec![form(b"abc"), form(b"xyz")],
    );
    let error = run(&mut doc, &plan(), &Limits::default()).expect_err("two intents");
    assert_eq!(error.code, code::CONTEXT, "{error}");
    assert_eq!(error.places.len(), 2, "{error}");
    assert!(error.places[0].contains("obj 5 0"), "{error}");
    assert!(error.places[1].contains("obj 6 0"), "{error}");
}
