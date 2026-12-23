//! Heavy synthetic pages A8: 10,000 polygons, 10,000 fills with curves, 1,000 paths under a clip on
//! A4.
//!
#![allow(dead_code)]

use crate::common::{Lcg, Pdf, fmt};

pub const A4: &str = "0 0 595.28 841.89";

fn point(rng: &mut Lcg) -> String {
    format!(
        "{} {}",
        rng.decimal(-20.0, 615.0),
        rng.decimal(-20.0, 860.0)
    )
}

fn color(rng: &mut Lcg) -> String {
    let c = |rng: &mut Lcg| fmt((rng.unit() * 1000.0).round() / 1000.0);
    if rng.below(3) == 0 {
        format!("{} g ", c(rng))
    } else {
        format!("{} {} {} {} k ", c(rng), c(rng), c(rng), c(rng))
    }
}

/// 10,000 polygon fills of 3–8 vertices.
pub fn polygons() -> String {
    let mut rng = Lcg(0x5114_a801);
    let mut s = String::new();
    for _ in 0..10_000 {
        s.push_str(&color(&mut rng));
        let n = 3 + rng.below(6);
        for i in 0..n {
            s.push_str(&point(&mut rng));
            s.push_str(if i == 0 { " m " } else { " l " });
        }
        s.push_str(if rng.below(2) == 0 { "f\n" } else { "f*\n" });
    }
    s
}

/// 10,000 fills with curves: 2–4 curves per path.
pub fn curves() -> String {
    let mut rng = Lcg(0x5114_a802);
    let mut s = String::new();
    for _ in 0..10_000 {
        s.push_str(&color(&mut rng));
        s.push_str(&point(&mut rng));
        s.push_str(" m ");
        for _ in 0..2 + rng.below(3) {
            for _ in 0..3 {
                s.push_str(&point(&mut rng));
                s.push(' ');
            }
            s.push_str("c ");
        }
        s.push_str("h f\n");
    }
    s
}

/// 1,000 paths under a clip: the clip is a rectangle or a polygon, the fill — a polygon with a
/// curve.
pub fn clipped() -> String {
    let mut rng = Lcg(0x5114_a803);
    let mut s = String::new();
    for _ in 0..1_000 {
        s.push_str("q ");
        if rng.below(2) == 0 {
            s.push_str(&format!(
                "{} {} {} re W n ",
                point(&mut rng),
                rng.decimal(20.0, 400.0),
                rng.decimal(20.0, 400.0)
            ));
        } else {
            for i in 0..5 {
                s.push_str(&point(&mut rng));
                s.push_str(if i == 0 { " m " } else { " l " });
            }
            s.push_str(if rng.below(2) == 0 { "W n " } else { "W* n " });
        }
        s.push_str(&color(&mut rng));
        s.push_str(&point(&mut rng));
        s.push_str(" m ");
        for _ in 0..4 {
            s.push_str(&point(&mut rng));
            s.push_str(" l ");
        }
        for _ in 0..3 {
            s.push_str(&point(&mut rng));
            s.push(' ');
        }
        s.push_str("c h f Q\n");
    }
    s
}

/// Three pages in the order of A8: the name and the PDF bytes.
pub fn pages() -> [(&'static str, Vec<u8>); 3] {
    [
        ("многоугольники", Pdf::new(A4, &polygons()).bytes()),
        ("кривые", Pdf::new(A4, &curves()).bytes()),
        ("обтравка", Pdf::new(A4, &clipped()).bytes()),
    ]
}
