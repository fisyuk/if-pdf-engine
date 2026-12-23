//! `Page::gs_box`: the box numbers and `/UserUnit` as Ghostscript reads them — the same as
//! `Real::gs` of each number; the former methods — exact numbers.
mod common;

use common::{open, single};
use ifpdf_model::{BoxKind, GsBox, Object, Real};

/// A real token through the `ifpdf-cos` parse.
fn real(lexeme: &str) -> Real {
    let doc = open(&single(
        "",
        "",
        &format!("/MediaBox [0 0 100 100] /X {lexeme}"),
        &[],
    ))
    .unwrap();
    let page = doc.page(1).unwrap().unwrap();
    match page.dict().get(b"X") {
        Some(Object::Real(real)) => real.clone(),
        other => panic!("{other:?}"),
    }
}

fn gs(lexeme: &str) -> f64 {
    let (value, beyond) = real(lexeme).gs();
    assert!(!beyond, "{lexeme}");
    f64::from(value)
}

fn gs_box(bytes: &[u8], kind: BoxKind) -> (Option<GsBox>, Vec<&'static str>) {
    let doc = open(bytes).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let read = page.gs_box(kind).unwrap();
    (read.value, read.warnings.iter().map(|w| w.code).collect())
}

#[test]
fn boxes_read_like_real_gs() {
    let bytes = single(
        "",
        "/MediaBox [0.3 -0.070588235 71.84 1000010.97]",
        "/CropBox [10.3 10.7 89.6 90.2] /TrimBox [1 2 3.000000001 4] /UserUnit 1.0000001 \
         /Resources << >>",
        &[],
    );
    let doc = open(&bytes).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    // An inherited MediaBox.
    let (media, warnings) = gs_box(&bytes, BoxKind::Media);
    let media = media.unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        media.corners,
        [gs("0.3"), -gs("0.070588235"), gs("71.84"), gs("1000010.97")]
    );
    assert_eq!(media.user_unit, gs("1.0000001"));
    // The former methods — exact numbers.
    assert_eq!(page.media_box().right, 71.84);
    assert_eq!(page.user_unit(), 1.0000001);
    assert_ne!(media.corners[2], 71.84);
    let crop = gs_box(&bytes, BoxKind::Crop).0.unwrap();
    assert_eq!(
        crop.corners,
        [gs("10.3"), gs("10.7"), gs("89.6"), gs("90.2")]
    );
    let trim = gs_box(&bytes, BoxKind::Trim).0.unwrap();
    assert_eq!(trim.corners, [1.0, 2.0, gs("3.000000001"), 4.0]);
    assert_eq!(gs_box(&bytes, BoxKind::Bleed).0, None);
    assert_eq!(gs_box(&bytes, BoxKind::Art).0, None);
}

#[test]
fn no_crop_box_and_default_user_unit() {
    let bytes = single("", "", "/MediaBox [0 0 200 100] /Resources << >>", &[]);
    assert_eq!(gs_box(&bytes, BoxKind::Crop).0, None);
    let media = gs_box(&bytes, BoxKind::Media).0.unwrap();
    assert_eq!(media.corners, [0.0, 0.0, 200.0, 100.0]);
    assert_eq!(media.user_unit, 1.0);
}

/// Beyond the gs reading limit — the exact value and `pdf.gs_limit` (R15): a real with an integer
/// part from 2³¹, an integer larger than 2³² − 1.
#[test]
fn beyond_gs_reading_is_exact_with_warning() {
    for (media, right) in [
        ("[0 0 2147483648.5 100]", 2_147_483_648.5),
        ("[0 0 4294967296 100]", 4_294_967_296.0),
    ] {
        let bytes = single("", "", &format!("/MediaBox {media} /Resources << >>"), &[]);
        let (gs, warnings) = gs_box(&bytes, BoxKind::Media);
        assert_eq!(gs.unwrap().corners[2], right, "{media}");
        assert_eq!(warnings, ["pdf.gs_limit"], "{media}");
    }
    let bytes = single(
        "",
        "",
        "/MediaBox [0 0 4294967295 100] /Resources << >>",
        &[],
    );
    let (gs, warnings) = gs_box(&bytes, BoxKind::Media);
    assert_eq!(gs.unwrap().corners[2], 4_294_967_295.0);
    assert!(warnings.is_empty());
}
