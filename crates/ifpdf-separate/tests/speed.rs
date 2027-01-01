//! Speed, release. Shares: the operation census (the third interpreter pass, R11), the render,
//! the encoding (plates and composite). `#[ignore]`:
//!
//!
//!
//! ```sh
//! cargo test --release -p ifpdf-separate --features probes --test speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of three. Slower than gs three times — a stop; encoding longer than the
//! render — an open item.

#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;
#[path = "../../ifpdf-render/tests/heavy/mod.rs"]
mod heavy;
mod util;

use std::process::Command;
use std::time::{Duration, Instant};

use common::{GS, Temp, gs_ready, open};
use ifpdf_content::Interpreter;
use ifpdf_plates::{
    Equivalent, Ink, TiffCompression, jpeg_gray, png_gray, tiff_composite, tiff_gray,
};
use ifpdf_render::{Options, geometry, render};
use util::*;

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

const PPI: u32 = 300;

#[test]
#[ignore]
fn heavy_pages_against_gs() {
    if !gs_ready("heavy_pages_against_gs") {
        return;
    }
    let dir = Temp::new("separate-speed");
    let engine = engine();
    let mut slow = Vec::new();
    let mut encoding_over_render = Vec::new();
    for (name, bytes) in heavy::pages() {
        let path = dir.0.join(format!("{name}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        let out = dir.0.join(name);
        std::fs::create_dir_all(&out).unwrap();
        let gs = best(|| {
            let status = Command::new(GS)
                .args([
                    "-q",
                    "-dSAFER",
                    "-dBATCH",
                    "-dNOPAUSE",
                    "-dNONATIVEFONTMAP",
                    &format!("-r{PPI}"),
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
        // Shares: the operation census and the render — separately.
        let census = best(|| {
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            let g = geometry(&page, &Options::new(PPI)).unwrap().value;
            let interpreter = Interpreter::new(
                &doc,
                ifpdf_content::Options {
                    device: g.device,
                    ..ifpdf_content::Options::default()
                },
            )
            .unwrap()
            .value;
            interpreter.inks(&page).unwrap();
        });
        let rendered = best(|| {
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, &Options::new(PPI)).unwrap();
        });
        let plates = {
            let doc = open(&bytes);
            let page = doc.page(1).unwrap().unwrap();
            render(&doc, &page, &Options::new(PPI)).unwrap().plates
        };
        let inks: Vec<&[u8]> = plates
            .planes
            .iter()
            .map(|p| match &p.samples {
                ifpdf_render::Samples::U8(v) => v.as_slice(),
                ifpdf_render::Samples::U16(_) => unreachable!(),
            })
            .collect();
        let (w, h) = (plates.width, plates.height);
        for format in ["tiff", "png", "jpeg"] {
            // Encoding the same plates and composite with the `ifpdf-plates` functions.
            let encoding = best(|| {
                for ink in &inks {
                    let ink = Ink::U8(ink);
                    match format {
                        "tiff" => drop(tiff_gray(w, h, ink, PPI, TiffCompression::Lzw, u64::MAX)),
                        "png" => drop(png_gray(w, h, ink, PPI, u64::MAX)),
                        _ => drop(jpeg_gray(w, h, ink, PPI as u16, 90)),
                    }
                }
                let with: Vec<(Ink<'_>, Equivalent)> = inks
                    .iter()
                    .zip(Equivalent::PROCESS)
                    .map(|(ink, e)| (Ink::U8(ink), e))
                    .collect();
                drop(tiff_composite(
                    w,
                    h,
                    &with,
                    PPI,
                    TiffCompression::Lzw,
                    u64::MAX,
                ));
            });
            let ticket = sep::Options {
                ppi: PPI,
                format: format_of(format),
                ..Default::default()
            };
            let total = best(|| {
                let run = run(&engine, ticket.clone(), &bytes);
                assert_eq!(run.outcome.status, Status::Ok, "{}", error_text(&run));
            });
            let ratio = total.as_secs_f64() / gs.as_secs_f64();
            let share = |d: Duration| 100.0 * d.as_secs_f64() / total.as_secs_f64();
            eprintln!(
                "{name}, {format}: operation {:.3} s — census {:.3} ({:.1} %), render {:.3} ({:.1} %), encoding {:.3} ({:.1} %); gs {:.3} s; operation / gs {ratio:.2}",
                total.as_secs_f64(),
                census.as_secs_f64(),
                share(census),
                rendered.as_secs_f64(),
                share(rendered),
                encoding.as_secs_f64(),
                share(encoding),
                gs.as_secs_f64(),
            );
            if ratio >= 3.0 {
                slow.push(format!("{name} {format}"));
            }
            if encoding > rendered {
                encoding_over_render.push(format!("{name} {format}"));
            }
        }
    }
    eprintln!("encoding longer than the render: {encoding_over_render:?}");
    assert!(slow.is_empty(), "slower than gs three times: {slow:?}");
}
