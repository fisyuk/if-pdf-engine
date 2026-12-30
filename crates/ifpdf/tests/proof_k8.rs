//! The PNG of `ifpdf -difPDFProof` by the command of the `preview` side of the `gsref` stand is
//! byte-equal to the API preview with the same parameters. The comparison is with the API in the
//! same run.
//!
//! The same parameters include black point compensation: the CLI is the gs compatibility mode and
//! its proof path keeps `render.bpc = true`, while the engine default and so `preview_file` have it
//! off. `k8_synthetic` compares with `preview_file` where black point compensation does not show;
//! on page 3 with print annotations (a DeviceRGB appearance through an ICC link at Relative) it
//! compares with `ifpdf_preview::preview` at `render.bpc = true` ([`api_bpc`], the `preview_file`
//! parameters copied there) and asserts that `preview_file` differs.
//!
//!
//! - `k8_synthetic` (CI): a grid of pages × ppi × box × annotations × antialiasing, all pairs of
//!   values (`PAIRS`), the full product — `k8_synthetic_full` (`#[ignore]`); `pngalpha`,
//!   `png16malpha` — the same command with their device and a transparent background.
//!
//! Catches: a CLI option mapped to the wrong `preview_file` parameter, alone or with another;
//! axes: page, ppi, box, annotations, antialiasing — the option mapping, device — the
//! transparent background of the alpha devices.
mod common;
#[path = "proof_k8/shared.rs"]
mod shared;

use common::{dir, pixels, raw_pdf, stream};
use gsref::Recipe;
use gsref::recipe::{Annots, PageBox};
use ifpdf_model::BoxKind;
use ifpdf_preview::{FileOptions, Format, preview_file};
use shared::*;

fn file_options(page: u32, r: &Recipe, transparent: bool) -> FileOptions {
    FileOptions {
        page,
        ppi: r.dpi,
        page_box: match r.page_box {
            PageBox::Crop => BoxKind::Crop,
            PageBox::Trim => BoxKind::Trim,
            PageBox::Bleed => BoxKind::Bleed,
            PageBox::Art => BoxKind::Art,
            PageBox::Media => BoxKind::Media,
        },
        annotations: match r.annots {
            Annots::Print => ifpdf_model::AnnotationChoice::Print,
            _ => ifpdf_model::AnnotationChoice::None,
        },
        transparent,
        antialias: r.aa > 1,
        format: Format::Png,
        ..FileOptions::default()
    }
}

/// Five pages: a CMYK fill; a spot ink with overprint; an annotation with an appearance; different
/// Media, Crop, Trim; a slanted edge.
fn grid_pdf() -> Vec<u8> {
    let page = |content: u32, extra: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] {extra} /Contents {content} 0 R \
             /Resources << /ColorSpace << /G 13 0 R >> /ExtGState << /OP << /OP true /op true >> >> >> >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R 6 0 R 7 0 R] /Count 5 >>".to_owned(),
        page(8, ""),
        page(9, ""),
        page(
            10,
            "/Annots [<< /Type /Annot /Subtype /Square /Rect [20 20 90 80] /F 4 /AP << /N 14 0 R >> >>]",
        ),
        page(11, "/CropBox [10 5 190 95] /TrimBox [30 15 170 85]"),
        page(12, ""),
        stream(
            "",
            "0.1 0.8 0.3 0 k 0 0 200 100 re f 0 0 0 1 k 20.4 20.4 60 30 re f",
        ),
        stream(
            "",
            "0.6 0 0 0 k 0 0 120 100 re f /OP gs /G cs 0.8 scn 60 10 120 60 re f",
        ),
        stream("", "0 0.4 1 0 k 0 0 200 100 re f"),
        stream(
            "",
            "0 0 0 0.3 k 0 0 200 100 re f 1 0 0 0 k 0 0 25 25 re f 175 75 25 25 re f 0 1 0 0 k 60 30 80 40 re f",
        ),
        stream(
            "",
            "0.2 0.7 0 0 k 5 3 m 196 70 l 12 97 l f 0 0 0 1 k 100 4 m 190 10 l 120 50 l f",
        ),
        "[/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>]"
            .to_owned(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 70 60]",
            "1 0 0 rg 0 0 70 60 re f 0 0 1 RG 4 w 10 10 m 60 50 l S",
        ),
    ])
}

/// The grid of `k8_synthetic`: page (1–5), ppi (72, 150), page box (`media`, `crop`, `trim`),
/// annotations (`print`, none), antialiasing (1, 4). The CLI and the API share one code path
/// past the options, so a defect of this test is a wrong mapping of one option or of two
/// options together: every pair of values of every two factors appears in some row (15 rows,
/// the least for 5 × 3 values; checked in the test). The full product, 120 rows, is
/// `k8_synthetic_full` (`#[ignore]`).
const PAIRS: [(u32, u32, PageBox, Annots, u8); 15] = [
    (1, 150, PageBox::Media, Annots::Print, 4),
    (1, 150, PageBox::Crop, Annots::None, 1),
    (1, 72, PageBox::Trim, Annots::Print, 1),
    (2, 72, PageBox::Media, Annots::None, 1),
    (2, 150, PageBox::Crop, Annots::None, 4),
    (2, 72, PageBox::Trim, Annots::Print, 4),
    (3, 72, PageBox::Media, Annots::Print, 1),
    (3, 150, PageBox::Crop, Annots::None, 4),
    (3, 72, PageBox::Trim, Annots::None, 1),
    (4, 72, PageBox::Media, Annots::None, 1),
    (4, 150, PageBox::Crop, Annots::None, 1),
    (4, 150, PageBox::Trim, Annots::Print, 4),
    (5, 150, PageBox::Media, Annots::Print, 1),
    (5, 72, PageBox::Crop, Annots::Print, 4),
    (5, 72, PageBox::Trim, Annots::None, 4),
];

/// The rows of the full product of the grid of [`PAIRS`].
fn full_grid() -> Vec<(u32, u32, PageBox, Annots, u8)> {
    let mut rows = Vec::new();
    for page in 1..=5 {
        for ppi in [72, 150] {
            for page_box in [PageBox::Media, PageBox::Crop, PageBox::Trim] {
                for annots in [Annots::Print, Annots::None] {
                    for aa in [1, 4] {
                        rows.push((page, ppi, page_box, annots, aa));
                    }
                }
            }
        }
    }
    rows
}

/// K8 on the synthetic grid: the engine PNG by the side's command equals `preview_file` on the
/// rows of `grid`, and on page 3 with print annotations the API with the CLI's parameters
/// ([`api_bpc`]); `pngalpha`, `png16malpha`, over white, — pages 2, 4, 5 at `aa` 1 and 4 (all rows: 2 × 3 ×
/// 2).
fn k8_on(grid: &[(u32, u32, PageBox, Annots, u8)]) {
    let d = dir("p5a_k8");
    let input = d.join("grid.pdf");
    let bytes = grid_pdf();
    std::fs::write(&input, &bytes).unwrap();
    let resources = resources();
    let api = |page: u32, r: &Recipe, transparent: bool| {
        api_bpc(
            &bytes,
            &file_options(page, r, transparent),
            resources.clone(),
        )
        .unwrap()
    };
    let default = |page: u32, r: &Recipe, transparent: bool| {
        let file = file_options(page, r, transparent);
        preview_file(&bytes, &file, resources.clone())
            .result
            .unwrap()
            .bytes
    };
    for &(page, ppi, page_box, annots, aa) in grid {
        let r = recipe(ppi, page_box, annots, aa);
        let got = call(&input, page, &r, &d.join("call"), None);
        let png = got.png.unwrap_or_else(|e| panic!("{e}: {}", got.stderr));
        let png = without_srgb(&png);
        let what = format!("page {page}, {ppi} ppi, {page_box:?}, {annots:?}, aa {aa}");
        if page != 3 || annots != Annots::Print {
            assert!(png == Some(default(page, &r, false)), "{what}");
        } else {
            assert!(png == Some(api(page, &r, false)), "{what}");
            // The DeviceRGB annotation appearance goes through an ICC link at Relative, where
            // black point compensation shows.
            assert!(
                png != Some(default(page, &r, false)),
                "page 3, {ppi} ppi, {page_box:?}, aa {aa}: `preview_file` (engine default) \
                 equals the CLI proof, so either the API default turned black point \
                 compensation on or the CLI proof lost it (the engine default is off)"
            );
        }
    }
    for device in ["pngalpha", "png16malpha"] {
        for page in [2, 4, 5] {
            for aa in [1, 4] {
                let r = recipe(72, PageBox::Crop, Annots::Print, aa);
                let got = call(&input, page, &r, &d.join("call"), Some(device));
                let png = got.png.unwrap_or_else(|e| panic!("{e}: {}", got.stderr));
                // Over white, the picture without alpha.
                let white = pixels(&default(page, &r, false)).2;
                let over =
                    |c: u8, a: u8| (u32::from(c) * u32::from(a) + 127) / 255 + 255 - u32::from(a);
                let (_, _, rgba) = pixels(&png);
                assert_eq!(rgba.len() / 4, white.len() / 3);
                for (px, white) in rgba.chunks(4).zip(white.chunks(3)) {
                    let near = |(&c, &w): (&u8, &u8)| over(c, px[3]).abs_diff(u32::from(w)) <= 1;
                    assert!(
                        px.iter().zip(white).all(near),
                        "{device}: page {page}, aa {aa}: {px:?} over white is not {white:?}"
                    );
                }
            }
        }
    }
}

/// K8 on the synthetics by [`PAIRS`] (CI).
#[test]
fn k8_synthetic() {
    let full = full_grid();
    assert_eq!(full.len(), 120);
    let factor = |row: &(u32, u32, PageBox, Annots, u8), k: usize| match k {
        0 => format!("{}", row.0),
        1 => format!("{}", row.1),
        2 => format!("{:?}", row.2),
        3 => format!("{:?}", row.3),
        _ => format!("{}", row.4),
    };
    for a in 0..5 {
        for b in a + 1..5 {
            let need: std::collections::BTreeSet<_> =
                full.iter().map(|r| (factor(r, a), factor(r, b))).collect();
            let have: std::collections::BTreeSet<_> =
                PAIRS.iter().map(|r| (factor(r, a), factor(r, b))).collect();
            assert_eq!(have, need, "PAIRS: factors {a} and {b}");
        }
    }
    k8_on(&PAIRS);
}

/// K8 on the synthetics: the full product of the grid, 120 rows (`#[ignore]`).
#[test]
#[ignore]
fn k8_synthetic_full() {
    k8_on(&full_grid());
}
