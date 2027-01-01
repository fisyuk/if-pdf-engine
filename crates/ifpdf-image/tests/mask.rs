//! A `/Mask` stream mask: [`ifpdf_image::open_mask`] opens the mask stream as a one-bit image with
//! its own `/Width`, `/Height`, `/Decode` and filters. The relation: the mask rows equal the rows
//! of the same mask drawn as an `ImageMask` XObject (the same data path), and 'opens' is the
//! number 0 by `/Decode`.
mod common;

use common::{images, open, pdf, stream, zlib};
use ifpdf_content::{Flow, Src};
use ifpdf_image::{Error, Limits};
use ifpdf_model::filter::Work;

/// The image rows.
type Rows = Vec<Vec<u8>>;

/// The rows of the `/Mask` of object 12 and the rows of the same mask as the `ImageMask` XObject of
/// object 13.
fn mask_and_stencil(dict: &[u8], data: &[u8]) -> (Result<Rows, Error>, Rows) {
    let image = stream(
        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
          /BitsPerComponent 8 /Mask 12 0 R",
        &[0],
    );
    let mask = stream(
        &[b"/Type /XObject /Subtype /Image ".as_slice(), dict].concat(),
        data,
    );
    let stencil = stream(
        &[
            b"/Type /XObject /Subtype /Image /ImageMask true ".as_slice(),
            dict,
        ]
        .concat(),
        data,
    );
    let bytes = pdf(
        b"q 10 0 0 10 0 0 cm /Im1 Do /Im2 Do Q",
        b"<</XObject <</Im1 11 0 R /Im2 13 0 R>>>>",
        &[(11, image), (12, mask), (13, stencil)],
    );
    let doc = open(&bytes);
    let found = images(&doc);
    let rows = |opened: Result<ifpdf_image::Opened<'_>, Error>| -> Result<Rows, Error> {
        let mut opened = opened?;
        let mut work = Work::new(usize::MAX);
        let mut rows = Vec::new();
        opened.rows(&mut work, |_, row| {
            rows.push(row.to_vec());
            Flow::Continue
        })?;
        Ok(rows)
    };
    let value = doc
        .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
        .unwrap()
        .unwrap();
    let src = Src::Value(value);
    let mut work = Work::new(usize::MAX);
    let mask_rows = rows(ifpdf_image::open_mask(
        &doc,
        &src,
        &Limits::default(),
        &mut work,
    ));
    let mut work = Work::new(usize::MAX);
    let stencil_rows = rows(ifpdf_image::open(
        &doc,
        &found[1],
        None,
        &Limits::default(),
        &mut work,
    ))
    .unwrap();
    (mask_rows, stencil_rows)
}

#[test]
fn mask_rows_equal_stencil_rows() {
    let data = [0b0110_0000, 0b1001_0000, 0b0110_0000, 0b1001_0000];
    for (dict, bytes) in [
        (b"/Width 4 /Height 4".as_slice(), data.to_vec()),
        (
            b"/Width 4 /Height 4 /BitsPerComponent 1".as_slice(),
            data.to_vec(),
        ),
        (
            b"/Width 4 /Height 4 /Filter /FlateDecode".as_slice(),
            zlib(&data),
        ),
        // `/Filter null` means no filter, as for an image.
        (b"/Width 4 /Height 4 /Filter null".as_slice(), data.to_vec()),
        (
            b"/Width 4 /Height 4 /Filter [/FlateDecode] /Decode [1 0]".as_slice(),
            zlib(&data),
        ),
    ] {
        let (mask, stencil) = mask_and_stencil(dict, &bytes);
        assert_eq!(mask.unwrap(), stencil, "{}", String::from_utf8_lossy(dict));
    }
}

/// The abbreviations of an inline image in a `/Mask` (measure `rare`, `m_mask_*`) read as their
/// full names, each with its image note naming 8.9.7.
#[test]
fn abbreviations_read_with_a_note_each() {
    let read = |dict: &[u8]| {
        let bytes = pdf(b"", b"<<>>", &[(12, stream(dict, &[0b0100_0000]))]);
        let doc = open(&bytes);
        let id = ifpdf_model::ObjId { num: 12, r#gen: 0 };
        let src = Src::Value(doc.value(id).unwrap().unwrap());
        let mut work = Work::new(usize::MAX);
        let mut opened = ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work).unwrap();
        let shape = (opened.layout(), format!("{:?}", opened.decode()));
        let notes = opened.rows(&mut work, |_, _| Flow::Continue).unwrap();
        (shape, notes.warnings, notes.standard)
    };
    let (short, notes, _) = read(b"/W 2 /Height 1 /D [1 0]");
    let (full, none, _) = read(b"/Width 2 /Height 1 /Decode [1 0]");
    assert_eq!(short, full);
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(notes.len(), 2, "{notes:?}");
    for (note, key) in notes.iter().zip(["/W ", "/D "]) {
        assert!(note.contains(key) && note.contains("8.9.7"), "{note}");
    }
    // Beside the full name: one note of what gs reads otherwise, none of an equal value.
    //
    let (both, notes, standard) = read(b"/Width 2 /Height 1 /Decode [1 0] /W 1 /H 1 /D [0 1]");
    assert_eq!((both, notes), (full, none));
    let [note] = &standard[..] else {
        panic!("{standard:?}");
    };
    assert!(
        note.contains("/Width beside /W, /Decode beside /D:") && note.contains("8.9.7"),
        "{note}"
    );
}

/// 'Opens' is the number 0 by `/Decode`: with [1 0] the ones open.
#[test]
fn decode_inverts_open_samples() {
    let image = |decode: &[u8]| {
        let mask = stream(
            &[b"/Width 2 /Height 1 ".as_slice(), decode].concat(),
            &[0b0100_0000],
        );
        let bytes = pdf(b"", b"<<>>", &[(12, mask)]);
        let doc = open(&bytes);
        let value = doc
            .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
            .unwrap()
            .unwrap();
        let src = Src::Value(value);
        let mut work = Work::new(usize::MAX);
        let opened = ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work).unwrap();
        let layout = opened.layout();
        assert!(layout.stencil && layout.bits == 1 && layout.components == 1);
        let mut out = [0f32; 1];
        (0..2)
            .map(|x| {
                opened.decode().numbers(&[0b0100_0000], x, &mut out);
                out[0] == 0.0
            })
            .collect::<Vec<bool>>()
    };
    assert_eq!(image(b""), [true, false]);
    assert_eq!(image(b"/Decode [1 0]"), [false, true]);
}

/// A mask that is not 1 bit is the standard's forbidden shape (Table 87: an image mask), with the
/// render's note; without a size it is G; its `/F` is a file specification, never `/Filter` (gs
/// agrees, measure `images`, `m_mask_*`).
#[test]
fn mask_kinds() {
    let kind = |dict: &[u8]| {
        let bytes = pdf(b"", b"<<>>", &[(12, stream(dict, &[0; 16]))]);
        let doc = open(&bytes);
        let value = doc
            .value(ifpdf_model::ObjId { num: 12, r#gen: 0 })
            .unwrap()
            .unwrap();
        let src = Src::Value(value);
        let mut work = Work::new(usize::MAX);
        ifpdf_image::open_mask(&doc, &src, &Limits::default(), &mut work).err()
    };
    assert!(matches!(
        kind(b"/Width 4 /Height 4 /BitsPerComponent 8"),
        Some(Error::Forbidden { text, clause })
            if text == ifpdf_image::mask_bits_text(8.0) && text.contains(clause)
    ));
    assert!(matches!(kind(b"/Width 4"), Some(Error::Repair(_))));
    assert!(matches!(
        kind(b"/Width 4 /Height 4 /F /AHx"),
        Some(Error::External { .. })
    ));
}

/// A 16-bit colour key by default is compared with the sample (ISO 32000-1 §8.9.6.4): /Mask
/// [16384 32768] hides exactly the samples 16,384…32,768 — 4000 and 8000, but not 3FFF and 8001
/// (gs goes through `frac` — M22, differently).
#[test]
fn sixteen_bit_key_compares_samples_by_default() {
    let samples = [0x3FFFu16, 0x4000, 0x8000, 0x8001];
    let data: Vec<u8> = samples.iter().flat_map(|v| v.to_be_bytes()).collect();
    let bytes = pdf(
        b"q 4 0 0 1 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                b"/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray \
                  /BitsPerComponent 16 /Mask [16384 32768]",
                &data,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = Work::new(usize::MAX);
    let opened = ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
    let key = opened.color_key().expect("key");
    for (x, v) in samples.iter().enumerate() {
        assert_eq!(
            key.hides(&data, x as u32),
            (16_384..=32_768).contains(v),
            "{v:04X}"
        );
    }
}

/// A JPX colour key of precision 5: the `/Mask` numbers are in units of a p-bit sample (§8.9.6.4),
/// the sample is in 16 bits of the full scale. For `prec5_cmyk.jp2` (C = 0, 1, 2, 4, 8, 16, 30, 31)
/// `/Mask [8 16 0 31 0 31 0 31]` hides exactly the columns with C = 8 and 16.
///
#[test]
fn jpx_key_in_units_of_precision() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prec5_cmyk.jp2");
    let jp2 = std::fs::read(path).unwrap();
    let bytes = pdf(
        b"q 8 0 0 1 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(
            11,
            stream(
                b"/Type /XObject /Subtype /Image /Width 8 /Height 1 /Filter /JPXDecode \
                  /Mask [8 16 0 31 0 31 0 31]",
                &jp2,
            ),
        )],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = Work::new(usize::MAX);
    let mut opened = ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
    let mut rows = Vec::new();
    opened
        .rows(&mut work, |_, row| {
            rows.push(row.to_vec());
            Flow::Continue
        })
        .unwrap();
    let key = opened.color_key().expect("key");
    let hidden: Vec<bool> = (0..8).map(|x| key.hides(&rows[0], x)).collect();
    let cyan = [0u32, 1, 2, 4, 8, 16, 30, 31];
    let want: Vec<bool> = cyan.iter().map(|c| (8..=16).contains(c)).collect();
    assert_eq!(hidden, want);
}

/// A colour key of a `colr` 18 image is compared with the coded Y, Cb, Cr (§8.9.6.4: before any
/// conversion), not with the R, G, B the rows hold. The coded values are those of `ifpdf-jpx`; the
/// dictionary cuts the 96 × 64 pixels into 48 × 128, and the key follows the stream.
#[test]
fn jpx_sycc_key_compares_the_coded_values() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-jpx/tests/fixtures/rgb8_97_ict.jp2");
    let mut jp2 = std::fs::read(path).unwrap();
    let colr = jp2.windows(4).position(|w| w == b"colr").unwrap() + 4;
    // METH, PREC, APPROX, EnumCS (T.800 I.5.3.3): 16 becomes 18.
    assert_eq!(jp2[colr..colr + 7], [1, 0, 0, 0, 0, 0, 16]);
    jp2[colr + 6] = 18;
    let decoded = ifpdf_jpx::decode(&jp2, &Default::default(), &Default::default()).unwrap();
    let [y, cb, cr] = &decoded.planes[..] else {
        panic!("{} planes", decoded.planes.len());
    };
    let ranges = [y, cb, cr].map(|plane| (plane[0] - 20, plane[0] + 20));
    let within = |v: [i32; 3]| {
        v.iter()
            .zip(ranges)
            .all(|(v, (lo, hi))| (lo..=hi).contains(v))
    };
    let numbers: String = ranges.map(|(lo, hi)| format!("{lo} {hi} ")).concat();
    let dict = format!(
        "/Type /XObject /Subtype /Image /Width 48 /Height 128 /Filter /JPXDecode /Mask [{numbers}]"
    );
    let bytes = pdf(
        b"q 8 0 0 1 0 0 cm /Im1 Do Q",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict.as_bytes(), &jp2))],
    );
    let doc = open(&bytes);
    let image = images(&doc).remove(0);
    let mut work = Work::new(usize::MAX);
    let mut opened = ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
    // Taken before the decode, as a caller that borrows the image for its rows does.
    let key = opened.color_key().expect("key").clone();
    let (mut hidden, mut converted) = (Vec::new(), Vec::new());
    opened
        .rows(&mut work, |j, row| {
            hidden.extend((0..48).map(|x| key.hides_at(row, x, j)));
            converted.extend(
                row.chunks(3)
                    .map(|p| within([0, 1, 2].map(|c| i32::from(p[c])))),
            );
            Flow::Continue
        })
        .unwrap();
    let want: Vec<bool> = (0..y.len()).map(|i| within([y[i], cb[i], cr[i]])).collect();
    assert!(want.contains(&true) && want.contains(&false));
    assert!(hidden == want, "not the pixels of the coded values");
    assert!(converted != want, "the fixture does not tell the two apart");
}

/// The missing rows of a stencil cost their bytes, beside what the reading costs without them,
/// before the first of them is given.
#[test]
fn missing_rows_of_a_stencil_are_image_work() {
    let dict = b"/Type /XObject /Subtype /Image /ImageMask true /Width 1 /Height 10000 \
                 /Filter /FlateDecode";
    let doc = open(&pdf(
        b"/Im1 Do",
        b"<</XObject <</Im1 11 0 R>>>>",
        &[(11, stream(dict, &zlib(&[])))],
    ));
    let image = images(&doc).remove(0);
    let read = |pad: bool, left: usize| {
        let mut work = Work::new(left);
        let mut opened =
            ifpdf_image::open(&doc, &image, None, &Limits::default(), &mut work).unwrap();
        let mut rows = Rows::new();
        let row = |_: u32, row: &[u8]| {
            rows.push(row.to_vec());
            Flow::Continue
        };
        let result = match pad {
            true => opened.rows_padded(&mut work, 0xFF, row),
            false => opened.rows(&mut work, row),
        };
        (rows, left - work.left(), result.err())
    };
    let (_, plain, _) = read(false, 1 << 20);
    let (rows, spent, error) = read(true, 1 << 20);
    assert!(error.is_none(), "{error:?}");
    assert!(rows == vec![vec![0xFFu8]; 10_000], "{} rows", rows.len());
    assert_eq!(spent - plain, 10_000);
    let (rows, _, error) = read(true, 5_000);
    assert!(
        matches!(
            error,
            Some(Error::Limit {
                what: "image_work",
                ..
            })
        ),
        "{error:?}"
    );
    assert!(rows.is_empty(), "{} rows", rows.len());
}
