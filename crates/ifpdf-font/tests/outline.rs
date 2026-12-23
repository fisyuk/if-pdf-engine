//! `Fonts::outline`: the outline — a FreeType load of the same gid at ppem = upem without hinting;
//! the matrix — the render's path; a substitution with fitting; an empty glyph.
mod common;

use std::sync::Arc;

use common::{Embed, FontSpec, first_font, fixture, open, pdf};
use ifpdf_font::{Fonts, Library, Limits, OutlineSegment, OutlineSource};
use ifpdf_freetype::{Face, LoadFlags, Segment};

const WIN: &str = "/Encoding /WinAnsiEncoding";

/// FreeType points (26.6 → units) of the face `bytes` for `gid` at ppem = upem without hinting: the
/// segment ends in order.
fn freetype_points(bytes: Vec<u8>, gid: u32) -> Vec<[f64; 2]> {
    let library = ifpdf_freetype::Library::new(&ifpdf_freetype::Limits::default()).unwrap();
    let mut face = Face::new(&library, Arc::from(bytes)).unwrap();
    let upem = i64::from(face.units_per_em());
    face.set_size(upem * 64, upem * 64, 72, 72).unwrap();
    face.load(
        gid,
        LoadFlags::NO_HINTING | LoadFlags::NO_AUTOHINT | LoadFlags::NO_BITMAP,
    )
    .unwrap();
    let at = |p: [i64; 2]| [p[0] as f64 / 64.0, p[1] as f64 / 64.0];
    face.outline()
        .unwrap()
        .iter()
        .map(|s| match *s {
            Segment::Move(p)
            | Segment::Line(p)
            | Segment::Conic(_, p)
            | Segment::Cubic(_, _, p) => at(p),
        })
        .collect()
}

/// The ends of the outline's segments (without `Close`).
fn ends(segments: &[OutlineSegment]) -> Vec<[f64; 2]> {
    segments
        .iter()
        .filter_map(|s| match *s {
            OutlineSegment::Move(p) | OutlineSegment::Line(p) | OutlineSegment::Cubic(_, _, p) => {
                Some(p)
            }
            OutlineSegment::Close => None,
        })
        .collect()
}

/// The outline, gid and matrix of code `code` of the first font of the page `spec`.
fn outline_of(spec: &FontSpec, show: &str, code: u32) -> (ifpdf_font::Outline, u32) {
    let bytes = pdf(
        spec,
        &format!("BT /F1 12 Tf 10 15 Td {show} Tj ET"),
        200,
        100,
    );
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let pick = fonts.pick_glyph(&font, code).unwrap();
    let outline = fonts.outline(&font, code).unwrap().unwrap();
    assert_eq!(outline.key.gid, pick.gid, "the glyph goes by the pick rule");
    (outline, pick.gid)
}

fn same_points(ours: &[[f64; 2]], theirs: &[[f64; 2]]) {
    assert_eq!(ours.len(), theirs.len());
    for (a, b) in ours.iter().zip(theirs) {
        assert!(
            (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9,
            "{a:?} {b:?}"
        );
    }
}

fn truetype() -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(Embed::new("FontFile2", "", fixture("pdfetest-sans.ttf"))),
    )
}

fn type1(file: &str) -> FontSpec {
    FontSpec::simple(
        "/Subtype /Type1 /BaseFont /PdfeTestT1",
        32,
        Some(Embed::new("FontFile", "", fixture(file))),
    )
}

#[test]
fn truetype_outline_is_unhinted_load_at_upem() {
    let (o, gid) = outline_of(&truetype(), "(A)", 0x41);
    same_points(
        &ends(&o.segments),
        &freetype_points(fixture("pdfetest-sans.ttf"), gid),
    );
    assert_eq!(o.matrix, [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0]);
    assert!(matches!(o.key.source, OutlineSource::Program(_)));
}

#[test]
fn type1_outline_is_unhinted_load_at_upem() {
    // The built-in encoding of t1.pfb: 65 → B.
    let (o, gid) = outline_of(&type1("t1.pfb"), "(A)", 0x41);
    same_points(&ends(&o.segments), &freetype_points(fixture("t1.pfb"), gid));
    assert_eq!(o.matrix, [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
}

#[test]
fn cff_2048_outline_and_matrix() {
    let spec = FontSpec::simple(
        "/Subtype /Type1 /BaseFont /PdfeTestCFF",
        32,
        Some(Embed::new(
            "FontFile3",
            "/Subtype /Type1C",
            fixture("type1c-2048.cff"),
        )),
    );
    let (o, gid) = outline_of(&spec, "(A)", 0x41);
    same_points(
        &ends(&o.segments),
        &freetype_points(fixture("type1c-2048.cff"), gid),
    );
    assert_eq!(o.matrix, [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0]);
}

#[test]
fn cid_fdarray_outline_and_matrix() {
    let spec = FontSpec::type0(
        "PdfeTestCid",
        "/Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>",
        Some(Embed::new(
            "FontFile3",
            "/Subtype /CIDFontType0C",
            fixture("cid-fdarray.cff"),
        )),
    );
    let (o, gid) = outline_of(&spec, "<002b>", 0x2b);
    same_points(
        &ends(&o.segments),
        &freetype_points(fixture("cid-fdarray.cff"), gid),
    );
    assert_eq!(o.matrix, [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
}

/// Rollback 21: the skewed FontMatrix of `t1-matrix.pfb` ([0.0005 0 0.0001 0.0005]) against 0.001
/// of `t1.pfb`; the `t1-matrix` charstrings — the same outlines twice as large (em 2000): in text
/// space (x, y) → (x + 0.2y, y).
#[test]
fn skewed_font_matrix_applies_once() {
    let text = |file: &str| {
        let (o, _) = outline_of(&type1(file), "(A)", 0x41);
        let m = o.matrix;
        ends(&o.segments)
            .into_iter()
            .map(|[x, y]| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]])
            .collect::<Vec<_>>()
    };
    let (plain, skew) = (text("t1.pfb"), text("t1-matrix.pfb"));
    assert_eq!(plain.len(), skew.len());
    for (p, s) in plain.iter().zip(&skew) {
        let want = [p[0] + 0.2 * p[1], p[1]];
        // Rounding of charstrings to whole units: ≤ ½ unit for each font — no more than 1.5·10⁻³
        // em; a double skew would shift x by 0.2y (~0.04 em).
        assert!(
            (want[0] - s[0]).abs() < 1.5e-3 && (want[1] - s[1]).abs() < 1.5e-3,
            "{want:?} {s:?}"
        );
    }
}

/// A non-embedded substitution with width fitting: the source is the file and `fit`, the matrix —
/// `Program::matrix` / upem.
#[test]
fn substitute_with_fit() {
    // Narrow /Widths: fitting k < 1.
    let widths = (32..=126).map(|_| "300").collect::<Vec<_>>().join(" ");
    let spec = FontSpec::simple(
        &format!(
            "/Subtype /TrueType /BaseFont /PdfeUnknownSans {WIN} /FirstChar 32 /LastChar 126 /Widths [{widths}]"
        ),
        32,
        None,
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (a) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let program = fonts.program(&font).unwrap();
    let k = program.fit.expect("fitting");
    let o = fonts.outline(&font, 0x61).unwrap().unwrap();
    assert_eq!(
        o.key.source,
        OutlineSource::Substitute {
            file: program.substitute.unwrap(),
            fit: Some(k.to_bits())
        }
    );
    assert!((o.matrix[0] - k / 2048.0).abs() < 1e-12 && o.matrix[0] == o.matrix[3]);
}

/// The fit factor r of a non-embedded `/Type1 /FooBar`, flags 32, substituted by flags.
/// `wf_zero` (a sum 0 in integer thousandths, not in single-precision em) fits at a tiny r > 0,
/// `wf_n100` (a negative sum) at r < 0, `wz_exact` (a sum of exactly 0.0) does not fit, and the
/// real of `wp_f32` counts as gs reads it: the same r, bit for bit, as its single-precision
/// integer.
#[test]
fn fit_factor_by_the_width_sum() {
    let fit = |first: usize, widths: &[&str]| {
        let spec = FontSpec::simple(
            &format!(
                "/Subtype /Type1 /BaseFont /FooBar /FirstChar {first} /LastChar {} /Widths [{}]",
                first + widths.len() - 1,
                widths.join(" ")
            ),
            32,
            None,
        );
        let bytes = pdf(&spec, "BT /F1 24 Tf 10 15 Td (a) Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        fonts.program(&font).unwrap().fit
    };
    let run = |w96| [vec![w96], vec!["400"; 26]].concat();
    let r = fit(96, &run("-10400")).expect("wf_zero fits");
    assert!(r > 0.0 && r < 1e-14, "wf_zero: {r}");
    let r = fit(96, &run("-10500")).expect("wf_n100 fits");
    assert!(r > -0.01 && r < 0.0, "wf_n100: {r}");
    let exact = [vec!["-400", "400"], vec!["0"; 25]].concat();
    assert_eq!(fit(96, &exact), None, "wz_exact");
    let real = fit(97, &["16777216.5", "500", "-16777216"]).expect("wp_f32 fits");
    let int = fit(97, &["16777216", "500", "-16777216"]).expect("its integer twin fits");
    assert_eq!(
        real.to_bits(),
        int.to_bits(),
        "wp_f32: {real} against {int}"
    );
}

/// A space — an empty glyph, `None`; a code outside the font — by the `pick` rule.
#[test]
fn empty_and_missing_glyphs() {
    let bytes = pdf(&truetype(), "BT /F1 12 Tf 10 15 Td ( ) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    assert!(fonts.outline(&font, 0x20).unwrap().is_none());
    // A code outside the font: the glyph is the one `pick` chose (or nothing, if it is not drawn).
    let pick = fonts.pick_glyph(&font, 0x01).unwrap();
    if let Some(o) = fonts.outline(&font, 0x01).unwrap() {
        assert!(pick.draw && o.key.gid == pick.gid);
    }
}
