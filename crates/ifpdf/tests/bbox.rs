//! The `bbox` device, through the binary: the bytes on stderr. The lines are those of gs 10.08.0
//! where a row does not say otherwise. What a mark is, is tested in
//! `ifpdf-geometry/tests/extent.rs`.
mod common;

use std::path::Path;
use std::process::Output;

use common::{bin, call, dir, raw_pdf, stream};

const BOX: &str = "10 20 30 40 re f";
/// The lines of [`BOX`] at the default resolution.
const LINES: &str = "%%BoundingBox: 9 19 41 61\n\
     %%HiResBoundingBox: 9.990000 19.997999 40.013999 60.011998\n";
/// The lines of [`BOX`] with `100 30 50 40 re f`.
const WIDE: &str = "%%BoundingBox: 9 19 151 71\n\
     %%HiResBoundingBox: 9.990000 19.997999 150.011995 70.001998\n";
const NONE: &str = "%%BoundingBox: 0 0 0 0\n\
     %%HiResBoundingBox: 0.000000 0.000000 0.000000 0.000000\n";

/// Pages of 200 x 100 pt, each its content and the rest of its dictionary.
fn pages(pages: &[(&str, &str)], resources: &str) -> Vec<u8> {
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 3 + 2 * i))
        .collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        ),
    ];
    for (i, (content, extra)) in pages.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] {extra} \
             /Resources << {resources} >> /Contents {} 0 R >>",
            4 + 2 * i
        ));
        objs.push(stream("", content));
    }
    raw_pdf(&objs)
}

/// `bbox` on the file `pdf` in `d`.
fn bbox(d: &Path, pdf: &[u8], keys: &[&str]) -> Output {
    std::fs::write(d.join("in.pdf"), pdf).expect("input");
    let mut args = vec!["-dNOPAUSE", "-dBATCH", "-sDEVICE=bbox"];
    args.extend_from_slice(keys);
    args.push("in.pdf");
    call(&bin(), &args, d)
}

/// The one page `content` gives the lines `want`, and nothing else on stderr.
fn check(name: &str, content: &str, extra: &str, resources: &str, runs: &[(&[&str], &str)]) {
    let d = dir(&format!("bbox_{name}"));
    let pdf = pages(&[(content, extra)], resources);
    for (keys, want) in runs {
        let o = bbox(&d, &pdf, keys);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(
            (o.status.code(), &*err),
            (Some(0), *want),
            "{name} {keys:?}"
        );
    }
}

/// The lines of a box on whole points at 72 ppi.
fn whole(b: [u32; 4]) -> String {
    let [x0, y0, x1, y1] = b;
    format!(
        "%%BoundingBox: {x0} {y0} {x1} {y1}\n\
         %%HiResBoundingBox: {x0}.000000 {y0}.000000 {x1}.000000 {y1}.000000\n"
    )
}

/// The grid at 4000 ppi, where the division by the scale is not exact, and at 72; the cut at the
/// raster's edge, which at 4000 ppi is not the page's.
#[test]
fn grid_and_page_edge() {
    let black = format!("0 g {BOX}");
    check("a_int", &black, "", "", &[(&[], LINES)]);
    check(
        "c_rect",
        "0 g 20 30 100 40 re W n 0 0 200 100 re f",
        "",
        "",
        &[
            (
                &[],
                "%%BoundingBox: 19 29 121 71\n\
                 %%HiResBoundingBox: 19.997999 29.987999 120.005996 70.001998\n",
            ),
            (&["-r72"], &whole([20, 30, 120, 70])),
        ],
    );
    let page = "%%BoundingBox: 0 0 200 101\n\
         %%HiResBoundingBox: 0.000000 0.000000 199.997994 100.007997\n";
    check("a_over", "0 g -50 -50 500 500 re f", "", "", &[(&[], page)]);
    // Not gs, whose shading leaves the page: ISO 32000-2, 14.11.2.1.
    let axial = "/Shading << /H << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [50 0 150 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >>";
    check("h_ax", "/H sh", "", axial, &[(&[], page)]);
    // Not gs (9 1 201 99): the pixels of a line on the right side are past the page
    // (ISO 32000-2, 10.7.4).
    check(
        "a_right",
        &format!("{black} 200 0 0 100 re f"),
        "",
        "",
        &[(&["-r72"], &whole([10, 20, 40, 60]))],
    );
}

/// The page boxes and keys, and the sheet of `-g`: a mark beyond it does not widen the box.
#[test]
fn page_geometry() {
    let black = format!("0 g {BOX}");
    check(
        "a_two",
        &format!("{black} 100 70 5 5 re f"),
        "",
        "",
        &[(&["-r72", "-g100x50"], &whole([10, 20, 40, 50]))],
    );
    check(
        "m_crop",
        "0 g 0 0 200 100 re f",
        "/CropBox [20 10 120 80]",
        "",
        &[(
            &[],
            "%%BoundingBox: 19 9 121 81\n\
             %%HiResBoundingBox: 19.997999 9.990000 120.005996 80.009998\n",
        )],
    );
    // Not gs, which takes half a pixel more in x: ISO 32000-2, 10.7.4.
    let turned = whole([20, 160, 60, 190]);
    check("m_rot90", &black, "/Rotate 90", "", &[(&["-r72"], &turned)]);
    check(
        "m_unit",
        &black,
        "/UserUnit 2",
        "",
        &[
            (&["-r72"], &whole([20, 40, 80, 120])),
            (&["-r72", "-dNoUserUnit"], &whole([10, 20, 40, 60])),
        ],
    );
}

/// White is what the 8-bit RGB devices give as 255 255 255.
#[test]
fn white() {
    let tint = "/ColorSpace << /W [/Separation /Varn /DeviceCMYK << /FunctionType 2 /Domain [0 1] \
         /C0 [0 0 0 0] /C1 [0 0 0 0] /N 1 >>] >>";
    let content = |colour: &str| format!("0 g {BOX} {colour} 100 30 50 40 re f");
    let opaque: &[&str] = &["-dWhiteIsOpaque"];
    check(
        "w_g1",
        &content("1 g"),
        "",
        "",
        &[(&[], LINES), (opaque, WIDE)],
    );
    check("w_cmyk0", &content("0 0 0 0 k"), "", "", &[(&[], LINES)]);
    check("w_sepw", &content("/W cs 1 scn"), "", tint, &[(&[], LINES)]);
    check("w_g998", &content("0.998 g"), "", "", &[(&[], WIDE)]);
}

/// The pairs go to stderr in page order; an output name is taken and no file is made.
#[test]
fn pages_in_order() {
    let black = format!("0 g {BOX}");
    let three = pages(&[(&black, ""), ("", ""), ("0 g 100 70 5 5 re f", "")], "");
    let last = "%%BoundingBox: 99 69 106 76\n\
         %%HiResBoundingBox: 99.989997 69.983998 105.011997 75.005998\n";
    let d = dir("bbox_m_three");
    let o = bbox(&d, &three, &["-q", "-o", "x", "-sPageList=1,3"]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(String::from_utf8_lossy(&o.stderr), format!("{LINES}{last}"));
    assert_eq!(o.stdout, b"");
    assert!(!d.join("x").exists());
    let o = bbox(&d, &three, &["-q"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        format!("{LINES}{NONE}{last}")
    );
}

/// `-dPDFSTOPONERROR`: the pairs of the pages before the broken one, none for it or after it.
#[test]
fn stop_on_error() {
    let black = format!("0 g {BOX}");
    let broken = "0 g 100 30 50 40 re f /Nope Do 10 20 5 5 re f";
    let pdf = pages(&[(&black, ""), (broken, ""), (&black, "")], "");
    let d = dir("bbox_e_xobj");
    let pairs = |o: &Output| -> String {
        String::from_utf8_lossy(&o.stderr)
            .split_inclusive('\n')
            .filter(|line| line.starts_with("%%"))
            .collect()
    };
    let o = bbox(&d, &pdf, &[]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert_eq!(pairs(&o), format!("{LINES}{WIDE}{LINES}"));
    let o = bbox(&d, &pdf, &["-dPDFSTOPONERROR"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(pairs(&o), LINES);
}
