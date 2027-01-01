//! `/DefaultRGB` speed. `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --features probes --test default_rgb_speed -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The time is the best of five alternating runs (open, interpreter and page render).

mod common;

use std::time::{Duration, Instant};

use common::*;
use ifpdf_render::{Options, render};

/// The best time of two jobs out of five runs; the runs alternate so that the machine load falls to
/// both equally.
fn best_pair(mut a: impl FnMut(), mut b: impl FnMut()) -> (Duration, Duration) {
    let mut out = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        let t = Instant::now();
        a();
        out.0 = out.0.min(t.elapsed());
        let t = Instant::now();
        b();
        out.1 = out.1.min(t.elapsed());
    }
    out
}

/// An A4 page: 10,000 fills of 2 × 2 pt with different colours — `rg` at an ICCBased (sRGB)
/// `/DefaultRGB`, the twin has `/X cs … scn` with the same ICCBased.
fn page(twin: bool) -> Vec<u8> {
    let mut content = String::new();
    for k in 0..10_000usize {
        let (r, g, b) = (
            (k % 101) as f64 / 100.0,
            ((k / 101) % 99) as f64 / 98.0,
            (k % 7) as f64 / 6.0,
        );
        let (x, y) = (20 + 5 * (k % 100), 20 + 5 * ((k / 100) % 150));
        if twin {
            content.push_str(&format!(
                "/X cs {r:.4} {g:.4} {b:.4} scn {x} {y} 2 2 re f\n"
            ));
        } else {
            content.push_str(&format!("{r:.4} {g:.4} {b:.4} rg {x} {y} 2 2 re f\n"));
        }
    }
    let mut pdf = Pdf::new("0 0 595 842", &content);
    let key = if twin { "X" } else { "DefaultRGB" };
    pdf.resources = format!("/ColorSpace << /{key} [/ICCBased 5 0 R] >>");
    pdf.objects = vec![stream("/N 3", SRGB)];
    pdf.bytes()
}

/// The render's plate hash.
fn draw(bytes: &[u8], ppi: u32) -> String {
    let doc = open(bytes);
    let page = doc.page(1).unwrap().unwrap();
    let r = render(&doc, &page, &Options::new(ppi)).unwrap();
    plates_hash(&to_gsref(&r.plates))
}

/// A8: 10,000 `rg` at an ICCBased `/DefaultRGB` — not slower than the same page with an explicit
/// `/X cs … scn` by more than 1.1 times; the render is the same (72 and 300 ppi).
#[test]
#[ignore]
fn default_rgb_no_slower_than_explicit() {
    let with_default = page(false);
    let twin = page(true);
    let mut slow = Vec::new();
    for ppi in [72, 300] {
        assert_eq!(draw(&with_default, ppi), draw(&twin, ppi), "{ppi} ppi");
        let (t_twin, t_default) = best_pair(
            || {
                draw(&twin, ppi);
            },
            || {
                draw(&with_default, ppi);
            },
        );
        let ratio = t_default.as_secs_f64() / t_twin.as_secs_f64();
        eprintln!(
            "{ppi} ppi: /DefaultRGB {:.3} s, /X cs … scn {:.3} s, ratio {ratio:.3}",
            t_default.as_secs_f64(),
            t_twin.as_secs_f64()
        );
        if ratio > 1.1 {
            slow.push(format!("{ppi} ppi: {ratio:.3}"));
        }
    }
    assert!(
        slow.is_empty(),
        "slower than the twin by more than 1.1 times: {slow:?}"
    );
}
