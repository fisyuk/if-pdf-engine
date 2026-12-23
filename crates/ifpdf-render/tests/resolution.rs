//! Resolution per axis: the field `Options::resolution` and `axes()`. A pair (n, n) with an
//! integer n — the same plates as `ppi = n`; the size and the initial matrix — per axis; stroke
//! adjust by default — by the smaller axis; invalid axes — `render.options`.

use ifpdf_cos::testing::{document, stream_object};
use ifpdf_model::{Bytes, Document};
use ifpdf_render::{Options, Plates, geometry, render};

/// One page: `page` — the keys of the page dictionary, `content` — the content.
fn open(page: &str, content: &str) -> Document {
    Document::open(
        Bytes::from(pdf(page, content)),
        &ifpdf_model::Limits::default(),
    )
    .expect("the synthetics open")
}

fn pdf(page: &str, content: &str) -> Vec<u8> {
    let objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /Contents 4 0 R {page} >>").into_bytes(),
        stream_object(content.as_bytes(), ""),
    ];
    document(&objects)
}

fn plates(doc: &Document, options: &Options) -> Plates {
    let page = doc.page(1).expect("page").expect("the page is readable");
    render(doc, &page, options).expect("render").plates
}

fn with_axes(pair: [f64; 2]) -> Options {
    let mut options = Options::new(pair[0].max(pair[1]).ceil() as u32);
    options.resolution = Some(pair);
    options
}

/// Fills, stroke at fractional positions and `/Rotate`: everything that depends on the matrix.
const CONTENT: &str = "0 0 0 1 k 0 0 72 36 re f 1 0 0 0 k 0 30 6 6 re f \
                       0 1 0 0 K 1.7 w 5.13 2 m 5.13 34 l 2 3.21 m 70 3.21 l S";

#[test]
fn integer_pair_equals_ppi() {
    for page in [
        "/MediaBox [0 0 72 36] /Resources << >>",
        "/MediaBox [10 20 82 56] /Rotate 90 /Resources << >>",
    ] {
        let doc = open(page, CONTENT);
        for ppi in [72u32, 100, 150, 300] {
            let pair = with_axes([f64::from(ppi); 2]);
            assert!(
                plates(&doc, &pair) == plates(&doc, &Options::new(ppi)),
                "{page}, {ppi} ppi"
            );
        }
    }
}

#[test]
fn size_and_matrix_by_axes() {
    // The raster — trunc(Pw·rx/72 + ½) × trunc(Ph·ry/72 + ½); the numbers are a gs
    // measurement.
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    for (pair, size) in [
        ([150.0, 300.0], (150, 150)),
        ([300.0, 150.0], (300, 75)),
        ([100.5, 100.5], (101, 50)),
        ([72.4, 72.4], (72, 36)),
        ([72.6, 36.3], (73, 18)),
        ([100.5, 50.0], (101, 25)),
    ] {
        let g = geometry(&page, &with_axes(pair)).expect("geometry").value;
        assert_eq!((g.width, g.height), size, "{pair:?}");
        let [rx, ry] = pair;
        let want = [
            f64::from((rx / 72.0) as f32),
            0.0,
            0.0,
            f64::from((-ry / 72.0) as f32),
            0.0,
            f64::from(size.1),
        ];
        assert_eq!(g.default, want, "{pair:?}");
    }
}

/// Lines of 1.7 pt at fractional positions; `sa` — `/SA` in the ExtGState or not.
fn strokes(sa: Option<bool>) -> Document {
    let (page, content) = strokes_page(sa);
    open(&page, &content)
}

/// The dictionary and the content of the page [`strokes`].
fn strokes_page(sa: Option<bool>) -> (String, String) {
    let mut body = String::new();
    for i in 0..18 {
        let x = 5.13 + 3.37 * f64::from(i);
        body += &format!("{x} 2 m {x} 34 l ");
    }
    for i in 0..17 {
        let y = 3.21 + 1.73 * f64::from(i);
        body += &format!("2 {y} m 70 {y} l ");
    }
    let (pre, resources) = match sa {
        Some(v) => (
            "/G0 gs ",
            format!("/Resources << /ExtGState << /G0 << /SA {v} >> >> >>"),
        ),
        None => ("", "/Resources << >>".to_string()),
    };
    (
        format!("/MediaBox [0 0 72 36] {resources}"),
        format!("{pre}0 0 0 1 K 1.7 w {body}S"),
    )
}

#[test]
fn stroke_adjust_default_by_smaller_axis() {
    // The gs mode: without `/SA` — as `/SA true` if min(rx, ry) < 150, otherwise as `/SA false`.
    //
    let (none, on, off) = (strokes(None), strokes(Some(true)), strokes(Some(false)));
    for (pair, adjust) in [
        ([200.0, 100.0], true),
        ([100.0, 200.0], true),
        ([149.5, 149.5], true),
        ([150.5, 100.0], true),
        ([150.0, 150.5], false),
        ([150.0, 300.0], false),
    ] {
        let mut options = with_axes(pair);
        options.gs_mode = true;
        let default = plates(&none, &options);
        let (same, other) = if adjust { (&on, &off) } else { (&off, &on) };
        assert!(
            default == plates(same, &options),
            "{pair:?}: default {adjust}"
        );
        assert!(
            default != plates(other, &options),
            "{pair:?}: /SA is distinguishable"
        );
    }
}

#[test]
fn bad_axes_are_options_error() {
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    for pair in [
        [f64::NAN, 72.0],
        [72.0, 0.0],
        [f64::INFINITY, 72.0],
        [72.0, f64::NEG_INFINITY],
        [0.5, 72.0],
        [-1.0, 72.0],
    ] {
        let mut options = Options::new(72);
        options.resolution = Some(pair);
        let error = render(&doc, &page, &options).expect_err("invalid axis");
        assert_eq!(error.code(), "render.options", "{pair:?}");
        let error = geometry(&page, &options).expect_err("invalid axis");
        assert_eq!(error.code(), "render.options", "{pair:?}");
    }
    let mut options = with_axes([72.0, 72.0]);
    options.page_space = true;
    let error = render(&doc, &page, &options).expect_err("page_space with resolution");
    assert_eq!(error.code(), "render.options");
}

#[test]
fn side_beyond_limit_is_error() {
    // A side beyond the raster limit on one axis — an error, not a panic.
    let doc = open("/MediaBox [0 0 72 36] /Resources << >>", CONTENT);
    let page = doc.page(1).unwrap().unwrap();
    let mut options = Options::new(72);
    options.resolution = Some([1.0e12, 72.0]);
    let error = render(&doc, &page, &options).expect_err("a side beyond the limit");
    assert_eq!(error.code(), "render.limit");
}

/// The page of the group `sa` in the gs mode at all 10 resolutions of the measurement = gs byte
/// for byte (the K plate against the K channel of the gs `pamcmyk32`). The CLI has no gs mode:
/// there the stroke is by the standard, without adjustment (`pdf.by_standard`).
///
#[test]
fn k3_stroke_adjust_equals_gs() {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("the check against gs is skipped — gs on macOS only");
        return;
    }
    let gs = std::path::Path::new(gsref::manifest::DEFAULT_GS);
    gsref::manifest::verify(gs).expect("gs manifest");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("s178_k3");
    std::fs::create_dir_all(&dir).unwrap();
    let (page, content) = strokes_page(None);
    std::fs::write(dir.join("sa.pdf"), pdf(&page, &content)).unwrap();
    let doc = strokes(None);
    for pair in [
        [100.0, 100.0],
        [200.0, 200.0],
        [100.0, 200.0],
        [200.0, 100.0],
        [149.0, 150.0],
        [150.0, 149.0],
        [149.5, 149.5],
        [150.5, 100.0],
        [150.0, 150.0],
        [150.0, 150.5],
    ] {
        let r = format!("-r{}x{}", pair[0], pair[1]);
        let out = std::process::Command::new(gs)
            .args(["-q", "-sDEVICE=pamcmyk32", "-o", "-", &r, "sa.pdf"])
            .current_dir(&dir)
            .output()
            .expect("gs");
        assert!(out.status.success(), "gs {r}");
        let end = out
            .stdout
            .windows(7)
            .position(|w| w == b"ENDHDR\n")
            .unwrap()
            + 7;
        let black: Vec<u8> = out.stdout[end..].chunks(4).map(|p| p[3]).collect();
        let mut options = with_axes(pair);
        options.gs_mode = true;
        let plates = plates(&doc, &options);
        let ifpdf_render::Samples::U8(ours) = &plates.planes[3].samples else {
            panic!("8 bits");
        };
        assert!(ours == &black, "{r}");
    }
}
