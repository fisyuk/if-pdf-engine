//! A8: speed. Three heavy synthetic A4 pages at 300 and 600 ppi: the own render (opening, census,
//! run, planes) against gs with the reference recipe (`tiffsep`, recipe R13, the whole process).
//! `#[ignore]`, release, one at a time:
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of three runs. Separately, the interpreter time: building the
//! `Interpreter`, the census (`inks`) and a run without a sink.

mod common;
mod heavy;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use heavy::pages;
use ifpdf_content::{Interpreter, NoSink};
use ifpdf_render::{Options, render};

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
#[ignore]
fn heavy_pages_against_gs() {
    if !gs_ready("heavy_pages_against_gs") {
        return;
    }
    let dir = Temp::new("speed");
    let mut slow = Vec::new();
    for (name, bytes) in pages() {
        let path = dir.0.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        for ppi in [300, 600] {
            let mut work = 0;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                work = r.spent.work;
            });
            let out = dir.0.join(format!("{name}-{ppi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let status = Command::new(GS)
                    .args([
                        "-q",
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{ppi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            eprintln!(
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {ratio:.2}, work {work}",
                ours.as_secs_f64(),
                gs.as_secs_f64()
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {ppi}"));
            }
        }
    }
    assert!(
        slow.is_empty(),
        "slower than gs by a factor of two or more: {slow:?}"
    );
}

/// The interpreter time on the same pages: building, the census and a run without a sink.
#[test]
#[ignore]
fn interpreter_time() {
    for (name, bytes) in pages() {
        let doc = open(&bytes);
        let page = doc.page(1).unwrap().unwrap();
        let new = best(|| {
            Interpreter::new(&doc, ifpdf_content::Options::default()).unwrap();
        });
        let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
            .unwrap()
            .value;
        let inks = best(|| {
            interpreter.inks(&page).unwrap();
        });
        let run = best(|| {
            interpreter.run(&page, &mut NoSink).unwrap();
        });
        eprintln!(
            "{name}: Interpreter::new {:.4} s, census {:.3} s, run {:.3} s",
            new.as_secs_f64(),
            inks.as_secs_f64(),
            run.as_secs_f64()
        );
    }
}

/// Random DeviceRGB; Separation through type 4; DeviceN with 20 spot colourants under overprint
/// (OPM 1).
///
fn color_pages() -> [(&'static str, Vec<u8>); 3] {
    const A4: &str = "0 0 595.28 841.89";
    let mut rng = Lcg(0x5115_a8a8);
    let rect = |rng: &mut Lcg| {
        format!(
            "{:.2} {:.2} {:.2} {:.2} re f\n",
            rng.unit() * 560.0,
            rng.unit() * 800.0,
            5.0 + rng.unit() * 60.0,
            5.0 + rng.unit() * 60.0
        )
    };
    let mut rgb = String::new();
    for _ in 0..10_000 {
        rgb.push_str(&format!(
            "{:.3} {:.3} {:.3} rg ",
            rng.unit(),
            rng.unit(),
            rng.unit()
        ));
        rgb.push_str(&rect(&mut rng));
    }
    let mut separation = String::from("/S cs ");
    for _ in 0..10_000 {
        separation.push_str(&format!("{:.4} scn ", rng.unit()));
        separation.push_str(&rect(&mut rng));
    }
    let mut device_n = String::from("/OP gs /N cs ");
    for _ in 0..10_000 {
        let tones: Vec<String> = (0..20)
            .map(|_| {
                if rng.below(3) == 0 {
                    format!("{:.3}", rng.unit())
                } else {
                    "0".to_string()
                }
            })
            .collect();
        device_n.push_str(&format!("{} scn ", tones.join(" ")));
        device_n.push_str(&rect(&mut rng));
    }
    let mut separation_pdf = Pdf::new(A4, &separation);
    separation_pdf.resources = "/ColorSpace << /S [/Separation /SpotA /DeviceCMYK 5 0 R] >>".into();
    separation_pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1 0 1]",
        b"{ dup 0.2 mul exch dup 0.7 mul exch dup 0.1 mul exch 0.05 mul }",
    )];
    let names: Vec<String> = (0..20).map(|i| format!("/Spot{i:02}")).collect();
    let mut device_n_pdf = Pdf::new(A4, &device_n);
    device_n_pdf.resources = format!(
        "/ColorSpace << /N [/DeviceN [{}] /DeviceCMYK 5 0 R] >> \
         /ExtGState << /OP << /OP true /op true /OPM 1 >> >>",
        names.join(" ")
    );
    let pops = "pop ".repeat(19);
    device_n_pdf.objects = vec![stream(
        "/FunctionType 4 /Domain [0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 0 1 \
         0 1 0 1 0 1 0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
        format!("{{ {pops}dup 0.5 mul exch dup 0.3 mul exch 0 exch }}").as_bytes(),
    )];
    [
        ("random RGB", Pdf::new(A4, &rgb).bytes()),
        ("Separation through type 4", separation_pdf.bytes()),
        (
            "DeviceN on 20 spot colourants under overprint",
            device_n_pdf.bytes(),
        ),
    ]
}

/// The colour pages at 300 and 600 ppi against `gs tiffsep` with the reference recipe and the
/// profiles `gsref.txt` (the whole process, one gs at a time): the goal is not slower than gs;
/// twice as slow or more is a stop with a profile.
#[test]
#[ignore]
fn color_pages_against_gs() {
    if !gs_ready("color_pages_against_gs") {
        return;
    }
    let profiles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let profile = |name: &str| profiles.join(name).display().to_string();
    let dir = Temp::new("speed-color");
    let mut slow = Vec::new();
    for (name, bytes) in color_pages() {
        let path = dir.0.join("page.pdf");
        std::fs::write(&path, &bytes).unwrap();
        for ppi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("out-{ppi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let status = Command::new(GS)
                    .args([
                        "-q",
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{ppi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        &format!("-sDefaultGrayProfile={}", profile("sGrey-v4.icc")),
                        &format!("-sDefaultRGBProfile={}", profile("sRGB.icc")),
                        &format!("-sDefaultCMYKProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        &format!("-sOutputICCProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {ratio:.2}; links {}, function operations {}, memory {} MiB",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                spent.color.links,
                spent.color.function_ops,
                spent.memory >> 20
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {ppi}"));
            }
        }
    }
    assert!(
        slow.is_empty(),
        "slower than gs by a factor of two or more: {slow:?}"
    );
}

/// Smooth waves and noise (the seed is in the test), `n` components by rows.
///
fn picture(width: usize, height: usize, n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut out = Vec::with_capacity(width * height * n);
    for y in 0..height {
        for x in 0..width {
            for c in 0..n {
                let phase = c as f64 * 1.7;
                let wave = (x as f64 / (31.0 + 7.0 * c as f64) + phase).sin()
                    * (y as f64 / (47.0 + 5.0 * c as f64) - phase).cos();
                let noise = rng.unit() * 40.0 - 20.0;
                out.push((128.0 + 90.0 * wave + noise).clamp(0.0, 255.0) as u8);
            }
        }
    }
    out
}

/// The same RGB snapshot in JPX 9/7 (an irreversible transform, 40:1 compression): Homebrew
/// `opj_compress` in a temporary folder; the engine has no JPX encoder.
fn jpx_97(dir: &std::path::Path, width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
    let ppm = dir.join("picture.ppm");
    let mut data = format!("P6\n{width} {height}\n255\n").into_bytes();
    data.extend_from_slice(rgb);
    std::fs::write(&ppm, data).unwrap();
    let jp2 = dir.join("picture.jp2");
    let status = Command::new("/opt/homebrew/bin/opj_compress")
        .arg("-i")
        .arg(&ppm)
        .arg("-o")
        .arg(&jp2)
        .args(["-I", "-r", "40"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("opj_compress Homebrew");
    assert!(status.success(), "opj_compress");
    std::fs::read(jp2).unwrap()
}

/// DCT 4:2:0 over the whole page (2480 × 3508, DeviceRGB); the same snapshot in JPX 9/7; CMYK 16
/// bits uncompressed over the whole page (2480 × 3508); 10 000 small tilted images (16 × 16 gray,
/// random rotation and scale); an enlargement with `/Interpolate` (CMYK 128 × 180 over the whole
/// page); 8 JPX repeats on a sheet (a 2 × 4 grid, each `Do` decompresses anew: there is no cache
/// of the decompressed data).
fn image_pages(dir: &std::path::Path) -> Vec<(&'static str, Vec<u8>)> {
    const A4: &str = "0 0 595.28 841.89";
    let full = "q 595.28 0 0 841.89 0 0 cm /Im Do Q";
    let (w, h) = (2480usize, 3508usize);
    let rgb = picture(w, h, 3, 0x5117_a801);
    let dct = ifpdf_jpeg::encode(
        &ifpdf_jpeg::Image {
            width: w as u32,
            height: h as u32,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: &rgb,
        },
        &ifpdf_jpeg::EncodeOptions::default(),
    )
    .unwrap();
    let jpx = jpx_97(dir, w, h, &rgb);
    let image = |filter: &str,
                 space: &str,
                 bits: u32,
                 width: usize,
                 height: usize,
                 extra: &str,
                 data: &[u8]| {
        stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {width} /Height {height} \
                 /ColorSpace {space} /BitsPerComponent {bits} {filter} {extra}"
            ),
            data,
        )
    };
    let page = |content: &str, object: Vec<u8>| {
        let mut pdf = Pdf::new(A4, content);
        pdf.resources = "/XObject << /Im 5 0 R >>".into();
        pdf.objects = vec![object];
        pdf.bytes()
    };
    let mut rng = Lcg(0x5117_a802);
    let cmyk16: Vec<u8> = (0..w * h * 4)
        .flat_map(|_| ((rng.below(65_536)) as u16).to_be_bytes())
        .collect();
    let gray = picture(16, 16, 1, 0x5117_a803);
    let mut small = String::new();
    for _ in 0..10_000 {
        let (theta, size) = (rng.unit() * std::f64::consts::TAU, 3.0 + rng.unit() * 20.0);
        let (c, s) = (theta.cos() * size, theta.sin() * size);
        small.push_str(&format!(
            "q {} {} {} {} {} {} cm /Im Do Q\n",
            fmt((c * 1e3).round() / 1e3),
            fmt((s * 1e3).round() / 1e3),
            fmt((-s * 1e3).round() / 1e3),
            fmt((c * 1e3).round() / 1e3),
            fmt((rng.unit() * 570.0 * 100.0).round() / 100.0),
            fmt((rng.unit() * 815.0 * 100.0).round() / 100.0)
        ));
    }
    let coarse = picture(128, 180, 4, 0x5117_a804);
    let mut grid = String::new();
    for k in 0..8 {
        let (x, y) = ((k % 2) as f64 * 297.64, (k / 2) as f64 * 210.47);
        grid.push_str(&format!(
            "q 297.64 0 0 210.47 {} {} cm /Im Do Q\n",
            fmt(x),
            fmt(y)
        ));
    }
    vec![
        (
            "DCT 4:2:0 over the whole page",
            page(
                full,
                image("/Filter /DCTDecode", "/DeviceRGB", 8, w, h, "", &dct),
            ),
        ),
        (
            "JPX 9/7 over the whole page",
            page(
                full,
                image("/Filter /JPXDecode", "/DeviceRGB", 8, w, h, "", &jpx),
            ),
        ),
        (
            "CMYK 16 bits uncompressed",
            page(full, image("", "/DeviceCMYK", 16, w, h, "", &cmyk16)),
        ),
        (
            "10 000 small slanted images",
            page(&small, image("", "/DeviceGray", 8, 16, 16, "", &gray)),
        ),
        (
            "увеличение с /Interpolate",
            page(
                full,
                image("", "/DeviceCMYK", 8, 128, 180, "/Interpolate true", &coarse),
            ),
        ),
        (
            "8 repeats of JPX on a sheet",
            page(
                &grid,
                image("/Filter /JPXDecode", "/DeviceRGB", 8, w, h, "", &jpx),
            ),
        ),
    ]
}

/// The image pages at 300 and 600 ppi against `gs tiffsep` with the reference recipe and the
/// profiles `gsref.txt` (the whole process, one gs at a time; the gs time is M10). The goal is
/// not slower than gs; twice as slow or more is a stop with a profile.
#[test]
#[ignore]
fn image_pages_against_gs() {
    if !gs_ready("image_pages_against_gs") {
        return;
    }
    let profiles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let profile = |name: &str| profiles.join(name).display().to_string();
    let dir = Temp::new("speed-images");
    let mut slow = Vec::new();
    for (name, bytes) in image_pages(&dir.0) {
        let path = dir.0.join("page.pdf");
        std::fs::write(&path, &bytes).unwrap();
        for ppi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("out-{ppi}"));
            std::fs::create_dir_all(&out).unwrap();
            let gs = best(|| {
                let output = Command::new(GS)
                    .args([
                        "-dSAFER",
                        "-dBATCH",
                        "-dNOPAUSE",
                        "-dNONATIVEFONTMAP",
                        &format!("-r{ppi}"),
                        "-sDEVICE=tiffsep",
                        "-dTIFFDateTime=false",
                        "-dPrintSpotCMYK=true",
                        "-dMaxSpots=60",
                        "-dMaxBitmap=1000000000000000",
                        &format!("-sDefaultGrayProfile={}", profile("sGrey-v4.icc")),
                        &format!("-sDefaultRGBProfile={}", profile("sRGB.icc")),
                        &format!("-sDefaultCMYKProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        &format!("-sOutputICCProfile={}", profile("ISOcoated_v2_bas.ICC")),
                        "-dFirstPage=1",
                        "-dLastPage=1",
                    ])
                    .arg(format!("-sOutputFile={}", out.join("p.tif").display()))
                    .arg(&path)
                    .output()
                    .unwrap();
                assert!(output.status.success());
                // The A8 page is a valid input: gs is silent (a complaint would be a different
                // input).
                let said = [&output.stdout, &output.stderr]
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .join("");
                assert!(!said.contains("rror"), "{name}: gs complains: {said}");
            });
            let ratio = ours.as_secs_f64() / gs.as_secs_f64();
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {ratio:.2}; image_work {} MiB, image_bytes {} MiB, work {}, memory {} MiB",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                spent.image_work >> 20,
                spent.image_bytes >> 20,
                spent.work,
                spent.memory >> 20
            );
            if ratio >= 2.0 {
                slow.push(format!("{name} {ppi}"));
            }
        }
    }
    assert!(
        slow.is_empty(),
        "slower than gs by a factor of two or more: {slow:?}"
    );
}

/// A document of 20 pages, each a full-page fill in one shared ICCBased `/N 4` space with the ISO
/// Coated v2 profile `/FlateDecode` (N = P, so the drawing is as before and the only new work is
/// the header read, a whole decode of the profile per page), at 72 ppi: the own render of the 20
/// pages against `gs -sDEVICE=tiff32nc -r72` of the file with the reference profiles, best of
/// three, and `R` = 20 × the best of three decodes of the profile stream. Prints own, gs, own/gs
/// and (own − R)/gs.
#[test]
#[ignore]
fn icc_header_read_against_gs() {
    if !gs_ready("icc_header_read_against_gs") {
        return;
    }
    const PAGES: u32 = 20;
    let profile = ifpdf_cos::testing::zlib(ISOCOATED);
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {PAGES} >>",
            (0..PAGES)
                .map(|k| format!("{} 0 R", 4 + 2 * k))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .into_bytes(),
        stream("/N 4 /Filter /FlateDecode", &profile),
    ];
    for k in 0..PAGES {
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents {} 0 R \
                 /Resources << /ColorSpace << /CS0 [/ICCBased 3 0 R] >> >> >>",
                5 + 2 * k
            )
            .into_bytes(),
        );
        objects.push(stream("", b"/CS0 cs 0.2 0.4 0.6 0.8 sc 0 0 595 842 re f"));
    }
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (k, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n", k + 1).as_bytes());
        bytes.extend_from_slice(object);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in &offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    let doc = open(&bytes);
    let ours = best(|| {
        for number in 1..=PAGES as usize {
            let page = doc.page(number).unwrap().unwrap();
            render(&doc, &page, &Options::new(72)).unwrap();
        }
    });
    let value = doc
        .value(ifpdf_model::ObjId { num: 3, r#gen: 0 })
        .unwrap()
        .unwrap();
    let decode = best(|| {
        let mut work = ifpdf_model::filter::Work::new(usize::MAX);
        let mut length = 0usize;
        doc.decode(value.stream().unwrap(), usize::MAX, &mut work, |block| {
            length += block.len();
        })
        .unwrap();
        assert_eq!(length, ISOCOATED.len());
    });
    let read = decode.as_secs_f64() * f64::from(PAGES);
    let dir = Temp::new("speed-icc-header");
    let path = dir.0.join("pages.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let profiles = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ifpdf-color/profiles");
    let profile = |name: &str| profiles.join(name).display().to_string();
    let gs = best(|| {
        let status = Command::new(GS)
            .args([
                "-q",
                "-dSAFER",
                "-dBATCH",
                "-dNOPAUSE",
                "-r72",
                "-sDEVICE=tiff32nc",
                &format!("-sDefaultGrayProfile={}", profile("sGrey-v4.icc")),
                &format!("-sDefaultRGBProfile={}", profile("sRGB.icc")),
                &format!("-sDefaultCMYKProfile={}", profile("ISOcoated_v2_bas.ICC")),
                &format!("-sOutputICCProfile={}", profile("ISOcoated_v2_bas.ICC")),
            ])
            .arg(format!(
                "-sOutputFile={}",
                dir.0.join("p%02d.tif").display()
            ))
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
    });
    let (own, gs) = (ours.as_secs_f64(), gs.as_secs_f64());
    eprintln!(
        "icc header read, {PAGES} pages, 72 ppi: own {own:.3} s, gs {gs:.3} s, R {read:.3} s, own/gs {:.2}, (own - R)/gs {:.2}",
        own / gs,
        (own - read) / gs
    );
}
