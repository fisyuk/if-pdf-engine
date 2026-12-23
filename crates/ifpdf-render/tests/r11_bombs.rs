//! Limits and bombs of layers and annotations. `#[ignore]`, release, one at a time:
//!
//! ```sh
//! cargo test --release -p ifpdf-render --test r11_bombs -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The times of a ratio are the least of `cpu_time::ROUNDS` thread-CPU samples ([`least`]).

mod common;
#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::time::{Duration, Instant};

use common::*;
use ifpdf_content::{Interpreter, Options};
use ifpdf_model::ErrorKind;
use ifpdf_render::{Error, render};

/// The least of `cpu_time::ROUNDS` thread-CPU samples of each of `runs`, the runs taking turns,
/// so a stretch of load falls on all of them alike. A sample is a `cpu_time::per_run` mean,
/// never 0, since it may be a ratio's denominator. The render runs on the calling thread
/// (`threads` 1).
fn least<const N: usize>(runs: [&dyn Fn(); N]) -> [Duration; N] {
    cpu_time::least(cpu_time::ROUNDS, |index| {
        cpu_time::per_run(|| (), |()| runs.get(index).map(|run| run())).0
    })
}

/// A page with `count` different OCMDs (`/OCGs [5 0 R]` — an array, each has its own visibility
/// memory) and a `BDC` with each; OCG 5 has an `/Intent` of `names` names (`Design`…, `View`).
fn ocmds(count: usize, names: usize) -> Vec<u8> {
    let mut intent = "/Design ".repeat(names.saturating_sub(1));
    intent.push_str("/View");
    let mut pdf = Pdf::new("0 0 100 100", "");
    pdf.catalog = " /OCProperties << /OCGs [5 0 R] /D << >> >>".into();
    pdf.objects
        .push(format!("<< /Type /OCG /Name (L) /Intent [{intent}] >>").into_bytes());
    let mut properties = String::new();
    let mut content = String::new();
    for index in 0..count {
        pdf.objects
            .push(b"<< /Type /OCMD /OCGs [5 0 R] /P /AnyOn >>".to_vec());
        properties.push_str(&format!("/m{index} {} 0 R ", 6 + index));
        content.push_str(&format!("/OC /m{index} BDC 0 0 1 1 re f EMC\n"));
    }
    pdf.resources = format!("/Properties << {properties}>>");
    pdf.content = content.into_bytes();
    pdf.bytes()
}

fn inks(bytes: &[u8]) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page").expect("page");
    interpreter.inks(&page).expect("pass");
}

/// The intent of an OCG is counted once — the length of `/Intent` is not multiplied by the number
/// of OCMDs. Relation: 20 000 OCMDs with an `/Intent` of 10⁵ names — not longer than three sums of
/// '20 000 OCMDs with one name' and 'one OCMD with 10⁵ names'.
#[test]
#[ignore]
fn intent_is_read_once_per_group() {
    const COUNT: usize = 20_000;
    const NAMES: usize = 100_000;
    let big = ocmds(COUNT, NAMES);
    let small = ocmds(COUNT, 1);
    let one = ocmds(1, NAMES);
    let [t_big, t_small, t_one] = least([&|| inks(&big), &|| inks(&small), &|| inks(&one)]);
    eprintln!(
        "OCMD × /Intent: {COUNT} × {NAMES} — {t_big:?}; {COUNT} × 1 — {t_small:?}; 1 × {NAMES} \
         — {t_one:?}"
    );
    assert!(
        t_big <= 3 * (t_small + t_one),
        "{t_big:?} > 3 × ({t_small:?} + {t_one:?})"
    );
}

/// A 200 × 100 page with `count` printable `Square` annotations of one appearance (object 5):
/// `/Annots` — an array object 7 of `count` references to annotation 6. As direct dictionaries 10⁶
/// annotations would not pass the `value_items` limit of the model (10⁶ value elements), as
/// different objects — the `entries` limit (10⁵ xref entries).
fn annotations(count: usize) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 200 100", "");
    pdf.objects.push(stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 1 1]",
        b"0 1 0 0 k 0 0 1 1 re f",
    ));
    pdf.objects.push(
        b"<< /Type /Annot /Subtype /Square /F 4 /Rect [100 0 200 100] /AP << /N 5 0 R >> >>"
            .to_vec(),
    );
    pdf.objects
        .push(format!("[{}]", "6 0 R ".repeat(count)).into_bytes());
    pdf.page.push_str(" /Annots 7 0 R");
    pdf.bytes()
}

fn render_page(bytes: &[u8]) -> Result<(), Error> {
    let doc = open(bytes);
    let page = doc.page(1).expect("page").expect("page");
    render(&doc, &page, &ifpdf_render::Options::new(72)).map(|_| ())
}

/// A8: 10⁶ printable annotations with one appearance — `Ok` or a limit; the time is linear: 3 · 10⁵
/// not longer than 4.5 × 10⁵. '10⁶' — 999 000: an array with itself not more than 10⁶ elements.
#[test]
#[ignore]
fn million_annotations_are_linear() {
    let small = annotations(100_000);
    let mid = annotations(300_000);
    let [t_small, t_mid] = least([&|| render_page(&small).expect("10⁵ annotations"), &|| {
        render_page(&mid).expect("3 · 10⁵ annotations")
    }]);
    let big = annotations(999_000);
    let t = Instant::now();
    let outcome = render_page(&big);
    let t_big = t.elapsed();
    eprintln!(
        "annotations: 10⁵ — {t_small:?}, 3 · 10⁵ — {t_mid:?}, 999 000 — {t_big:?}, {outcome:?}"
    );
    assert!(
        matches!(outcome, Ok(()) | Err(Error::Limit { .. })),
        "{outcome:?}"
    );
    assert!(
        t_mid.as_secs_f64() <= 4.5 * t_small.as_secs_f64(),
        "{t_mid:?} > 4,5 × {t_small:?}"
    );
}

/// A8: the appearance is a form nested 1 025 times: a depth limit, not a stack overflow. Relation:
/// the refusal — `Limit` at the default `depth` limit, while with a limit twice as high the same
/// input is drawn.
#[test]
#[ignore]
fn deep_view_is_depth_limit() {
    const DEPTH: usize = 1_025;
    let mut pdf = Pdf::new("0 0 200 100", "");
    // Object 5 — the appearance, 6…5 + DEPTH — nested forms; the last one is empty.
    for level in 0..=DEPTH {
        let id = 5 + level;
        let (resources, content) = if level < DEPTH {
            (
                format!("/Resources << /XObject << /F {} 0 R >> >>", id + 1),
                "/F Do",
            )
        } else {
            (String::new(), "0 0 1 1 re f")
        };
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {resources}"),
            content.as_bytes(),
        ));
    }
    pdf.page
        .push_str(" /Annots [<</Subtype/Square/F 4/Rect[100 0 200 100]/AP<</N 5 0 R>>>>]");
    let bytes = pdf.bytes();
    let outcome = render_page(&bytes);
    eprintln!("appearance with nesting {DEPTH}: {outcome:?}");
    match outcome {
        Err(Error::Pdf(e)) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        other => panic!("expected the depth limit, got {other:?}"),
    }
    let mut options = ifpdf_render::Options::new(72);
    assert!(options.content.depth < DEPTH, "default limit");
    options.content.depth = 2 * DEPTH;
    let doc = open(&bytes);
    let page = doc.page(1).expect("page").expect("page");
    let deeper = render(&doc, &page, &options).map(|_| ());
    assert!(deeper.is_ok(), "with the limit {}: {deeper:?}", 2 * DEPTH);
}

/// A8: `/Rect` 10⁹ pt and a degenerate `/Matrix` of the appearance — no panic. float32 overflow: gs
/// reads a `/Matrix` of 10⁻⁴⁰ as 0 (B′ is degenerate only by the gs numbers); a `/Matrix` of 10⁻³⁸
/// with a `/Rect` of 10⁹ gives a scale of 10⁴⁵ — infinity in float32; a `/Rect` of 10³⁹ (a real:
/// the model does not read such an integer) — beyond the reading of gs and float32.
///
#[test]
#[ignore]
fn huge_rect_and_flat_matrix_do_not_panic() {
    for (rect, matrix) in [
        ("0 0 1000000000 1000000000", ""),
        ("-1000000000 -1000000000 1000000000 1000000000", ""),
        ("100 0 200 100", "/Matrix [0 0 0 0 0 0]"),
        ("0 0 1000000000 1000000000", "/Matrix [0 0 0 0 0 0]"),
        (
            "0 0 1000000000 1000000000",
            "/Matrix [0.000000000000000000000000000001 0 0 0.000000000000000000000000000001 0 0]",
        ),
        (
            "100 0 200 100",
            "/Matrix [0.0000000000000000000000000000000000000001 0 0 0.0000000000000000000000000000000000000001 0 0]",
        ),
        (
            "0 0 1000000000 1000000000",
            "/Matrix [0.00000000000000000000000000000000000001 0 0 0.00000000000000000000000000000000000001 0 0]",
        ),
        ("0 0 1000000000000000000000000000000000000000.0 100", ""),
        (
            "-1000000000000000000000000000000000000000.0 0 1000000000000000000000000000000000000000.5 100",
            "",
        ),
    ] {
        let mut pdf = Pdf::new("0 0 200 100", "");
        pdf.objects.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {matrix}"),
            b"0 1 0 0 k 0 0 100 100 re f",
        ));
        pdf.page.push_str(&format!(
            " /Annots [<</Subtype/Square/F 4/Rect[{rect}]/AP<</N 5 0 R>>>>]"
        ));
        let outcome = render_page(&pdf.bytes());
        eprintln!(
            "/Rect [{rect}] {matrix}: {:?}",
            outcome.as_ref().map_err(Error::code)
        );
    }
}

/// A page with `count` OCMDs and a `BDC` with each; all have one array object of `groups`
/// references to OCGs as `/OCGs`. `direct` — OCMDs as direct dictionaries in `/Properties`,
/// otherwise — as objects.
fn shared_ocmds(count: usize, groups: usize, direct: bool) -> Vec<u8> {
    let mut pdf = Pdf::new("0 0 100 100", "");
    // Object 5 — an array of OCGs, objects 6 … 5 + groups — OCGs.
    let refs: String = (0..groups).map(|g| format!("{} 0 R ", 6 + g)).collect();
    pdf.catalog = " /OCProperties << /OCGs 5 0 R /D << >> >>".into();
    pdf.objects.push(format!("[{refs}]").into_bytes());
    for _ in 0..groups {
        pdf.objects.push(b"<< /Type /OCG /Name (L) >>".to_vec());
    }
    let mut properties = String::new();
    let mut content = String::new();
    for index in 0..count {
        if direct {
            properties.push_str(&format!(
                "/m{index} << /Type /OCMD /OCGs 5 0 R /P /AllOn >> "
            ));
        } else {
            pdf.objects
                .push(b"<< /Type /OCMD /OCGs 5 0 R /P /AllOn >>".to_vec());
            properties.push_str(&format!("/m{index} {} 0 R ", 6 + groups + index));
        }
        content.push_str(&format!("/OC /m{index} BDC 0 0 1 1 re f EMC\n"));
    }
    pdf.resources = format!("/Properties << {properties}>>");
    pdf.content = content.into_bytes();
    pdf.bytes()
}

/// A8: 10⁵ OCMDs of 10⁴ OCGs each. As objects — a model limit before any work: there are more xref
/// entries than `Limits::entries` (10⁵), the document does not open; this half checks only the xref
/// entry limit, not the OCMDs. As direct dictionaries in `/Properties` with a shared `/OCGs` — they
/// pass: `Ok`, the time is linear — 10⁵ OCMDs not longer than 15 × 10⁴. The linearity both for
/// objects and for direct dictionaries is given by the visibility memory by the `/OCGs` reference
/// (`ifpdf-content/src/memo.rs`, key `Membership`); the second half holds it.
#[test]
#[ignore]
fn ocmd_bomb_is_refused_before_work_or_linear() {
    let objects = shared_ocmds(100_000, 10_000, false);
    let t = Instant::now();
    let opened = ifpdf_model::Document::open(
        ifpdf_model::Bytes::from(objects),
        &ifpdf_model::Limits::default(),
    );
    let t_open = t.elapsed();
    match opened {
        Err(error) => assert_eq!(error.kind, ErrorKind::Limit, "{error:?}"),
        Ok(_) => panic!("10⁵ OCMDs as objects opened"),
    }
    let small = shared_ocmds(10_000, 10_000, true);
    let big = shared_ocmds(100_000, 10_000, true);
    let [t_small, t_big] = least([&|| render_page(&small).expect("10⁴ OCMD"), &|| {
        render_page(&big).expect("10⁵ OCMD")
    }]);
    eprintln!(
        "OCMD × OCG: 10⁵ × 10⁴ as objects — Limit in {t_open:?}; direct: 10⁴ — {t_small:?}, 10⁵ — {t_big:?}"
    );
    assert!(
        t_big.as_secs_f64() <= 15.0 * t_small.as_secs_f64(),
        "{t_big:?} > 15 × {t_small:?}"
    );
}
