//! A8 of the stroke: speed. Three heavy synthetic A4 pages at 300 and 600 ppi: the own render
//! (opening, census, run, planes) against gs with the reference recipe (`tiffsep`, the whole
//! process). `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test stroke_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of three runs. A8 does not stop the run: twice as slow as gs or more is
//! an open item with a profile; the test only prints.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};

const A4: &str = "0 0 595 842";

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

fn coord(rng: &mut Lcg, hi: f64) -> String {
    fmt((rng.unit() * hi * 100.0).round() / 100.0)
}

/// 10 000 polylines of 3–6 segments: all joins, thicknesses 0.5–4 pt, a dash for half of them.
fn joins_and_dashes() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a801);
    let mut s = String::from("0 G ");
    let dashes = ["[]", "[3 2]", "[6 2 1 2]", "[0.5 1.5]", "[4]"];
    for _ in 0..10_000 {
        let (x, y) = (rng.unit() * 595.0, rng.unit() * 842.0);
        let _ = std::fmt::Write::write_fmt(
            &mut s,
            format_args!(
                "{} w {} J {} j {} 0 d {} {} m ",
                fmt(0.5 + (rng.unit() * 35.0).round() / 10.0),
                rng.below(3),
                rng.below(3),
                dashes[rng.below(5) as usize],
                fmt((x * 100.0).round() / 100.0),
                fmt((y * 100.0).round() / 100.0)
            ),
        );
        for _ in 0..3 + rng.below(4) {
            let dx = rng.unit() * 60.0 - 30.0;
            let dy = rng.unit() * 60.0 - 30.0;
            let _ = std::fmt::Write::write_fmt(
                &mut s,
                format_args!(
                    "{} {} l ",
                    fmt(((x + dx) * 100.0).round() / 100.0),
                    fmt(((y + dy) * 100.0).round() / 100.0)
                ),
            );
        }
        s.push_str(if rng.below(4) == 0 { "s " } else { "S " });
    }
    Pdf::new(A4, &s).bytes()
}

/// 10 000 thin (`0 w`) lines and curves.
fn thin_curves() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a802);
    let mut s = String::from("0 G 0 w ");
    for k in 0..10_000 {
        let p: Vec<String> = (0..8)
            .map(|i| coord(&mut rng, if i % 2 == 0 { 595.0 } else { 842.0 }))
            .collect();
        if k % 2 == 0 {
            s.push_str(&format!(
                "{} {} m {} {} {} {} {} {} c S ",
                p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]
            ));
        } else {
            s.push_str(&format!("{} {} m {} {} l S ", p[0], p[1], p[2], p[3]));
        }
    }
    Pdf::new(A4, &s).bytes()
}

/// 1 000 wide curves (`20–60 w`, `1 J 1 j`) under a clip: a circle of four curves and a polygon.
fn wide_curves_clipped() -> Vec<u8> {
    let mut rng = Lcg(0x5124_a803);
    let mut s = String::from(
        "0 G 297 100 m 462 100 595 233 595 421 c 595 609 462 742 297 742 c 132 742 0 609 0 \
         421 c 0 233 132 100 297 100 c h W n 50 50 m 545 80 l 500 800 l 80 760 l 300 420 l h \
         W* n 1 J 1 j ",
    );
    for _ in 0..1_000 {
        let p: Vec<String> = (0..8)
            .map(|i| coord(&mut rng, if i % 2 == 0 { 595.0 } else { 842.0 }))
            .collect();
        s.push_str(&format!(
            "{} w {} {} m {} {} {} {} {} {} c S ",
            fmt(20.0 + (rng.unit() * 400.0).round() / 10.0),
            p[0],
            p[1],
            p[2],
            p[3],
            p[4],
            p[5],
            p[6],
            p[7]
        ));
    }
    Pdf::new(A4, &s).bytes()
}

#[test]
#[ignore]
fn heavy_stroke_pages_against_gs() {
    if !gs_ready("heavy_stroke_pages_against_gs") {
        return;
    }
    let dir = Temp::new("stroke-speed");
    let pages = [
        ("10 000 strokes with joins and dashes", joins_and_dashes()),
        ("10 000 thin lines with curves", thin_curves()),
        ("1 000 wide curves under a clip", wide_curves_clipped()),
    ];
    for (k, (name, bytes)) in pages.iter().enumerate() {
        let path = dir.0.join(format!("{k}.pdf"));
        std::fs::write(&path, bytes).unwrap();
        for ppi in [300, 600] {
            let mut spent = None;
            let ours = best(|| {
                let doc = open(bytes);
                let page = doc.page(1).unwrap().unwrap();
                let r = render(&doc, &page, &Options::new(ppi)).unwrap();
                spent = Some(r.spent);
            });
            let out = dir.0.join(format!("{k}-{ppi}"));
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
            let spent = spent.unwrap();
            eprintln!(
                "{name}, {ppi} ppi: own {:.3} s, gs {:.3} s, ratio {:.2}; segments {}, piece edges {}, thin pixels {}, work {}",
                ours.as_secs_f64(),
                gs.as_secs_f64(),
                ours.as_secs_f64() / gs.as_secs_f64(),
                spent.stroke_segments,
                spent.stroke_edges,
                spent.stroke_thin_pixels,
                spent.work
            );
        }
    }
}
