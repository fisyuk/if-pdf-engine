//! Canvas: the `Options::media` field. A canvas equal to the page box gives the same plates as
//! `Page`; `Paper` changes only entry 0 of the §24 warning; an invalid canvas — `render.options`.
//! The placement check against gs — K1 in `ifpdf/tests/geometry.rs`. A translated page:
//! `Options::translate`.

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Media, Options, Plates, Samples, Window, geometry, render};

fn open(page: &str, content: &str) -> Document {
    open_with(page, content, Vec::new())
}

/// The page with `extra` as objects 5, 6, ….
fn open_with(page: &str, content: &str, extra: Vec<Vec<u8>>) -> Document {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    objects.extend(extra);
    Document::open(
        Bytes::from(document(&objects)),
        &ifpdf_model::Limits::default(),
    )
    .expect("the synthetics open")
}

fn plates(doc: &Document, options: &Options) -> Plates {
    let page = doc.page(1).expect("page").expect("the page is readable");
    render(doc, &page, options).expect("render").plates
}

fn with_media(ppi: u32, media: Media) -> Options {
    let mut options = Options::new(ppi);
    options.media = media;
    options
}

const CONTENT: &str = "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f \
                       0 1 0 0 K 1.7 w 5.13 2 m 5.13 34 l 2 3.21 m 70 3.21 l S";

/// A canvas equal to the page box after `/Rotate` — no shift and no scale: the `Fixed` and `Fit`
/// plates equal the `Page` plates. The target media of `Page` has those sides in pt at any ppi and
/// the default matrix.
#[test]
fn canvas_equal_to_box_is_page() {
    for (page, size) in [
        ("/MediaBox [0 0 72 36] /Resources << >>", [72.0, 36.0]),
        (
            "/MediaBox [10 20 82 56] /Rotate 90 /Resources << >>",
            [36.0, 72.0],
        ),
    ] {
        let doc = open(page, CONTENT);
        for ppi in [72u32, 150] {
            let [width, height] = size;
            let base = plates(&doc, &Options::new(ppi));
            let first = doc.page(1).unwrap().unwrap();
            let read = geometry(&first, &Options::new(ppi)).expect("geometry");
            assert_eq!(
                read.value.media,
                Some(ifpdf_content::TargetMedia {
                    size,
                    device: read.value.default
                }),
                "{page}, {ppi} ppi"
            );
            for media in [Media::Fixed { width, height }, Media::Fit { width, height }] {
                assert!(
                    plates(&doc, &with_media(ppi, media)) == base,
                    "{page}, {ppi} ppi, {media:?}"
                );
            }
        }
    }
}

/// `Paper` — entry 0 of the §24 candidates: a page within the tolerance of it gives the warning,
/// without `Paper` — none; the raster size — from the page box.
#[test]
fn paper_is_record_zero() {
    let doc = open("/MediaBox [0 0 100.03 50] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let plain = geometry(&page, &Options::new(72)).expect("geometry");
    assert_eq!(plain.value.gs_media, None);
    let paper = with_media(
        72,
        Media::Paper {
            width: 100.0,
            height: 50.0,
        },
    );
    let near = geometry(&page, &paper).expect("geometry");
    let found = near.value.gs_media.expect("entry 0");
    assert_eq!(found.format, [100.0, 50.0]);
    assert_eq!(
        (near.value.width, near.value.height),
        (plain.value.width, plain.value.height)
    );
    let warned = |w: &[ifpdf_model::Warning]| w.iter().any(|w| w.text.contains("fitted"));
    assert!(warned(&near.warnings) && !warned(&plain.warnings));
    // On a canvas (`Fixed`, `Fit`) there is no fitting in gs either (§24.1): no entry.
    for media in [
        Media::Fixed {
            width: 100.0,
            height: 50.0,
        },
        Media::Fit {
            width: 100.0,
            height: 50.0,
        },
    ] {
        let read = geometry(&page, &with_media(72, media)).expect("geometry");
        assert_eq!(read.value.gs_media, None, "{media:?}");
        assert!(!warned(&read.warnings), "{media:?}");
        // The canvas is the target media of `/FixedPrint` (before it): its size, the default
        // matrix of the render.
        assert_eq!(
            read.value.media,
            Some(ifpdf_content::TargetMedia {
                size: [100.0, 50.0],
                device: read.value.default
            }),
            "{media:?}"
        );
    }
}

/// An invalid canvas and `page_space` with a canvas — `render.options`, a canvas side in pixels
/// beyond the raster limit — too, not a panic.
#[test]
fn bad_media_is_options_error() {
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let mut cases = Vec::new();
    for [width, height] in [
        [f64::NAN, 50.0],
        [100.0, 0.0],
        [f64::INFINITY, 50.0],
        [100.0, -1.0],
        [1.0e12, 50.0],
    ] {
        cases.push(Media::Fixed { width, height });
        cases.push(Media::Fit { width, height });
        if [width, height] != [1.0e12, 50.0] {
            cases.push(Media::Paper { width, height });
        }
    }
    for media in cases {
        let options = with_media(72, media);
        let error = render(&doc, &page, &options).expect_err("invalid canvas");
        assert_eq!(error.code(), "render.options", "{media:?}");
        let error = geometry(&page, &options).expect_err("invalid canvas");
        assert_eq!(error.code(), "render.options", "{media:?}");
    }
    let mut options = with_media(
        72,
        Media::Paper {
            width: 100.0,
            height: 50.0,
        },
    );
    options.page_space = true;
    let error = render(&doc, &page, &options).expect_err("page_space with a canvas");
    assert_eq!(error.code(), "render.options");
}

/// Sample (x, y) of plane `plane`.
fn sample(plates: &Plates, plane: usize, x: u32, y: u32) -> u16 {
    let at = (y * plates.width + x) as usize;
    match &plates.planes[plane].samples {
        Samples::U8(values) => u16::from(values[at]),
        Samples::U16(values) => values[at],
    }
}

/// Pixel (x, y) has a colourant on some plate.
fn inked(plates: &Plates, x: u32, y: u32) -> bool {
    (0..plates.planes.len()).any(|p| sample(plates, p, x, y) > 0)
}

/// `got` equals `page` moved by (dx, dy) pixels, paper where no page pixel moves in.
fn assert_moved(got: &Plates, page: &Plates, dx: u32, dy: u32, what: &str) {
    let names = |p: &Plates| p.planes.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(got), names(page), "{what}: plates");
    for y in 0..got.height {
        for x in 0..got.width {
            let from = x
                .checked_sub(dx)
                .zip(y.checked_sub(dy))
                .filter(|&(px, py)| px < page.width && py < page.height);
            for plane in 0..got.planes.len() {
                let want = from.map_or(0, |(px, py)| sample(page, plane, px, py));
                assert_eq!(
                    sample(got, plane, x, y),
                    want,
                    "{what}: plane {plane}, pixel ({x}, {y})"
                );
            }
        }
    }
}

/// A `/Rotate 90` page with its MediaBox origin off zero and a CropBox inside, everything at whole
/// pixels at 144 ppi; `translate [6, −3.5]` pt moves it 12 columns right and 7 rows down on the
/// medium. On `Page` that is the page render moved, with the medium (the `/FixedPrint` target)
/// unmoved; on a `Fixed` canvas 30 × 20 pt larger, the same page moved from the canvas's lower left
/// corner, the moved CropBox its only page clip.
#[test]
fn translate_whole_pixels() {
    let rgb: Vec<u8> = (0..36u32).map(|k| (k * 71 % 256) as u8).collect();
    let image = stream_object(
        &rgb,
        "/Type /XObject /Subtype /Image /Width 4 /Height 3 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8",
    );
    // The magenta fill crosses the CropBox top side (y 77), the right side of the medium under
    // `/Rotate 90` (ISO 32000-2 §7.7.3.3, Table 31: clockwise).
    let doc = open_with(
        "/MediaBox [13 7 113 87] /CropBox [18 12 98 77] /Rotate 90 \
         /Resources << /XObject << /Im0 5 0 R >> >>",
        "0 0 0 1 k 20 15 30 20 re f 1 0 0 0 k 60 20 10 40 re f 0 1 0 0 k 40 60 20 27 re f \
         q 8 0 0 6 30 40 cm /Im0 Do Q",
        vec![image],
    );
    let page = doc.page(1).unwrap().unwrap();
    let plain = Options::new(144);
    let base = plates(&doc, &plain);
    assert_eq!((base.width, base.height), (160, 200));
    let mut moved = Options::new(144);
    moved.translate = Some([6.0, -3.5]);
    assert_moved(&plates(&doc, &moved), &base, 12, 7, "Page");
    let target = |options: &Options| geometry(&page, options).expect("geometry").value.media;
    assert!(target(&plain).is_some());
    assert_eq!(target(&moved), target(&plain));
    moved.media = Media::Fixed {
        width: 110.0,
        height: 120.0,
    };
    let canvas = plates(&doc, &moved);
    assert_eq!((canvas.width, canvas.height), (220, 240));
    assert_moved(&canvas, &base, 12, 240 - 200 + 7, "Fixed");
}

//
//
//
//
//
#[test]
fn translate_fraction_clips_outward() {
    let doc = open(
        "/MediaBox [0 0 40.5 30.5] /Resources << >>",
        "0 g -10 -10 61 51 re f",
    );
    let canvas = Media::Fixed {
        width: 50.0,
        height: 40.0,
    };
    // (media, translate, [(column, inked)] at row 20, [(row, inked)] at column 20).
    type Probes = &'static [(u32, bool)];
    let cases: [(Media, bool, [f64; 2], Probes, Probes); 4] = [
        (
            Media::Page,
            false,
            [0.6, 0.6],
            &[(0, true), (40, true)],
            &[(0, true), (30, true)],
        ),
        (
            Media::Page,
            true,
            [0.6, 0.6],
            &[(0, true), (40, true)],
            &[(0, false), (1, true), (30, true)],
        ),
        (
            canvas,
            false,
            [0.0, 0.3],
            &[(40, true), (41, false)],
            &[(8, false), (9, true), (39, true)],
        ),
        (
            canvas,
            false,
            [0.6, 0.6],
            &[(41, true), (42, false)],
            &[(8, true)],
        ),
    ];
    for (media, gs_mode, translate, columns, rows) in cases {
        let mut options = with_media(72, media);
        options.gs_mode = gs_mode;
        options.translate = Some(translate);
        let got = plates(&doc, &options);
        for &(x, ink) in columns {
            assert_eq!(
                inked(&got, x, 20),
                ink,
                "{media:?} {translate:?}: column {x}"
            );
        }
        for &(y, ink) in rows {
            assert_eq!(inked(&got, 20, y), ink, "{media:?} {translate:?}: row {y}");
        }
    }
}

/// The frame along the page's sides, `/SA true`, on a canvas a pixel larger at `output_pixel`
/// 1: each side is one pixel (ISO 32000-2 10.7.5), those on the right and at the bottom inside
/// the page, whose edge is one though the raster goes on.
#[test]
fn page_frame_on_a_larger_canvas() {
    let doc = open(
        "/MediaBox [0 0 60 40] /Resources << /ExtGState << /Sa << /SA true >> >> >>",
        "/Sa gs 1 w 0 0 60 40 re S",
    );
    let canvas = Media::Fixed {
        width: 61.0,
        height: 41.0,
    };
    let got = plates(&doc, &with_media(72, canvas));
    let columns: Vec<u32> = (0..61).filter(|&x| inked(&got, x, 20)).collect();
    let rows: Vec<u32> = (0..41).filter(|&y| inked(&got, 20, y)).collect();
    assert_eq!((columns, rows), (vec![0, 59], vec![1, 40]));
}

/// A non-finite or too far translation, and `translate` with `page_space`, a fitted canvas or
/// a window, are `render.options`; `Paper` with `translate` renders.
///
#[test]
fn translate_options() {
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let moved = |translate: [f64; 2]| {
        let mut options = Options::new(72);
        options.translate = Some(translate);
        options
    };
    let mut cases = vec![moved([f64::NAN, 0.0]), moved([0.0, -1.0e12])];
    let mut space = moved([1.0, 1.0]);
    space.page_space = true;
    cases.push(space);
    let mut fit = moved([1.0, 1.0]);
    fit.media = Media::Fit {
        width: 100.0,
        height: 50.0,
    };
    cases.push(fit);
    let mut window = moved([1.0, 1.0]);
    window.window = Some(Window {
        x: 0,
        y: 0,
        width: 10,
        height: 10,
    });
    cases.push(window);
    for options in cases {
        let error = render(&doc, &page, &options).expect_err("refused");
        assert_eq!(error.code(), "render.options", "{error}");
    }
    let mut paper = moved([1.0, 1.0]);
    paper.media = Media::Paper {
        width: 100.0,
        height: 50.0,
    };
    render(&doc, &page, &paper).expect("Paper with translate");
}
