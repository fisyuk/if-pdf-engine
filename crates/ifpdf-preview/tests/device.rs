//! An RGB or grey device page: `device_max_k` — a render in the device space at k × ppi and k × k
//! averaging by the grid and shift of the preview. The k × ppi raster — by ISO 32000-2 §10.7.4: a
//! subpixel that the shape touches is painted.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;

use std::sync::Arc;

use common::{Pdf, open};
use ifpdf_preview::{DevicePage, NO_AA, PreviewOptions, Samples, device_max_k, device_memory};
use ifpdf_render::{Error, Options, Process, Profiles, geometry, render};

const GREY: &[u8] = include_bytes!("../../ifpdf-color/profiles/sGrey-v4.icc");
const SRGB: &[u8] = include_bytes!("../../ifpdf-color/profiles/sRGB.icc");
const COATED: &[u8] = include_bytes!("../../ifpdf-color/profiles/ISOcoated_v2_bas.ICC");

/// Options at 72 ppi: profiles sGrey, sRGB, ISO Coated, output — sRGB or sGrey.
fn options(process: Process, transparent: bool) -> PreviewOptions {
    let mut render = Options::new(72);
    let output = if process == Process::Gray { GREY } else { SRGB };
    render.profiles = Profiles::new(
        Arc::from(GREY),
        Arc::from(SRGB),
        Arc::from(COATED),
        Arc::from(output),
    );
    render.process = process;
    PreviewOptions {
        render,
        antialias: true,
        transparent,
        keep_faint: false,
        target: None,
    }
}

fn device(pdf: &[u8], o: &PreviewOptions, max_k: u8) -> Result<DevicePage, Error> {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("the page reads");
    device_max_k(&doc, &page, o, max_k)
}

/// The planes of the render `ifpdf_render::render` at `ppi` with the device page options — pixel
/// after pixel; width and height.
fn planes(pdf: &[u8], o: &PreviewOptions, ppi: u32) -> (usize, usize, Vec<u8>) {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("the page reads");
    let mut render_options = o.render.clone();
    render_options.ppi = ppi;
    render_options.alpha = o.transparent;
    let plates = render(&doc, &page, &render_options).expect("render").plates;
    let (w, h) = (plates.width as usize, plates.height as usize);
    let mut out = Vec::with_capacity(w * h * plates.planes.len());
    for i in 0..w * h {
        for plane in &plates.planes {
            match &plane.samples {
                ifpdf_render::Samples::U8(v) => out.push(v[i]),
                ifpdf_render::Samples::U16(v) => out.push((v[i] >> 8) as u8),
            }
        }
    }
    (w, h, out)
}

/// The page height in pixels at `ppi`.
fn height(pdf: &[u8], ppi: u32) -> i64 {
    let doc = open(pdf);
    let page = doc.page(1).expect("page").expect("the page reads");
    let mut o = Options::new(ppi);
    o.process = Process::Gray;
    i64::from(geometry(&page, &o).expect("geometry").value.height)
}

fn page(media: &str, content: &str, resources: &str) -> Vec<u8> {
    let mut pdf = Pdf::new(media, content);
    pdf.resources = resources.into();
    pdf.bytes()
}

/// k = 1: the image is the planes of `ifpdf_render::render` with the same options, rearranged pixel
/// by pixel, byte for byte — `Rgb`, `Rgba`, `Gray`.
#[test]
fn k1_is_the_render_planes() {
    let pdf = page(
        "0 0 40 20",
        "1 0 0 rg 2.3 2.2 20 10 re f q /T gs 0 0 1 rg 10.5 5.5 20 10 re f Q \
         0.5 g 25 2 10 15.4 re f 0 0 0 1 k 33 1 3 3 re f",
        "/ExtGState << /T << /ca 0.5 >> >>",
    );
    for (process, transparent, samples) in [
        (Process::Rgb, false, Samples::Rgb),
        (Process::Rgb, true, Samples::Rgba),
        (Process::Gray, false, Samples::Gray),
    ] {
        let o = options(process, transparent);
        let got = device(&pdf, &o, 1).expect("device page");
        assert_eq!(got.k, 1);
        assert_eq!(got.image.samples, samples);
        let (w, h, want) = planes(&pdf, &o, 72);
        assert_eq!(
            (got.image.width as usize, got.image.height as usize),
            (w, h)
        );
        let differ = got
            .image
            .data
            .iter()
            .zip(&want)
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(got.image.data.len(), want.len(), "{samples:?}");
        assert_eq!(differ, 0, "{samples:?}: bytes differ");
        assert!(want.iter().any(|&v| v != 255), "{samples:?}: drawn");
    }
}

/// DeviceGray 0, x 10.3…20.6, y 5.4…14.6, page 40 × 20 pt, k = 4. Row 10 — the averaging of the k ×
/// ppi raster computed here; the edges x = 10 and 20 — not further than 17 from the gs level 67
/// (the level step at bits 4), inside 0, as in gs.
#[test]
fn g1_row_is_the_average_of_the_raster() {
    let pdf = page("0 0 40 20", "0 g 10.3 5.4 10.3 9.2 re f", "");
    let o = options(Process::Gray, false);
    let got = device(&pdf, &o, 4).expect("device page");
    assert_eq!(got.k, 4);
    let (w, h) = (got.image.width as usize, got.image.height as usize);
    assert_eq!((w, h), (40, 20));
    let (kw, kh, raster) = planes(&pdf, &o, 288);
    let d = kh as i64 - 4 * h as i64;
    let row: Vec<u8> = (0..w)
        .map(|x| {
            let mut sum = 0u32;
            for j in 0..4i64 {
                for c in 0..4 {
                    let (r, col) = (4 * 10 + j + d, 4 * x + c);
                    sum += if (0..kh as i64).contains(&r) && col < kw {
                        u32::from(raster[r as usize * kw + col])
                    } else {
                        255
                    };
                }
            }
            ((sum + 8) / 16) as u8
        })
        .collect();
    assert_eq!(&got.image.data[10 * w..11 * w], &row[..]);
    for x in [10, 20] {
        let v = i32::from(row[x]);
        assert!((v - 67).abs() <= 17, "x = {x}: {v} against 67 in gs");
    }
    assert!(row[11..20].iter().all(|&v| v == 0), "inside 0: {row:?}");
}

/// A page height whose raster at 4 × ppi alone, H_k rows, is not 4·H (the raster of k = 4 is). The
/// rows of the rectangle are in the same places as at k = 1; the top output row, where nothing is
/// drawn, is white.
#[test]
fn shift_keeps_rows_in_place() {
    let pdf = page("0 0 20 19.6", "0 g 4 5 12 10 re f", "");
    let (h, hk) = (height(&pdf, 72), height(&pdf, 288));
    assert!(hk < 4 * h, "H_k = {hk}, H = {h}: H_k < k·H is required");
    let o = options(Process::Gray, false);
    let rows = |k: u8| {
        let got = device(&pdf, &o, k).expect("device page");
        assert_eq!(got.k, k);
        let w = got.image.width as usize;
        let painted: Vec<bool> = got
            .image
            .data
            .chunks_exact(w)
            .map(|row| row.iter().any(|&v| v != 255))
            .collect();
        (painted, got.image.data)
    };
    let (one, _) = rows(1);
    let (four, data) = rows(4);
    assert!(one.iter().filter(|&&p| p).count() >= 8, "drawn");
    assert_eq!(four, one, "the rectangle rows at k = 4 and k = 1");
    assert!(data[..20].iter().all(|&v| v == 255), "the top row is white");
}

/// A page filled over its edges, with sides that end inside a pixel, is at k = 4 the image of k =
/// 1, byte for byte: gs paints a pixel at a side of the page or of the CropBox whole or not at
/// all.
#[test]
fn page_sides_are_not_averaged() {
    for (name, entry) in [("page", ""), ("crop", " /CropBox [3.3 2.6 35.4 27.7]")] {
        let mut pdf = Pdf::new("0 0 40.5 30.75", "0.2 g -10 -10 60 60 re f");
        pdf.page.push_str(entry);
        let o = options(Process::Gray, false);
        let of = |k: u8| {
            let got = device(&pdf.bytes(), &o, k).expect("device page");
            assert_eq!(got.k, k, "{name}");
            got.image
        };
        let one = of(1);
        assert!(one.data.iter().any(|&v| v != 255), "{name}: drawn");
        assert!(one == of(4), "{name}");
    }
}

/// The page of 30.5 pt holds the row it covers by half at its top, and its side is no edge for a
/// line beside it: a line of width 0 on the pixels of row 1 stands on them.
///
#[test]
fn a_line_beside_the_page_side_stands_on_pixels() {
    let pdf = page("0 0 40.5 30.5", "0 w -5 29.25 m 50 29.25 l S", "");
    let got = device(&pdf, &options(Process::Gray, false), 4).expect("device page");
    assert_eq!((got.k, got.image.width, got.image.height), (4, 41, 31));
    for (y, row) in got.image.data.as_chunks::<41>().0.iter().enumerate() {
        let want = if y == 1 { 0 } else { 255 };
        assert!(row.iter().all(|&v| v == want), "row {y}: {row:?}");
    }
}

/// Alpha: a red rectangle on an empty page, the left edge x = 10.6 (two of four subpixel columns
/// are covered), k = 4: the edge pixel — A = 128, colour 255, 0, 0; outside the rectangle — (255,
/// 255, 255, 0).
#[test]
fn alpha_edge_keeps_unassociated_color() {
    let pdf = page("0 0 40 20", "1 0 0 rg 10.6 5 19.4 10 re f", "");
    let got = device(&pdf, &options(Process::Rgb, true), 4).expect("device page");
    assert_eq!(got.k, 4);
    assert_eq!(got.image.samples, Samples::Rgba);
    let px = |x: usize, y: usize| {
        let at = 4 * (y * got.image.width as usize + x);
        got.image.data[at..at + 4].to_vec()
    };
    assert_eq!(px(10, 10), [255, 0, 0, 128]);
    assert_eq!(px(15, 10), [255, 0, 0, 255]);
    assert_eq!(px(5, 10), [255, 255, 255, 0]);
    assert_eq!(px(1, 1), [255, 255, 255, 0]);
}

/// Limits: at a small `pixels` k = 4 and 2 do not pass — k = 1 and [`NO_AA`], the image is as at k
/// = 1; memory below its own — the refusal `memory` before the render.
#[test]
fn limits_fall_back_and_memory_refuses() {
    let pdf = page("0 0 40 20", "1 0 0 rg 10.6 5 19.4 10 re f", "");
    let mut o = options(Process::Rgb, false);
    o.render.limits.pixels = 20_000;
    let got = device(&pdf, &o, 4).expect("device page");
    assert_eq!(got.k, 1);
    assert!(got.warnings.iter().any(|w| w.code == NO_AA));
    let plain = device(&pdf, &options(Process::Rgb, false), 1).expect("k = 1");
    assert_eq!(got.image, plain.image);
    assert!(!plain.warnings.iter().any(|w| w.code == NO_AA));

    let own = device_memory(40, 20, 3);
    let mut o = options(Process::Rgb, false);
    o.render.limits.memory = own - 1;
    match device(&pdf, &o, 4) {
        Err(Error::Limit {
            what: "memory",
            need,
            limit,
        }) => assert_eq!((need, limit), (own, own - 1)),
        other => panic!("a memory refusal was expected: {other:?}"),
    }
}

/// `Cmyk` and a transparent background with `Gray` — an options error, not a panic.
#[test]
fn cmyk_and_gray_alpha_are_option_errors() {
    let pdf = page("0 0 40 20", "0 g 1 1 5 5 re f", "");
    let mut cmyk = options(Process::Rgb, false);
    cmyk.render.process = Process::Cmyk;
    for o in [cmyk, options(Process::Gray, true)] {
        match device(&pdf, &o, 4) {
            Err(Error::Options(_)) => {}
            other => panic!("an options error was expected: {other:?}"),
        }
    }
}
