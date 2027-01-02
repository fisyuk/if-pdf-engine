//! The gs position chain (R7), implicit `ET`/`BT` (R9, §11.2), a Type 3 glyph at an integer origin
//! (R10, §14), widths from the program through the sink (R7). The expectations are the numbers of
//! table §19 (the gs measurement) or the rule of the description, recalculated from the input.
//!
//!
mod common;

use std::sync::Arc;

use common::*;
use ifpdf_content::{
    Clip, Feature, Flow, Font, GlyphGs, Interpreter, Options, Outcome, Paint, PaintKind, Scope,
    Sink,
};

/// A snapshot of a visible glyph.
#[derive(Clone, Copy, Debug)]
struct G {
    code: u32,
    width: Option<f64>,
    exact: Option<[f64; 6]>,
    gs: Option<GlyphGs>,
}

#[derive(Default)]
struct Probe {
    glyphs: Vec<G>,
    /// The CTM of paths inside a Type 3 glyph: exact and gs.
    glyph_paths: Vec<([f64; 6], [f32; 6])>,
    /// The `Tr` mode of the glyph regions.
    renders: Vec<u8>,
    /// The clip nodes of paths outside glyphs: the text clip and its glyphs.
    clips: Vec<Option<usize>>,
    depth: usize,
    /// The answer of widths from the program and the number of questions.
    program: Option<f64>,
    asked: usize,
    /// The answer of `Sink::cid_matrix` (the M of a CIDFontType0 glyph) and `Sink::font_matrix`.
    cid: Option<[f32; 4]>,
    font_matrix: Option<[f32; 2]>,
}

impl Sink for Probe {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        match &paint.kind {
            PaintKind::Text { glyphs, .. } if paint.visible => {
                self.glyphs.extend(glyphs.iter().map(|g| G {
                    code: g.code,
                    width: g.width,
                    exact: g.matrix.map(|m| m.exact),
                    gs: g.gs,
                }));
            }
            PaintKind::Path { .. } if self.depth > 0 => {
                self.glyph_paths
                    .push((paint.state.ctm.exact, paint.state.ctm.gs));
            }
            PaintKind::Path { .. } => self.clips.push(match &*paint.state.clip {
                Clip::Text { glyphs, .. } => Some(glyphs.len()),
                _ => None,
            }),
            _ => {}
        }
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        if let Scope::Glyph { render, .. } = scope {
            self.depth += 1;
            self.renders.push(*render);
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if let Scope::Glyph { .. } = scope {
            self.depth -= 1;
        }
    }

    fn width(&mut self, _font: &Arc<Font>, _code: u32, _hidden: bool) -> Option<f64> {
        self.asked += 1;
        self.program
    }

    fn cid_matrix(&mut self, _font: &Arc<Font>, _code: u32) -> Option<[f32; 4]> {
        self.cid
    }

    fn font_matrix(&mut self, _font: &Arc<Font>) -> Option<[f32; 2]> {
        self.font_matrix
    }
}

/// A sink with the answers of the program matrices: `cid` is the M of a CIDFontType0 glyph,
/// `font_matrix` is FontMatrix·(1, 0) of Type 1 or CFF.
fn probe_matrices(bytes: &[u8], cid: Option<[f32; 4]>, font_matrix: Option<[f32; 2]>) -> Probe {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Probe {
        cid,
        font_matrix,
        ..Probe::default()
    };
    interpreter.run(&page, &mut sink).unwrap();
    sink
}

/// The origin steps in x in 24.8 between neighbouring glyphs.
fn steps(probe: &Probe) -> Vec<i64> {
    probe
        .glyphs
        .windows(2)
        .map(|w| w[1].gs.unwrap().origin[0] - w[0].gs.unwrap().origin[0])
        .collect()
}

/// The `/W` width of CIDFontType0 goes back through N = M⁻¹ in `f32` and forward by the symbol
/// matrix M × S. A description example: W 275 at S.xx = 25 (`Tf` 1, Tm 25) and M = [0.001 …] is
/// 1759/256 px (N.xx = 999.99994 < 1000), the CIDFontType2 path (W/1000 through S) is 1760. An M
/// with a slant (xy ≠ 0) returns the same width in x (M⁻¹·M) to within one 24.8 unit, there is no
/// vertical component. `Tc` is a separate vector: + trunc(Tc/fs·25·256).
///
#[test]
fn cid_width_through_font_matrix() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [79 [275]]>>]>>>>>>";
    let page = |content: &[u8]| Page::new(content, font).bytes();
    let line = page(b"BT /F 1 Tf 25 0 0 25 10 10 Tm <004F004F004F> Tj ET");
    let m = [0.001f32, 0.0, 0.0, 0.001];
    assert_eq!(steps(&probe_matrices(&line, Some(m), None)), [1759, 1759]);
    assert_eq!(steps(&probe_matrices(&line, None, None)), [1760, 1760]);
    let slanted = probe_matrices(&line, Some([0.001, 0.0003, 0.0, 0.001]), None);
    for step in steps(&slanted) {
        assert!((step - 1760).abs() <= 1, "{step}");
    }
    let [a, b] = [slanted.glyphs[0], slanted.glyphs[1]].map(|g| g.gs.unwrap().origin[1]);
    assert!((a - b).abs() <= 1, "{a} {b}");
    let spaced = page(b"BT /F 1 Tf 0.01 Tc 25 0 0 25 10 10 Tm <004F004F> Tj ET");
    let tc = (f64::from(0.01f32) / 1.0 * 25.0 * 256.0).trunc() as i64;
    assert_eq!(steps(&probe_matrices(&spaced, Some(m), None)), [1759 + tc]);
}

fn probe_with(bytes: &[u8], options: Options, program: Option<f64>) -> (Outcome, Probe) {
    probe_in(bytes, options, program, false)
}

fn probe_in(
    bytes: &[u8],
    options: Options,
    program: Option<f64>,
    gs_mode: bool,
) -> (Outcome, Probe) {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, options).unwrap().value;
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Probe {
        program,
        ..Probe::default()
    };
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    (outcome, sink)
}

/// A simple TrueType without a program with `/Widths` (A 556, B 667, space 278).
const SIMPLE: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 32 /LastChar 66 /Widths [278 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 556 667] /FontDescriptor 30 0 R>>>>>>";
const DESCRIPTOR: &[u8] = b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80>>";

fn simple(content: &[u8], height: u32) -> Vec<u8> {
    Page::new(content, SIMPLE)
        .obj(30, DESCRIPTOR)
        .size(height)
        .bytes()
}

/// The integer origin pixel (§3): (c + 128) >> 8.
fn pixel(origin: [i64; 2]) -> [i64; 2] {
    origin.map(|c| (c + 128) >> 8)
}

/// §3, rows 18–34 of table §19 (a gs measurement, 72 ppi, a 120 pt page): the integer origin of the
/// first glyph of the string.
#[test]
fn origin_rounding_rows_18_34() {
    let device = Options {
        device: [1.0, 0.0, 0.0, -1.0, 0.0, 120.0],
        ..Options::default()
    };
    // (a row of §19, Td x, Td y, the expected x, the device row)
    let rows: [(u32, &str, &str, i64, i64); 17] = [
        (18, "10", "50", 10, 70),
        (19, "10.4375", "50", 10, 70),
        (20, "10.5", "50", 11, 70),
        (21, "11.4375", "50", 11, 70),
        (22, "11.5", "50", 12, 70),
        (23, "10", "50.5", 10, 70),
        (24, "10", "50.625", 10, 69),
        (25, "10", "51.5", 10, 69),
        (26, "10", "51.625", 10, 68),
        (27, "10.5", "50", 11, 70),
        (28, "10.49609375", "50", 10, 70),
        (29, "10.50390625", "50", 11, 70),
        (30, "10.498046875", "50", 11, 70),
        (31, "10.501953125", "50", 11, 70),
        (32, "10", "50.5", 10, 70),
        (33, "10", "50.49609375", 10, 70),
        (34, "10", "50.50390625", 10, 69),
    ];
    for (row, x, y, px, py) in rows {
        let content = format!("BT /F 12 Tf {x} {y} Td (A) Tj ET");
        let (_, probe) = probe_with(&simple(content.as_bytes(), 120), device, None);
        let gs = probe.glyphs[0].gs.expect("the position is known");
        assert_eq!(pixel(gs.origin), [px, py], "row {row}");
    }
}

/// The shift of the gs chain by §10.2 from the show matrix M of the string: the `/Widths` width in
/// `f32`, `Tc`/fs and `Tw`/fs (only for code 32) in `f32`, conversion to 24.8 by terms with
/// truncation; the `TJ` numbers in `f64` without truncation. Example e18: 300 ppi, `Tz` 87.5.
#[test]
fn advance_in_fixed_point() {
    let device = Options {
        device: [300.0 / 72.0, 0.0, 0.0, -300.0 / 72.0, 0.0, 500.0],
        ..Options::default()
    };
    let content = b"BT /F 11 Tf 87.5 Tz 0.37 Tc 1.3 Tw 13.3 41.7 Td [(AB A) -123.5 (BA)] TJ ET";
    let (_, probe) = probe_with(&simple(content, 120), device, None);
    let g = &probe.glyphs;
    assert_eq!(g.len(), 6);
    let m = g[0].gs.unwrap().matrix;
    let (fs, tc, tw) = (11.0f32, 0.37f32, 1.3f32);
    let w = |code: u32| -> f32 {
        let raw: f64 = match code {
            65 => 556.0,
            66 => 667.0,
            _ => 278.0,
        };
        let mut w = (raw * 0.001) as f32 + tc / fs;
        if code == 32 {
            w += tw / fs;
        }
        w
    };
    let t = |v: f64| (v * 256.0).trunc() as i64;
    let mut point = [f64::from(m[4]), f64::from(m[5])];
    for (index, glyph) in g.iter().enumerate() {
        if index == 4 {
            let shift = 123.5 / 1000.0;
            point[0] += shift * f64::from(m[0]);
            point[1] += shift * f64::from(m[1]);
        }
        let origin = point.map(|v| (v * 256.0 + 0.5).floor() as i64);
        assert_eq!(glyph.gs.unwrap().origin, origin, "glyph {index}");
        let wd = f64::from(w(glyph.code));
        point[0] += t(wd * f64::from(m[0])) as f64 / 256.0;
        point[1] += t(wd * f64::from(m[1])) as f64 / 256.0;
    }
}

/// §10.2 item 6: after the string the current point returns to Tm with Tm.tx rounded to `f32`. At
/// Tm.tx = 2¹⁷ the `f32` step is 1/64: the origin of the second string is taken from the rounded
/// Tm, not from the end point of the first.
#[test]
fn return_through_tm_in_f32() {
    let content = b"BT /F 12 Tf 1 0 0 1 131072 50 Tm (B) Tj (B) Tj ET";
    let (_, probe) = probe_with(&simple(content, 120), Options::default(), None);
    let first = probe.glyphs[0].gs.unwrap();
    let m = first.matrix.map(f64::from);
    let w = f64::from((667.0f64 * 0.001) as f32);
    let end = m[4] + ((w * m[0]) * 256.0).trunc() / 256.0;
    // In Trm: (end − M.tx)/M.xx; as a vector through [fs 0 0 fs] × Tm (Tm.a = 1): × 12.
    let u = (end - m[4]) / m[0];
    let tx = (131_072.0f64 + u * 12.0) as f32;
    let second = probe.glyphs[1].gs.unwrap();
    assert_eq!(second.matrix[4], tx);
    assert_eq!(
        second.origin[0],
        (f64::from(tx) * 256.0 + 0.5).floor() as i64
    );
    assert_ne!(
        second.origin[0],
        (end * 256.0 + 0.5).floor() as i64,
        "the example distinguishes a return through f32"
    );
}

/// §11.2, Z2: a `Tr` 7 → 0 change inside `BT` is an implicit `ET` (the clip from 'A' takes effect)
/// and an implicit `BT` (Tm and Tlm are identity: 'B' is at the coordinate origin) in both chains.
#[test]
fn clip_to_fill_mode_closes_text_object() {
    let content = b"BT /F 12 Tf 30 40 Td 7 Tr (A) Tj 0 Tr (B) Tj ET 0 0 10 10 re f";
    let (outcome, probe) = probe_with(&simple(content, 120), Options::default(), None);
    let b = probe.glyphs.iter().find(|g| g.code == 66).unwrap();
    let exact = b.exact.unwrap();
    assert_eq!([exact[4], exact[5]], [0.0, 0.0]);
    assert_eq!(b.gs.unwrap().origin, [0, 0]);
    assert_eq!(
        probe.clips,
        vec![Some(1)],
        "a clip from the single glyph 'A'"
    );
    assert!(
        outcome
            .repairs
            .iter()
            .any(|w| w.text.contains("Tr from a clipping mode"))
    );
}

const T3: &[u8] = b"<</Font <</F <</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 31 0 R>> /Encoding <</Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000]>>>>>>";

/// §3, §14: a Type 3 glyph is at an origin rounded to a whole pixel in the gs chain; the exact
/// chain is without rounding. The `Tr` mode is in the glyph region; the glyph does not go into the
/// clip.
#[test]
fn type3_glyph_at_integral_origin() {
    let page = |content: &[u8]| {
        Page::new(content, T3)
            .obj(
                31,
                &stream(b"", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"),
            )
            .bytes()
    };
    let (_, probe) = probe_with(
        &page(b"BT /F 20 Tf 10.3 10.6 Td (A) Tj 7 Tr (A) Tj ET 0 0 1 1 re f"),
        Options::default(),
        None,
    );
    let (exact, gs) = probe.glyph_paths[0];
    assert_eq!([exact[4], exact[5]], [10.3, 10.6]);
    assert_eq!([gs[4], gs[5]], [10.0, 11.0]);
    //
    //
    let scale = (f64::from(0.001f32) * 20.0) as f32;
    assert_eq!([gs[0], gs[3]], [scale, scale]);
    assert_eq!(probe.renders, vec![0, 7]);
    // A Type 3 glyph does not go into the clip; there is no clip without glyphs (ISO 32000-1
    // §9.3.6).
    assert_eq!(
        probe.clips,
        vec![None],
        "a Type 3 glyph does not go into the clip"
    );
}

/// R7: the widths from the program are the sink's answer; the decision is shared by both chains; a
/// hidden show is asked by the sink too: it shifts the position (ISO 32000-1 §8.11.3.1). Without an
/// answer the positions are unknown in both chains.
#[test]
fn program_widths_from_sink() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Properties <</oc 20 0 R>>>>";
    let bytes = Page::new(
        b"BT /F 10 Tf 10 10 Td (AB) Tj /OC /oc BDC (A) Tj EMC ET",
        font,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let (outcome, probe) = probe_with(&bytes, Options::default(), Some(500.0));
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));
    assert_eq!(probe.asked, 3, "and a hidden glyph");
    let [a, b] = [probe.glyphs[0], probe.glyphs[1]];
    assert_eq!(a.width, Some(0.5));
    assert_eq!(b.exact.unwrap()[4] - a.exact.unwrap()[4], 5.0);
    assert_eq!(b.gs.unwrap().origin[0] - a.gs.unwrap().origin[0], 5 * 256);
    let (_, none) = probe_with(&bytes, Options::default(), None);
    assert!(none.glyphs[1].exact.is_none() && none.glyphs[1].gs.is_none());
}

/// A hidden glyph has no width: the position does not shift, as gs does, with `pdf.gs_reading`; the
/// positions are not lost. A visible 'B' after a hidden 'A' stands where it does on a page without
/// the hidden show; with the sink's answer it is shifted by the width.
///
#[test]
fn hidden_glyph_without_width_keeps_position() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Properties <</oc 20 0 R>>>>";
    let hidden = Page::new(
        b"BT /F 10 Tf 10 10 Td /OC /oc BDC (A) Tj EMC (B) Tj ET",
        font,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let plain = Page::new(b"BT /F 10 Tf 10 10 Td (B) Tj ET", font).bytes();
    let (outcome, probe) = probe_with(&hidden, Options::default(), None);
    let (_, alone) = probe_with(&plain, Options::default(), None);
    let [b, alone] = [probe.glyphs[0], alone.glyphs[0]];
    assert_eq!((b.code, alone.code), (66, 66));
    assert!(b.exact.is_some() && b.gs.is_some(), "the position is known");
    assert_eq!((b.exact, b.gs), (alone.exact, alone.gs));
    let reading = |o: &Outcome| {
        o.warnings
            .iter()
            .any(|w| w.code == "pdf.gs_reading" && w.text.contains("width of a hidden glyph"))
    };
    assert!(reading(&outcome), "{:?}", outcome.warnings);
    let (known, shifted) = probe_with(&hidden, Options::default(), Some(500.0));
    assert!(!reading(&known));
    let moved = shifted.glyphs[0].exact.unwrap()[4] - alone.exact.unwrap()[4];
    assert_eq!(moved, 5.0);
}

/// §10.4: the origin of a WMode 1 glyph: the truncated terms (−vx/1000, −vy/1000) × Trm×CTM are
/// added to the point rounded to 24.8; v = (w0/2, `/DW2`[0]).
#[test]
fn vertical_origin_shift() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-V /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /W [1 [600]] /DW2 [700 -1100]>>]>>>>>>";
    let bytes = Page::new(
        b"BT /F 13.3 Tf 0.5 0.866 -0.866 0.5 50.3 60.7 Tm <00010001> Tj ET",
        font,
    )
    .bytes();
    let (_, probe) = probe_with(&bytes, Options::default(), None);
    let g = probe.glyphs[0].gs.unwrap();
    let m = g.matrix.map(f64::from);
    let t = |v: f64| (v * 256.0).trunc() as i64;
    let (vx, vy) = (300.0f64 / 1000.0, 700.0f64 / 1000.0);
    let start = [m[4], m[5]].map(|v| (v * 256.0 + 0.5).floor() as i64);
    let expected = [
        start[0] + t(-vx * m[0]) + t(-vy * m[2]),
        start[1] + t(-vx * m[1]) + t(-vy * m[3]),
    ];
    assert_eq!(g.origin, expected);
    // The shift: (0, w1y/1000) by terms.
    let next = probe.glyphs[1].gs.unwrap();
    let w = f64::from((-1100.0f64 / 1000.0) as f32);
    assert_eq!(
        next.origin,
        [expected[0] + t(w * m[2]), expected[1] + t(w * m[3])]
    );
}

/// A Type 3 glyph moves by W·a along x, 0 at a = 0: only the horizontal component of the width
/// through `/FontMatrix` is used (ISO 32000-2 Table 110, `Widths`). Both chains give it, gs an
/// integer origin in 24.8, the exact one Tm; `Glyph::width` is the same number, and the second
/// glyph tells the difference from gs where the matrix turns or mirrors. In gs mode the shift is
/// sign(W)·|FontMatrix·(W, 0)|, silent: gs at 72 ppi, 40 pt, 'AA' puts the second glyph at (+40, 0)
/// pixels at W = 1000 and at (−40, 0) at W = −1000 for all four matrices. A lone glyph moves
/// nothing that is seen: no record.
#[test]
fn type3_advance_along_x() {
    let device = Options {
        device: [1.0, 0.0, 0.0, -1.0, 0.0, 200.0],
        ..Options::default()
    };
    let page = |matrix: &str, width: i64, show: &str| {
        let font = format!(
            "<</Font <</F <</Type /Font /Subtype /Type3 /FontBBox [-1000 -1000 1000 1000] \
                 /FontMatrix [{matrix}] /CharProcs <</g 31 0 R>> /Encoding <</Differences \
                 [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [{width}]>>>>>>"
        );
        Page::new(
            format!("BT /F 40 Tf 150 100 Td {show} Tj ET").as_bytes(),
            font.as_bytes(),
        )
        .obj(31, &stream(b"", b"1000 0 d0 0 0 100 100 re f"))
        .size(200)
        .bytes()
    };
    let notes = |outcome: &Outcome| {
        let told = |w: &&ifpdf_model::Warning| {
            matches!(w.code, ifpdf_content::BY_STANDARD | "pdf.gs_reading")
        };
        let told = outcome.warnings.iter().filter(told);
        told.map(|w| w.text.contains("horizontal component of its width"))
            .collect::<Vec<_>>()
    };
    for (matrix, a, turned) in [
        ("0.001 0 0 0.001 0 0", 0.001, false),
        ("-0.001 0 0 0.001 0 0", -0.001, true),
        ("0 0.001 -0.001 0 0 0", 0.0, true),
        ("0.0008 0.0006 -0.0006 0.0008 0 0", 0.0008, true),
    ] {
        for width in [1000i64, -1000] {
            for gs_mode in [false, true] {
                let what = format!("{matrix} {width} gs mode {gs_mode}");
                let bytes = page(matrix, width, "(AA)");
                let (outcome, probe) = probe_in(&bytes, device, None, gs_mode);
                let [first, second] = [probe.glyphs[0], probe.glyphs[1]];
                let w = match gs_mode {
                    true => width.signum() as f64,
                    false => width as f64 * a,
                };
                let (a, b) = (first.gs.unwrap().origin, second.gs.unwrap().origin);
                assert_eq!(
                    [pixel(b)[0] - pixel(a)[0], pixel(b)[1] - pixel(a)[1]],
                    [(40.0 * w).round() as i64, 0],
                    "{what}"
                );
                let (a, b) = (first.exact.unwrap(), second.exact.unwrap());
                let off = [b[4] - a[4] - 40.0 * w, b[5] - a[5]];
                assert!(off.iter().all(|d| d.abs() < 1e-9), "{what}: {off:?}");
                let given = first.width.unwrap();
                assert!(
                    (given - w).abs() < 1e-9 && (w != 0.0 || given.is_sign_positive()),
                    "{what}: {given}"
                );
                let expected = if turned && !gs_mode {
                    vec![true]
                } else {
                    vec![]
                };
                assert_eq!(notes(&outcome), expected, "{what}");
            }
        }
    }
    let (outcome, _) = probe_with(&page("-0.001 0 0 0.001 0 0", 1000, "(A)"), device, None);
    assert!(notes(&outcome).is_empty(), "a lone glyph");
}

/// The position departed from gs on two points of the standard: a hidden show (§8.11.3.1) and a
/// show in mode 3 (§9.4.4): a visible glyph after them gives both `pdf.by_standard` records, not
/// the last one; each once per page.
#[test]
fn moved_reports_every_clause() {
    let resources = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 32 /LastChar 66 /Widths [278 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 556 667] /FontDescriptor 30 0 R>>>> /Properties <</oc 20 0 R>>>>";
    let page = Page::new(
        b"BT /F 10 Tf 10 10 Td /OC /oc BDC (A) Tj EMC 3 Tr (A) Tj 0 Tr (B) Tj (B) Tj ET \
          BT /F 10 Tf 10 30 Td 3 Tr (A) Tj 0 Tr (B) Tj ET",
        resources,
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .obj(30, DESCRIPTOR)
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let (outcome, _) = probe_with(&page, Options::default(), None);
    let count = |clause: &str| {
        outcome
            .warnings
            .iter()
            .filter(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains(clause))
            .count()
    };
    assert_eq!(
        (count("§8.11.3.1"), count("§9.4.4")),
        (1, 1),
        "{:?}",
        outcome.warnings
    );
}

/// Type 3 text in mode 7 is hidden by ISO 32000-2 9.3.6 and gs, which draws it, advances the same
/// way: the show gives its own clause, not that of mode 3 (§9.4.4), and tells no earlier shift; the
/// width of a code outside `/FirstChar`…`/LastChar` (Table 112) stays a shift the next visible
/// glyph tells.
#[test]
fn type3_in_mode_7_reports_its_clause() {
    let resources = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 32 /LastChar 66 /Widths [278 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 556 667] /FontDescriptor 30 0 R>> /T <</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</a 21 0 R>> /Encoding <</Type /Encoding /Differences [65 /a /a]>> /FirstChar 65 /LastChar 65 /Widths [1000] /FontDescriptor 31 0 R /Resources <<>>>>>>>>";
    let (mode, shift, width) = ("9.3.6", "§9.4.4", "Table 112");
    for (content, want) in [
        ("/T 10 Tf 7 Tr (A) Tj /F 10 Tf (B) Tj", vec![mode]),
        ("/T 10 Tf 7 Tr (B) Tj /F 10 Tf (B) Tj", vec![mode, width]),
        ("/F 10 Tf 3 Tr (A) Tj /T 10 Tf 7 Tr (A) Tj", vec![mode]),
    ] {
        let page = Page::new(format!("BT 10 10 Td {content} ET").as_bytes(), resources)
            .obj(
                21,
                b"<</Length 32>>\nstream\n1000 0 d0 100 100 600 600 re f  \nendstream",
            )
            .obj(30, DESCRIPTOR)
            .obj(
                31,
                b"<</Type /FontDescriptor /FontName /T /Flags 4 /MissingWidth 500>>",
            )
            .bytes();
        let (outcome, _) = probe_with(&page, Options::default(), None);
        let told: Vec<&str> = [mode, shift, width]
            .into_iter()
            .filter(|clause| {
                (outcome.warnings.iter())
                    .any(|w| w.code == ifpdf_content::BY_STANDARD && w.text.contains(clause))
            })
            .collect();
        assert_eq!(told, want, "{content}: {:?}", outcome.warnings);
    }
}

/// The `/Widths` width of Type 1 and CFF is the vector length w₀·FontMatrix·(1, 0), w₀ = f32(W·k),
/// k = 0.001/|FontMatrix·(1, 0)|: both components enter the length. A slanted FontMatrix (xy ≠ 0)
/// gives the same step as an upright one, W/1000·fs (ISO 32000-1 Table 111: 1000 units are 1 text
/// unit); with xx alone the step would be shorter by √2. W 500, `Tf` 10: 5 pt = 1280/256 ± 1.
///
#[test]
fn slanted_font_matrix_width() {
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>>>>";
    let bytes = Page::new(b"BT /F 10 Tf 10 10 Td (AAA) Tj ET", font)
        .obj(30, DESCRIPTOR)
        .bytes();
    let straight = steps(&probe_matrices(&bytes, None, Some([0.001, 0.0])));
    let slanted = steps(&probe_matrices(&bytes, None, Some([0.001, 0.001])));
    assert_eq!(straight, [1280, 1280]);
    for step in slanted {
        assert!((step - 1280).abs() <= 1, "{step}");
    }
    // The second case: the rollback 'xx in both k and the length' (k = 0.001/xx, length |w₀·xx|)
    // cancels xx: the step is changed only by rounding. W 400, `Tf` 10: W/1000·fs = 4 pt = 1024/256
    // exactly; by §26.1 it is 1024, with xx alone 1023 (a search by the formulas, scratchpad).
    //
    let font = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [400] /FontDescriptor 30 0 R>>>>>>";
    let bytes = Page::new(b"BT /F 10 Tf 10 10 Td (AAA) Tj ET", font)
        .obj(30, DESCRIPTOR)
        .bytes();
    let (a, b) = (f64::from(0.001f32), f64::from(0.001f32));
    // The step by the width length: trunc(f32(length)·S·256), S = 10.
    let step = |length: f64| (f64::from(length as f32) * 10.0 * 256.0).trunc() as i64;
    let w0 = f64::from((400.0 * (0.001 / a.hypot(b))) as f32);
    let rule = step(((w0 * a).powi(2) + (w0 * b).powi(2)).sqrt());
    let w0_xx = f64::from((400.0 * (0.001 / a)) as f32);
    let only_xx = step(w0_xx * a);
    assert_eq!(rule, 400 * 10 * 256 / 1000);
    assert_ne!(rule, only_xx, "the input distinguishes");
    assert_eq!(
        steps(&probe_matrices(&bytes, None, Some([0.001, 0.001]))),
        [rule, rule]
    );
}

/// `Tc`/fs is a division in `f64` of the stored `f32`, the sum with the width goes to `f32` (not an
/// `f32` division). An input where they differ by one 24.8 unit (a search by the formula): W 556,
/// `Tf` 1.5, `Tc` 0.376, Tm 100: the step trunc(f32(f32(0.556) + Tc/fs)·S·256) with S =
/// f32(1.5·100); with an `f32` division it is one unit less.
///
#[test]
fn char_spacing_divides_in_f64() {
    let bytes = simple(
        b"BT /F 1.5 Tf 0.376 Tc 100 0 0 100 10 10 Tm (AA) Tj ET",
        200,
    );
    let (_, probe) = probe_with(&bytes, Options::default(), None);
    let (fs, tc) = (f64::from(1.5f32), f64::from(0.376f32));
    let w = f64::from((f64::from(0.556f32) + tc / fs) as f32);
    let s = f64::from((fs * 100.0) as f32);
    let want = (w * s * 256.0).trunc() as i64;
    let f32_div = f64::from((f64::from(0.556f32) + f64::from((tc / fs) as f32)) as f32);
    assert_ne!(
        want,
        (f32_div * s * 256.0).trunc() as i64,
        "the input distinguishes"
    );
    assert_eq!(steps(&probe), [want]);
}
