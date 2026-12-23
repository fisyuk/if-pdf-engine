//! `-c "<</PageOffset [x y]>> setpagedevice" -f` on the command line, the page translated on its
//! canvas as gs draws it (route (B), decision 5). The probes are those of gs 10.08.0 in the
//! measures named at each run. Then the refusals.
mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{bin, call, dir, raw, stream_bytes};

/// The T2 page of `ifpdf-preview` (60.6 × 50.45 pt: 61 × 50 at 72 ppi, H_k = 202 at k = 4): fills
/// with fractional edges and one RGB image, the top-left pixel unpainted.
fn t2_page() -> Vec<u8> {
    let content = "0.2 0.4 0.6 rg 3.3 4.7 20.2 30.1 re f 0.9 0.1 0.1 rg 25.5 10.25 34.9 38.35 re f \
                   q 20 0 0 15 35.3 2.2 cm /Im0 Do Q";
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 60.6 50.45] \
          /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        stream_bytes("", content.as_bytes()),
        stream_bytes(
            "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB \
             /BitsPerComponent 8",
            b"\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\x00",
        ),
    ])
}

/// A page of a measure's case: its MediaBox `[0 0 w h]`, `more` in the page dictionary, `content`.
fn case_page(w: f64, h: f64, more: &str, content: &str) -> Vec<u8> {
    raw(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] {more} /Resources << >> \
             /Contents 4 0 R >>"
        )
        .into_bytes(),
        stream_bytes("", content.as_bytes()),
    ])
}

/// 40 × 30 pt, a black fill past the page box.
fn over_page() -> Vec<u8> {
    case_page(40.0, 30.0, "", "0 g -10 -10 60 50 re f")
}

/// A decoded raster: planes of `w × h` samples.
#[derive(Debug)]
struct Raster {
    w: usize,
    h: usize,
    planes: Vec<Vec<u16>>,
}

/// The planes of an interleaved buffer of `w × h` pixels.
fn planar(w: u32, h: u32, data: &[u8]) -> Raster {
    let (w, h) = (w as usize, h as usize);
    let n = data.len() / (w * h).max(1);
    let planes = (0..n)
        .map(|k| {
            data.iter()
                .skip(k)
                .step_by(n)
                .map(|&v| u16::from(v))
                .collect()
        })
        .collect();
    Raster { w, h, planes }
}

fn wide(s: &gsref::Samples) -> Vec<u16> {
    match s {
        gsref::Samples::U8(v) => v.iter().map(|&x| u16::from(x)).collect(),
        gsref::Samples::U16(v) => v.clone(),
    }
}

/// The files a run wrote into `d` (but the input), decoded by kind.
fn outputs(d: &Path) -> BTreeMap<String, Raster> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(d).expect("folder") {
        let path = entry.expect("entry").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".pdf") {
            continue;
        }
        let b = std::fs::read(&path).expect("output");
        let raster = if name.ends_with(".png") {
            match gsref::read::png(&b, 1 << 24).expect("PNG") {
                gsref::read::PngImage::Rgb {
                    width,
                    height,
                    channels,
                } => Raster {
                    w: width as usize,
                    h: height as usize,
                    planes: channels
                        .iter()
                        .map(|c| c.iter().map(|&v| u16::from(v)).collect())
                        .collect(),
                },
                gsref::read::PngImage::Gray(g) => Raster {
                    w: g.width as usize,
                    h: g.height as usize,
                    planes: vec![wide(&g.ink)],
                },
            }
        } else if name.contains('(') {
            let g = gsref::read::tiff(&b, 1 << 24).expect("TIFF plate");
            Raster {
                w: g.width as usize,
                h: g.height as usize,
                planes: vec![wide(&g.ink)],
            }
        } else {
            let (w, h, data) = gsref::read::tiff_composite(&b, 1 << 24).expect("TIFF composite");
            planar(w, h, &data)
        };
        out.insert(name, raster);
    }
    out
}

/// Run `args` on `input` in a fresh folder: exit code, stderr, the folder.
fn run(name: &str, input: &[u8], args: &[&str]) -> (i32, String, std::path::PathBuf) {
    let d = dir(&format!("s177_{name}"));
    std::fs::write(d.join("in.pdf"), input).expect("input");
    let mut all: Vec<&str> = args.to_vec();
    if !all.contains(&"in.pdf") {
        all.push("in.pdf");
    }
    let o = call(&bin(), &all, &d);
    let code = o.status.code().unwrap_or(-1);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    (code, err, d)
}

/// A run that must succeed: its decoded files.
fn ok(name: &str, input: &[u8], args: &[&str]) -> BTreeMap<String, Raster> {
    let (code, err, d) = run(name, input, args);
    assert_eq!(code, 0, "{name}: {err}");
    outputs(&d)
}

/// The samples of pixel (x, y) on every plane.
fn pixel(r: &Raster, x: usize, y: usize) -> Vec<u16> {
    assert!(x < r.w && y < r.h, "pixel ({x}, {y}) of {} × {}", r.w, r.h);
    r.planes.iter().map(|p| p[y * r.w + x]).collect()
}

/// Pixel (x, y) has ink (`ink`) or is paper (no ink), in colourant samples: `gsref::read` gives
/// an RGB PNG channel as 255 − v, and the print proof's black is not full ink.
fn assert_ink(r: &Raster, x: usize, y: usize, ink: bool, what: &str) {
    let got = pixel(r, x, y);
    let want = if ink { "ink" } else { "paper" };
    assert_eq!(
        got.iter().any(|&v| v > 0),
        ink,
        "{what}: pixel ({x}, {y}) is not {want}: {got:?}"
    );
}

/// The one file of a run whose name ends with `suffix`.
fn file<'a>(files: &'a BTreeMap<String, Raster>, suffix: &str) -> &'a Raster {
    let found: Vec<_> = files.iter().filter(|(n, _)| n.ends_with(suffix)).collect();
    assert_eq!(found.len(), 1, "{suffix}: files {:?}", files.keys());
    found[0].1
}

const G6: &str = "<</PageOffset [0.6 -0.6]>> setpagedevice";

/// gs `g6` of `s177_clip` on the `over` page (`-r72 -g50x40 -dFIXEDMEDIA`, `[0.6 -0.6]`, the page
/// box at columns 0.6–40.6 and rows 9.4–39.4), on the plates, the RGB device and the print
/// proof; then the k-raster on the `bar` page of `s177_frac`.
#[test]
fn offset_as_gs() {
    let canvas = ["-r72", "-g50x40", "-dFIXEDMEDIA", "-c", G6, "-f"];
    let runs: [(&str, &[&str], &str); 3] = [
        (
            "sep",
            &["-sDEVICE=tiffsep", "-sCompression=none", "-o", "out.tif"],
            "(Black).tif",
        ),
        ("rgb", &["-sDEVICE=png16m", "-o", "out.png"], "out.png"),
        (
            "proof",
            &["-sDEVICE=png16m", "-difPDFProof", "-o", "out.png"],
            "out.png",
        ),
    ];
    for (name, device, suffix) in runs {
        let args: Vec<&str> = device.iter().chain(&canvas).copied().collect();
        let files = ok(&format!("g6_{name}"), &over_page(), &args);
        let r = file(&files, suffix);
        assert_eq!((r.w, r.h), (50, 40), "{name}: canvas");
        for (x, ink) in [(0, true), (40, true), (41, false)] {
            assert_ink(r, x, 20, ink, &format!("{name}: row 20"));
        }
        for (y, ink) in [(9, true), (39, true), (8, false)] {
            assert_ink(r, 20, y, ink, &format!("{name}: column 20"));
        }
    }
    // The k-raster: the bar at columns 0.6–10.6 (gs at row 20: red 118 at column 0, 67 at 10, so
    // ink 137 and 188).
    let bar = case_page(100.0, 40.0, "", "0 g 50 0 10 40 re f");
    let files = ok(
        "f4_aa",
        &bar,
        &[
            "-sDEVICE=png16m",
            "-dGraphicsAlphaBits=4",
            "-r72",
            "-g40x40",
            "-dFIXEDMEDIA",
            "-o",
            "out.png",
            "-c",
            "<</PageOffset [-49.4 0]>> setpagedevice",
            "-f",
        ],
    );
    let r = file(&files, "out.png");
    let ink = |x: usize| pixel(r, x, 20)[0];
    let (first, last) = (ink(0), ink(10));
    assert!(
        0 < first && first < 255 && 0 < last && last < 255,
        "{first} {last}"
    );
    assert!(
        last > first,
        "column 10 {last} is not darker than column 0 {first}"
    );
    for x in 1..=9 {
        assert_eq!(pixel(r, x, 20), [255; 3], "k-raster: column {x}");
    }
    assert_ink(r, 11, 20, false, "k-raster");
}

/// M1 `po_nog` of `s177_cli` on its `plain` page (200 × 200 pt, a square at 50–60 pt), with no
/// canvas key: the page raster, the square moved as gs draws it (`s177_pageoffset`).
#[test]
fn offset_on_page_raster() {
    let plain = case_page(200.0, 200.0, "", "0 g 50 50 10 10 re f");
    let files = ok(
        "po_nog",
        &plain,
        &[
            "-sDEVICE=png16m",
            "-r144",
            "-o",
            "out.png",
            "-c",
            "<</PageOffset [-30 30]>> setpagedevice",
            "-f",
        ],
    );
    let r = file(&files, "out.png");
    assert_eq!((r.w, r.h), (400, 400));
    assert_ink(r, 50, 350, true, "po_nog");
    assert_ink(r, 110, 290, false, "po_nog");
}

/// The `rot90` page of `s177_cli` on `tiffsep` without a canvas key: the offset acts after
/// `/Rotate` (`s177_rotate`), the composite as `png16m` (`s177_pageoffset`).
#[test]
fn offset_on_rotated_plates() {
    let rot90 = case_page(200.0, 200.0, "/Rotate 90", "0 g 50 50 10 10 re f");
    let files = ok(
        "po_rot90",
        &rot90,
        &[
            "-sDEVICE=tiffsep",
            "-sCompression=none",
            "-r144",
            "-o",
            "out.tif",
            "-c",
            "<</PageOffset [-30 30]>> setpagedevice",
            "-f",
        ],
    );
    let r = file(&files, "out.tif");
    assert_ink(r, 50, 170, true, "rot90");
    assert_ink(r, 110, 110, false, "rot90");
    assert_ink(r, 170, 50, false, "rot90");
}

/// The `grp` page of `s177_group` (a `/DeviceCMYK` page group) on `png16m` with gs `g6`'s keys:
/// outside the page the canvas is the page's own unpainted pixel, as gs.
#[test]
fn offset_on_cmyk_group() {
    let grp = case_page(
        40.0,
        30.0,
        "/Group << /S /Transparency /CS /DeviceCMYK >>",
        "0 0 1 0 k 10 10 20 10 re f",
    );
    let zero = ok(
        "grp_zero",
        &grp,
        &["-sDEVICE=png16m", "-r72", "-o", "out.png"],
    );
    let paper = pixel(file(&zero, "out.png"), 3, 3);
    let files = ok(
        "grp_g6",
        &grp,
        &[
            "-sDEVICE=png16m",
            "-r72",
            "-g50x40",
            "-dFIXEDMEDIA",
            "-o",
            "out.png",
            "-c",
            G6,
            "-f",
        ],
    );
    let r = file(&files, "out.png");
    for (x, y) in [(45, 20), (20, 5), (3, 12)] {
        assert_eq!(pixel(r, x, y), paper, "pixel ({x}, {y})");
    }
    assert_ne!(pixel(r, 20, 25), paper, "the fill");
}

/// The canvas on RGB and gray without `PageOffset`, on the T2 page: `-g` on `png16m`, the
/// side keys with `-dFIXEDMEDIA` on `pnggray`; a raster of the canvas.
#[test]
fn canvas_on_rgb_and_gray() {
    let runs: [(&str, &[&str]); 2] = [
        (
            "rgb",
            &["-sDEVICE=png16m", "-r72", "-g30x20", "-o", "out.png"],
        ),
        (
            "gray",
            &[
                "-sDEVICE=pnggray",
                "-r72",
                "-dDEVICEWIDTH=30",
                "-dDEVICEHEIGHT=20",
                "-dFIXEDMEDIA",
                "-o",
                "out.png",
            ],
        ),
    ];
    for (name, args) in runs {
        let files = ok(&format!("canvas_{name}"), &t2_page(), args);
        let r = file(&files, "out.png");
        assert_eq!((r.w, r.h), (30, 20), "{name}");
    }
}

/// A refused run: exit 1, the code in stderr, no output file.
fn refused(name: &str, input: &[u8], args: &[&str], code: &str) {
    let (exit, err, d) = run(name, input, args);
    assert_eq!(exit, 1, "{name}: {err}");
    assert!(err.contains(code), "{name}: {err}");
    let files: Vec<_> = std::fs::read_dir(&d)
        .expect("folder")
        .map(|e| e.expect("entry").file_name())
        .filter(|n| n != "in.pdf")
        .collect();
    assert!(files.is_empty(), "{name}: files {files:?}");
}

const PO: &str = "<</PageOffset [-30 -10]>> setpagedevice";

/// P1's refusals (W5), each `postscript.setpagedevice` with no file; a whole offset stands for all.
#[test]
fn refusals() {
    let page = t2_page();
    let sep = [
        "-sDEVICE=tiffsep",
        "-sCompression=none",
        "-r72",
        "-o",
        "out.tif",
    ];
    let with = |base: &[&'static str], more: &[&'static str]| -> Vec<&'static str> {
        base.iter().chain(more).copied().collect()
    };
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        (
            "fit",
            with(&sep, &["-dPDFFitPage", "-c", PO, "-f"]),
            "postscript.setpagedevice",
        ),
        (
            "downscale",
            with(&sep, &["-dDownScaleFactor=2", "-c", PO, "-f"]),
            "postscript.setpagedevice",
        ),
        (
            "tiffsep1",
            vec!["-sDEVICE=tiffsep1", "-r72", "-o", "out.tif", "-c", PO, "-f"],
            "postscript.setpagedevice",
        ),
        (
            "pdfwrite",
            vec!["-sDEVICE=pdfwrite", "-o", "out.out", "-c", PO, "-f"],
            "postscript.setpagedevice",
        ),
        (
            "after_input",
            with(&sep, &["in.pdf", "-c", PO, "-f"]),
            "postscript.setpagedevice",
        ),
        (
            "twice",
            with(&sep, &["-c", PO, "-f", "-c", PO, "-f"]),
            "postscript.setpagedevice",
        ),
    ];
    for (name, args, code) in cases {
        refused(name, &page, &args, code);
    }
}
