//! An image shown by `/Im Do` from a form XObject without its own `/Resources` is found in the
//! resources of the page that calls the form, also through a caller form that has `/Resources`
//! without `/Im` (gs 10.08.0 draws all these scenes as the control). A 1 × 1 DeviceRGB image
//! `00 ff 00` scaled to the whole 100 × 100 page; i1r (the control) gives the form its own
//! `/Resources` with `/Im`. Regression guards: no `src` change of this part.
//!
//!
mod common;

use ifpdf_render::{Rendered, Samples};

fn scene(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/s173_p3/{name}.pdf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn render(name: &str, ppi: u32, gs_mode: bool) -> Rendered {
    let pdf = scene(name);
    let doc = common::open(&pdf);
    let page = doc.page(1).expect("page").expect("page reads");
    let mut options = common::gs_options(ppi);
    options.gs_mode = gs_mode;
    ifpdf_render::render(&doc, &page, &options)
        .unwrap_or_else(|e| panic!("{name}, {ppi} ppi, gs mode {gs_mode}: {e}"))
}

fn hash(r: &Rendered) -> String {
    common::plates_hash(&common::to_gsref(&r.plates))
}

/// Number of pixels of `plate` with ink.
fn inked(r: &Rendered, plate: &[u8]) -> usize {
    let plane = r
        .plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == plate)
        .unwrap_or_else(|| panic!("no plate {}", String::from_utf8_lossy(plate)));
    match &plane.samples {
        Samples::U8(v) => v.iter().filter(|&&x| x != 0).count(),
        Samples::U16(v) => v.iter().filter(|&&x| x != 0).count(),
    }
}

/// The control draws: the image covers the whole page, so every pixel of the cyan and the
/// yellow plate carries ink (RGB green converts to C and Y > 0, step 0 table).
fn control(ppi: u32, gs_mode: bool) -> String {
    let r = render("i1r", ppi, gs_mode);
    let pixels = (r.plates.width * r.plates.height) as usize;
    for plate in [&b"Cyan"[..], b"Yellow"] {
        assert_eq!(
            inked(&r, plate),
            pixels,
            "i1r, {ppi} ppi, gs mode {gs_mode}: {} plate covers the page",
            String::from_utf8_lossy(plate)
        );
    }
    hash(&r)
}

/// i1n: the form has no `/Resources`, `/Im` is in the page. i3: the page calls F1 (own
/// `/Resources` with F2 only), F1 calls F2 without `/Resources`. i4: as i3, F1 also names
/// `/Im`. Each draws the control's plates byte for byte.
#[test]
fn image_in_form_without_resources_equals_control() {
    for ppi in [72, 300] {
        for gs_mode in [false, true] {
            let want = control(ppi, gs_mode);
            for name in ["i1n", "i3", "i4"] {
                assert_eq!(
                    hash(&render(name, ppi, gs_mode)),
                    want,
                    "{name} = i1r at {ppi} ppi, gs mode {gs_mode}"
                );
            }
        }
    }
}

/// i2n: the form without `/Resources` fills its lower-left quarter green (`0 1 0 rg`, the
/// image's colour) and then shows the image over the whole page. Its plates equal the
/// control's: the image is drawn in full over the fill.
#[test]
fn image_over_fill_in_form_without_resources() {
    for ppi in [72, 300] {
        for gs_mode in [false, true] {
            assert_eq!(
                hash(&render("i2n", ppi, gs_mode)),
                control(ppi, gs_mode),
                "i2n = i1r at {ppi} ppi, gs mode {gs_mode}"
            );
        }
    }
}
