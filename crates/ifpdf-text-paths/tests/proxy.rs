//! Step 0 of P1: the tolerance proxy, the plates of the source against the gs output
//! `-dNoOutputFonts` at 300 ppi by cases (b); P2 (item 5) by the cases (a) of P2 and the
//! patterns at 72 and 300 ppi. A measurement, not a check: run `cargo test -p ifpdf-text-paths
//! --test proxy -- --ignored --nocapture`.
mod support;

use support::{case, ink, open, try_edge};

/// Cases (b) of P1 and P2–P3 are 'ours — gs' pairs where gs and the standard agree (R10).
pub const PAIRS: [&str; 25] = [
    "fill",
    "fill-twice",
    "quote",
    "tj-kern",
    "rise-scale",
    "tm-rot",
    "ctm",
    "cid-h",
    "cid-v",
    "clip7",
    "clip4",
    "marked",
    "gs-in-bt",
    "form",
    "annot",
    "pattern",
    "t1",
    "t1-skew",
    "cff-2048",
    "cid-fdarray",
    "t3",
    "t3-stroke",
    "t3-d1color",
    "t3-d0big",
    "mixed",
];

#[test]
#[ignore]
fn source_against_gs_at_300_ppi() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    let mut worst = 0;
    for name in PAIRS {
        let c = case(name);
        let (far, count) = match try_edge(&src, c.first, &gs, c.first, 300) {
            Ok(v) => v,
            Err(e) => {
                println!("{name}\tрендер: {e}");
                continue;
            }
        };
        let far72 = try_edge(&src, c.first, &gs, c.first, 72).map_or(0, |v| v.0);
        let ink = ink(&src, c.first, 300);
        println!("{name}\tE={far}\tdiffering={count}\tpainted={ink}\tE72={far72}");
        worst = worst.max(far);
    }
    println!("largest E={worst}");
}

/// Cases (a) of P2 (with the patterns `pattern`, `pattern-cell`, `pattern-ctx`, `pattern-tr6`).
pub const P2: [&str; 16] = [
    "stroke-tz",
    "fillstroke",
    "clip7",
    "clip4",
    "clip5",
    "note2",
    "dash",
    "clip-spaces",
    "clip-mixed",
    "clip-cm",
    "clip-ctx",
    "pattern-tr6",
    "pattern",
    "pattern-cell",
    "pattern-ctx",
    "hidden-clip7",
];

/// P2, item 5: the 'source — gs output' proxy over all pages of a case, 72 and 300 ppi.
#[test]
#[ignore]
fn p2_source_against_gs() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    for name in P2 {
        let c = case(name);
        for p in c.first..c.first + c.pages {
            let at = |ppi| match try_edge(&src, p, &gs, p, ppi) {
                Ok((far, count)) => format!("{far}\t{count}"),
                Err(e) => format!("рендер: {e}\t-"),
            };
            println!(
                "{name}\tpage {}\tE72={}\tE300={}\tpainted={}",
                p - c.first + 1,
                at(72),
                at(300),
                ink(&src, p, 300)
            );
        }
    }
}

/// New cases of P3 (step 0.4).
pub const P3: [&str; 7] = [
    "t3-hidden",
    "t3-stencil",
    "t3-d1image",
    "t3-d1out",
    "t3-d0w",
    "t3-clip-mixed",
    "t3-space",
];

/// P3, step 0.5: the 'source — gs output' proxy over the new cases, 72 and 300 ppi; plates of
/// `ifpdf-render` of the source: the ink of the image of a non-mask `t3-d1image` outside `re f`
/// (page x 26–42, y 108–124 pt) and the draws of `t3-d1out` beyond the `d1` box (x 54–90, y 60–140
/// pt and y 104–140 pt): the sum of samples of all plates at 72 ppi.
#[test]
#[ignore]
fn p3_source_against_gs() {
    let src = open(&std::fs::read(support::fixture("cases.pdf")).unwrap());
    let gs = open(&std::fs::read(support::fixture("cases-gs.pdf")).unwrap());
    for name in P3 {
        let p = case(name).first;
        let at = |ppi| match try_edge(&src, p, &gs, p, ppi) {
            Ok((far, count)) => format!("{far}\t{count}"),
            Err(e) => format!("рендер: {e}\t-"),
        };
        println!(
            "{name}\tE72={}\tE300={}\tpainted={}",
            at(72),
            at(300),
            ink(&src, p, 300)
        );
    }
    // Sum of the samples of the plates in a rectangle of the page (pt, origin at the bottom), 72
    // ppi.
    let sum = |name: &str, x: [usize; 2], y: [usize; 2]| -> u64 {
        support::plates(&src, case(name).first, 72)
            .iter()
            .map(|(_, s, w, h)| {
                let mut t = 0u64;
                for row in h - y[1]..h - y[0] {
                    for col in x[0]..x[1] {
                        t += u64::from(s[row * w + col]);
                    }
                }
                t
            })
            .sum()
    };
    println!(
        "t3-d1image: an image outside re f — {}",
        sum("t3-d1image", [26, 42], [108, 124])
    );
    println!(
        "t3-d1out: beyond the d1 box — {} (x), {} (y)",
        sum("t3-d1out", [54, 90], [60, 140]),
        sum("t3-d1out", [10, 90], [104, 140])
    );
}
