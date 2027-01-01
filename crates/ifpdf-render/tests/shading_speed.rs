//! The speed of shadings of types 2 and 3 against gs with the reference recipe (`tiffsep`, the
//! whole process). `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test shading_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Pages (the seed is in the test): A4 with 1 000 axial and 200 radial shadings, each under its own
//! `re W n`, at 300 and 600 ppi; A0 with an axial shading over the whole page and a non-linear
//! function at 100 ppi. The time is the best of three runs; twice as slow as gs or more is a
//! failure.
//!

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};

fn best(mut f: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap_or_default()
}

fn n(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn cmyk(rng: &mut Lcg) -> String {
    (0..4).map(|_| n(rng.unit())).collect::<Vec<_>>().join(" ")
}

/// The colour function: type 2 with `N` 1, 1.5 or 2.2; every fifth is stitched from two.
fn function(rng: &mut Lcg) -> String {
    let t2 = |rng: &mut Lcg| {
        let exponent = ["1", "1.5", "2.2"][(rng.next() % 3) as usize];
        format!(
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N {exponent} >>",
            cmyk(rng),
            cmyk(rng)
        )
    };
    if rng.unit() < 0.2 {
        let (a, b) = (t2(rng), t2(rng));
        let bound = n(0.3 + 0.4 * rng.unit());
        format!(
            "<< /FunctionType 3 /Domain [0 1] /Functions [{a} {b}] /Bounds [{bound}] \
             /Encode [0 1 0 1] >>"
        )
    } else {
        t2(rng)
    }
}

/// A4: 50 axial and 20 radial objects, 1 000 and 200 drawings, each under its own `re W n`.
fn mixed() -> Vec<u8> {
    let (w, h) = (595.0, 842.0);
    let mut rng = Lcg(0x5119_a8a8);
    let mut shadings = Vec::new();
    for i in 0..70 {
        let (x0, y0) = (rng.unit() * w, rng.unit() * h);
        let ext = ["true true", "false false", "true false"][(rng.next() % 3) as usize];
        let (kind, coords) = if i < 50 {
            let (x1, y1) = (
                x0 + rng.unit() * 300.0 - 150.0,
                y0 + rng.unit() * 300.0 - 150.0,
            );
            (2, format!("{} {} {} {}", n(x0), n(y0), n(x1), n(y1)))
        } else {
            let (r0, r1) = (rng.unit() * 30.0, 40.0 + rng.unit() * 110.0);
            let (x1, y1) = (x0 + rng.unit() * 40.0 - 20.0, y0 + rng.unit() * 40.0 - 20.0);
            (
                3,
                format!(
                    "{} {} {} {} {} {}",
                    n(x0),
                    n(y0),
                    n(r0),
                    n(x1),
                    n(y1),
                    n(r1)
                ),
            )
        };
        let f = function(&mut rng);
        shadings.push(format!(
            "<< /ShadingType {kind} /ColorSpace /DeviceCMYK /Coords [{coords}] \
             /Extend [{ext}] /Function {f} >>"
        ));
    }
    let mut content = String::new();
    for (count, first, len) in [(1000, 0, 50), (200, 50, 20)] {
        for _ in 0..count {
            let (x, y) = (rng.unit() * (w - 20.0), rng.unit() * (h - 20.0));
            let (cw, ch) = (20.0 + rng.unit() * 130.0, 20.0 + rng.unit() * 130.0);
            let k = first + (rng.next() % len) as usize;
            content.push_str(&format!(
                "q {} {} {} {} re W n /S{k} sh Q\n",
                n(x),
                n(y),
                n(cw),
                n(ch)
            ));
        }
    }
    let mut pdf = Pdf::new("0 0 595 842", &content);
    let names: Vec<String> = (0..shadings.len())
        .map(|i| format!("/S{i} {} 0 R", 5 + i))
        .collect();
    pdf.resources = format!("/Shading << {} >>", names.join(" "));
    pdf.objects
        .extend(shadings.into_iter().map(|s| s.into_bytes()));
    pdf.bytes()
}

/// A0: an axial over the whole page, a type 2 function with `N` 2.2.
fn a0() -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 2384 3370", "/S0 sh");
    pdf.resources = "/Shading << /S0 5 0 R >>".into();
    pdf.objects.push(
        b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 2384 3370] \
          /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] \
          /C0 [0 0.2 0.9 0] /C1 [1 0.8 0 0.3] /N 2.2 >> >>"
            .to_vec(),
    );
    pdf.bytes()
}

#[test]
#[ignore]
fn shadings_against_gs() {
    if !gs_ready("shadings_against_gs") {
        return;
    }
    against_gs(vec![
        ("mixed", mixed(), vec![300, 600]),
        ("a0", a0(), vec![100]),
    ]);
}

/// The pages against gs: the best of three, twice as slow or more is a failure.
fn against_gs(pages: Vec<(&str, Vec<u8>, Vec<u32>)>) {
    let dir = Temp::new("shading-speed");
    let mut slow = Vec::new();
    for (name, bytes, ppis) in pages {
        let path = dir.0.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        for ppi in ppis {
            let mut warnings = Vec::new();
            let ours = best(|| {
                let doc = open(&bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                warnings = r.warnings.iter().map(|w| w.code).collect();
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
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {ratio:.2}, warnings {warnings:?}",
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

// Grid and Lab ----

/// Smooth 8-bit samples: `count` nodes × `n` outputs (sinusoids shifted per output).
fn smooth_samples(rng: &mut Lcg, width: usize, height: usize, n: usize) -> Vec<u8> {
    let phase: Vec<f64> = (0..n).map(|_| rng.unit() * 6.0).collect();
    let mut out = Vec::with_capacity(width * height * n);
    for y in 0..height {
        for x in 0..width {
            for p in &phase {
                let v = 0.5 + 0.5 * ((x as f64) / 23.0 + p).sin() * ((y as f64) / 31.0 + p).cos();
                out.push((v * 255.0).round() as u8);
            }
        }
    }
    out
}

/// A4: type 1 over the whole page, a table function `Size [256 256]`, n = 4 (F1).
fn f1_page() -> Vec<u8> {
    let mut rng = Lcg(0x5128_a8f1);
    let f = stream(
        "/FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1] /Size [256 256] \
         /BitsPerSample 8",
        &smooth_samples(&mut rng, 256, 256, 4),
    );
    let mut pdf = Pdf::new("0 0 595 842", "/Sh0 sh");
    pdf.resources = "/Shading << /Sh0 5 0 R >>".into();
    pdf.objects.push(
        b"<< /ShadingType 1 /ColorSpace /DeviceCMYK /Domain [0 1 0 1] \
          /Matrix [595 0 0 842 0 0] /Function 6 0 R >>"
            .to_vec(),
    );
    pdf.objects.push(f);
    pdf.bytes()
}

/// A4: 100 axials in a 10 × 10 grid, each under its own `re W n`; `space` and the function are
/// object 6 (for Ts9, a table `Size [256]`, n = 10; for Lab, type 2 by the shading).
fn hundred_axial(
    space: &str,
    objects: Vec<Vec<u8>>,
    function: impl Fn(usize) -> String,
) -> Vec<u8> {
    let mut content = String::new();
    let mut shadings = String::new();
    let mut extra = Vec::new();
    for k in 0..100 {
        let (x, y) = ((k % 10) as f64 * 59.5, (k / 10) as f64 * 84.2);
        content.push_str(&format!(
            "q {} {} 59.5 84.2 re W n /S{k} sh Q\n",
            n(x),
            n(y)
        ));
        shadings.push_str(&format!(" /S{k} {} 0 R", 5 + objects.len() + k));
        extra.push(
            format!(
                "<< /ShadingType 2 /ColorSpace {space} /Coords [{} {} {} {}] \
                 /Extend [true true] /Function {} >>",
                n(x),
                n(y),
                n(x + 59.5),
                n(y + 84.2),
                function(k)
            )
            .into_bytes(),
        );
    }
    let mut pdf = Pdf::new("0 0 595 842", &content);
    pdf.resources = format!("/Shading <<{shadings} >>");
    pdf.objects = objects;
    pdf.objects.extend(extra);
    pdf.bytes()
}

/// 100 axials with Ts9: DeviceN with 10 colourants, one table `Size [256]`, n = 10.
fn c9_page() -> Vec<u8> {
    let mut rng = Lcg(0x5128_a8c9);
    let table = stream(
        &format!(
            "/FunctionType 0 /Domain [0 1] /Range [{}] /Size [256] /BitsPerSample 8",
            ["0 1"; 10].join(" ")
        ),
        &smooth_samples(&mut rng, 256, 1, 10),
    );
    let tint = stream(
        &format!(
            "/FunctionType 4 /Domain [{}] /Range [0 1 0 1 0 1 0 1]",
            ["0 1"; 10].join(" ")
        ),
        b"{ pop pop pop pop pop pop }",
    );
    let names: Vec<String> = (0..10).map(|j| format!("/Sp{j}")).collect();
    let space = format!("[/DeviceN [{}] /DeviceCMYK 6 0 R]", names.join(" "));
    hundred_axial(&space, vec![table, tint], |_| "5 0 R".into())
}

/// 100 Lab axials (`Range [−100 100 −100 100]`), a type 2 function with random ends.
fn lab_page() -> Vec<u8> {
    let mut rng = Lcg(0x5128_a81b);
    let ends: Vec<String> = (0..100)
        .map(|_| {
            let mut c = || {
                format!(
                    "{} {} {}",
                    n(rng.unit() * 100.0),
                    n(rng.unit() * 200.0 - 100.0),
                    n(rng.unit() * 200.0 - 100.0)
                )
            };
            format!(
                "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >>",
                c(),
                c()
            )
        })
        .collect();
    hundred_axial(
        "[/Lab << /WhitePoint [0.9505 1 1.089] /Range [-100 100 -100 100] >>]",
        Vec::new(),
        |k| ends[k].clone(),
    )
}

/// F1, Ts9 and Lab at 300 ppi against gs.
#[test]
#[ignore]
fn r11_against_gs() {
    if !gs_ready("r11_against_gs") {
        return;
    }
    against_gs(vec![
        ("ф1", f1_page(), vec![300]),
        ("ц9", c9_page(), vec![300]),
        ("lab", lab_page(), vec![300]),
    ]);
}
