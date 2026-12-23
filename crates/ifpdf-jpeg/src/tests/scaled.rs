//! Compression with table scaling: the markers and the sampling are as in the gs `pdfwrite` DCT;
//! the Adobe marker transform codes are by Adobe TN 5116 (0 is none, 1 is YCbCr, 2 is YCCK). The
//! DQT tables by Annex K are in `ifpdf-image/tests/encode.rs`.
//!
//!

use super::golden::chunks;
use super::images;
use crate::{
    Encoder, ErrorKind, Image, JpegColor, Limits, Pixels, ScaledOptions, Subsampling,
    encode_scaled, read_header,
};

fn options(subsampling: Subsampling, ycc: Option<bool>) -> ScaledOptions {
    ScaledOptions {
        scale: 90,
        subsampling,
        ycc,
    }
}

/// (h, v) of the components from SOF0.
fn sampling(jpeg: &[u8]) -> Vec<(u8, u8)> {
    let parts = chunks(jpeg);
    let (_, sof) = parts.iter().find(|(m, _)| *m == 0xC0).expect("SOF0");
    let n = usize::from(sof[9]);
    (0..n)
        .map(|i| {
            let byte = sof[11 + 3 * i];
            (byte >> 4, byte & 0x0F)
        })
        .collect()
}

/// An Adobe marker is present, JFIF is not; the transform code, the space and the sampling go by
/// the field for any layout.
#[test]
fn markers_and_sampling_follow_options() {
    let cases = [
        (Pixels::Gray, None, 0, JpegColor::Gray),
        (Pixels::Rgb, None, 1, JpegColor::YCbCr),
        (Pixels::Rgb, Some(true), 1, JpegColor::YCbCr),
        (Pixels::Rgb, Some(false), 0, JpegColor::Rgb),
        (Pixels::Cmyk, None, 0, JpegColor::Cmyk),
        (Pixels::Cmyk, Some(false), 0, JpegColor::Cmyk),
        (Pixels::Cmyk, Some(true), 2, JpegColor::Ycck),
    ];
    for (pixels, ycc, transform, color) in cases {
        let img = &images(pixels)[0];
        for (subsampling, full) in [
            (Subsampling::S444, (1, 1)),
            (Subsampling::S422, (2, 1)),
            (Subsampling::S420, (2, 2)),
        ] {
            let what = format!("{pixels:?} {ycc:?} {subsampling:?}");
            let jpeg = encode_scaled(&img.image(), &options(subsampling, ycc)).expect(&what);
            let parts = chunks(&jpeg);
            assert!(!parts.iter().any(|(m, _)| *m == 0xE0), "{what}: JFIF");
            let header = read_header(&jpeg, &Limits::default()).expect(&what);
            assert!(!header.jfif, "{what}");
            assert_eq!(header.adobe_transform, Some(transform), "{what}");
            assert_eq!(header.color, color, "{what}");
            let expected: Vec<(u8, u8)> = (0..usize::from(header.components))
                .map(|c| if c == 0 || c == 3 { full } else { (1, 1) })
                .collect();
            assert_eq!(sampling(&jpeg), expected, "{what}");
        }
    }
}

/// Rows in parts and all at once give the same bytes.
#[test]
fn rows_in_parts_give_same_bytes() {
    for pixels in [Pixels::Gray, Pixels::Rgb, Pixels::Cmyk] {
        for img in images(pixels) {
            let opts = options(Subsampling::S420, None);
            let whole = encode_scaled(&img.image(), &opts).unwrap();
            let mut encoder = Encoder::new_scaled(img.width, img.height, pixels, &opts).unwrap();
            let stride = img.width as usize * pixels.components();
            let mut out = Vec::new();
            for part in img.data.chunks(stride * 5) {
                encoder.write_rows(part).unwrap();
                out.extend_from_slice(encoder.output());
                encoder.consume();
            }
            encoder.finish().unwrap();
            out.extend_from_slice(encoder.output());
            assert_eq!(out, whole, "{}", img.name);
        }
    }
}

#[test]
fn wrong_arguments_are_usage() {
    let opts = options(Subsampling::S420, None);
    let gray = [0u8; 4];
    let image = |width, height, data| Image {
        width,
        height,
        pixels: Pixels::Gray,
        data,
    };
    let kind = |r: Result<Vec<u8>, crate::Error>| r.unwrap_err().kind;
    assert_eq!(
        kind(encode_scaled(&image(0, 2, &gray), &opts)),
        ErrorKind::Usage
    );
    assert_eq!(
        kind(encode_scaled(&image(2, 3, &gray), &opts)),
        ErrorKind::Usage
    );
    let ycc = options(Subsampling::S420, Some(true));
    assert_eq!(
        kind(encode_scaled(&image(2, 2, &gray), &ycc)),
        ErrorKind::Usage
    );
}
