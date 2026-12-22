//! The `/SMask` mask (brief S1-56, P1, step 4): the samples, sizes and `/Decode` numbers of a mask
//! opened by `open_smask` are the same as for the same stream drawn as a separate DeviceGray image;
//! a dictionary not per ISO 32000-2 Table 143 reads as the render reads it (brief S1-263 P6-5).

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
    let parent: Vec<u8> = (0..36u8).map(|v| v * 7).collect();
    pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do Q q 10 0 0 10 20 20 cm /Im2 Do Q",
        b"<</XObject <</Im1 11 0 R /Im2 12 0 R>>>>",
        &[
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
        ],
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
/// the note, as the render reads them (brief S1-263 P6-5).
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
        (Some(1), vec![SMASK_NO_BPC.to_string()])
    );
}
