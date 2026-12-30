//! What the lowering converts: images, OpenType programs, PDF 2.0, `/VE`, the keys of
//! transparency. "Same picture": one page at 72 ppi on an RGB device, byte for byte.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{Flow, Interpreter};
use ifpdf_cos::testing::{Builder, Row};
use ifpdf_image::JpxColor;
use ifpdf_model::filter::Work;
use ifpdf_model::{Body, Bytes, Dict, Document, Limits, ObjId, Object, SaveOptions, Version};
use ifpdf_version::{Class, Error, LOWER, Lower, Lowered, census, lower, lower_threads};

const GRAY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const RGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

macro_rules! jpx {
    ($name:literal) => {
        include_bytes!(concat!("../../ifpdf-jpx/tests/fixtures/", $name, ".jp2")).as_slice()
    };
}

macro_rules! font {
    ($name:literal) => {
        include_bytes!(concat!("../../ifpdf-font/tests/fixtures/", $name)).as_slice()
    };
}

// `K26.globals` is garbage that gs and the engine pass over.
const JBIG2: &[u8] = include_bytes!("../../ifpdf-image/tests/fixtures/K26.jb2");
const GLOBALS: &[u8] = include_bytes!("../../ifpdf-image/tests/fixtures/K26.globals");

// 16 × 16, one component of 3 bits, every value.
const INDEX3: &[u8] = include_bytes!("fixtures/index3.jp2");

fn v(minor: u8) -> Version {
    Version { major: 1, minor }
}

fn id(number: u32) -> ObjId {
    ObjId::new(number, 0)
}

fn stream(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A file of version `version` (`2.0`) with the objects given; 1 is the catalog.
fn file(version: &str, trailer: &str, objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut builder = Builder::new(version);
    let mut rows = vec![(0, Row::Free(65535))];
    let mut sorted: Vec<_> = objects.iter().collect();
    sorted.sort_by_key(|(number, _)| *number);
    let mut last = 0;
    for (number, body) in sorted {
        for gap in last + 1..*number {
            rows.push((gap, Row::Free(0)));
        }
        let at = builder.obj(*number, 0, body);
        rows.push((*number, Row::At(at, 0)));
        last = *number;
    }
    let size = last + 1;
    let xref = builder.table(&rows, &format!("/Size {size} /Root 1 0 R {trailer}"));
    builder.startxref(xref);
    builder.0
}

/// Objects 1 to 4: a page of 100 × 80 pt over a yellow ground.
fn page(resources: &str, keys: &str, content: &str) -> Vec<(u32, Vec<u8>)> {
    let content = format!("1 1 0 rg 0 0 100 80 re f {content}");
    vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /Contents 4 0 R /Resources << {resources} >> {keys} >>").into_bytes(),
        ),
        (4, stream("", content.as_bytes())),
    ]
}

const DO: &str = "q 80 0 0 60 10 10 cm /I Do Q";

/// The page that paints the image 5.
fn painted(resources: &str, more: Vec<(u32, Vec<u8>)>) -> Vec<(u32, Vec<u8>)> {
    let mut objects = page(&format!("/XObject << /I 5 0 R >> {resources}"), "", DO);
    objects.extend(more);
    objects
}

fn open(bytes: &[u8]) -> Document {
    Document::open(Bytes::from(bytes.to_vec()), &Limits::default()).unwrap()
}

fn limits() -> ifpdf_version::Limits {
    ifpdf_version::Limits::for_ppi(72)
}

fn flatten() -> ifpdf_flatten::Flatten {
    ifpdf_flatten::Flatten {
        ppi: 72,
        color: ifpdf_flatten::Color {
            gray: Arc::from(GRAY),
            rgb: Arc::from(RGB),
            cmyk: Arc::from(COATED),
            target: ifpdf_flatten::Target::Cmyk,
            bpc: false,
            management: Default::default(),
        },
        annotations: ifpdf_flatten::Annotations::Keep,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    }
}

fn change(minor: u8) -> Lower {
    Lower {
        version: v(minor),
        flatten: None,
    }
}

/// Lowered, saved and opened again: at the target nothing is left to convert or refuse.
fn lowered(source: &[u8], change: &Lower) -> (Lowered, Document) {
    let mut doc = open(source);
    let report = lower(&mut doc, change, &limits()).unwrap();
    let out = open(&doc.save(&SaveOptions::default()).unwrap().bytes);
    let left: Vec<String> = census(&out, change.version, &limits())
        .unwrap()
        .features
        .iter()
        .filter(|found| found.class != Class::Keep)
        .map(|found| found.feature.name())
        .collect();
    assert_eq!(left, Vec::<String>::new());
    assert_eq!(out.version(), change.version);
    (report, out)
}

/// The refusal of `lower`; the document is unchanged.
fn refusal(source: &[u8], change: &Lower) -> Error {
    let mut doc = open(source);
    let error = lower(&mut doc, change, &limits()).unwrap_err();
    assert_eq!(error.code, LOWER, "{error}");
    assert_eq!(doc.store().changed().count(), 0);
    error
}

/// The refused features of the census.
fn refused(source: &[u8], minor: u8) -> Vec<String> {
    census(&open(source), v(minor), &limits())
        .unwrap()
        .features
        .iter()
        .filter(|found| found.class == Class::Refuse)
        .map(|found| found.feature.name())
        .collect()
}

fn picture(doc: &Document) -> Vec<ifpdf_render::Samples> {
    let page = doc.page(1).unwrap().unwrap();
    let mut options = ifpdf_render::Options::new(72);
    options.process = ifpdf_render::Process::Rgb;
    let [gray, rgb, cmyk] = [GRAY, RGB, COATED].map(Arc::<[u8]>::from);
    options.profiles = ifpdf_render::Profiles::new(gray, rgb.clone(), cmyk, rgb);
    let rendered = ifpdf_render::render(doc, &page, &options).unwrap();
    let planes = rendered.plates.planes;
    planes.into_iter().map(|plane| plane.samples).collect()
}

fn dict(doc: &Document, number: u32) -> Dict {
    let parsed = doc.get(id(number)).unwrap().unwrap();
    match &parsed.body {
        Body::Object(Object::Dict(dict)) => dict.clone(),
        Body::Stream(stream) => stream.dict.clone(),
        other => panic!("{other:?}"),
    }
}

/// The bits, the components and the rows of an image as the renderer reads them.
fn samples(doc: &Document, number: u32) -> (u8, u8, Vec<u8>) {
    let page = doc.page(1).unwrap().unwrap();
    let options = ifpdf_content::Options::default();
    let interpreter = Interpreter::new(doc, options).unwrap().value;
    let value = doc.value(id(number)).unwrap().unwrap();
    let image = interpreter.image(&page, &value).unwrap();
    let mut work = Work::new(1 << 24);
    let limits = ifpdf_image::Limits::default();
    let mut opened = ifpdf_image::open(doc, &image, None, &limits, &mut work).unwrap();
    let mut rows = Vec::new();
    let take = |_, row: &[u8]| {
        rows.extend_from_slice(row);
        Flow::Continue
    };
    opened.rows(&mut work, take).unwrap();
    let layout = opened.layout();
    (layout.bits, layout.components, rows)
}

const JPX: &str = "/Type /XObject /Subtype /Image /Filter /JPXDecode";

/// `/Decode` acts beside `/ColorSpace` and is ignored without it (ISO 32000-2, 7.4.9); the image
/// is on no page.
#[test]
fn a_jpeg_2000_image_keeps_its_samples_and_its_decode() {
    for (space, kept) in [("/ColorSpace /DeviceGray", true), ("", false)] {
        let mut objects = page("", "", "");
        let keys = format!("{JPX} /Width 37 /Height 23 /Decode [1 0] /DL 9 {space}");
        objects.push((5, stream(&keys, jpx!("gray8_53"))));
        let source = file("1.7", "", &objects);
        let (report, out) = lowered(&source, &change(4));
        assert_eq!((report.images, report.warnings.len()), (1, 0));
        assert_eq!(samples(&out, 5), samples(&open(&source), 5));
        let dict = dict(&out, 5);
        assert_eq!(dict.contains_key(b"Decode"), kept, "{space}");
        assert!(!dict.contains_key(b"DL"));
        assert_eq!(dict.get(b"BitsPerComponent"), Some(&Object::Int(8)));
    }
}

/// `/Indexed` data of 3 bits are written with 8, and `/Decode` maps the highest sample of the depth
/// (ISO 32000-2, 7.4.9, 8.9.5.2): it still gives each index its colour. Expected: the input without
/// `/Decode`, whose palette is in the order the array gives.
#[test]
fn an_indexed_jpeg_2000_image_of_3_bits_keeps_its_colours() {
    let palette = [
        "000000", "ff0000", "00ff00", "0000ff", "00ffff", "ff00ff", "808080", "ffffff",
    ];
    let source = |palette: &str, decode: &str| {
        let keys = format!(
            "{JPX} /Width 16 /Height 16 /ColorSpace [/Indexed /DeviceRGB 7 <{palette}>] {decode}"
        );
        file("1.7", "", &painted("", vec![(5, stream(&keys, INDEX3))]))
    };
    let mut turned = palette;
    turned.reverse();
    for (decode, order) in [("[0 7]", palette), ("[7 0]", turned)] {
        let (_, out) = lowered(
            &source(&palette.concat(), &format!("/Decode {decode}")),
            &change(4),
        );
        let expected = picture(&open(&source(&order.concat(), "")));
        assert!(picture(&out) == expected, "{decode}");
    }
}

/// The space of the data under a page with a `/DefaultRGB` that is not sRGB.
#[test]
fn a_jpeg_2000_image_without_a_space_keeps_its_picture() {
    let romm = ifpdf_color::builtin_romm_rgb_profile();
    for (name, data, width, height, color) in [
        ("gray8_53", jpx!("gray8_53"), 37, 23, JpxColor::SGray),
        // The decoder corrects its tile-parts and says so: most files of the public set.
        (
            "gray8_tp_tnsot",
            jpx!("gray8_tp_tnsot"),
            40,
            30,
            JpxColor::SGray,
        ),
        ("rgb8_97_ict", jpx!("rgb8_97_ict"), 96, 64, JpxColor::SRgb),
        ("cmyk8_53", jpx!("cmyk8_53"), 40, 30, JpxColor::Cmyk),
        ("sub420", jpx!("sub420"), 16, 8, JpxColor::SYcc),
        (
            "enum14",
            jpx!("enum14"),
            96,
            64,
            JpxColor::Lab(ifpdf_image::LabRange::new([0.0; 4])),
        ),
    ] {
        let keys = format!("{JPX} /Width {width} /Height {height}");
        let source = file(
            "1.7",
            "",
            &painted(
                "/ColorSpace << /DefaultRGB [/ICCBased 6 0 R] >>",
                vec![(5, stream(&keys, data)), (6, stream("/N 3", romm))],
            ),
        );
        let doc = open(&source);
        let kind = |color: &JpxColor| std::mem::discriminant(color);
        let page = doc.page(1).unwrap().unwrap();
        let it = Interpreter::new(&doc, ifpdf_content::Options::default()).unwrap();
        let value = doc.value(id(5)).unwrap().unwrap();
        let image = it.value.image(&page, &value).unwrap();
        let limits = ifpdf_image::Limits::default();
        let opened =
            ifpdf_image::open(&doc, &image, None, &limits, &mut Work::new(1 << 24)).unwrap();
        let read = opened.layout().jpx.unwrap();
        assert_eq!(kind(&read), kind(&color), "{name}: the fixture");
        let (_, out) = lowered(&source, &change(4));
        assert!(dict(&out, 5).contains_key(b"ColorSpace"), "{name}");
        assert!(picture(&out) == picture(&doc), "{name}: the picture");
    }
}

/// The mask of an image is DeviceGray (ISO 32000-2, Table 143); painted by `Do` as well, it needs
/// the space of its data.
#[test]
fn a_jpeg_2000_soft_mask_is_device_gray() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /SMask 6 0 R";
    let objects = |content: &str, xobjects: &str| {
        let resources = format!("/XObject << /I 5 0 R {xobjects} >>");
        let mut objects = page(&resources, "", content);
        objects.push((5, stream(image, &[0, 0, 255])));
        let keys = format!("{JPX} /Width 37 /Height 23");
        objects.push((6, stream(&keys, jpx!("gray8_53"))));
        file("1.7", "", &objects)
    };
    let source = objects(DO, "");
    let (_, out) = lowered(&source, &change(4));
    let space = dict(&out, 6).get(b"ColorSpace").cloned();
    assert_eq!(
        space.as_ref().and_then(Object::as_name),
        Some(&b"DeviceGray"[..])
    );
    assert!(picture(&out) == picture(&open(&source)));

    let error = refusal(
        &objects(&format!("{DO} q 9 0 0 9 0 0 cm /M Do Q"), "/M 6 0 R"),
        &change(4),
    );
    assert_eq!(error.object, Some(id(6)));
    assert!(error.text.contains("/SMask"), "{error}");
}

/// Above 8 bits: the nearest 8-bit sample, computed here from the rows of the input.
#[test]
fn deep_samples_are_rounded() {
    let deep: Vec<u8> = (0..32u32)
        .flat_map(|i| ((i * 2113 + 129) as u16).to_be_bytes())
        .collect();
    let plain = "/Type /XObject /Subtype /Image /Width 8 /Height 4 /BitsPerComponent 16 /ColorSpace /DeviceGray /Decode [1 0]";
    let coded = format!("{JPX} /Width 33 /Height 21 /ColorSpace /DeviceGray /Decode [1 0]");
    for (keys, data) in [(plain, deep.as_slice()), (&coded, jpx!("gray12"))] {
        let mut objects = page("", "", "");
        objects.push((5, stream(keys, data)));
        let source = file("1.7", "", &objects);
        let (bits, components, rows) = samples(&open(&source), 5);
        assert_eq!((bits, components), (16, 1));
        let nearest: Vec<u8> = rows
            .chunks(2)
            .map(|pair| {
                let value = f64::from(u16::from_be_bytes([pair[0], pair[1]]));
                (value * 255.0 / 65535.0).round() as u8
            })
            .collect();
        let (report, out) = lowered(&source, &change(4));
        assert_eq!(samples(&out, 5), (8, 1, nearest));
        assert!(dict(&out, 5).contains_key(b"Decode"));
        let codes: Vec<_> = report.warnings.iter().map(|w| (w.code, w.object)).collect();
        assert_eq!(codes, [("version.changed", Some(id(5)))]);
        let text = &report.warnings[0].text;
        assert!(text.contains(" 1 image of "), "{text}");
    }
    let mut objects = page("", "", "");
    let keys = format!("{plain} /Mask [0 100]");
    objects.push((5, stream(&keys, &deep)));
    let source = file("1.7", "", &objects);
    assert_eq!(refused(&source, 4).len(), 1);
    assert_eq!(refusal(&source, &change(4)).object, Some(id(5)));
}

/// JBIG2 with `/JBIG2Globals` to PDF 1.3.
#[test]
fn a_jbig2_image_keeps_its_picture() {
    let keys = "/Type /XObject /Subtype /Image /Width 32 /Height 8 /BitsPerComponent 1 /ColorSpace /DeviceGray /Filter /JBIG2Decode /DecodeParms << /JBIG2Globals 6 0 R >>";
    let source = file(
        "1.7",
        "",
        &painted("", vec![(5, stream(keys, JBIG2)), (6, stream("", GLOBALS))]),
    );
    let (_, out) = lowered(&source, &change(3));
    let filter = dict(&out, 5).get(b"Filter").cloned();
    assert_eq!(
        filter.as_ref().and_then(Object::as_name),
        Some(&b"CCITTFaxDecode"[..])
    );
    assert!(picture(&out) == picture(&open(&source)));
}

/// The opacity of the data has no form yet: refused by the census and by the lowering.
#[test]
fn opacity_in_the_data_is_refused() {
    let keys = format!("{JPX} /Width 24 /Height 12 /ColorSpace /DeviceGray /SMaskInData 1");
    let source = file(
        "1.7",
        "",
        &painted("", vec![(5, stream(&keys, jpx!("gray_alpha_cdef")))]),
    );
    assert_eq!(refused(&source, 4).len(), 1);
    let error = refusal(&source, &change(4));
    assert_eq!(error.object, Some(id(5)));
    assert!(error.text.contains("/SMaskInData"), "{error}");
}

const DESCRIPTOR: &str = "/Type /FontDescriptor /FontName /AAAAAA+Test /Flags 32 /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80";

/// A page of text in the font 5 with the OpenType program 7 (its descriptor is 6).
fn text(font: &str, shown: &str, program: &[u8]) -> Vec<u8> {
    let content = format!("0 g BT /F 40 Tf 10 20 Td {shown} Tj ET");
    let mut objects = page("/Font << /F 5 0 R >>", "", &content);
    objects.extend([
        (5, font.as_bytes().to_vec()),
        (
            6,
            format!("<< {DESCRIPTOR} /FontFile3 7 0 R >>").into_bytes(),
        ),
        (7, stream("/Subtype /OpenType", program)),
        (
            8,
            b"<< /Type /Font /Subtype /CIDFontType0 /BaseFont /AAAAAA+Test /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 600 /FontDescriptor 6 0 R >>".to_vec(),
        ),
    ]);
    if !font.contains("8 0 R") {
        objects.pop();
    }
    file("1.7", "", &objects)
}

fn simple(subtype: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /{subtype} /BaseFont /AAAAAA+Test /FirstChar 65 /LastChar 66 /Widths [600 600] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>"
    )
}

/// Each OpenType program in the form of ISO 32000-2, Table 124; the glyphs stay.
#[test]
fn an_opentype_program_takes_the_form_of_its_tables() {
    let composite = "<< /Type /Font /Subtype /Type0 /BaseFont /AAAAAA+Test /Encoding /Identity-H /DescendantFonts [8 0 R] >>".to_owned();
    let bare = page("", "", "");
    let blank = picture(&open(&file("1.7", "", &bare)));
    for (font, shown, program, key, subtype) in [
        (
            simple("Type1"),
            "(AB)",
            font!("otf-cff.otf"),
            "FontFile3",
            Some(&b"Type1C"[..]),
        ),
        (
            composite,
            "<00010002>",
            font!("otf-cid.otf"),
            "FontFile3",
            Some(b"CIDFontType0C"),
        ),
        (
            simple("TrueType"),
            "(AB)",
            font!("pdfetest-sans.ttf"),
            "FontFile2",
            None,
        ),
    ] {
        let source = text(&font, shown, program);
        let (report, out) = lowered(&source, &change(4));
        assert_eq!((report.fonts, report.warnings.len()), (1, 0));
        assert!(dict(&out, 6).contains_key(key.as_bytes()), "{font}");
        let program = dict(&out, 7);
        let written = program.get(b"Subtype").and_then(Object::as_name);
        assert_eq!(written, subtype, "{font}");
        let length = program.get(b"Length1").and_then(Object::as_int);
        assert_eq!(length.is_some(), subtype.is_none(), "{font}");
        let before = picture(&open(&source));
        assert!(before != blank, "{font}: the text is drawn");
        assert!(picture(&out) == before, "{font}: the picture");
    }

    // The same program with its `CFF ` table named `CFF2`.
    let mut program = font!("otf-cff.otf").to_vec();
    let at = program.windows(4).position(|tag| tag == b"CFF ").unwrap();
    program[at..at + 4].copy_from_slice(b"CFF2");
    let source = text(&simple("Type1"), "(AB)", &program);
    assert_eq!(refused(&source, 4).len(), 1);
    let error = refusal(&source, &change(4));
    assert_eq!(error.object, Some(id(6)));
    assert!(error.text.contains("CFF2"), "{error}");
}

/// One page with every feature the lowering converts or keeps.
fn every() -> Vec<u8> {
    let mut objects = page(
        "/XObject << /I 5 0 R /D 10 0 R /J 11 0 R /M 13 0 R >> /Font << /F 14 0 R >> /ExtGState << /G 17 0 R >> /Properties << /O 18 0 R >>",
        "",
        &format!("/OC /O BDC {DO} EMC /G gs 0 0 1 rg 5 5 40 40 re f"),
    );
    objects[0].1 =
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [18 0 R] /D << >> >> >>".to_vec();
    let keys = format!("{JPX} /Width 37 /Height 23");
    let deep = "/Type /XObject /Subtype /Image /Width 2 /Height 1 /BitsPerComponent 16 /ColorSpace /DeviceGray /SMask 6 0 R";
    let jbig2 = "/Type /XObject /Subtype /Image /Width 32 /Height 8 /BitsPerComponent 1 /ImageMask true /Filter /JBIG2Decode";
    let rgb = format!("{JPX} /Width 96 /Height 64");
    objects.extend([
        (5, stream(&keys, jpx!("gray8_53"))),
        (6, stream(&keys, jpx!("gray8_53"))),
        (10, stream(deep, &[1, 2, 3, 4])),
        (11, stream(jbig2, JBIG2)),
        (13, stream(&rgb, jpx!("rgb8_97_ict"))),
        (14, simple("Type1").replace("6 0 R", "15 0 R").into_bytes()),
        (
            15,
            format!("<< {DESCRIPTOR} /FontFile3 16 0 R >>").into_bytes(),
        ),
        (16, stream("/Subtype /OpenType", font!("otf-cff.otf"))),
        (17, b"<< /Type /ExtGState /ca 0.5 >>".to_vec()),
        (18, b"<< /Type /OCG /Name (a) >>".to_vec()),
    ]);
    file("1.7", "", &objects)
}

/// Every step at once, at each target: what is written needs no further step, and its bytes do
/// not depend on the threads.
#[test]
fn a_file_with_every_feature_is_lowered_whole() {
    let source = every();
    for minor in [3, 4, 5] {
        let mut order = change(minor);
        order.flatten = (minor == 3).then(flatten);
        lowered(&source, &order);
        let [one, many] = [1, 8].map(|threads| {
            let mut doc = open(&source);
            lower_threads(&mut doc, &order, &limits(), threads).unwrap();
            doc.save(&SaveOptions::default()).unwrap().bytes.to_vec()
        });
        assert!(one == many, "1.{minor}");
    }
}

/// A page of `version` with the annotation 5, its appearance 6 and more objects.
fn annotated(version: &str, annotation: &str, form: &str, more: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let mut objects = page("", "/Annots [5 0 R]", "");
    let form = format!("/Type /XObject /Subtype /Form /BBox [0 0 60 40] {form}");
    objects.extend([
        (
            5,
            format!("<< /Type /Annot /Rect [10 10 70 50] /AP << /N 6 0 R >> {annotation} >>")
                .into_bytes(),
        ),
        (6, stream(&form, b"0 1 1 rg 0 0 60 40 re f")),
    ]);
    objects.extend(more);
    file(version, "", &objects)
}

/// ISO 32000-2, Table 166: `/BM` of an annotation is a key of PDF 2.0, and the renderer applies it in
/// every version: the lowering keeps it for a reader that draws the output as the input, or refuses;
/// a mode that is printed is never lost without a word.
#[test]
fn an_annotation_blend_mode_is_kept_or_refused() {
    const NAME: &str = "an annotation /BM";
    let blend = "/Subtype /Square /F 4 /BM /Multiply";
    let own = |version: &str| {
        let mut objects = page("", "/Annots [5 0 R]", "");
        let annotation = format!("<< /Type /Annot /Rect [10 10 70 50] /C [0 1 1] {blend} >>");
        objects.push((5, annotation.into_bytes()));
        file(version, "", &objects)
    };
    let source = annotated("2.0", blend, "", vec![]);
    assert_eq!(refused(&source, 6), [NAME]);
    assert_eq!(refusal(&source, &change(6)).object, Some(id(5)));
    for source in [source, own("2.0"), own("1.7")] {
        let found = census(&open(&source), v(3), &limits()).unwrap().features;
        let places: Vec<_> = (found.iter())
            .filter(|found| found.feature.name() == NAME)
            .map(|found| (found.class, found.places.len(), found.places[0].object))
            .collect();
        assert_eq!(places, [(Class::Refuse, 1, Some(id(5)))]);
    }
    let square = "/Subtype /Square /F 4";
    for (version, keys) in [
        ("1.7", blend),
        ("2.0", "/Subtype /Square /F 4 /BM /Normal /ca 0.5"),
    ] {
        let source = annotated(version, keys, "", vec![]);
        let (report, out) = lowered(&source, &change(4));
        assert_eq!(report.warnings, [], "{version} {keys}");
        let drawn = picture(&out);
        assert!(drawn == picture(&open(&source)), "{version} {keys}");
        let twin = picture(&open(&annotated(version, square, "", vec![])));
        assert_eq!(drawn != twin, keys == blend, "{version} {keys}");
    }
    for change in to_13() {
        refusal(&annotated("1.7", blend, "", vec![]), &change);
        assert_eq!(refusal(&own("1.7"), &change).object, Some(id(5)));
        let unprinted = blend.replace("/F 4", "/F 0");
        let (report, out) = lowered(&annotated("1.7", &unprinted, "", vec![]), &change);
        let codes: Vec<_> = report.warnings.iter().map(|warning| warning.code).collect();
        assert_eq!(codes, ["flatten.annotation_view"]);
        let mode = dict(&out, 5).get(b"BM").cloned();
        assert!(mode.is_none_or(|mode| mode.as_name() == Some(b"Normal")));
    }
}

/// Text strings are converted by their keys; byte strings and every other object stay.
#[test]
fn a_pdf_2_file_loses_its_utf_8_strings_and_nothing_else() {
    let mut objects = page("", "/OutputIntents [<< /S /X >>]", "");
    let signature =
        b"<< /Type /Sig /Filter /X /ByteRange [0 1 2 3] /Contents <EFBBBF41> /Name <EFBBBF41> >>"
            .to_vec();
    objects.extend([
        (5, b"<< /Title <EFBBBFD096> /Kept <EFBBBF41> >>".to_vec()),
        (6, signature),
        (7, b"<< /Title 8 0 R /Dest <EFBBBF41> >>".to_vec()),
        (8, b"<EFBBBF42>".to_vec()),
        (9, b"[/Indexed /DeviceGray 1 <EFBBBF41>]".to_vec()),
        (
            10,
            b"<< /Names [<EFBBBF41> 9 0 R] /Type /ExtGState /UseBlackPtComp /ON /HTO [0 0] >>"
                .to_vec(),
        ),
    ]);
    let trailer = "/Info 5 0 R /ID [<EFBBBF414243444546474849> <EFBBBF414243444546474849>]";
    let source = file("2.0", trailer, &objects);
    let mut doc = open(&source);
    let before: BTreeMap<u32, String> = (1..=10).map(|n| (n, body(&doc, n))).collect();
    let report = lower(&mut doc, &change(6), &limits()).unwrap();
    assert_eq!(report.strings, 3);
    let texts: Vec<_> = report.warnings.iter().map(|w| (w.code, w.object)).collect();
    // `/UseBlackPtComp`, `/HTO`, the `/OutputIntents` of the page: a line each.
    assert_eq!(
        texts,
        [
            ("version.changed", Some(id(10))),
            ("version.changed", Some(id(10))),
            ("version.changed", Some(id(3)))
        ]
    );
    let changed: Vec<u32> = (1..=10).filter(|n| body(&doc, *n) != before[n]).collect();
    assert_eq!(changed, [5, 8]);
    let title = dict(&doc, 5).get(b"Title").cloned();
    assert_eq!(title, Some(Object::Str(b"\xFE\xFF\x04\x16".to_vec())));
    let saved = open(&doc.save(&SaveOptions::default()).unwrap().bytes);
    let kept = saved.store().trailer().get(b"ID").cloned();
    let Some(Object::Array(ids)) = kept else {
        panic!("{kept:?}");
    };
    assert_eq!(
        ids.first(),
        Some(&Object::Str(b"\xEF\xBB\xBFABCDEFGHI".to_vec()))
    );
}

fn body(doc: &Document, number: u32) -> String {
    format!("{:?}", doc.get(id(number)).unwrap().unwrap().body)
}

/// ISO 32000-2, Table 97: `/VE` is a key of PDF 1.6.
#[test]
fn a_visibility_expression_stays_with_a_warning() {
    let membership = "<< /Type /OCMD /OCGs 7 0 R /VE [/Not 7 0 R] >>";
    let resources = format!("/Properties << /A 6 0 R /B {membership} >>");
    let mut objects = page(&resources, "", "/OC /A BDC 0 g 0 0 9 9 re f EMC");
    objects[0].1 =
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [7 0 R] /D << >> >> >>".to_vec();
    objects.extend([
        (6, membership.into()),
        (7, b"<< /Type /OCG /Name (a) >>".to_vec()),
    ]);
    let source = file("1.7", "", &objects);
    let (report, out) = lowered(&source, &change(5));
    for number in [3, 6] {
        assert_eq!(body(&out, number), body(&open(&source), number));
    }
    let [warning] = report.warnings.as_slice() else {
        panic!("{:?}", report.warnings);
    };
    assert_eq!(
        (warning.code, warning.object),
        ("version.changed", Some(id(3)))
    );
    assert!(warning.text.contains(" 2 places"), "{}", warning.text);
}

/// The two calls below PDF 1.4: without the flattening parameters and with them.
fn to_13() -> [Lower; 2] {
    let mut with = change(3);
    with.flatten = Some(flatten());
    [change(3), with]
}

/// L2561: a page without transparency keeps no key of it, whatever else the step edits.
#[test]
fn keys_of_transparency_leave_a_document_without_transparent_pages() {
    let keys = format!("{JPX} /Width 96 /Height 64 /ColorSpace /DeviceRGB /SMask 6 0 R");
    let mut objects = page(
        "/XObject << /I 5 0 R >> /ExtGState << /G 7 0 R >>",
        "",
        "0 g 0 0 9 9 re f",
    );
    objects.extend([
        (5, stream(&keys, jpx!("rgb8_97_ict"))),
        (
            6,
            stream(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                &[128],
            ),
        ),
        (7, b"<< /Type /ExtGState /ca 0.5 >>".to_vec()),
    ]);
    let source = file("1.7", "", &objects);
    for change in to_13() {
        let (report, out) = lowered(&source, &change);
        assert_eq!((report.images, report.warnings.len()), (1, 0));
        assert!(!dict(&out, 5).contains_key(b"SMask"));
        let state = dict(&out, 7).get(b"ca").cloned();
        assert!(state.is_none_or(|ca| ca == Object::Int(1)));
    }
}

/// What only a screen shows: a markup annotation stays with its appearance, a widget loses the
/// keys; each has its line.
#[test]
fn an_annotation_that_does_not_print_stays() {
    let state =
        "/Resources << /ExtGState << /G << /BM /Multiply >> >> >> /Group << /S /Transparency >>";
    for (subtype, code, stays) in [
        (
            "/Highlight /QuadPoints [10 50 70 50 10 10 70 10]",
            "version.changed",
            true,
        ),
        ("/Widget /FT /Tx /T (a)", "flatten.annotation_view", false),
    ] {
        let source = annotated("1.7", &format!("/Subtype {subtype}"), state, vec![]);
        for change in to_13() {
            let (report, out) = lowered(&source, &change);
            let lines: Vec<_> = report.warnings.iter().map(|w| w.code).collect();
            assert_eq!(lines, [code]);
            let page = out.page(1).unwrap().unwrap();
            assert_eq!(page.annotations().unwrap().value.len(), 1);
            assert_eq!(dict(&out, 6).contains_key(b"Group"), stays, "{subtype}");
        }
    }
}

/// A place that cannot be edited is no refusal: the document passes with its keys.
#[test]
fn two_pages_with_one_array_of_annotations_pass() {
    let mut objects = page("/ExtGState << /G 7 0 R >>", "/Annots 6 0 R", "");
    objects[1].1 = b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>".to_vec();
    objects.extend([
        (
            5,
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /Annots 6 0 R >>".to_vec(),
        ),
        (
            6,
            b"[<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Border [0 0 0] >>]".to_vec(),
        ),
        (7, b"<< /Type /ExtGState /ca 0.5 >>".to_vec()),
    ]);
    let source = file("1.7", "", &objects);
    for change in to_13() {
        let (report, out) = lowered(&source, &change);
        let lines: Vec<_> = report.warnings.iter().map(|w| w.code).collect();
        assert_eq!(lines, ["version.changed"], "{:?}", report.warnings);
        assert_eq!(body(&out, 7), body(&open(&source), 7));
    }
}
