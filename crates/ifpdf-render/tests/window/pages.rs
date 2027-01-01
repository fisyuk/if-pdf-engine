//! The images and the fonts of the pages of `window.rs` and `turn.rs`.

use crate::common::stream;

pub const IMAGES_RESOURCES: &str =
    "/XObject << /Im1 5 0 R /Im2 6 0 R /Im3 7 0 R /Im4 8 0 R /Im5 9 0 R /Im6 11 0 R >>";

/// Objects 5 to 11: an RGB image 4 × 3 (scaled up by 7.3 and skewed), a gray image 60 × 45 drawn
/// into 20 × 15 pixels (scaled down by 3), an interpolated image, a stencil mask, an image with
/// `/SMask` (object 10), a gray JPX 24 × 12 with its opacity inside and no `/ColorSpace` (the two
/// readings of one stream are kept apart in the store and between passes).
pub fn images_objects() -> Vec<Vec<u8>> {
    let rgb: Vec<u8> = (0..36u32).map(|k| (k * 71 % 256) as u8).collect();
    let gray: Vec<u8> = (0..60 * 45u32)
        .map(|k| ((k % 60) * 4 + (k / 60) * 3) as u8)
        .collect();
    let mask: Vec<u8> = vec![0x3c, 0x7e, 0xe7, 0xc3, 0xc3, 0xe7, 0x7e, 0x3c];
    let smask: Vec<u8> = (0..16u32).map(|k| (k * 17) as u8).collect();
    vec![
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 60 /Height 45 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &gray,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 3 /Height 2 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Interpolate true",
            &[0, 128, 255, 255, 128, 0],
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ImageMask true \
             /BitsPerComponent 1",
            &mask,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8 /SMask 10 0 R",
            &rgb,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &smask,
        ),
        stream(
            "/Type /XObject /Subtype /Image /Width 24 /Height 12 /Filter /JPXDecode \
             /SMaskInData 1",
            include_bytes!("../../../ifpdf-jpx/tests/fixtures/gray_alpha_cdef.jp2"),
        ),
    ]
}

/// The font of the text tests (`f1-nobytecode.ttf`, a Liberation Sans subset) as `/F1`.
pub fn font_objects(first: usize) -> (String, Vec<Vec<u8>>) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-font/tests/fixtures/f1-nobytecode.ttf");
    let font = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    program_objects(first, &font)
}

/// [`font_objects`] of the TrueType program `font`.
pub fn program_objects(first: usize, font: &[u8]) -> (String, Vec<Vec<u8>>) {
    (
        format!(
            "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans \
             /Encoding /WinAnsiEncoding /FontDescriptor {} 0 R >> >>",
            first + 1
        ),
        vec![
            stream(&format!("/Length1 {}", font.len()), font),
            format!(
                "<< /Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 \
                 /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile2 {first} 0 R >>"
            )
            .into_bytes(),
        ],
    )
}
