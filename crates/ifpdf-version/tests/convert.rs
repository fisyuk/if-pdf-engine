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

/// A message of the decoder that leaves the samples whole is no damage under another filter
/// either.
#[test]
fn a_jpeg_2000_image_under_flate_with_a_message_is_converted() {
    let data = jpx!("gray8_tp_tnsot");
    // Zlib of one stored block (RFC 1950, RFC 1951, 3.2.4).
    let length = u16::try_from(data.len()).unwrap();
    let mut zlib = vec![0x78, 0x01, 0x01];
    zlib.extend_from_slice(&length.to_le_bytes());
    zlib.extend_from_slice(&(!length).to_le_bytes());
    zlib.extend_from_slice(data);
    let (a, b) = data.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65_521;
        (a, (b + a) % 65_521)
    });
    zlib.extend_from_slice(&(b << 16 | a).to_be_bytes());
    let keys = "/Type /XObject /Subtype /Image /Filter [/FlateDecode /JPXDecode] \
                /Width 40 /Height 30";
    let source = file("1.7", "", &painted("", vec![(5, stream(keys, &zlib))]));
    let (_, out) = lowered(&source, &change(4));
    assert!(picture(&out) == picture(&open(&source)));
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
    // `/BPC` counts where the full name is absent, and no abbreviation stays beside the new keys.
    let alone = plain.replace("/BitsPerComponent", "/BPC");
    let short = "/Type /XObject /Subtype /Image /W 8 /H 4 /BPC 16 /CS /DeviceGray /Decode [1 0]";
    for (keys, data) in [
        (plain, deep.as_slice()),
        (&alone, &deep),
        (short, &deep),
        (&coded, jpx!("gray12")),
    ] {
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
        let written = dict(&out, 5);
        assert!(written.contains_key(b"Decode"));
        for (key, short) in [("Width", "W"), ("Height", "H"), ("BitsPerComponent", "BPC")] {
            assert!(written.contains_key(key.as_bytes()), "{keys}");
            assert!(!written.contains_key(short.as_bytes()), "{keys}");
        }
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

/// `/G`, `/RGB` and `/CMYK`, which ISO 32000-2, 8.9.7, has for inline images alone, as the space of
/// an image XObject: read as the page run reads them, with its repair in the report. Another name is
/// refused.
#[test]
fn a_short_name_of_a_space_is_read_as_a_page_run_reads_it() {
    let short = "/W 8 /H 4 /BPC 16 /CS";
    let long = "/Width 8 /Height 4 /BitsPerComponent 16 /ColorSpace";
    let source = |keys: &str, name: &str, data: &[u8]| {
        let keys = format!("/Type /XObject /Subtype /Image {keys} /{name}");
        file("1.7", "", &painted("", vec![(5, stream(&keys, data))]))
    };
    for (name, components) in [("G", 1u8), ("RGB", 3), ("CMYK", 4)] {
        // Two equal bytes: the sample of 8 bits is the same number.
        let eight: Vec<u8> = (0..32 * u32::from(components))
            .map(|i| (i * 37 + 5) as u8)
            .collect();
        let deep: Vec<u8> = eight.iter().flat_map(|&byte| [byte, byte]).collect();
        for keys in [short, long] {
            let source = source(keys, name, &deep);
            let doc = open(&source);
            let mut interpreter = Interpreter::new(&doc, Default::default()).unwrap().value;
            interpreter.set_gs_reading(true);
            let page = doc.page(1).unwrap().unwrap();
            let run = interpreter.run(&page, &mut ifpdf_content::NoSink).unwrap();
            let repair = (run.repairs.iter())
                .find(|repair| repair.text.contains(&format!("/{name} is an")))
                .unwrap();
            let (report, out) = lowered(&source, &change(4));
            assert_eq!(samples(&out, 5), (8, components, eight.clone()));
            assert!(picture(&out) == picture(&doc), "{keys} /{name}");
            let codes: Vec<_> = report.warnings.iter().map(|w| (w.code, w.object)).collect();
            let own = Some(id(5));
            assert_eq!(codes, [("version.changed", own), (repair.code, own)]);
            let text = &report.warnings[1].text;
            assert!(text.ends_with(&repair.text), "{text}");
        }
    }
    let error = refusal(&source(short, "Gray", &[7; 64]), &change(4));
    assert_eq!((&*error.code, error.object), ("version.lower", Some(id(5))));
    assert!(error.text.contains("colour space /Gray"), "{error:?}");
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

/// Opacity in JPEG 2000 data (ISO 32000-2, 7.4.9, Table 87): from PDF 1.4 on an `/SMask`, below it
/// nothing but a flattened page keeps it.
#[test]
fn opacity_in_the_data_becomes_a_soft_mask() {
    let palette: String = (0..=255u8)
        .map(|i| format!("{i:02x}{:02x}{:02x}", 255 - i, i / 2))
        .collect();
    let indexed = format!("[/Indexed /DeviceRGB 255 <{palette}>]");
    let mask = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray";
    let image = |size: &str, space: &str, keys: &str, data: &[u8]| {
        let keys = format!("{JPX} {size} /ColorSpace {space} {keys}");
        vec![(5, stream(&keys, data)), (6, stream(mask, &[99]))]
    };
    let (small, cdef) = ("/Width 24 /Height 12", jpx!("gray_alpha_cdef"));
    let none = image(
        "/Width 37 /Height 23",
        "/DeviceGray",
        "/SMaskInData 1",
        jpx!("gray8_53"),
    );
    let premultiplied = image(small, "/DeviceGray", "/SMaskInData 2", cdef);
    // `cdef` of the fixture says 1: value 2 against it is read as gs reads it, with a line.
    let against = vec!["pdf.gs_repair"];
    // The image; whether it has an `/SMask` and the numbers of `/Matte`; the lines.
    for (name, objects, soft, matte, lines) in [
        (
            "1",
            image(small, "/DeviceGray", "/SMaskInData 1", cdef),
            true,
            0,
            vec![],
        ),
        ("2", premultiplied.clone(), true, 0, against.clone()),
        (
            "2 over /Indexed",
            image(small, &indexed, "/SMaskInData 2", cdef),
            true,
            3,
            against.clone(),
        ),
        (
            "an /SMask beside",
            image(small, "/DeviceGray", "/SMaskInData 2 /SMask 6 0 R", cdef),
            true,
            0,
            vec![],
        ),
        ("no opacity", none, false, 0, against),
    ] {
        let source = file("1.7", "", &painted("", objects));
        let (report, out) = lowered(&source, &change(4));
        let found: Vec<_> = report.warnings.iter().map(|w| w.code).collect();
        assert_eq!(found, lines, "{name}");
        assert!(report.warnings.iter().all(|w| w.object == Some(id(5))));
        let written = dict(&out, 5);
        assert!(!written.contains_key(b"SMaskInData"), "{name}");
        assert_eq!(written.contains_key(b"SMask"), soft, "{name}");
        if let Some(Object::Ref(mask)) = written.get(b"SMask") {
            let numbers = match dict(&out, mask.num).get(b"Matte") {
                Some(Object::Array(items)) => items.len(),
                _ => 0,
            };
            assert_eq!(numbers, matte, "{name}");
        }
        assert!(picture(&out) == picture(&open(&source)), "{name}");
    }

    // On no page: nothing is flattened.
    let mut objects = page("", "", "");
    objects.extend(premultiplied);
    let source = file("1.7", "", &objects);
    let (report, out) = lowered(&source, &change(3));
    let written = dict(&out, 5);
    assert!(!written.contains_key(b"SMask") && !written.contains_key(b"SMaskInData"));
    assert_eq!(samples(&out, 5), samples(&open(&source), 5));
    let [line] = report.warnings.as_slice() else {
        panic!("{:?}", report.warnings);
    };
    assert_eq!((line.code, line.object), ("version.changed", Some(id(5))));
    assert!(line.text.contains(" 1 image not written"), "{}", line.text);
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

/// ISO 32000-1, Table 119: `UniJIS-UTF16-V` is of PDF 1.5, `GBK2K-H` of 1.4; a newer CMap stands in
/// the file with its base (ISO 32000-2, 9.7.5.4), an older one stays a name.
#[test]
fn a_cmap_newer_than_the_target_stands_in_the_file() {
    // Every CID has a glyph, neighbours another one.
    let glyphs: Vec<u8> = (0..30_000u32)
        .flat_map(|cid| [0, (cid % 20 + 3) as u8])
        .collect();
    let source = |cmap: &str, order: &str, codes: &str| {
        let content = format!("0 g BT /F 30 Tf 30 40 Td <{codes}> Tj ET");
        let mut objects = page("/Font << /F 5 0 R >>", "", &content);
        let font = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /AAAAAA+Test /Encoding /{cmap} /DescendantFonts [8 0 R] >>"
        );
        let descendant = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /AAAAAA+Test /CIDSystemInfo << /Registry (Adobe) /Ordering ({order}) /Supplement 4 >> /DW 600 /FontDescriptor 6 0 R /CIDToGIDMap 9 0 R >>"
        );
        objects.extend([
            (5, font.into_bytes()),
            (
                6,
                format!("<< {DESCRIPTOR} /FontFile2 7 0 R >>").into_bytes(),
            ),
            (7, stream("", font!("pdfetest-sans.ttf"))),
            (8, descendant.into_bytes()),
            (9, stream("", &glyphs)),
        ]);
        file("1.7", "", &objects)
    };
    let japan = source("UniJIS-UTF16-V", "Japan1", "0041");
    let gb = source("GBK2K-H", "GB1", "4143");
    // The CMaps in the file, from the one the font names to its last base.
    for (source, minor, names) in [
        (&japan, 4, &["UniJIS-UTF16-V", "UniJIS-UTF16-H"][..]),
        (&gb, 3, &["GBK2K-H"]),
        (&gb, 4, &[]),
    ] {
        let (report, out) = lowered(source, &change(minor));
        assert_eq!(report.warnings, []);
        let mut held = dict(&out, 5).get(b"Encoding").cloned();
        for name in names {
            let Some(Object::Ref(at)) = held else {
                panic!("{name}: {held:?}");
            };
            let cmap = dict(&out, at.num);
            let written = cmap.get(b"CMapName").and_then(Object::as_name);
            assert_eq!(written, Some(name.as_bytes()));
            held = cmap.get(b"UseCMap").cloned();
        }
        let left = held.as_ref().and_then(Object::as_name);
        assert_eq!(left, names.is_empty().then_some(&b"GBK2K-H"[..]));
        assert!(picture(&out) == picture(&open(source)), "{names:?}");
    }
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

/// Text streams (ISO 32000-2, 7.9.3) and property lists in content, by the spellings of the mark
/// (7.3.4.2). XML is no text string (`/XFA`), and an `/OC` operator belongs to the optional content
/// step, which edits the same stream below PDF 1.5.
#[test]
fn utf_8_text_in_streams_and_in_content_is_converted() {
    let field =
        "<< /FT /Tx /T (f) /V 7 0 R /RV 8 0 R /AA << /K << /S /JavaScript /JS 9 0 R >> >> >>";
    let content = "/OC /O BDC 0 g 5 5 20 20 re f EMC \
         /Span << /ActualText <EFBBBFD096> /X (\\357\\273\\277y) >> BDC 1 0 0 rg 30 5 9 9 re f EMC \
         /Span << /E (\\757\\273\\277z) /MCID 3 >> DP";
    let mut objects = page("/Properties << /O 12 0 R >>", "", content);
    objects[0].1 = b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] /XFA 10 0 R >> /OCProperties << /OCGs [12 0 R] /D << >> >> >>".to_vec();
    objects.extend([
        (6, field.into()),
        (7, stream("", b"\xEF\xBB\xBF\xD0\x96")),
        (8, stream("", b"plain")),
        (9, stream("/Filter /ASCIIHexDecode", b"EFBBBF41>")),
        (10, stream("", b"\xEF\xBB\xBF<a/>")),
        (12, b"<< /Type /OCG /Name (a) >>".to_vec()),
    ]);
    let source = file("2.0", "", &objects);
    for minor in [7, 4] {
        let (report, out) = lowered(&source, &change(minor));
        assert_eq!(report.strings, 4, "1.{minor}");
        assert!(report.warnings.iter().all(|w| w.code != "version.changed"));
        let texts = [7, 8, 9, 10].map(|number| decoded(&out, number));
        let expected: [&[u8]; 4] = [
            b"\xFE\xFF\x04\x16",
            b"plain",
            b"\xFE\xFF\0A",
            b"\xEF\xBB\xBF<a/>",
        ];
        assert_eq!(texts, expected);
        let page = out.page(1).unwrap().unwrap();
        let records =
            ifpdf_content::edit::operators(&out, ifpdf_content::edit::OpTarget::Page(&page));
        let records = records.unwrap();
        // The lists in the content, and whether the optional content is still there.
        let lists: Vec<&Dict> = (records.iter())
            .filter_map(|record| record.operands.get(1)?.as_dict())
            .collect();
        let [span, point] = lists.as_slice() else {
            panic!("{lists:?}");
        };
        let text = |dict: &Dict, key: &str| match dict.get(key.as_bytes()) {
            Some(Object::Str(bytes)) => bytes.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text(span, "ActualText"), b"\xFE\xFF\x04\x16");
        // A key of no table: its value may be a byte string.
        assert_eq!(text(span, "X"), b"\xEF\xBB\xBFy");
        assert_eq!(text(point, "E"), b"\xFE\xFF\0z");
        assert_eq!(point.get(b"MCID"), Some(&Object::Int(3)));
        let marks = records
            .iter()
            .filter(|record| record.name == b"BDC")
            .count();
        assert_eq!(marks, if minor == 7 { 2 } else { 1 });
        assert!(picture(&out) == picture(&open(&source)), "1.{minor}");
    }

    // Two parts of `/Contents`: the operator over both keeps its text; the operator whole in a part
    // that ends inside a string is edited beside that string.
    let marked = "/Span << /ActualText <EFBBBF41> >>";
    for (first, second, whole) in [
        (format!("0 g {marked}"), "BDC 9 9 9 9 re f EMC", false),
        (
            format!("0 g {marked} BDC 9 9 9 9 re f EMC [(ab"),
            "c)] 0 d",
            true,
        ),
    ] {
        let mut objects = page("", "", "");
        objects[2].1 =
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /Contents [4 0 R 5 0 R] >>"
                .to_vec();
        objects[3].1 = stream("", first.as_bytes());
        objects.push((5, stream("", second.as_bytes())));
        let source = file("2.0", "", &objects);
        for minor in [7, 4] {
            let (report, out) = lowered(&source, &change(minor));
            assert_eq!(report.strings, usize::from(whole));
            assert_eq!(decoded(&out, 5), second.as_bytes());
            assert!(picture(&out) == picture(&open(&source)), "1.{minor}");
            if whole {
                assert!(report.warnings.is_empty(), "{:?}", report.warnings);
                let page = out.page(1).unwrap().unwrap();
                let target = ifpdf_content::edit::OpTarget::Page(&page);
                let records = ifpdf_content::edit::operators(&out, target).unwrap();
                let list = (records.iter())
                    .find(|record| record.name == b"BDC")
                    .and_then(|record| record.operands.get(1)?.as_dict())
                    .unwrap();
                let text = list.get(b"ActualText");
                assert_eq!(text, Some(&Object::Str(b"\xFE\xFF\0A".to_vec())));
                assert!(decoded(&out, 4).ends_with(b"[(ab"));
                continue;
            }
            let [line] = report.warnings.as_slice() else {
                panic!("{:?}", report.warnings);
            };
            assert_eq!((line.code, line.object), ("version.changed", Some(id(4))));
            let what = "UTF-8 text of 1 marked-content sequence kept";
            assert!(line.text.contains(what), "{}", line.text);
            assert_eq!(decoded(&out, 4), first.as_bytes());
        }
    }

    // A form that only the resources of a later page name.
    let mut objects = page("", "", "");
    objects[1].1 = b"<< /Type /Pages /Count 2 /Kids [3 0 R 5 0 R] >>".to_vec();
    objects.extend([
        (5, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 80] /Contents 6 0 R /Resources << /XObject << /F 7 0 R >> >> >>".to_vec()),
        (6, stream("", b"/F Do")),
        (7, stream("/Type /XObject /Subtype /Form /BBox [0 0 100 80]", format!("{marked} BDC 9 9 9 9 re f EMC").as_bytes())),
    ]);
    let (report, _) = lowered(&file("2.0", "", &objects), &change(7));
    assert_eq!(report.strings, 1);
}

/// Content that cannot be read is no refusal at 1.5 and above, where nothing else reads it: a line
/// names the first of it, whatever the threads, and claims no UTF-8 text there. What reads well is
/// converted.
#[test]
fn content_that_cannot_be_read_is_named_apart_from_kept_text() {
    let mut objects = page("", "", "");
    objects[1].1 = b"<< /Type /Pages /Count 4 /Kids [5 0 R 6 0 R 7 0 R 8 0 R] >>".to_vec();
    let marked = "/Span << /ActualText <EFBBBF41> >>";
    for (number, content) in [(5, "9"), (6, "10"), (7, "[11 0 R 12"), (8, "13")] {
        let end = if number == 7 { "]" } else { "" };
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents {content} 0 R{end} >>"
        );
        objects.push((number, page.into_bytes()));
    }
    let broken = || stream("/Filter /ASCII85Decode", b"\x7F~>");
    objects.extend([
        (9, stream("", format!("{marked} BDC EMC").as_bytes())),
        (10, broken()),
        (11, stream("", marked.as_bytes())),
        (12, stream("", b"BDC EMC")),
        (13, broken()),
    ]);
    let source = file("2.0", "", &objects);
    for threads in [1, 8] {
        let mut doc = open(&source);
        let report = lower_threads(&mut doc, &change(7), &limits(), threads).unwrap();
        assert_eq!(report.strings, 1);
        let lines: Vec<_> = (report.warnings.iter())
            .map(|w| (w.code, w.object, w.text.split_once(": ").unwrap().1))
            .collect();
        let [kept, unread] = lines.as_slice() else {
            panic!("{lines:?}");
        };
        let text = "UTF-8 text of 1 marked-content sequence kept";
        assert_eq!(*kept, ("version.changed", Some(id(11)), text));
        assert_eq!((unread.0, unread.1), ("version.changed", Some(id(10))));
        let text = "marked-content sequences not searched for UTF-8 text: ";
        assert!(unread.2.starts_with(text), "{}", unread.2);
    }
}

/// The parts of a page share the budget of its content (`Limits::content`, `decoded`), each as often
/// as `/Contents` names it, with a filter or without: a page over it is named, one that fills it is
/// converted.
#[test]
fn a_page_over_the_budget_is_named_whatever_the_filters_of_its_parts() {
    let budget = 1000;
    let mut limits = limits();
    limits.content.decoded = budget;
    let list = "/Span << /ActualText <EFBBBF41> >> BDC EMC ";
    // One unfiltered stream many times; it and one with a filter.
    for (contents, fits) in [
        ("6 0 R ".repeat(9), true),
        ("6 0 R ".repeat(10), false),
        ("6 0 R ".repeat(4) + "7 0 R", true),
        ("6 0 R ".repeat(5) + "7 0 R", false),
    ] {
        let mut objects = page("", "", "");
        objects[2].1 = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents [5 0 R {contents}] >>"
        )
        .into_bytes();
        let hex = "20".repeat(500) + ">";
        objects.extend([
            (5, stream("", format!("{list:100}").as_bytes())),
            (6, stream("", &[b' '; 100])),
            (7, stream("/Filter /ASCIIHexDecode", hex.as_bytes())),
        ]);
        let mut doc = open(&file("2.0", "", &objects));
        let report = lower(&mut doc, &change(7), &limits).unwrap();
        let lines: Vec<_> = report.warnings.iter().map(|w| (w.code, &*w.text)).collect();
        let text = "marked-content sequences not searched for UTF-8 text: ";
        assert_eq!(report.strings, usize::from(fits), "{contents}: {lines:?}");
        assert_eq!(lines.len(), usize::from(!fits), "{contents}: {lines:?}");
        assert!(
            lines
                .iter()
                .all(|(code, line)| *code == "version.changed" && line.contains(text))
        );
    }
}

/// The decoded data of a stream.
fn decoded(doc: &Document, number: u32) -> Vec<u8> {
    let parsed = doc.get(id(number)).unwrap().unwrap();
    let Body::Stream(stream) = &parsed.body else {
        panic!("{number}");
    };
    let mut out = Vec::new();
    let mut work = Work::new(1 << 20);
    doc.decode(stream, 1 << 20, &mut work, |chunk| {
        out.extend_from_slice(chunk)
    })
    .unwrap();
    out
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

/// The elements of the arrays of membership dictionaries count against `walk`: one group named more
/// often than the limit allows refuses the change.
#[test]
fn a_membership_dictionary_longer_than_the_limit_is_refused() {
    let walk = 1000;
    let membership = format!("<< /Type /OCMD /OCGs [{}] >>", "7 0 R ".repeat(walk + 1));
    let group = (7, b"<< /Type /OCG /Name (a) >>".to_vec());
    let source = annotated(
        "1.7",
        &format!("/Subtype /Stamp /OC {membership}"),
        "",
        vec![group],
    );
    let mut doc = open(&source);
    let few = ifpdf_version::Limits { walk, ..limits() };
    let error = lower(&mut doc, &change(4), &few).unwrap_err();
    assert_eq!(error.code, LOWER, "{error}");
    assert!(
        error.text.contains("its membership dictionaries"),
        "{error}"
    );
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
