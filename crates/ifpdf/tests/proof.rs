//! The `-difPDFProof` colour proof on `png16m`, `pngalpha`, `png16malpha` (K5, antialiasing, R5
//! classes and their action). The output is checked against the `ifpdf_preview` API in the same
//! run; K8 with the `gsref` side — `tests/proof_k8.rs`.
mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use common::{bin, call, dir, raw_pdf, sizes_pdf, stream, synth, tiff_tags};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{FileProfile, PreviewOptions, preview_max_k};
use ifpdf_render::Profiles;

const PROOF: &str = "-difPDFProof";
const PSO: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/PSO_Uncoated_ISO12647_bas.ICC"
);
const SRGB: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sRGB.icc"
);
const GREY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sGrey-v4.icc"
);

/// One page 72 × 36 pt: a slanted CMYK edge and a rectangle.
fn slant(page: &str) -> Vec<u8> {
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] {page} /Contents 4 0 R /Resources << >> >>"
        ),
        stream(
            "",
            "0.2 0.7 0 0 k 5 3 m 66 30 l 8 33 l f 0 0 0 1 k 40 4 20 9 re f",
        ),
    ])
}

/// Two spot inks on a 72 × 36 pt page.
fn two_spots() -> Vec<u8> {
    let sep = |name: &str, c1: &str| {
        format!(
            "[/Separation /{name} /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [{c1}] /N 1 >>]"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /A {} /B {} >> >> >>",
            sep("Gold", "0 0.2 0.8 0.1"),
            sep("Blue", "1 0.6 0 0")
        ),
        stream(
            "",
            "/A cs 1 scn 4 4 30 20 re f /B cs 0.7 scn 30 10 30 20 re f",
        ),
    ])
}

/// Two pages: the second is an annotation without an appearance, one a reader draws by its own
/// means: a `Link` with a `/Border` of six items.
///
///
fn second_left_out() -> Vec<u8> {
    let page = |content: u32, annots: &str| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents {content} 0 R /Resources << >> {annots} >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page(5, ""),
        page(
            5,
            "/Annots [<< /Type /Annot /Subtype /Link /Rect [2 2 8 8] /F 4 /Border [0 0 1 [3] 0 0] >>]",
        ),
        stream("", "1 0 0 0 k 10 10 30 10 re f"),
    ])
}

fn run(d: &Path, args: &[&str]) -> std::process::Output {
    call(&bin(), args, d)
}

fn code(o: &std::process::Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn stderr(o: &std::process::Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// PNG width, height and colour type by IHDR (ISO/IEC 15948, 11.2.2).
fn ihdr(png: &[u8]) -> (u32, u32, u8) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let be = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (be(16), be(20), png[25])
}

/// The proof API PNG with the CLI parameters: page 1, box `media`; profile in the file —
/// built-in sRGB.
fn api(pdf: &[u8], ppi: u32, k: u8, transparent: bool, profiles: Profiles) -> Vec<u8> {
    let rgb = profiles.bytes().rgb.to_vec();
    api_preview(pdf, ppi, k, transparent, profiles)
        .image()
        .png(ppi, Some(FileProfile::Srgb(&rgb)))
        .unwrap()
}

fn api_preview(
    pdf: &[u8],
    ppi: u32,
    k: u8,
    transparent: bool,
    profiles: Profiles,
) -> ifpdf_preview::Preview {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = ifpdf_render::Options::new(ppi);
    render.page_box = BoxKind::Media;
    render.bpc = true;
    render.profiles = profiles;
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent,
        keep_faint: false,
        target: None,
    };
    preview_max_k(&doc, &page, &o, k).unwrap()
}

/// K5: without a key and with a key after an input — output in the device space; `%d`, PNGs in a
/// row, stdout; an annotation left out on the second page; a key on `tiffsep`.
#[test]
fn k5_codes_and_streams() {
    let d = dir("p5a_k5");
    synth(&d);
    for args in [
        &["-sDEVICE=png16m", "-o", "x.png", "one.pdf"][..],
        &["-sDEVICE=pngalpha", "-o", "x.png", "one.pdf", PROOF],
    ] {
        // Without the proof (the switch after the input does not turn it on) — output in
        // the device colour space.
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        assert!(d.join("x.png").exists());
        std::fs::remove_file(d.join("x.png")).unwrap();
    }
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "s%d.png", "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let pages: Vec<Vec<u8>> = (1..=3)
        .map(|n| std::fs::read(d.join(format!("s{n}.png"))).unwrap())
        .collect();
    for p in &pages {
        assert_eq!(ihdr(p), (72, 36, 2));
    }
    let all = pages.concat();
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "s.png", "three.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert_eq!(std::fs::read(d.join("s.png")).unwrap(), all);
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "-", "three.pdf"],
    );
    assert_eq!((code(&o), &o.stdout, o.stderr.is_empty()), (0, &all, true));
    // Without `-q` with `-o -` — progress lines as for `pamcmyk32`.
    let png = run(&d, &["-sDEVICE=png16m", PROOF, "-o", "-", "three.pdf"]);
    let pam = run(&d, &["-sDEVICE=pamcmyk32", "-o", "-", "three.pdf"]);
    let pam_q = run(&d, &["-q", "-sDEVICE=pamcmyk32", "-o", "-", "three.pdf"]);
    let head = |out: &[u8], data: &[u8]| out[..out.len() - data.len()].to_vec();
    assert!(png.stdout.ends_with(&all) && pam.stdout.ends_with(&pam_q.stdout));
    assert_eq!(head(&png.stdout, &all), head(&pam.stdout, &pam_q.stdout));
    assert_eq!(png.stderr, pam.stderr);
    // The annotation of page 2 gs draws by its own means is left out with its `render.unmodelled`
    // note (it was 'not ready': code 1, the page 1 file deleted). Code 0, both pages written; the
    // 'draft' has nothing left to skip and writes the same files.
    std::fs::write(d.join("nr.pdf"), second_left_out()).unwrap();
    let pages = |o: &std::process::Output| -> Vec<Vec<u8>> {
        assert_eq!(code(o), 0, "{}", stderr(o));
        (1..=2)
            .map(|n| std::fs::read(d.join(format!("n{n}.png"))).unwrap())
            .collect()
    };
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "n%d.png", "nr.pdf"],
    );
    assert!(
        stderr(&o).contains("Warning: render.unmodelled: nr.pdf: page 2: "),
        "{}",
        stderr(&o)
    );
    let plain = pages(&o);
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            "-difPDFDraft",
            "-o",
            "n%d.png",
            "nr.pdf",
        ],
    );
    assert!(!stderr(&o).contains("render.draft"), "{}", stderr(&o));
    assert_eq!(pages(&o), plain);
    // A key on `tiffsep` — the earlier 'not applied'.
    let o = run(
        &d,
        &["-q", "-sDEVICE=tiffsep", PROOF, "-o", "t.tif", "one.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert!(stderr(&o).contains("Warning: switch.ignored: -difPDFProof"));
}

/// K5: `pngalpha`, `png16malpha` — RGBA, the background is transparent (alpha 0), the fill — 255;
/// the bytes are the API with `transparent`.
#[test]
fn alpha_devices_are_transparent() {
    let d = dir("p5a_alpha");
    synth(&d);
    let one = std::fs::read(d.join("one.pdf")).unwrap();
    for (device, k) in [("pngalpha", 4), ("png16malpha", 1)] {
        let o = run(
            &d,
            &[
                "-q",
                &format!("-sDEVICE={device}"),
                PROOF,
                "-o",
                "a.png",
                "one.pdf",
            ],
        );
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        let png = std::fs::read(d.join("a.png")).unwrap();
        assert_eq!(ihdr(&png).2, 6, "{device}");
        assert_eq!(png, api(&one, 72, k, true, Profiles::default()), "{device}");
        let p = api_preview(&one, 72, k, true, Profiles::default());
        let alpha = p.alpha.unwrap();
        // The background (0, 0) and the middle of the rectangle 10 10 30 10 (x 25, row 36 − 15).
        assert_eq!((alpha[0], alpha[21 * 72 + 25]), (0, 255), "{device}");
    }
}

/// The page warning (no `/Resources`) is printed as many times as for
/// `pamcmyk32` — once.
#[test]
fn page_warning_once_as_cmyk() {
    let d = dir("p5a_warn_once");
    std::fs::write(
        d.join("s.pdf"),
        raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R >>".to_owned(),
            stream("", "0 0 0 1 k 10 10 30 10 re f"),
        ]),
    )
    .unwrap();
    let count = |args: &[&str]| {
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        stderr(&o).matches("Warning: pdf.resources: ").count()
    };
    let cmyk = count(&["-q", "-sDEVICE=pamcmyk32", "-o", "a.pam", "s.pdf"]);
    assert_eq!(cmyk, 1);
    for device in ["png16m", "pngalpha", "png16malpha"] {
        let device = format!("-sDEVICE={device}");
        let rgb = count(&["-q", &device, PROOF, "-o", "a.png", "s.pdf"]);
        assert_eq!(rgb, cmyk, "{device}");
    }
}

/// Antialiasing: device defaults, k = 2, one `switch.alpha`.
#[test]
fn antialias_by_alpha_bits() {
    let d = dir("p5a_aa");
    let pdf = slant("");
    std::fs::write(d.join("s.pdf"), &pdf).unwrap();
    let png = |device: &str, extra: &[&str]| {
        let dev = format!("-sDEVICE={device}");
        let mut args = vec!["-q", &dev, PROOF];
        args.extend_from_slice(extra);
        args.extend_from_slice(&["-o", "x.png", "s.pdf"]);
        let o = run(&d, &args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        (std::fs::read(d.join("x.png")).unwrap(), stderr(&o))
    };
    let both = |n: &str| {
        [
            format!("-dTextAlphaBits={n}"),
            format!("-dGraphicsAlphaBits={n}"),
        ]
    };
    let [t4, g4] = both("4");
    let [t1, g1] = both("1");
    let [t2, g2] = both("2");
    assert_eq!(png("pngalpha", &[]).0, png("pngalpha", &[&t4, &g4]).0);
    for device in ["png16m", "png16malpha"] {
        assert_eq!(png(device, &[]).0, png(device, &[&t1, &g1]).0, "{device}");
    }
    let (two, _) = png("png16m", &[&t2, &g2]);
    assert_eq!(two, api(&pdf, 72, 2, false, Profiles::default()));
    let (four, _) = png("png16m", &[&t4, &g4]);
    assert_ne!(two, four);
    assert_eq!(four, api(&pdf, 72, 4, false, Profiles::default()));
    let (bytes, err) = png("png16m", &[&t4]);
    assert_eq!(bytes, four);
    assert_eq!(err.matches("Warning: switch.alpha: ").count(), 1, "{err}");
    assert!(err.contains(
        "-dTextAlphaBits=4 -dGraphicsAlphaBits=1: one anti-aliasing for text and graphics; using 4"
    ));
    let (bytes, err) = png("pngalpha", &["-dGraphicsAlphaBits=1"]);
    assert_eq!(bytes, png("pngalpha", &[]).0);
    assert_eq!(err.matches("Warning: switch.alpha: ").count(), 1, "{err}");
}

/// R5 classes on RGB devices: the code on `png16m` with a key, the earlier class on `tiffsep`.
#[test]
fn rgb_classes_by_row() {
    let d = dir("p5a_classes");
    synth(&d);
    std::fs::write(d.join("spots.pdf"), two_spots()).unwrap();
    let (gray, cmyk, rgb) = (
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sDefaultCMYKProfile={PSO}"),
        format!("-sDefaultRGBProfile={SRGB}"),
    );
    let output = format!("-sOutputICCProfile={PSO}");
    // (key, input, code on png16m, code on tiffsep)
    let rows: [(&str, &str, i32, i32); 10] = [
        ("-dNoUserUnit", "one.pdf", 0, 0),
        (&gray, "one.pdf", 0, 0),
        (&cmyk, "one.pdf", 0, 0),
        // A CMYK profile is not one of the device.
        (&output, "one.pdf", 1, 0),
        (&rgb, "one.pdf", 0, 0),
        ("-dBlackPtComp=1", "one.pdf", 0, 0),
        ("-dBlackPtComp=0", "one.pdf", 0, 0),
        ("-dMaxSpots=1", "spots.pdf", 0, 1),
        // Without an output intent — no action (on the proof — as on CMYK).
        ("-dUsePDFX3Profile", "one.pdf", 0, 0),
        ("-dMaxSpots=10", "spots.pdf", 0, 0),
    ];
    for (switch, input, on_rgb, on_cmyk) in rows {
        let o = run(
            &d,
            &["-q", "-sDEVICE=png16m", PROOF, switch, "-o", "c.png", input],
        );
        assert_eq!(code(&o), on_rgb, "{switch}: {}", stderr(&o));
        if on_rgb == 1 {
            assert!(
                stderr(&o).contains(&format!("Error: profile.space: {switch}")),
                "{switch}: {}",
                stderr(&o)
            );
        }
        let o = run(
            &d,
            &["-q", "-sDEVICE=tiffsep", switch, "-o", "c%d.tif", input],
        );
        assert_eq!(code(&o), on_cmyk, "{switch} on tiffsep: {}", stderr(&o));
    }
}

/// The action of R5 keys on RGB: a DeviceCMYK profile is the press, source and print profile,
/// `-dNoUserUnit` removes `/UserUnit`, a profile of another space — `profile.space`.
#[test]
fn rgb_switches_act() {
    let d = dir("p5a_act");
    let pdf = slant("");
    std::fs::write(d.join("s.pdf"), &pdf).unwrap();
    let cmyk = format!("-sDefaultCMYKProfile={PSO}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            &cmyk,
            "-o",
            "p.png",
            "s.pdf",
        ],
    );
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let with = std::fs::read(d.join("p.png")).unwrap();
    let b = Profiles::default();
    let b = b.bytes();
    let press: Arc<[u8]> = Arc::from(std::fs::read(PSO).unwrap());
    let profiles = Profiles::new(Arc::from(b.gray), Arc::from(b.rgb), press.clone(), press);
    assert_eq!(with, api(&pdf, 72, 1, false, profiles));
    let o = run(
        &d,
        &["-q", "-sDEVICE=png16m", PROOF, "-o", "p.png", "s.pdf"],
    );
    assert_eq!(code(&o), 0);
    assert_ne!(with, std::fs::read(d.join("p.png")).unwrap());
    // `/UserUnit 2`: with the key — the size as of the same page without `/UserUnit`.
    std::fs::write(d.join("u.pdf"), slant("/UserUnit 2")).unwrap();
    let size = |args: &[&str]| {
        let o = run(&d, args);
        assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
        let (w, h, _) = ihdr(&std::fs::read(d.join("u.png")).unwrap());
        (w, h)
    };
    let plain = size(&["-q", "-sDEVICE=png16m", PROOF, "-o", "u.png", "s.pdf"]);
    let removed = size(&[
        "-q",
        "-sDEVICE=png16m",
        PROOF,
        "-dNoUserUnit",
        "-o",
        "u.png",
        "u.pdf",
    ]);
    let kept = size(&["-q", "-sDEVICE=png16m", PROOF, "-o", "u.png", "u.pdf"]);
    assert_eq!(removed, plain);
    assert_ne!(kept, plain);
    // An RGB profile in the DeviceCMYK key — `profile.space` before the render.
    let wrong = format!("-sDefaultCMYKProfile={SRGB}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            &wrong,
            "-o",
            "w.png",
            "s.pdf",
        ],
    );
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("Error: profile.space: "),
        "{}",
        stderr(&o)
    );
    assert!(!d.join("w.png").exists());
}

/// A page whose raster has a side of 0 pixels leaves the run, as in gs: pages of 72 x 36, 2 x 2 and
/// 72 x 72 pt at `-r10` (0.28 px a side on page 2) are files 1 and 2 of `%d` with the sizes of
/// pages 1 and 3, on the two device paths. `-dPDFSTOPONERROR` stops the run before anything is
/// written; a run of such pages alone writes nothing and is no error.
///
#[test]
fn page_under_one_pixel_is_skipped() {
    let d = dir("s1386-tiny");
    for (name, sizes) in [
        ("three.pdf", &[(72, 36), (2, 2), (72, 72)][..]),
        ("tiny.pdf", &[(2, 2), (2, 2)]),
        ("one.pdf", &[(2, 2)]),
    ] {
        std::fs::write(d.join(name), sizes_pdf(sizes)).expect("input");
    }
    // The exit code, stderr and the files of a run by name, in its own empty folder.
    let run = |case: &str, args: &[&str], input: &str| {
        let w = d.join(case);
        std::fs::create_dir_all(&w).expect("folder");
        let input = format!("../{input}");
        let o = call(&bin(), &[&["-q"][..], args, &[&input]].concat(), &w);
        let files: BTreeMap<String, Vec<u8>> = std::fs::read_dir(&w)
            .expect("folder")
            .map(|e| {
                let e = e.expect("entry");
                let name = e.file_name().to_string_lossy().into_owned();
                (name, std::fs::read(e.path()).expect("file"))
            })
            .collect();
        (code(&o), stderr(&o), files)
    };
    let skipped = |err: &str| err.matches("Warning: pages.too_small: ").count();

    let (png, sep) = (["-sDEVICE=png16m", "-o", "o%d.png"], "-sDEVICE=tiffsep");
    let (code, err, files) = run("png", &[&["-r10"][..], &png].concat(), "three.pdf");
    assert_eq!(code, 0, "{err}");
    assert_eq!(skipped(&err), 1, "{err}");
    assert!(
        err.contains(": page 2: the raster at 10 ppi is 0 × 0 pixels; "),
        "{err}"
    );
    let size = |(name, png): (&String, &Vec<u8>)| {
        let (w, h, _) = ihdr(png);
        (name.clone(), w, h)
    };
    let sizes: Vec<_> = files.iter().map(size).collect();
    let want = [("o1.png", 10, 5), ("o2.png", 10, 10)];
    assert_eq!(sizes, want.map(|(name, w, h)| (name.to_owned(), w, h)));

    let (code, err, files) = run("sep", &["-r10", sep, "-o", "o%d.tif"], "three.pdf");
    assert_eq!(code, 0, "{err}");
    assert_eq!(skipped(&err), 1, "{err}");
    assert!(
        err.contains(": page 2: the raster at 10 ppi is 0 × 0 pixels; "),
        "{err}"
    );
    let side = |name: &str| {
        let tags = tiff_tags(&files[name]);
        (tags[&256].2, tags[&257].2)
    };
    assert_eq!((side("o1.tif"), side("o2.tif")), ((10, 5), (10, 10)));
    assert!(!files.contains_key("o3.tif"), "{:?}", files.keys());

    let (code, err, files) = run(
        "stop",
        &[&["-r10", "-dPDFSTOPONERROR"][..], &png].concat(),
        "three.pdf",
    );
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("Error: separate.size: "), "{err}");
    assert!(files.is_empty(), "{:?}", files.keys());

    let (code, err, files) = run("all", &[&["-r10"][..], &png].concat(), "tiny.pdf");
    assert_eq!((code, skipped(&err)), (0, 2), "{err}");
    assert!(!err.contains("pages.none"), "{err}");
    assert!(files.is_empty(), "{:?}", files.keys());

    // 2 pt are 2 px at the 72 ppi of the x axis and 0 px at the 10 ppi of the y axis.
    let (code, err, files) = run("axes", &["-r72x10", sep, "-o", "o%d.tif"], "one.pdf");
    assert_eq!((code, skipped(&err)), (0, 1), "{err}");
    assert!(
        err.contains("the raster at 72x10 ppi is 2 × 0 pixels; "),
        "{err}"
    );
    assert!(files.is_empty(), "{:?}", files.keys());
}

/// A page left out leaves the run before the keys with a condition on the file are checked: a font
/// without a program there refuses no `-sFONTPATH` on the CMYK and the RGB devices, on a page of
/// ordinary size it does. The count of `-dMaxSpots` is read before `-dNoUserUnit` edits the
/// document. An input with no page to draw is not asked for its output intent.
///
#[test]
fn a_page_left_out_meets_no_condition() {
    let d = dir("s1438-conditions");
    let page = |media: &str, more: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {media}] {more} >>")
    };
    let file = |name: &str, catalog: &str, pages: &[String], more: &[String]| {
        let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 3 + i)).collect();
        let mut objects = vec![
            format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                kids.len()
            ),
        ];
        objects.extend_from_slice(pages);
        objects.extend_from_slice(more);
        std::fs::write(d.join(name), raw_pdf(&objects)).expect("input");
    };
    let text = "/Contents 5 0 R /Resources << /Font << /F << /Type /Font /Subtype /Type1 \
                /BaseFont /Helvetica >> >> >>";
    let word = [stream("", "BT /F 9 Tf (a) Tj ET")];
    file(
        "tiny.pdf",
        "",
        &[page("72 36", ""), page("2 2", text)],
        &word,
    );
    file(
        "large.pdf",
        "",
        &[page("72 36", ""), page("72 36", text)],
        &word,
    );
    file("unit.pdf", "", &[page("72 36", "/UserUnit 2")], &[]);
    let intent = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX \
                  /OutputConditionIdentifier (X) /DestOutputProfile 4 0 R >>]";
    let profile = "(a profile that nothing asks for) Tj";
    file(
        "intent.pdf",
        intent,
        &[page("2 2", "")],
        &[stream("/N 4", profile)],
    );

    let run = |args: &[&str]| {
        let _ = std::fs::remove_dir_all(d.join("out"));
        std::fs::create_dir_all(d.join("out")).expect("folder");
        let o = call(
            &bin(),
            &[&["-q", "-r10", "-o", "out/o%d"][..], args].concat(),
            &d,
        );
        let files = std::fs::read_dir(d.join("out")).expect("folder").count();
        (code(&o), files, stderr(&o))
    };
    for device in ["-sDEVICE=tiff32nc", "-sDEVICE=png16m"] {
        let (code, files, err) = run(&[device, "-sFONTPATH=.", "tiny.pdf"]);
        assert_eq!((code, files), (0, 1), "{device}: {err}");
        let (code, files, err) = run(&[device, "-sFONTPATH=.", "large.pdf"]);
        assert_eq!((code, files), (1, 0), "{device}: {err}");
        assert!(err.contains("switch.unsupported: -sFONTPATH"), "{err}");
    }
    let (code, files, err) = run(&[
        "-sDEVICE=tiffsep",
        "-dNoUserUnit",
        "-dMaxSpots=4",
        "unit.pdf",
    ]);
    assert_eq!((code, files), (0, 5), "{err}");
    let (code, files, err) = run(&["-sDEVICE=png16m", "-dUsePDFX3Profile", "intent.pdf"]);
    assert_eq!((code, files), (0, 0), "{err}");
}

/// Small text keeps its stems on a page with transparency (ISO 32000-2, 10.7.4): 5 pt at 100 ppi
/// without anti-aliasing gives the same file with a transparency sign in the resources and without
/// it.
#[test]
fn small_text_is_the_same_beside_transparency() {
    let d = dir("s1426_stems");
    let page = |state: &str| {
        let text =
            "BT /F 5 Tf 4 24 Td (Willing illusion, hilt and tilt) Tj 0 -8 Td (minimum HILLS) Tj ET";
        let resources = format!(
            "/Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >> >> /ExtGState << {state} >>"
        );
        common::page_pdf(text, &resources, "", "", &[])
    };
    let png = |name: &str, state: &str| {
        std::fs::write(d.join(name), page(state)).expect("input");
        let o = run(
            &d,
            &["-q", "-sDEVICE=png16m", PROOF, "-r100", "-o", "s.png", name],
        );
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        std::fs::read(d.join("s.png")).expect("page")
    };
    let plain = png("plain.pdf", "");
    assert!(plain == png("group.pdf", "/G << /ca 0.5 >>"));
}
