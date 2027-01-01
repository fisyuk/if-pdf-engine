//! The `/SMask` mask: the samples, sizes and `/Decode` numbers of a mask opened by `open_smask` are
//! the same as for the same stream drawn as a separate DeviceGray image; a dictionary not per ISO
//! 32000-2 Table 143 reads as the render reads it.

mod common;

use common::{Got, images, open, pdf, rows_of, stream};
use ifpdf_content::{Flow, Image};
use ifpdf_image::encode::{self, Encode, Shape};
use ifpdf_image::smask::{SMASK_NO_BPC, Soft, open_smask, read};
use ifpdf_image::{Error, Limits};
use ifpdf_model::Document;
use ifpdf_model::filter::Work;

/// The result of opening: rows, the `/Decode` numbers (as `Debug` text), `/Matte`.
struct Opened {
    got: Got,
    decode: String,
    matte: Option<Vec<f64>>,
}

/// The mask rows by `open_smask`.
fn mask_rows(doc: &Document, parent: &Image) -> Result<Opened, Error> {
    let Soft::Image(mut mask, matte, _) = read(doc, parent)? else {
        panic!("the mask is read as an image");
    };
    let mut work = Work::new(usize::MAX);
    let (mut opened, _) = open_smask(doc, &mut mask, &Limits::default(), &mut work)?;
    let layout = opened.layout();
    let decode = format!("{:?}", opened.decode());
    let mut rows = Vec::new();
    let notes = opened.rows(&mut work, |_, row| {
        rows.push(row.to_vec());
        Flow::Continue
    })?;
    Ok(Opened {
        got: Got {
            layout,
            rows,
            notes,
        },
        decode,
        matte,
    })
}

/// The `/Decode` numbers of the event image opened by `ifpdf_image::open`.
fn decode_of(doc: &Document, image: &Image) -> String {
    let mut work = Work::new(usize::MAX);
    let opened = ifpdf_image::open(doc, image, None, &Limits::default(), &mut work).unwrap();
    format!("{:?}", opened.decode())
}

/// The file: an RGB 4×3 parent (object 11) with `/SMask 12 0 R`; the page has the parent and the
/// mask stream itself as a separate image.
fn file(mask_dict: &str, mask_data: &[u8]) -> Vec<u8> {
    file_with(mask_dict, mask_data, None)
}

/// [`file`] with an object more.
fn file_with(mask_dict: &str, mask_data: &[u8], more: Option<(u32, Vec<u8>)>) -> Vec<u8> {
    let parent: Vec<u8> = (0..36u8).map(|v| v * 7).collect();
    let mut objects = vec![
        (
            11,
            stream(
                b"/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB /BitsPerComponent 8 /SMask 12 0 R",
                &parent,
            ),
        ),
        (
            12,
            stream(
                format!("/Type /XObject /Subtype /Image {mask_dict}").as_bytes(),
                mask_data,
            ),
        ),
    ];
    objects.extend(more);
    pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q q 10 0 0 10 20 20 cm /Im2 Do Q",
        b"<</XObject <</Im1 11 0 R /Im2 12 0 R>>>>",
        &objects,
    )
}

/// The mask samples `width × height` of `bits` bits, bytes by number.
fn samples(width: u32, height: u32, bits: u8) -> (Shape, Vec<u8>) {
    let shape = Shape {
        width,
        height,
        components: 1,
        bits,
        rgb: false,
    };
    let data = (0..shape.row_bytes() * height as usize)
        .map(|i| (i * 53 + 17) as u8)
        .collect();
    (shape, data)
}

/// A mask with its own sizes, bits, filter, `/Decode` and `/Matte` opens as the same stream as a
/// separate DeviceGray image.
#[test]
fn mask_is_the_same_stream_as_gray_image() {
    let limits = Limits::default();
    for bits in [1u8, 2, 4, 8, 16] {
        for (width, height) in [(7u32, 5u32), (4, 3), (1, 9)] {
            for (extra, flate) in [
                ("", false),
                (" /Decode [1 0]", false),
                (" /Interpolate true", true),
            ] {
                let (shape, raw) = samples(width, height, bits);
                let (filter, data) = if flate {
                    let encoded = encode::encode(&Encode::Flate, &shape, &raw, &limits).unwrap();
                    let parms = encoded.parms.as_ref().unwrap();
                    let text: Vec<String> = parms
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "/{} {}",
                                String::from_utf8_lossy(k.as_bytes()),
                                v.as_int().unwrap()
                            )
                        })
                        .collect();
                    (
                        format!(
                            " /Filter /FlateDecode /DecodeParms << {} >>",
                            text.join(" ")
                        ),
                        encoded.data,
                    )
                } else {
                    (String::new(), raw.clone())
                };
                let matte = if (width, height) == (4, 3) {
                    " /Matte [0.5 0.25 1]"
                } else {
                    ""
                };
                let dict = format!(
                    "/Width {width} /Height {height} /ColorSpace /DeviceGray /BitsPerComponent {bits}{filter}{extra}{matte}"
                );
                let what = dict.clone();
                let bytes = file(&dict, &data);
                let doc = open(&bytes);
                let found = images(&doc);
                assert_eq!(found.len(), 2, "{what}");
                let mask = mask_rows(&doc, &found[0]).expect(&what);
                let alone = rows_of(&doc, &found[1], &limits).expect(&what);
                assert_eq!(mask.got.layout, alone.layout, "{what}");
                assert_eq!(
                    (mask.got.layout.width, mask.got.layout.height),
                    (width, height)
                );
                assert_eq!(mask.got.rows, alone.rows, "{what}");
                assert_eq!(mask.got.notes, alone.notes, "{what}");
                assert_eq!(mask.got.rows.concat(), raw, "{what}");
                assert_eq!(mask.decode, decode_of(&doc, &found[1]), "{what}");
                let expected_matte = (!matte.is_empty()).then(|| vec![0.5, 0.25, 1.0]);
                assert_eq!(mask.matte, expected_matte, "{what}");
            }
        }
    }
}

/// A mask dictionary not per Table 143 (the space is not DeviceGray, `/Mask`, `/SMask`, `/ImageMask
/// true`) leaves the image out, naming the table; one without `/BitsPerComponent` reads at 1 bit with
/// the note, as the render reads them.
#[test]
fn mask_dict_outside_table_143_reads_as_the_render() {
    for (dict, table) in [
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            "Table 143",
        ),
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Mask [0 10]",
            "Table 143",
        ),
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /SMask 11 0 R",
            "Table 143",
        ),
        (
            "/Width 2 /Height 2 /ImageMask true /BitsPerComponent 1",
            "Table 143",
        ),
        (
            "/Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
            "Table 87",
        ),
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 3",
            "Table 87",
        ),
        (
            "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter 123",
            "Table 5",
        ),
    ] {
        let bytes = file(dict, &[0u8; 12]);
        let doc = open(&bytes);
        let found = images(&doc);
        let parent = found.first().expect("parent");
        assert!(
            matches!(read(&doc, parent), Ok(Soft::Forbidden(text)) if text.contains(table)),
            "{dict}"
        );
    }
    let bytes = file("/Width 2 /Height 2 /ColorSpace /DeviceGray", &[0u8; 12]);
    let doc = open(&bytes);
    let found = images(&doc);
    let parent = found.first().expect("parent");
    let Ok(Soft::Image(mask, None, notes)) = read(&doc, parent) else {
        panic!("no /BitsPerComponent: the mask image");
    };
    assert_eq!(
        (mask.bits, notes),
        (Some(1), vec![("pdf.content", SMASK_NO_BPC.to_string())])
    );
}

/// The abbreviations of an inline image in an `/SMask` (measure `rare`, `m_smask_*`) read as
/// their full names, each with its note naming 8.9.7; `/BPC` is no absent key.
#[test]
fn abbreviations_read_with_a_note_each() {
    let data = [10, 20, 30, 40];
    let read_as = |dict: &str| {
        let doc = open(&file(dict, &data));
        let parent = images(&doc).remove(0);
        let Ok(Soft::Image(mask, None, notes)) = read(&doc, &parent) else {
            panic!("{dict}: the mask image");
        };
        let opened = mask_rows(&doc, &parent).expect(dict);
        let size = (mask.width, mask.height, mask.bits, mask.decode);
        (size, opened.got.rows, opened.decode, notes)
    };
    let short = read_as("/W 2 /H 2 /ColorSpace /DeviceGray /BPC 8 /D [1 0]");
    let full =
        read_as("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Decode [1 0]");
    assert_eq!((&short.0, &short.1, &short.2), (&full.0, &full.1, &full.2));
    assert!(full.3.is_empty(), "{:?}", full.3);
    let keys = ["/W ", "/H ", "/BPC ", "/D "];
    assert_eq!(short.3.len(), keys.len(), "{:?}", short.3);
    for ((code, note), key) in short.3.iter().zip(keys) {
        assert!(note.contains(key) && note.contains("8.9.7"), "{note}");
        assert_eq!(*code, "pdf.content", "{note}");
    }
    // Beside a full name: of another value one note for the keys of it, the full name read; of the
    // same value, through a reference too, none.
    let gray = "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Decode [1 0]";
    let both = read_as(&format!("{gray} /W 1 /H 2 /BPC 8 /D [0 1]"));
    assert_eq!((&both.0, &both.1, &both.2), (&full.0, &full.1, &full.2));
    let [(code, note)] = &both.3[..] else {
        panic!("{:?}", both.3);
    };
    assert_eq!(*code, ifpdf_content::BY_STANDARD, "{note}");
    assert!(
        note.contains("/Width beside /W, /Decode beside /D:") && note.contains("8.9.7"),
        "{note}"
    );
}

/// The depth of a JPEG 2000 mask is that of its data, `/BitsPerComponent` "shall be ignored if
/// present" (ISO 32000-2, Table 87): absent, no word on it; 12, which gs refuses, drawn with the
/// note by the standard. `/Interpolate` is read past a reference; one to no object is an absent
/// key.
#[test]
fn a_jpx_mask_takes_its_depth_from_the_data() {
    let data = include_bytes!("../../ifpdf-jpx/tests/fixtures/gray8_53.jp2").as_slice();
    let planes = ifpdf_jpx::decode(data, &Default::default(), &Default::default());
    let plane: Vec<u8> = planes.unwrap().planes[0].iter().map(|&v| v as u8).collect();
    for (keys, by_standard, interpolate) in [
        ("", 0, false),
        ("/BitsPerComponent 12", 1, false),
        ("/Interpolate 13 0 R", 0, true),
        ("/Interpolate 99 0 R", 0, false),
    ] {
        let dict =
            format!("/Width 37 /Height 23 /ColorSpace /DeviceGray /Filter /JPXDecode {keys}");
        let doc = open(&file_with(&dict, data, Some((13, b"true".to_vec()))));
        let parent = images(&doc).remove(0);
        let mask = match read(&doc, &parent) {
            Ok(Soft::Image(mask, None, notes)) if notes.is_empty() => mask,
            other => panic!("{keys}: {other:?}"),
        };
        assert_eq!((mask.bits, mask.interpolate), (None, interpolate), "{keys}");
        let got = mask_rows(&doc, &parent).expect(keys).got;
        assert_eq!(got.rows.concat(), plane, "{keys}");
        let notes = &got.notes;
        assert_eq!(notes.standard.len(), by_standard, "{keys}: {notes:?}");
        assert!(notes.standard.iter().all(|note| note.contains("Table 87")));
        assert!(notes.warnings.is_empty() && notes.repairs.is_empty() && notes.drawn.is_empty());
    }
}

/// A null value in the dictionary of an `/SMask` is an absent key (ISO 32000-2 7.3.7): of a key
/// that Table 143 forbids, and beside the abbreviation, which then speaks.
#[test]
fn a_null_key_is_an_absent_one() {
    let read_as = |dict: &str| {
        let doc = open(&file(dict, &[10, 20, 30, 40]));
        let parent = images(&doc).remove(0);
        match read(&doc, &parent) {
            Ok(Soft::Image(mask, matte, notes)) => {
                let size = (mask.width, mask.height, mask.bits, mask.decode);
                let opened = mask_rows(&doc, &parent).expect(dict);
                let rows = (opened.got.rows, opened.decode);
                format!("{size:?} {matte:?} {notes:?} {rows:?}")
            }
            other => format!("{other:?}"),
        }
    };
    let gray = "/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8";
    for (keys, null) in [
        (gray, "/ImageMask null"),
        (gray, "/Mask null"),
        (gray, "/SMask null"),
        (gray, "/Decode null"),
        (gray, "/Filter null"),
        ("/Width 2 /Height 2 /BitsPerComponent 8", "/ColorSpace null"),
        (
            "/W 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8",
            "/Width null",
        ),
    ] {
        let without = read_as(keys);
        assert!(without.starts_with("(2.0, 2.0"), "{keys}: {without}");
        assert_eq!(read_as(&format!("{keys} {null}")), without, "{keys} {null}");
    }
}

/// The `/SMask` of the page of [`file`] with the mask dictionary `keys`.
fn soft_of(keys: &str) -> Soft {
    let dict = format!("/Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 {keys}");
    let doc = open(&file(&dict, &[0u8; 4]));
    let parent = images(&doc).remove(0);
    read(&doc, &parent).unwrap()
}

/// A `/Matte` of more numbers than an image has components fits no parent, and the text says so.
///
#[test]
fn a_matte_over_the_components_of_an_image_is_forbidden() {
    let Soft::Forbidden(text) = soft_of(&format!("/Matte [{}]", "0 ".repeat(33))) else {
        panic!("/Matte of 33 numbers");
    };
    assert_eq!(
        text,
        "image /SMask: /Matte of 33 numbers, more than an image has components (ISO 32000-2 Table \
         144): the image is not drawn"
    );
}

/// T3, guard: such an array that holds a name is read as absent, as gs draws it.
#[test]
fn a_long_matte_with_a_name_is_absent() {
    let soft = soft_of(&format!("/Matte [{} /X]", "0 ".repeat(32)));
    let Soft::Image(_, None, notes) = soft else {
        panic!("{soft:?}");
    };
    let note = ("pdf.content", ifpdf_image::smask::MATTE_ITEMS.to_string());
    assert_eq!(notes, [note]);
}

/// The rows of object 12, a mask of the dictionary `keys`, read as the `/Mask` or the `/SMask`.
fn rows_as(soft: bool, keys: &str, data: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let doc = open(&file(keys, data));
    let parent = images(&doc).remove(0);
    if soft {
        return mask_rows(&doc, &parent).map(|opened| opened.got.rows);
    }
    let id = ifpdf_model::ObjId { num: 12, r#gen: 0 };
    let src = ifpdf_content::Src::Value(doc.value(id).unwrap().unwrap());
    let mut work = Work::new(usize::MAX);
    let mut rows = Vec::new();
    ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work)?.rows(
        &mut work,
        |_, row| {
            rows.push(row.to_vec());
            Flow::Continue
        },
    )?;
    Ok(rows)
}

/// T3, guards: 1,000 filters of a mask are the refusal of a long chain; the longest chain that is
/// drawn, `/Crypt`, four filters and a codec, still draws.
#[test]
fn filter_chains_of_a_mask() {
    // Two white rows of CCITT group 4 (ITU-T T.6: the code V0 is the bit 1 for each).
    let mut data = vec![0xC0u8];
    for _ in 0..4 {
        data = data
            .iter()
            .flat_map(|b| format!("{b:02X}").into_bytes())
            .collect();
        data.push(b'>');
    }
    let base = "/Width 8 /Height 2 /BitsPerComponent 1";
    let chain = format!(
        "{base} /Filter [/Crypt {} /CCITTFaxDecode] /DecodeParms [null null null null null \
         <</K -1 /Columns 8 /Rows 2 /EndOfBlock false>>]",
        "/ASCIIHexDecode ".repeat(4)
    );
    let long = format!("{base} /Filter [{}]", "/ASCIIHexDecode ".repeat(1000));
    for soft in [false, true] {
        assert_eq!(rows_as(soft, &chain, &data).unwrap(), [[0xFFu8], [0xFF]]);
        let error = rows_as(soft, &long, &data).unwrap_err().to_string();
        assert!(error.contains("filter chain longer than 4"), "{error}");
    }
}
