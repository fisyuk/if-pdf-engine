//! P5a: the `-difPDFProof` colour proof on `png16m`, `pngalpha`, `png16malpha` (brief S1-47, P5a:
//! K5, antialiasing, R5 classes and their action). The output is checked against the
//! `ifpdf_preview` API in the same run; K8 with the `gsref` side — `tests/proof_k8.rs`.
mod common;

use std::path::Path;
use std::sync::Arc;

use common::{bin, boxed, call, dir, raw_pdf, stream, synth};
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
/// means (since S1-263 P5-7 left out by the render with its `render.unmodelled` note, before that
/// 'not ready'): a `Link` with a `/Border` of six items (a `Square` with `/BM` before S1-280 P3 M5,
/// drawn since).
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

/// The proof API PNG with the CLI parameters (brief P5a, R3): page 1, box `media`; profile in
/// the file — built-in sRGB (brief S1-71 P2b, item 5).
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
    };
    preview_max_k(&doc, &page, &o, k).unwrap()
}

/// K5: without a key and with a key after an input — output in the device space (S1-71 P2b); `%d`,
/// PNGs in a row, stdout; an annotation left out on the second page; a key on `tiffsep`.
#[test]
fn k5_codes_and_streams() {
    let d = dir("p5a_k5");
    synth(&d);
    for args in [
        &["-sDEVICE=png16m", "-o", "x.png", "one.pdf"][..],
        &["-sDEVICE=pngalpha", "-o", "x.png", "one.pdf", PROOF],
    ] {
        // S1-71 P2b: without the proof (the switch after the input does not turn it on) —
        // output in the device colour space.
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
    // S1-263 P5-7: the annotation of page 2 gs draws by its own means is left out with its
    // `render.unmodelled` note (it was 'not ready': code 1, the page 1 file deleted). Code 0, both
    // pages written; the 'draft' has nothing left to skip and writes the same files.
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
/// `pamcmyk32` — once (brief P5a, R7; diff review P5a, item 1).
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

/// Antialiasing (brief P5a, R4): device defaults, k = 2, one `switch.alpha`.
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

/// R5 classes on RGB devices: code and `switch.unsupported` on `png16m` with a key, the earlier
/// class on `tiffsep`.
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
        (&output, "one.pdf", 1, 0),
        (&rgb, "one.pdf", 1, 0),
        ("-dBlackPtComp=1", "one.pdf", 0, 0),
        ("-dBlackPtComp=0", "one.pdf", 1, 0),
        ("-dMaxSpots=1", "spots.pdf", 0, 1),
        // Without an output intent — no action (P5b, item 6: on the proof — as on CMYK).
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
                stderr(&o).contains(&format!("Error: switch.unsupported: {switch}")),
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

/// The action of R5 keys on RGB: a DeviceCMYK profile reaches `render.profiles`,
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
    let profiles = Profiles::new(
        Arc::from(b.gray),
        Arc::from(b.rgb),
        Arc::from(std::fs::read(PSO).unwrap()),
        Arc::from(b.output),
    );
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

/// Brief S1-252 P3d (coordinator's ruling): a page under one pixel on the `png16m` writer is
/// `separate.size` with the text of the CMYK devices, never `internal.encode`: gs 10.08 draws no
/// page for a 2 × 2 pt page at `-r10` (`docs/tasks/S1-252-P3d/measurements.md`, measure
/// `p3d_tiny`).
///
/// The census shape, 2 × 2 pt at `-r10` (0.28 px a side): `png16m` and `tiffsep` give the same
/// code and text, exit 1, and no file; at `-r72` (2 px a side) `png16m` writes its file.
#[test]
fn page_under_one_pixel_on_png16m() {
    let d = dir("s252-tiny");
    std::fs::write(
        d.join("tiny.pdf"),
        boxed(0.0, 0.0, 2.0, 2.0, "", Some("0 0 1 rg 0 0 2 2 re f")),
    )
    .expect("input");
    let run = |device: &str, ppi: &str, out: &str| {
        let output = format!("-sOutputFile={out}");
        let device = format!("-sDEVICE={device}");
        let o = call(
            &bin(),
            &[
                "-q",
                "-dNOPAUSE",
                "-dBATCH",
                &device,
                ppi,
                &output,
                "tiny.pdf",
            ],
            &d,
        );
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.code(), err, d.join(out).exists())
    };
    let tail = "page 1: raster 0 × 0 is empty; exclude the page with the pages field";
    let png = run("png16m", "-r10", "tiny.png");
    let sep = run("tiffsep", "-r10", "tiny.tif");
    for (name, (code, err, file)) in [("png16m", &png), ("tiffsep", &sep)] {
        assert_eq!(*code, Some(1), "{name}: {err}");
        assert!(err.contains("separate.size: "), "{name}: {err}");
        assert!(err.contains(tail), "{name}: {err}");
        assert!(!file, "{name}: a file is left");
    }
    let drawn = run("png16m", "-r72", "drawn.png");
    assert_eq!(drawn.0, Some(0), "{}", drawn.1);
    assert!(drawn.2, "png16m at -r72: no file");
}
