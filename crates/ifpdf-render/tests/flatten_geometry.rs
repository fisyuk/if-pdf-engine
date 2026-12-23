//! The 'page space' geometry (T3): the field `Options::page_space`. Without the field the plates
//! are the old ones; with the field on a page without `/Rotate` and with CropBox = MediaBox — the
//! same, except the rounding band (the last column and the top row); `/Rotate` and CropBox do not
//! act, `/UserUnit` and the MediaBox origin — as for a page.

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Options, Plates, Samples, render};

/// One page: `page` — the page dictionary keys, `content` — the content.
fn open(page: &str, content: &str) -> Document {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << >> {page} >>")
            .into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    Document::open(
        Bytes::from(document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("the synthetics open")
}

fn plates(doc: &Document, ppi: u32, page_space: bool) -> Plates {
    let page = doc.page(1).expect("page").expect("the page is readable");
    let mut options = Options::new(ppi);
    options.page_space = page_space;
    render(doc, &page, &options).expect("render").plates
}

fn bytes(plates: &Plates, plane: usize) -> &[u8] {
    match &plates.planes[plane].samples {
        Samples::U8(values) => values,
        Samples::U16(_) => panic!("8 bits"),
    }
}

/// The plate `plane` at the pixel (x, y), rows from top to bottom.
fn at(plates: &Plates, plane: usize, x: u32, y: u32) -> u8 {
    bytes(plates, plane)[(y * plates.width + x) as usize]
}

/// Four K squares at the corners and a cyan one in the middle.
const CONTENT: &str = "0 0 0 1 k 0 0 10 10 re f 90 0 10 10 re f 0 40 10 10 re f \
                       90 40 10 10 re f 1 0 0 0 k 40 20 20 10 re f";

#[test]
fn integral_size_matches_default_geometry() {
    // 100 × 50 pt at 72 and 144 ppi — integer sides: the plates are byte-for-byte the same.
    let doc = open("/MediaBox [0 0 100 50]", CONTENT);
    for ppi in [72, 144] {
        assert_eq!(
            plates(&doc, ppi, true),
            plates(&doc, ppi, false),
            "{ppi} ppi"
        );
    }
}

#[test]
fn fractional_size_rounds_up_and_differs_only_in_rounding_band() {
    // 100.3 × 50.2 pt at 72 ppi: by default 100 × 50, in the page space — 101 × 51 (rounded up);
    // the grid is anchored at the lower left corner: the row y of the default raster is the row y +
    // 1 of the page space (an extra row on top), the columns are the same.
    let doc = open("/MediaBox [0 0 100.3 50.2]", CONTENT);
    let base = plates(&doc, 72, false);
    let space = plates(&doc, 72, true);
    assert_eq!((base.width, base.height), (100, 50));
    assert_eq!((space.width, space.height), (101, 51));
    assert_eq!(space.planes.len(), base.planes.len());
    let mut differ = 0;
    for plane in 0..base.planes.len() {
        for y in 0..base.height {
            for x in 0..base.width {
                // The rounding band: the last column and the top row of the default raster.
                if x + 1 == base.width || y == 0 {
                    continue;
                }
                if at(&base, plane, x, y) != at(&space, plane, x, y + 1) {
                    differ += 1;
                }
            }
        }
    }
    assert_eq!(
        differ, 0,
        "outside the rounding band the plates are the same"
    );
    // A K square in the lower left corner — in the bottom row of the raster, in column 0.
    assert_eq!(at(&space, 3, 0, space.height - 1), 255);
}

#[test]
fn rotate_and_crop_box_do_not_apply() {
    let plain = open("/MediaBox [0 0 100 50]", CONTENT);
    let reference = plates(&plain, 72, true);
    for extra in [
        "/Rotate 90",
        "/Rotate 180",
        "/Rotate 270",
        "/CropBox [20 10 80 40]",
        "/Rotate 90 /CropBox [20 10 80 40]",
    ] {
        let doc = open(&format!("/MediaBox [0 0 100 50] {extra}"), CONTENT);
        assert_eq!(plates(&doc, 72, true), reference, "{extra}");
    }
    // Without the field the CropBox cuts the bleed, the rotation changes the raster.
    let cropped = open("/MediaBox [0 0 100 50] /CropBox [20 10 80 40]", CONTENT);
    assert_ne!(plates(&cropped, 72, false), reference);
    let turned = open("/MediaBox [0 0 100 50] /Rotate 90", CONTENT);
    assert_ne!(plates(&turned, 72, false), reference);
}

#[test]
fn user_unit_and_media_box_origin() {
    // `/UserUnit 2`: the sides in pt are twice as large, the raster 200 × 100 at 72 ppi; a K square
    // of 10 × 10 units — 20 × 20 pixels in the lower left corner.
    let doc = open("/MediaBox [0 0 100 50] /UserUnit 2", CONTENT);
    let space = plates(&doc, 72, true);
    assert_eq!((space.width, space.height), (200, 100));
    assert_eq!(at(&space, 3, 19, 80), 255);
    assert_eq!(at(&space, 3, 20, 79), 0);
    // The MediaBox origin (10.5; 20.25), sides 100.3 × 50.2: the raster 101 × 51; a square with its
    // lower left corner at the MediaBox origin — in the lower left pixel.
    let doc = open(
        "/MediaBox [10.5 20.25 110.8 70.45]",
        "0 0 0 1 k 10.5 20.25 10 10 re f",
    );
    let space = plates(&doc, 72, true);
    assert_eq!((space.width, space.height), (101, 51));
    assert_eq!(at(&space, 3, 0, 50), 255);
    assert_eq!(at(&space, 3, 9, 41), 255);
    assert_eq!(at(&space, 3, 10, 50), 0);
    assert_eq!(at(&space, 3, 0, 40), 0);
}

#[test]
fn near_integral_side_is_integral() {
    // 110.8 − 10.5 = 100.3 pt and 70.95 − 20.25 = 50.7 pt at 720 ppi — exactly 1003 × 507; in `f32`
    // the side 100.3 is slightly larger, and a plain 'round up' would give 1004 (the step 0
    // measurement of P1b).
    let doc = open("/MediaBox [10.5 20.25 110.8 70.95]", "");
    let space = plates(&doc, 720, true);
    assert_eq!((space.width, space.height), (1003, 507));
}
