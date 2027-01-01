//! Several `-dUse*Box`: the box is chosen on each page — the first by precedence Bleed, Trim, Art,
//! Crop of those named that exists and has a declared area; further — the path of one key. The W ×
//! H expectations are gs 10.08.0 measurements B, E, Zh, Z.
//!
//!

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::{bin, call, dir, open, raw_pdf, stream, untouched};
use ifpdf_model::BoxKind;

const CROP: &str = "/CropBox [0 0 300 160]";
const T: &str = "-dUseTrimBox";
const CR: &str = "-dUseCropBox";
const BL: &str = "-dUseBleedBox";
const A: &str = "-dUseArtBox";

/// MediaBox 400 × 200 pages with boxes `pages[i]`, a fill over the whole page.
fn doc(pages: &[String]) -> Vec<u8> {
    let n = pages.len();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + i)).collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")),
    ];
    for (i, boxes) in pages.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] {boxes} /Contents {} 0 R \
             /Resources << >> >>",
            3 + n + i
        ));
    }
    for _ in pages {
        objs.push(stream("", "0 0 0 1 k 0 0 400 200 re f"));
    }
    raw_pdf(&objs)
}

/// The test folder with the inputs of measurements B, E, Zh, Z.
fn inputs(name: &str) -> PathBuf {
    let d = dir(name);
    let trim = |b: &str| format!("{CROP} /TrimBox [{b}]");
    let files = [
        (
            "all.pdf",
            vec![format!(
                "{CROP} /BleedBox [0 0 280 150] /TrimBox [0 0 200 100] /ArtBox [0 0 100 60]"
            )],
        ),
        ("crop.pdf", vec![CROP.to_owned()]),
        (
            "z1.pdf",
            vec!["/BleedBox [10 10 10 150] /TrimBox [0 0 200 100]".to_owned()],
        ),
        ("z2.pdf", vec![trim("20 20 220 20")]),
        (
            "z3.pdf",
            vec![format!("{CROP} /BleedBox [0 0 280 150] /TrimBox [5 5 5 5]")],
        ),
        ("far.pdf", vec![trim("500 300 600 400")]),
        ("bad.pdf", vec![trim("0 0 100")]),
        ("rev.pdf", vec![trim("200 100 0 0")]),
        ("part.pdf", vec![trim("300 150 500 250")]),
        ("edge.pdf", vec![trim("400 0 500 100")]),
        ("thin.pdf", vec![trim("0 0 0.3 100")]),
        (
            "art3.pdf",
            vec!["/TrimBox [0 0 200 100] /ArtBox [0 0 100]".to_owned()],
        ),
        ("two.pdf", vec![trim("0 0 200 100"), CROP.to_owned()]),
        ("owt.pdf", vec![CROP.to_owned(), trim("0 0 200 100")]),
    ];
    for (file, pages) in files {
        std::fs::write(d.join(file), doc(&pages)).expect("input");
    }
    d
}

/// Run in the folder `d` with output into an empty `d/out`.
fn run(d: &Path, args: &[&str]) -> Output {
    let out = d.join("out");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).expect("output folder");
    call(&bin(), args, d)
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Files of `d/out`.
fn written(d: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(d.join("out"))
        .expect("output folder")
        .map(|e| e.expect("file").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// W × H of the pages of `png16m -difPDFProof -r72` in order (IHDR, ISO/IEC 15948, 11.2.2).
fn proof(d: &Path, args: &[&str]) -> Vec<(u32, u32)> {
    let mut all = vec![
        "-q",
        "-sDEVICE=png16m",
        "-difPDFProof",
        "-r72",
        "-o",
        "out/o%d.png",
    ];
    all.extend_from_slice(args);
    let o = run(d, &all);
    assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
    (1..)
        .map_while(|n| std::fs::read(d.join(format!("out/o{n}.png"))).ok())
        .map(|png| {
            let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().expect("4"));
            (be(16), be(20))
        })
        .collect()
}

/// W × H of the Black plate of `tiffsep -r72` by page (tags 256, 257 of the first IFD).
fn tiffsep(d: &Path, args: &[&str]) -> Vec<(u32, u32)> {
    let mut all = vec!["-q", "-sDEVICE=tiffsep", "-r72", "-o", "out/o%d.tif"];
    all.extend_from_slice(args);
    let o = run(d, &all);
    assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
    (1..)
        .map_while(|n| std::fs::read(d.join(format!("out/o{n}(Black).tif"))).ok())
        .map(|b| {
            let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
            let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            assert_eq!(&b[..4], b"II*\0", "TIFF II");
            let ifd = u32_at(4) as usize;
            let (mut w, mut h) = (0, 0);
            for k in 0..usize::from(u16_at(ifd)) {
                let e = ifd + 2 + 12 * k;
                let v = if u16_at(e + 2) == 3 {
                    u32::from(u16_at(e + 8))
                } else {
                    u32_at(e + 8)
                };
                match u16_at(e) {
                    256 => w = v,
                    257 => h = v,
                    _ => {}
                }
            }
            (w, h)
        })
        .collect()
}

/// The keys `keys` in forward and reverse order before the input `file`.
fn both(keys: &[&'static str], file: &'static str) -> [Vec<&'static str>; 2] {
    let mut forward = keys.to_vec();
    forward.push(file);
    let mut back: Vec<&str> = keys.iter().rev().copied().collect();
    back.push(file);
    [forward, back]
}

/// Colour proof: choice by precedence (B), zero area is skipped (E), the selected one does not
/// yield (Zh), a set of keys (Zh), a choice on each page of an input (Z).
#[test]
fn proof_choice() {
    let d = inputs("p7-proof");
    let one = |keys: &[&'static str], file, want: (u32, u32)| {
        for args in both(keys, file) {
            assert_eq!(proof(&d, &args), [want], "{args:?}");
        }
    };
    // B: `all.pdf`, `crop.pdf`.
    one(&[CR, T], "all.pdf", (200, 100));
    one(&[A, BL], "all.pdf", (280, 150));
    one(&[T, A], "all.pdf", (200, 100));
    one(&[A, CR], "all.pdf", (100, 60));
    one(&[CR, BL, A], "all.pdf", (280, 150));
    one(&[CR, T], "crop.pdf", (300, 160));
    one(&[BL, T], "crop.pdf", (400, 200));
    one(&[BL, A], "crop.pdf", (400, 200));
    one(&[T, A], "crop.pdf", (400, 200));
    // E: zero area.
    one(&[BL, T], "z1.pdf", (200, 100));
    one(&[T, CR], "z2.pdf", (300, 160));
    one(&[BL, T], "z3.pdf", (280, 150));
    // Zh: the selected one does not yield; a broken lower one is not read.
    one(&[T, CR], "far.pdf", (100, 100));
    one(&[T, CR], "part.pdf", (100, 50));
    one(&[T, CR], "rev.pdf", (200, 100));
    one(&[T, A], "art3.pdf", (200, 100));
    // Zh: a set of keys — removal, between inputs they accumulate.
    assert_eq!(
        proof(&d, &[T, CR, "-dUseTrimBox=false", "all.pdf"]),
        [(300, 160)]
    );
    assert_eq!(
        proof(&d, &[T, "all.pdf", CR, "all.pdf"]),
        [(200, 100), (200, 100)]
    );
    assert_eq!(
        proof(&d, &[T, CR, "all.pdf", "crop.pdf"]),
        [(200, 100), (300, 160)]
    );
    // Z: on each page of one input.
    for args in both(&[T, CR], "two.pdf") {
        assert_eq!(proof(&d, &args), [(200, 100), (300, 160)], "{args:?}");
    }
    assert_eq!(
        proof(&d, &[T, CR, "owt.pdf"]),
        [(300, 160), (200, 100)],
        "owt.pdf"
    );
}

/// A selected box without area in MediaBox (`edge`) is `switch.unsupported` with the name of its
/// key before the render, no files; a box narrower than a pixel (`thin`) leaves its page out of the
/// run; a broken selected box (`bad`) — the same error as with one key. All on the colour proof,
/// `tiffsep` and `inkcov`. `txtwrite` has no pixels: it reads the page of `thin`.
#[test]
fn side_zero_and_broken() {
    let d = inputs("p7-side");
    let devices: [&[&str]; 3] = [
        &["-sDEVICE=png16m", "-difPDFProof", "-o", "out/o%d.png"],
        &["-sDEVICE=tiffsep", "-o", "out/o%d.tif"],
        &["-sDEVICE=inkcov", "-o", "out/o.txt"],
    ];
    for device in devices {
        for (file, keys) in [
            ("edge.pdf", &[T][..]),
            ("edge.pdf", &[T, CR]),
            ("edge.pdf", &[CR, T]),
        ] {
            let mut args = vec!["-q", "-r72"];
            args.extend_from_slice(device);
            args.extend_from_slice(keys);
            args.push(file);
            let o = run(&d, &args);
            let err = stderr(&o);
            assert_eq!(code(&o), 1, "{args:?}: {err}");
            assert!(
                err.starts_with("Error: switch.unsupported: -dUseTrimBox: "),
                "{args:?}: {err}"
            );
            assert!(written(&d).is_empty(), "{args:?}: {:?}", written(&d));
        }
        for keys in [&[T][..], &[T, CR]] {
            let args = [&["-q", "-r72"][..], device, keys, &["thin.pdf"]].concat();
            let o = run(&d, &args);
            let err = stderr(&o);
            assert_eq!(code(&o), 0, "{args:?}: {err}");
            let skipped = err.matches("Warning: pages.too_small: ").count();
            assert_eq!(skipped, 1, "{args:?}: {err}");
            assert!(written(&d).is_empty(), "{args:?}: {:?}", written(&d));
        }
        let mut single = vec!["-q", "-r72"];
        single.extend_from_slice(device);
        let mut pair = single.clone();
        single.extend_from_slice(&[T, "bad.pdf"]);
        let alone = run(&d, &single);
        assert_eq!(code(&alone), 1, "{single:?}");
        pair.extend_from_slice(&[CR, T, "bad.pdf"]);
        let o = run(&d, &pair);
        assert_eq!(code(&o), 1, "{pair:?}");
        assert_eq!(stderr(&o), stderr(&alone), "{pair:?}");
        assert!(written(&d).is_empty(), "{pair:?}");
    }
    let o = run(
        &d,
        &["-q", "-sDEVICE=txtwrite", "-o", "out/o.txt", T, "thin.pdf"],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // `nullpage` draws nothing and asks the same.
    let o = run(&d, &["-q", "-sDEVICE=nullpage", T, "edge.pdf"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let text = "Error: switch.unsupported: -dUseTrimBox: ";
    assert!(stderr(&o).starts_with(text), "{}", stderr(&o));
}

/// CMYK raster: `tiffsep` — by precedence and on each page; `inkcov` — a line per
/// page of `two.pdf`.
#[test]
fn raster_choice() {
    let d = inputs("p7-raster");
    for args in both(&[T, CR], "all.pdf") {
        assert_eq!(tiffsep(&d, &args), [(200, 100)], "{args:?}");
    }
    assert_eq!(
        tiffsep(&d, &[T, CR, "two.pdf"]),
        [(200, 100), (300, 160)],
        "two.pdf"
    );
    let o = run(
        &d,
        &["-q", "-sDEVICE=inkcov", "-r72", "-o", "-", T, CR, "two.pdf"],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2);
}

/// The check of an empty raster gets the canvas the page render gets. With `-g200x100 -dFIXEDMEDIA`
/// the plate is the fixed canvas, so the page of the thin TrimBox of `thin.pdf` (left out at `-r72`
/// without a canvas, `side_zero_and_broken`) is drawn. An ordinary page on a canvas narrower than
/// half a pixel is left out.
///
#[test]
fn side_with_fixed_media() {
    let d = inputs("p7-fixed");
    assert_eq!(
        tiffsep(&d, &["-g200x100", "-dFIXEDMEDIA", T, "thin.pdf"]),
        [(200, 100)]
    );
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=tiffsep",
            "-r72",
            "-dDEVICEWIDTHPOINTS=0.3",
            "-dDEVICEHEIGHTPOINTS=50",
            "-dFIXEDMEDIA",
            "-o",
            "out/o%d.tif",
            "crop.pdf",
        ],
    );
    let err = stderr(&o);
    assert_eq!(code(&o), 0, "{err}");
    assert!(err.contains(" is 0 × 50 pixels; "), "{err}");
    assert!(written(&d).is_empty(), "{:?}", written(&d));

    // A box without area: `-dPDFFitPage` needs its size, `-dFIXEDMEDIA` alone does not.
    //
    let canvas = [
        "-q",
        "-r72",
        "-dDEVICEWIDTHPOINTS=100",
        "-dDEVICEHEIGHTPOINTS=50",
        "-dFIXEDMEDIA",
        T,
    ];
    for (device, fit, refused) in [
        ("tiffsep", true, true),
        ("txtwrite", true, true),
        ("nullpage", true, true),
        ("png16m", false, false),
        ("nullpage", false, false),
    ] {
        let device = format!("-sDEVICE={device}");
        let fit = ["-dPDFFitPage"].iter().filter(|_| fit);
        let mut args = canvas.to_vec();
        args.extend(fit.chain(&[&*device, "-o", "out/o%d", "edge.pdf"]));
        let o = run(&d, &args);
        let err = stderr(&o);
        assert_eq!(code(&o), i32::from(refused), "{args:?}: {err}");
        let text = "Error: switch.unsupported: -dUseTrimBox: ";
        assert_eq!(err.starts_with(text), refused, "{args:?}: {err}");
    }
}

/// `/MediaBox` of the pages of the `pdfwrite` output (W × H) and the remaining boxes.
fn pdfwrite(d: &Path, args: &[&str]) -> Vec<((f64, f64), Vec<BoxKind>)> {
    let mut all = vec!["-q", "-sDEVICE=pdfwrite", "-o", "out/o.pdf"];
    all.extend_from_slice(args);
    let o = run(d, &all);
    assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
    let doc = open(&std::fs::read(d.join("out/o.pdf")).expect("output"));
    (1..=doc.page_count())
        .map(|n| {
            let page = doc.page(n).expect("page").expect("readable");
            let m = page.media_box();
            let kept = [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim, BoxKind::Art]
                .into_iter()
                .filter(|&k| page.declared(k).expect("box").value.is_some())
                .collect();
            ((m.right - m.left, m.top - m.bottom), kept)
        })
        .collect()
}

/// `pdfwrite`: the choice as on the raster, on each page; the selected one is MediaBox, the others
/// are removed; none selected — CropBox stays.
#[test]
fn pdfwrite_choice() {
    let d = inputs("p7-pdfwrite");
    for args in both(&[CR, T], "all.pdf") {
        assert_eq!(pdfwrite(&d, &args), [((200.0, 100.0), vec![])], "{args:?}");
    }
    for args in both(&[A, BL], "all.pdf") {
        assert_eq!(pdfwrite(&d, &args), [((280.0, 150.0), vec![])], "{args:?}");
    }
    assert_eq!(
        pdfwrite(&d, &[BL, T, "crop.pdf"]),
        [((400.0, 200.0), vec![BoxKind::Crop])]
    );
    assert_eq!(
        pdfwrite(&d, &[T, CR, "far.pdf"]),
        [((100.0, 100.0), vec![])]
    );
    for args in both(&[T, CR], "two.pdf") {
        assert_eq!(
            pdfwrite(&d, &args),
            [((200.0, 100.0), vec![]), ((300.0, 160.0), vec![])],
            "{args:?}"
        );
    }
    // Principles 1 and 5: untouched input objects byte for byte, a second run the same bytes.
    let first = std::fs::read(d.join("out/o.pdf")).expect("output");
    pdfwrite(&d, &[CR, T, "two.pdf"]);
    let again = std::fs::read(d.join("out/o.pdf")).expect("output");
    assert!(first == again, "two runs — different bytes");
    let input = std::fs::read(d.join("two.pdf")).expect("input");
    assert!(untouched(&input, &again, &[]) > 0);
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=pdfwrite",
            "-o",
            "out/o.pdf",
            T,
            CR,
            "edge.pdf",
        ],
    );
    let err = stderr(&o);
    assert_eq!(code(&o), 1, "{err}");
    assert!(
        err.starts_with("Error: switch.unsupported: -dUseTrimBox: "),
        "{err}"
    );
    assert!(written(&d).is_empty(), "{:?}", written(&d));
    let alone = run(
        &d,
        &["-q", "-sDEVICE=pdfwrite", "-o", "out/o.pdf", T, "bad.pdf"],
    );
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=pdfwrite",
            "-o",
            "out/o.pdf",
            CR,
            T,
            "bad.pdf",
        ],
    );
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert_eq!(stderr(&o), stderr(&alone));
    assert!(written(&d).is_empty(), "{:?}", written(&d));
}
