//! P5b: the `-difPDFProof` colour proof on `jpeg`, `tiff24nc`, `pnggray`, `jpeggray`, `tiffgray`
//! (brief S1-47, P5b: K8-P5b, DQT, K5, the classes of item 6 and `-dJPEGQ`, the action of keys).
//! The output is checked against the `ifpdf_preview` API chain in the same run.
mod common;

use std::path::Path;

use common::{bin, call, dir, raw_pdf, stream, synth};
use ifpdf_host::Resources;
use ifpdf_model::{BoxKind, Bytes, Document, Limits};
use ifpdf_preview::{FileProfile, Image, PreviewOptions, Samples, TiffCompression, preview_max_k};
use ifpdf_render::Profiles;

const PROOF: &str = "-difPDFProof";
const NEW: [&str; 5] = ["jpeg", "tiff24nc", "pnggray", "jpeggray", "tiffgray"];
const ICC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-icc/tests/fixtures/icc/"
);
const GREY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/profiles/sGrey-v4.icc"
);
const WIDE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../ifpdf-color/src/group/WideGamutCompat-v4.icc"
);

fn icc(name: &str) -> String {
    format!("{ICC}{name}")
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

fn gray(device: &str) -> bool {
    device.ends_with("gray")
}

fn ext(device: &str) -> &'static str {
    match device {
        "jpeg" | "jpeggray" => "jpg",
        "tiff24nc" | "tiffgray" => "tif",
        _ => "png",
    }
}

/// A 72 × 36 pt page: CMYK fills, a spot ink, DeviceRGB, DeviceGray and a slanted edge.
/// `catalog` is the rest of the catalog, `more` — objects from number 5.
fn mixed(catalog: &str, more: &[String]) -> Vec<u8> {
    let mut objs = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /S [/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>] >> >> >>".to_owned(),
        stream(
            "",
            "0.2 0.4 0.6 0.1 k 0 0 18 36 re f /S cs 0.8 scn 18 0 18 36 re f 0.2 0.5 0.8 rg 36 0 18 36 re f 0.4 g 54 0 18 36 re f 0 0 0 1 k 5 3 m 66 30 l 8 33 l f",
        ),
    ];
    objs.extend_from_slice(more);
    raw_pdf(&objs)
}

/// The same drawing with the output intent `/GTS_PDFX`: the profile `profile` (N components).
fn with_intent(profile: &str, n: u32) -> Vec<u8> {
    let bytes = std::fs::read(profile).unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    mixed(
        "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFX /OutputConditionIdentifier (X) /DestOutputProfile 5 0 R >>]",
        &[stream(
            &format!("/N {n} /Filter /ASCIIHexDecode"),
            &format!("{hex}>"),
        )],
    )
}

/// A set with slot replacement: `None` — built-in.
fn set(rgb: Option<&str>, cmyk_and_output: Option<&str>) -> Profiles {
    let b = Profiles::default();
    let b = b.bytes();
    let read = |p: Option<&str>, builtin: &[u8]| -> std::sync::Arc<[u8]> {
        match p {
            Some(p) => std::sync::Arc::from(std::fs::read(p).unwrap()),
            None => std::sync::Arc::from(builtin),
        }
    };
    Profiles::new(
        std::sync::Arc::from(b.gray),
        read(rgb, b.rgb),
        read(cmyk_and_output, b.cmyk),
        read(cmyk_and_output, b.output),
    )
}

/// The API chain (brief P5b, K8): `preview_max_k` with the P5a options → gray proof (gray) →
/// a flat image file with the same ppi, quality, compression and profile.
fn chain(
    pdf: &[u8],
    device: &str,
    ppi: u32,
    k: u8,
    quality: u8,
    compression: TiffCompression,
    profiles: Profiles,
) -> Vec<u8> {
    let doc = Document::open(Bytes::from(pdf.to_vec()), &Limits::default()).unwrap();
    let page = doc.page(1).unwrap().unwrap();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (resources, _) = Resources::for_machine(cores, ifpdf_host::physical_memory());
    let mut render = ifpdf_render::Options::new(ppi);
    render.page_box = BoxKind::Media;
    render.bpc = true;
    render.profiles = profiles.clone();
    render.limits.memory = resources.memory;
    render.threads = resources.threads;
    let o = PreviewOptions {
        render,
        antialias: k > 1,
        transparent: false,
    };
    let proof = preview_max_k(&doc, &page, &o, k).unwrap();
    let image = if gray(device) {
        Image {
            width: proof.width,
            height: proof.height,
            samples: Samples::Gray,
            data: ifpdf_preview::gray_from_composite(&proof.cmyk, &profiles).unwrap(),
        }
    } else {
        proof.image()
    };
    let b = profiles.bytes();
    let icc = if gray(device) { b.gray } else { b.rgb };
    // Profile in PNG and JPEG (brief S1-71 P2b, item 5): built-in grey — `iCCP` named
    // `sGrey-v4.icc`, built-in RGB — `sRGB`.
    let profile = if gray(device) {
        FileProfile::Icc {
            name: b"sGrey-v4.icc",
            bytes: icc,
        }
    } else {
        FileProfile::Srgb(icc)
    };
    match ext(device) {
        "jpg" => image.jpeg(ppi, quality, Some(profile)).unwrap(),
        "tif" => image
            .tiff(
                ppi,
                compression,
                Some(icc),
                ifpdf_separate::Limits::default().output_bytes,
            )
            .unwrap(),
        _ => image.png(ppi, Some(profile)).unwrap(),
    }
}

/// The CLI file with the keys `extra` on `device`, the input `input`.
fn file(d: &Path, device: &str, extra: &[&str], input: &str) -> Vec<u8> {
    let out = format!("c.{}", ext(device));
    let dev = format!("-sDEVICE={device}");
    let mut args = vec!["-q", &dev, PROOF];
    args.extend_from_slice(extra);
    args.extend_from_slice(&["-o", &out, input]);
    let o = run(d, &args);
    assert_eq!(code(&o), 0, "{device} {extra:?}: {}", stderr(&o));
    std::fs::read(d.join(&out)).unwrap()
}

/// K8-P5b: on five devices the CLI file is byte-equal to the API chain — 72 ppi without keys and
/// 150 ppi with antialiasing 4, `-dJPEGQ=50` for JPEG, `-sCompression=lzw` for TIFF.
#[test]
fn k8_cli_equals_api_chain() {
    let d = dir("p5b_k8");
    let pdf = mixed("", &[]);
    std::fs::write(d.join("m.pdf"), &pdf).unwrap();
    for device in NEW {
        let cli = file(&d, device, &[], "m.pdf");
        let api = chain(
            &pdf,
            device,
            72,
            1,
            75,
            TiffCompression::None,
            Profiles::default(),
        );
        assert!(cli == api, "{device}, 72 ppi");
        let extra = match ext(device) {
            "jpg" => "-dJPEGQ=50",
            "tif" => "-sCompression=lzw",
            _ => "-dNOPAUSE",
        };
        let cli = file(
            &d,
            device,
            &["-r150", "-dTextAlphaBits=4", "-dGraphicsAlphaBits=4", extra],
            "m.pdf",
        );
        let api = chain(
            &pdf,
            device,
            150,
            4,
            50,
            TiffCompression::Lzw,
            Profiles::default(),
        );
        assert!(cli == api, "{device}, 150 ppi");
    }
}

/// The first four numbers of quantization table 0 (ITU-T T.81, B.2.4.1: zigzag order).
fn dqt0(jpeg: &[u8]) -> [u8; 4] {
    let mut at = 2;
    loop {
        assert_eq!(jpeg[at], 0xFF, "marker at {at}");
        let marker = jpeg[at + 1];
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        if marker == 0xDB {
            assert_eq!(jpeg[at + 4], 0, "8 bit, table 0");
            return jpeg[at + 5..at + 9].try_into().unwrap();
        }
        assert_ne!(marker, 0xDA, "DQT before SOS");
        at += 2 + len;
    }
}

/// DQT by `-dJPEGQ` on `jpeg` and `jpeggray` (measurement A): without a key, `=75`, `=0` — 8, 6, 6,
/// 7; `=50` — 16, 11, 12, 14; `=100` — 1, 1, 1, 1.
#[test]
fn jpegq_reaches_the_quantization_table() {
    let d = dir("p5b_dqt");
    synth(&d);
    for device in ["jpeg", "jpeggray"] {
        for (extra, want) in [
            (None, [8, 6, 6, 7]),
            (Some("-dJPEGQ=75"), [8, 6, 6, 7]),
            (Some("-dJPEGQ=0"), [8, 6, 6, 7]),
            (Some("-dJPEGQ=50"), [16, 11, 12, 14]),
            (Some("-dJPEGQ=100"), [1, 1, 1, 1]),
        ] {
            let jpeg = file(&d, device, extra.as_slice(), "one.pdf");
            assert_eq!(dqt0(&jpeg), want, "{device} {extra:?}");
        }
    }
}

/// The value of a 16-bit tag of the first IFD of a classic `II` TIFF.
fn tag(tiff: &[u8], wanted: u16) -> Option<u16> {
    let u16_at = |at: usize| u16::from_le_bytes([tiff[at], tiff[at + 1]]);
    let ifd = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    (0..usize::from(u16_at(ifd)))
        .map(|i| ifd + 2 + 12 * i)
        .find(|&e| u16_at(e) == wanted)
        .map(|e| u16_at(e + 8))
}

/// Three pages: `-o s%d` and `-o s` (in a row), stdout (`-q -o -`) — the same in a row and only it.
fn streams(d: &Path, device: &str) {
    let dev = format!("-sDEVICE={device}");
    let e = ext(device);
    let o = run(
        d,
        &["-q", &dev, PROOF, "-o", &format!("p%d.{e}"), "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    let mut joined = Vec::new();
    for n in 1..=3 {
        joined.extend(std::fs::read(d.join(format!("p{n}.{e}"))).unwrap());
    }
    let o = run(
        d,
        &["-q", &dev, PROOF, "-o", &format!("s.{e}"), "three.pdf"],
    );
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    assert!(
        std::fs::read(d.join(format!("s.{e}"))).unwrap() == joined,
        "{device}: in a row"
    );
    let o = run(d, &["-q", &dev, PROOF, "-o", "-", "three.pdf"]);
    assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
    assert!(o.stdout == joined, "{device}: stdout");
}

/// K5: without a key and with a key after an input — output in the device space (S1-71 P2b);
/// streams in a row for PNG and JPEG; TIFF without `%d` — one page or `output.template`, stdout —
/// `output.stdout`, compression by `-sCompression`; 'not ready' on the second page — the page 1
/// file is deleted.
#[test]
fn k5_codes_and_streams() {
    let d = dir("p5b_k5");
    synth(&d);
    for device in NEW {
        let dev = format!("-sDEVICE={device}");
        let out = format!("x.{}", ext(device));
        for args in [
            vec!["-q", &dev, "-o", &out, "one.pdf"],
            vec!["-q", &dev, "-o", &out, "one.pdf", PROOF],
        ] {
            // S1-71 P2b: without the proof — output in the device colour space.
            let o = run(&d, &args);
            assert_eq!(code(&o), 0, "{args:?}: {}", stderr(&o));
            assert!(d.join(&out).exists());
            std::fs::remove_file(d.join(&out)).unwrap();
        }
    }
    for device in ["jpeg", "pnggray", "jpeggray"] {
        streams(&d, device);
    }
    for device in ["tiff24nc", "tiffgray"] {
        let dev = format!("-sDEVICE={device}");
        let o = run(&d, &["-q", &dev, PROOF, "-o", "t.tif", "three.pdf"]);
        assert_eq!(code(&o), 1, "{device}");
        assert!(
            stderr(&o).contains("Error: output.template: "),
            "{}",
            stderr(&o)
        );
        assert!(!d.join("t.tif").exists());
        // The refusal boundary is two pages (diff review P5b, D-2).
        let o = run(
            &d,
            &["-q", &dev, PROOF, "-o", "two.tif", "one.pdf", "one.pdf"],
        );
        assert_eq!(code(&o), 1, "{device}: two pages");
        assert!(
            stderr(&o).contains("Error: output.template: "),
            "{}",
            stderr(&o)
        );
        assert!(!d.join("two.tif").exists());
        let o = run(&d, &["-q", &dev, PROOF, "-o", "t%d.tif", "three.pdf"]);
        assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
        assert!((1..=3).all(|n| d.join(format!("t{n}.tif")).exists()));
        let o = run(&d, &["-q", &dev, PROOF, "-o", "-", "one.pdf"]);
        assert_eq!(code(&o), 1, "{device}");
        assert!(
            stderr(&o).contains("Error: output.stdout: "),
            "{}",
            stderr(&o)
        );
        for (extra, want) in [
            (None, 1),
            (Some("-sCompression=lzw"), 5),
            (Some("-sCompression=none"), 1),
        ] {
            let tiff = file(&d, device, extra.as_slice(), "one.pdf");
            assert_eq!(tag(&tiff, 259), Some(want), "{device} {extra:?}");
            let (photometric, samples) = if gray(device) { (1, 1) } else { (2, 3) };
            assert_eq!(tag(&tiff, 262), Some(photometric));
            assert_eq!(tag(&tiff, 277), Some(samples));
        }
    }
    // The second page holds an annotation without an appearance, one a reader draws by its own
    // means (a `Link` with a `/Border` of six items; a `Square` with `/BM` before S1-280 P3 M5,
    // drawn since): since S1-263 P5-7 the render leaves it out with its `render.unmodelled` note
    // (it was 'not ready': code 1, the page 1 file deleted). Code 0, both pages written.
    std::fs::write(
        d.join("nr.pdf"),
        raw_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R /Resources << >> >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 5 0 R /Resources << >> /Annots [<< /Type /Annot /Subtype /Link /Rect [2 2 8 8] /F 4 /Border [0 0 1 [3] 0 0] >>] >>".to_owned(),
            stream("", "1 0 0 0 k 10 10 30 10 re f"),
        ]),
    )
    .unwrap();
    for device in NEW {
        let dev = format!("-sDEVICE={device}");
        let out = format!("n%d.{}", ext(device));
        let o = run(&d, &["-q", &dev, PROOF, "-o", &out, "nr.pdf"]);
        assert_eq!(code(&o), 0, "{device}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("Warning: render.unmodelled: nr.pdf: page 2: "),
            "{device}: {}",
            stderr(&o)
        );
        for n in 1..=2 {
            let file = d.join(format!("n{n}.{}", ext(device)));
            assert!(file.exists(), "{device}: page {n}");
            std::fs::remove_file(file).unwrap();
        }
    }
}

/// Item 6 classes on `pnggray` and `tiff24nc` (code and `switch.unsupported`), the earlier class on
/// `png16m` and `tiffsep`; `-dJPEGQ` by device; `-dMaxSpots` on gray; the profile space.
#[test]
fn classes_by_device() {
    let d = dir("p5b_classes");
    synth(&d);
    let two_spots = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 36] /Contents 4 0 R /Resources << /ColorSpace << /A [/Separation /Gold /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.2 0.8 0.1] /N 1 >>] /B [/Separation /Blue /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 0.6 0 0] /N 1 >>] >> >> >>".to_owned(),
        stream("", "/A cs 1 scn 4 4 30 20 re f /B cs 0.7 scn 30 10 30 20 re f"),
    ]);
    std::fs::write(d.join("spots.pdf"), two_spots).unwrap();
    let pso = icc("PSO_Uncoated_ISO12647_bas.ICC");
    let srgb = icc("sRGB.icc");
    let (gray_p, rgb_p, cmyk_p, out_p) = (
        format!("-sDefaultGrayProfile={GREY}"),
        format!("-sDefaultRGBProfile={srgb}"),
        format!("-sDefaultCMYKProfile={pso}"),
        format!("-sOutputICCProfile={pso}"),
    );
    // (key, input, codes on pnggray, tiff24nc, png16m, tiffsep)
    let rows: [(&str, &str, [i32; 4]); 7] = [
        (&gray_p, "one.pdf", [1, 0, 0, 0]),
        (&rgb_p, "one.pdf", [0, 1, 1, 0]),
        (&cmyk_p, "one.pdf", [0, 0, 0, 0]),
        (&out_p, "one.pdf", [1, 1, 1, 0]),
        ("-dBlackPtComp=0", "one.pdf", [1, 1, 1, 0]),
        ("-dUsePDFX3Profile", "one.pdf", [0, 0, 0, 0]),
        ("-dMaxSpots=1", "spots.pdf", [0, 0, 0, 1]),
    ];
    for (switch, input, codes) in rows {
        for (device, want) in ["pnggray", "tiff24nc", "png16m", "tiffsep"]
            .iter()
            .zip(codes)
        {
            let dev = format!("-sDEVICE={device}");
            let mut args = vec!["-q", &dev, switch, "-o", "c%d.x", input];
            if *device != "tiffsep" {
                args.insert(2, PROOF);
            }
            let o = run(&d, &args);
            assert_eq!(code(&o), want, "{switch} on {device}: {}", stderr(&o));
            if want == 1 && *device != "tiffsep" {
                assert!(
                    stderr(&o).contains(&format!("Error: switch.unsupported: {switch}")),
                    "{switch} on {device}: {}",
                    stderr(&o)
                );
            }
        }
    }
    // `-dMaxSpots=1` on gray — no action: bytes as without the key.
    assert!(
        file(&d, "pnggray", &["-dMaxSpots=1"], "spots.pdf")
            == file(&d, "pnggray", &[], "spots.pdf")
    );
    // `-dJPEGQ`: the range only on JPEG devices.
    for device in ["jpeg", "jpeggray"] {
        let dev = format!("-sDEVICE={device}");
        for (q, want) in [
            ("0", 0),
            ("1", 0),
            ("100", 0),
            ("101", 1),
            ("-1", 1),
            ("7.5", 1),
            ("50.0", 1),
        ] {
            let s = format!("-dJPEGQ={q}");
            let o = run(&d, &["-q", &dev, PROOF, &s, "-o", "q.jpg", "one.pdf"]);
            assert_eq!(code(&o), want, "{device} {s}: {}", stderr(&o));
            if want == 1 {
                assert!(stderr(&o).contains(&format!("Error: switch.unsupported: {s}")));
            }
        }
    }
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=png16m",
            PROOF,
            "-dJPEGQ=101",
            "-o",
            "q.png",
            "one.pdf",
        ],
    );
    assert_eq!(code(&o), 0, "png16m -dJPEGQ=101: {}", stderr(&o));
    // The profile space is checked on gray too.
    let s = format!("-sDefaultCMYKProfile={srgb}");
    let o = run(
        &d,
        &[
            "-q",
            "-sDEVICE=pnggray",
            PROOF,
            &s,
            "-o",
            "p.png",
            "one.pdf",
        ],
    );
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("Error: profile.space: "),
        "{}",
        stderr(&o)
    );
}

/// The action of keys: (a) `-dUsePDFX3Profile` with a CMYK intent — the proof with the print
/// profile of the intent, an RGB intent — a refusal, without an intent — as without the key; (b)
/// `-sDefaultRGBProfile` on gray reaches the DeviceRGB source; (v) `-sDefaultGrayProfile` on gray —
/// a refusal.
#[test]
fn switches_act() {
    let d = dir("p5b_act");
    let plain = mixed("", &[]);
    let pso = icc("PSO_Uncoated_ISO12647_bas.ICC");
    std::fs::write(d.join("p.pdf"), &plain).unwrap();
    std::fs::write(d.join("oi_cmyk.pdf"), with_intent(&pso, 4)).unwrap();
    std::fs::write(d.join("oi_rgb.pdf"), with_intent(&icc("sRGB.icc"), 3)).unwrap();
    let x3 = ["-dUsePDFX3Profile"];
    for device in ["png16m", "pnggray"] {
        let with = file(&d, device, &x3, "oi_cmyk.pdf");
        let api = chain(
            &with_intent(&pso, 4),
            device,
            72,
            1,
            75,
            TiffCompression::None,
            set(None, Some(&pso)),
        );
        assert!(with == api, "{device}: the chain with an intent");
        assert!(
            with != file(&d, device, &[], "oi_cmyk.pdf"),
            "{device}: the key changes the output"
        );
        assert!(file(&d, device, &x3, "p.pdf") == file(&d, device, &[], "p.pdf"));
        let dev = format!("-sDEVICE={device}");
        let o = run(&d, &["-q", &dev, PROOF, x3[0], "-o", "r.png", "oi_rgb.pdf"]);
        assert_eq!(code(&o), 1, "{device}: RGB intent");
        assert!(stderr(&o).contains("Error: switch.unsupported: -dUsePDFX3Profile"));
    }
    let rgb = format!("-sDefaultRGBProfile={WIDE}");
    let with = file(&d, "pnggray", &[&rgb], "p.pdf");
    let api = chain(
        &plain,
        "pnggray",
        72,
        1,
        75,
        TiffCompression::None,
        set(Some(WIDE), None),
    );
    assert!(with == api, "pnggray: the chain with a DeviceRGB profile");
    assert!(with != file(&d, "pnggray", &[], "p.pdf"));
    let s = format!("-sDefaultGrayProfile={GREY}");
    let o = run(
        &d,
        &["-q", "-sDEVICE=pnggray", PROOF, &s, "-o", "g.png", "p.pdf"],
    );
    assert_eq!(code(&o), 1);
}

/// The proof JPEG at ppi above 65,535 (brief P7, item 2): JFIF without density — in APP0
/// units 0, density 1 × 1 (bytes 13–17); outside them the file equals the `-r65535` file (a page
/// 1 × 1 pt — the same raster: 65,535 and 65,536 ppi give 910 pixels each). `jpeggray` — as
/// `jpeg`, `jpeg` has the earlier one (P5b).
#[test]
fn jpeg_density_beyond_16_bits() {
    let d = dir("p7-jfif");
    let dot = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 1 1] /Contents 4 0 R /Resources << >> >>"
            .to_owned(),
        stream("", "0 0 0 1 k 0 0 1 1 re f"),
    ]);
    std::fs::write(d.join("dot.pdf"), dot).unwrap();
    for device in ["jpeg", "jpeggray"] {
        let max = file(&d, device, &["-r65535"], "dot.pdf");
        let over = file(&d, device, &["-r65536"], "dot.pdf");
        assert_eq!(over[..4], [0xFF, 0xD8, 0xFF, 0xE0], "{device}: SOI, APP0");
        assert_eq!(&over[6..11], b"JFIF\0", "{device}");
        assert_eq!(over[13..18], [0, 0, 1, 0, 1], "{device}: units, density");
        assert_eq!(over.len(), max.len(), "{device}");
        assert!(
            over[..13] == max[..13] && over[18..] == max[18..],
            "{device}: outside bytes 13–17"
        );
        // SOF0: height and width — 1 pt at 65,536 ppi, rounded to the nearest.
        let sof = over
            .windows(2)
            .position(|w| w == [0xFF, 0xC0])
            .expect("SOF0");
        let be = |at: usize| u16::from_be_bytes([over[at], over[at + 1]]);
        let side = (65_536f64 / 72.0).round() as u16;
        assert_eq!((be(sof + 7), be(sof + 5)), (side, side), "{device}");
    }
}
