//! The own render against gs (`tiffsep`, the whole process) on A4 pages at 300 ppi — 10,000
//! Separation `/Black` fills and 1,000 `/All` fills in a page group `/CS /DeviceRGB`. `#[ignore]`,
//! release, one at a time; gs — one process each:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test group_color_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of three runs; the gs keys are as in `transparency_speed.rs`. Twice as slow
//! as gs or worse — the test fails.

mod common;
// The shared A3 builder: part of it is needed only by `group_color.rs`.
#[allow(dead_code)]
#[path = "group_color/scene.rs"]
mod scene;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};
use scene::{Doc, SPOT_REG};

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

/// A4 in pt.
const W: u32 = 595;
const H: u32 = 842;

/// An A4 page with a `/CS /DeviceRGB` group: `n` fills in the space `space` of random rectangles
/// and tones.
fn page(space: &'static str, n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut doc = Doc::new();
    doc.cs("SpA");
    let cs = doc.cs(space);
    let mut content = format!("{SPOT_REG}\n{cs}\n");
    for _ in 0..n {
        let (x, y) = (rng.unit() * 560.0, rng.unit() * 800.0);
        let (w, h) = (5.0 + rng.unit() * 60.0, 5.0 + rng.unit() * 60.0);
        content.push_str(&format!(
            "{:.3} scn {x:.2} {y:.2} {w:.2} {h:.2} re f\n",
            rng.unit()
        ));
    }
    doc.finish(
        "/Group << /S /Transparency /CS /DeviceRGB >>",
        &content,
        W,
        H,
    )
}

fn pages() -> [(&'static str, Vec<u8>); 2] {
    [
        (
            "10 000 заливок Separation /Black в группе RGB",
            page("SepKg", 10_000, 0x5129_a801),
        ),
        (
            "1 000 заливок /All в группе RGB",
            page("AllM", 1_000, 0x5129_a802),
        ),
    ]
}

#[test]
#[ignore]
fn group_color_against_gs() {
    if !gs_ready("group_color_against_gs") {
        return;
    }
    let dir = Temp::new("group-color-speed");
    let ppi = 300;
    let mut slow = Vec::new();
    for (k, (name, bytes)) in pages().into_iter().enumerate() {
        let path = dir.0.join(format!("p{k}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        let mut work = 0;
        let ours = best(|| {
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            let r = render(&doc, &page, &Options::new(ppi)).unwrap();
            work = r.spent.work;
        });
        let out = dir.0.join(format!("p{k}"));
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
            slow.push(name);
        }
    }
    assert!(slow.is_empty(), "slower than gs twice or more: {slow:?}");
}
