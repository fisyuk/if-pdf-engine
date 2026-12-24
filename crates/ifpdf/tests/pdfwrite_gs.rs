//! K9 — the `pdfwrite` base against gs: the number of pages, their order and the boxes of the
//! output equal the gs output; both outputs are read by `ifpdf-info`. Cases: one input,
//! `-dFirstPage`/`-dLastPage`, `-sPageList`, two inputs, an input repeat with its own pages, `%d`,
//! `-dUseTrimBox`, `-dNoUserUnit`. Our output is also checked against the expectation by the
//! construction of the synthetics (the page size `i` of the input is known), so without gs (not
//! macOS, `PDFE_GSREF_SKIP=1`) the test checks us by the expectation. gs — by the `gsref` path and
//! manifest. Render and untouched objects on the synthetics — `pdfwrite_base.rs`.

mod common;
#[path = "pdfwrite_gs/shared.rs"]
mod shared;

use std::path::Path;

use common::{bin, boxes_pdf, dir, sizes_pdf};
use shared::*;

const A: [[f64; 2]; 4] = [[100.0, 50.0], [110.0, 60.0], [120.0, 70.0], [130.0, 80.0]];
const B: [[f64; 2]; 2] = [[200.0, 100.0], [210.0, 110.0]];

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "one input",
            args: &["a.pdf"],
            out: "x.pdf",
            sizes: &A,
            crop_kept: false,
        },
        Case {
            name: "FirstPage/LastPage",
            args: &["-dFirstPage=2", "-dLastPage=3", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[1], A[2]],
            crop_kept: false,
        },
        Case {
            name: "PageList",
            args: &["-sPageList=1,3,4", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[2], A[3]],
            crop_kept: false,
        },
        Case {
            name: "two inputs",
            args: &["a.pdf", "b.pdf"],
            out: "x.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[0], B[1]],
            crop_kept: false,
        },
        Case {
            name: "повтор входа со своими страницами",
            args: &["-sPageList=3", "a.pdf", "-sPageList=1,2", "a.pdf"],
            out: "x.pdf",
            sizes: &[A[2], A[0], A[1]],
            crop_kept: false,
        },
        Case {
            name: "%d",
            args: &["a.pdf", "-sPageList=2", "b.pdf"],
            out: "p%d.pdf",
            sizes: &[A[0], A[1], A[2], A[3], B[1]],
            crop_kept: false,
        },
        // boxes: TrimBox 160 × 160; off: TrimBox 160 × 160 away from the origin; rot:
        // TrimBox 160 × 80 and `/Rotate 90` — visible 80 × 160.
        Case {
            name: "UseTrimBox",
            args: &["-dUseTrimBox", "boxes.pdf", "off.pdf", "rot.pdf"],
            out: "x.pdf",
            sizes: &[[160.0, 160.0], [160.0, 160.0], [80.0, 160.0]],
            crop_kept: false,
        },
        // `/UserUnit 2` on a 72 × 36 page: visible 144 × 72, with the key — 72 × 36.
        Case {
            name: "NoUserUnit",
            args: &["-dNoUserUnit", "uu.pdf"],
            out: "x.pdf",
            sizes: &[[72.0, 36.0]],
            crop_kept: false,
        },
        Case {
            name: "UserUnit без ключа",
            args: &["uu.pdf"],
            out: "x.pdf",
            sizes: &[[144.0, 72.0]],
            crop_kept: false,
        },
        // Without TrimBox: in ours CropBox stays — visible 190 × 190; gs — 200 × 200 (MediaBox),
        // the content clipped by CropBox. The difference is recorded.
        Case {
            name: "UseTrimBox без TrimBox",
            args: &["-dUseTrimBox", "croponly.pdf"],
            out: "x.pdf",
            sizes: &[[190.0, 190.0]],
            crop_kept: true,
        },
    ]
}

fn synth(d: &Path) {
    let all = "/CropBox [5 5 195 195] /BleedBox [10 10 190 190] /TrimBox [20 20 180 180] \
               /ArtBox [30 30 170 170]";
    let size = |s: &[[f64; 2]]| -> Vec<(u32, u32)> {
        s.iter().map(|[w, h]| (*w as u32, *h as u32)).collect()
    };
    let files = [
        ("a.pdf", sizes_pdf(&size(&A))),
        ("b.pdf", sizes_pdf(&size(&B))),
        ("boxes.pdf", boxes_pdf("0 0 200 200", all)),
        (
            "off.pdf",
            boxes_pdf("100 50 300 250", "/TrimBox [120 70 280 230]"),
        ),
        (
            "rot.pdf",
            boxes_pdf("0 0 200 200", "/TrimBox [20 20 180 100] /Rotate 90"),
        ),
        ("uu.pdf", boxes_pdf("0 0 72 36", "/UserUnit 2")),
        (
            "croponly.pdf",
            boxes_pdf("0 0 200 200", "/CropBox [5 5 195 195]"),
        ),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("synthetics");
    }
}

/// K9 on the step 0 synthetics.
#[test]
fn k9_synthetic() {
    let d = dir("k9");
    synth(&d);
    let gs = !without_gs("k9_synthetic");
    if gs {
        gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    }
    for case in cases() {
        let ours = produce(&bin(), &d, "o", &case);
        // Determinism (principle 5): a second run — the same bytes.
        assert_eq!(
            ours,
            produce(&bin(), &d, "o", &case),
            "{}: two runs",
            case.name
        );
        let mine = all_sheets(&ours);
        let sizes: Vec<[f64; 2]> = mine.iter().map(|s| s.size).collect();
        assert!(
            sizes.len() == case.sizes.len()
                && sizes.iter().zip(case.sizes).all(|(a, b)| near(a, b)),
            "{}: sizes {sizes:?}, expectation {:?}",
            case.name,
            case.sizes
        );
        if case.out.contains("%d") {
            assert_eq!(ours.len(), case.sizes.len(), "{}: files", case.name);
        }
        if gs {
            let theirs = produce(Path::new(GS), &d, "g", &case);
            assert_eq!(theirs.len(), ours.len(), "{}: gs files", case.name);
            let compared: Vec<Sheet> = if case.crop_kept {
                let kept: Vec<Sheet> = mine.iter().filter_map(without_crop).collect();
                assert_eq!(
                    kept.len(),
                    mine.len(),
                    "{}: CropBox did not stay",
                    case.name
                );
                kept
            } else {
                mine.clone()
            };
            if let Err(e) = agree(&all_sheets(&theirs), &compared, None) {
                panic!("{}: {e}", case.name);
            }
        }
    }
}
