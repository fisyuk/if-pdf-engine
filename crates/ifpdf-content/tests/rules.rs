//! A2: the execution rules beyond the table rows: the F1 matrices, the path object, `/OP`, extra
//! operands, widths and `Trm`, hidden text, span, glyph batches, repeat skipping in `inks`. The
//! expectations are derived from the input (the standard, a calculation), not taken from the
//! output.
mod common;

use common::*;
use ifpdf_content::cmap::CMapFaultKind;
use ifpdf_content::{
    Clip, Feature, Flow, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Pos, Scope,
    Segment, Sink, Span, StreamRef,
};
use ifpdf_model::ObjId;

/// A snapshot of a drawing event.
#[derive(Clone, Debug)]
struct Shot {
    kind: &'static str,
    visible: bool,
    segments: Vec<Segment>,
    exact: [f64; 6],
    gs: [f32; 6],
    fill: Vec<f64>,
    fill_set_by: Option<Span>,
    overprint: (bool, bool),
    page_clip: bool,
    glyphs: Vec<(u32, Option<f64>, Option<[f64; 6]>)>,
    spans: Vec<Span>,
}

#[derive(Default)]
struct Grab {
    shots: Vec<Shot>,
    operators: Vec<(Vec<u8>, Span)>,
    depth: usize,
    /// The refusal by CMap of the font of the last paint.
    fault: Option<CMapFaultKind>,
}

impl Sink for Grab {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.operators.push((op.name.to_vec(), op.span));
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let font = state.text.font.as_ref();
        self.fault = font.and_then(|font| font.cmap_fault().map(|fault| fault.kind));
        let (kind, segments, glyphs) = match &paint.kind {
            PaintKind::Path { path, .. } => ("path", path.segments.clone(), Vec::new()),
            PaintKind::Text { glyphs, .. } => (
                "text",
                Vec::new(),
                glyphs
                    .iter()
                    .map(|glyph| (glyph.code, glyph.width, glyph.matrix.map(|m| m.exact)))
                    .collect(),
            ),
            PaintKind::Image(_) => ("image", Vec::new(), Vec::new()),
            PaintKind::Shading { .. } => ("shading", Vec::new(), Vec::new()),
        };
        self.shots.push(Shot {
            kind,
            visible: paint.visible,
            segments,
            exact: state.ctm.exact,
            gs: state.ctm.gs,
            fill: state.fill.components.to_vec(),
            fill_set_by: state.fill.set_by,
            overprint: (state.overprint.fill, state.overprint.stroke),
            page_clip: matches!(&*state.clip, Clip::Page),
            glyphs,
            spans: paint.spans.to_vec(),
        });
        Flow::Continue
    }

    fn enter(&mut self, _scope: &Scope<'_>) -> Flow {
        self.depth += 1;
        Flow::Continue
    }

    fn leave(&mut self, _scope: &Scope<'_>) {
        self.depth -= 1;
    }
}

fn grab_with(bytes: &[u8], options: Options) -> (Outcome, Grab) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Grab::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    assert_eq!(sink.depth, 0);
    (outcome, sink)
}

fn grab(bytes: &[u8]) -> (Outcome, Grab) {
    grab_with(bytes, Options::default())
}

fn paths(grab: &Grab) -> Vec<&Shot> {
    grab.shots
        .iter()
        .filter(|shot| shot.kind == "path")
        .collect()
}

// ---- F1: a pair of matrices ----

/// `cm` 3,000 times with a shift of 1/3: the gs f32 chain lags behind the exact sum, a direct shift
/// of 1,000 equals 1,000 in both (brief S1-12, F1).
#[test]
fn f1_gs_chain_drifts_exact_does_not() {
    let mut content = "1 0 0 1 0.3333333333333333 0 cm\n".repeat(3000);
    content.push_str("0 0 1 1 re f");
    let (_, sink) = grab(&Page::new(content.as_bytes(), b"<<>>").bytes());
    let shot = paths(&sink)[0];
    assert!(shot.gs[4] < 1000.0, "gs e = {}", shot.gs[4]);
    assert!(
        shot.exact[4] >= 1000.0 - 1e-9,
        "exact e = {}",
        shot.exact[4]
    );
    let (_, direct) = grab(&Page::new(b"1 0 0 1 1000 0 cm 0 0 1 1 re f", b"<<>>").bytes());
    let shot = paths(&direct)[0];
    assert_eq!(shot.gs[4], 1000.0);
    assert_eq!(shot.exact[4], 1000.0);
}

/// `Options::device` 600 ppi and a shift of 0.1 10,000 times: gs has `e` in [8333, 8334).
#[test]
fn f1_device_600_ppi_column_8333() {
    let scale = 600.0 / 72.0;
    let options = Options {
        device: [scale, 0.0, 0.0, scale, 0.0, 0.0],
        ..Options::default()
    };
    let mut content = "1 0 0 1 0.1 0 cm\n".repeat(10_000);
    content.push_str("0 0 1 1 re f");
    let (_, sink) = grab_with(&Page::new(content.as_bytes(), b"<<>>").bytes(), options);
    let e = paths(&sink)[0].gs[4];
    assert!((8333.0..8334.0).contains(&e), "gs e = {e}");
}

// ---- the path object ----

/// `v`, `y` are curves with a repeated point (§8.5.2.1, Table 59); `re` is one segment.
#[test]
fn v_y_re_segments() {
    let (_, sink) =
        grab(&Page::new(b"10 10 m 20 20 30 30 v 40 40 50 50 y 0 0 5 5 re f", b"<<>>").bytes());
    assert_eq!(
        paths(&sink)[0].segments,
        vec![
            Segment::Move(10.0, 10.0),
            Segment::Curve(10.0, 10.0, 20.0, 20.0, 30.0, 30.0),
            Segment::Curve(40.0, 40.0, 50.0, 50.0, 50.0, 50.0),
            Segment::Rect(0.0, 0.0, 5.0, 5.0),
        ]
    );
}

/// `q`/`Q` do not save the path: the path is whole after `Q` (M4).
#[test]
fn path_survives_q_and_restore() {
    let (outcome, sink) = grab(&Page::new(b"10 10 m 50 10 l q Q 50 50 l f", b"<<>>").bytes());
    assert_eq!(
        paths(&sink)[0].segments,
        vec![
            Segment::Move(10.0, 10.0),
            Segment::Line(50.0, 10.0),
            Segment::Line(50.0, 50.0)
        ]
    );
    assert!(has(&outcome, "pdf.content", "q inside path construction"));
}

/// The path is in user coordinates, the CTM and the colour are at the moment of drawing (M2).
#[test]
fn path_takes_ctm_and_color_at_paint() {
    let (_, sink) = grab(
        &Page::new(
            b"10 10 m 50 10 l 2 0 0 2 0 0 cm 1 0 0 0 k 50 50 l f",
            b"<<>>",
        )
        .bytes(),
    );
    let shot = paths(&sink)[0];
    assert_eq!(shot.exact, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    assert_eq!(shot.fill, vec![1.0, 0.0, 0.0, 0.0]);
    assert_eq!(shot.segments.first(), Some(&Segment::Move(10.0, 10.0)));
}

/// The `W` clip acts after drawing (§8.5.4): the drawing itself is with the old one.
#[test]
fn clip_applies_after_paint() {
    let (_, sink) = grab(&Page::new(b"0 0 50 50 re W f 0 0 1 1 re f", b"<<>>").bytes());
    let shots = paths(&sink);
    assert!(shots[0].page_clip, "a draw with W — still without a clip");
    assert!(!shots[1].page_clip, "the next one — with a clip");
}

/// A text clip without glyphs does not clip (ISO 32000-1 §9.3.6: 'no clipping shall occur'; gs
/// clips everything: measurement C1, Ilya's decision 2026-11-29 'the standard is stronger than
/// gs'): the next drawing is with the page clip, without reading by gs.
#[test]
fn empty_text_clip_does_not_clip() {
    let (outcome, sink) = grab(&Page::new(b"BT 7 Tr ET 0 0 100 100 re f", b"<<>>").bytes());
    assert!(paths(&sink)[0].page_clip);
    assert!(!has(
        &outcome,
        "pdf.gs_reading",
        "text clipping without glyphs"
    ));
}

/// A text clip of more than one piece (65,536 glyphs): the node carries all the glyphs in order.
#[test]
fn text_clip_keeps_all_glyphs_in_order() {
    let mut content = b"BT /F 1 Tf 7 Tr (".to_vec();
    for _ in 0..35_000 {
        content.extend_from_slice(b"AB");
    }
    content.extend_from_slice(b") Tj ET 0 0 1 1 re f");
    let page = Page::new(&content, HIDDEN_RES).obj(30, DESCRIPTOR);
    let doc = open(&page.bytes());
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("and")
        .value;
    let page = doc.page(1).expect("page").expect("page");
    struct ClipSink(Vec<u32>);
    impl Sink for ClipSink {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, paint: &Paint<'_>) -> Flow {
            if let (PaintKind::Path { .. }, Clip::Text { glyphs, .. }) =
                (&paint.kind, &*paint.state.clip)
            {
                self.0 = glyphs.iter().map(|(_, glyph)| glyph.code).collect();
            }
            Flow::Continue
        }
    }
    let mut sink = ClipSink(Vec::new());
    interpreter.run(&page, &mut sink).expect("run");
    assert_eq!(sink.0.len(), 70_000);
    assert!(
        sink.0
            .iter()
            .enumerate()
            .all(|(index, &code)| code == if index % 2 == 0 { 65 } else { 66 })
    );
}

// ---- ExtGState, operands ----

/// `/OP true` without `/op` sets `op` as well (measurement G1: cyan under the fill is kept); a key
/// `/op` with a wrong value cancels this: `/OP true /op 5` = `/OP true /op false` (`research/22`
/// §16.1, measured on a page without the previous overprint).
#[test]
fn op_without_lowercase_sets_both() {
    let resources =
        b"<</ExtGState <</A <</OP true>> /B <</OP true /op false>> /C <</OP true /op 5>>>>>>";
    let (_, sink) = grab(&Page::new(b"/A gs 0 0 1 1 re f /B gs 0 0 1 1 re f", resources).bytes());
    let shots = paths(&sink);
    assert_eq!(shots[0].overprint, (true, true));
    assert_eq!(shots[1].overprint, (false, true));
    let alone = |content: &[u8]| {
        let (outcome, sink) = grab(&Page::new(content, resources).bytes());
        (paths(&sink)[0].overprint, outcome)
    };
    let (bad, outcome) = alone(b"/C gs 0 0 1 1 re f");
    assert_eq!(bad, alone(b"/B gs 0 0 1 1 re f").0);
    // A wrong `op` stops the parse (G).
    assert!(has(&outcome, "pdf.gs_repair", "/op ExtGState"));
}

/// Extra operands: the last N are taken (measurement: `0.5 0.2 0.4 0.6 0.8 k` = `0.2 0.4 0.6 0.8
/// k`).
#[test]
fn excess_operands_take_the_last() {
    let (outcome, sink) =
        grab(&Page::new(b"0.5 0.2 0.4 0.6 0.8 k 99 10 10 20 20 re f", b"<<>>").bytes());
    let shot = paths(&sink)[0];
    // The components are by the gs reading (brief S1-14, R15): for short fractions it is `f32`.
    assert_eq!(shot.fill, [0.2f32, 0.4, 0.6, 0.8].map(f64::from).to_vec());
    assert_eq!(shot.segments, vec![Segment::Rect(10.0, 10.0, 20.0, 20.0)]);
    assert!(has(&outcome, "pdf.content", "extra operands for k"));
    assert!(has(&outcome, "pdf.content", "extra operands for re"));
}

// ---- text ----

fn text_shots(grab: &Grab) -> Vec<(u32, Option<f64>, Option<[f64; 6]>)> {
    grab.shots
        .iter()
        .filter(|shot| shot.kind == "text")
        .flat_map(|shot| shot.glyphs.clone())
        .collect()
}

const SIMPLE: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 /LastChar 66 /Widths [500 600] /FontDescriptor 30 0 R>>>>>>";
const DESCRIPTOR: &[u8] =
    b"<</Type /FontDescriptor /FontName /X /Flags 32 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 /MissingWidth 250>>";

/// A simple font: the width is `/Widths`/1000, outside the range `/MissingWidth`; `Trm` = [Tfs·Th 0
/// 0 Tfs 0 Trise] × Tm × CTM, the shift is (w0·Tfs + Tc + Tw)·Th (§9.4.4).
#[test]
fn simple_font_widths_and_trm() {
    let page = Page::new(
        b"BT /F 10 Tf 2 0 0 2 100 200 Tm 1 Tc 50 Tz (AB C) Tj ET",
        SIMPLE,
    )
    .obj(30, DESCRIPTOR);
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let widths: Vec<_> = glyphs.iter().map(|glyph| glyph.1).collect();
    assert_eq!(widths, vec![Some(0.5), Some(0.6), Some(0.25), Some(0.25)]);
    // Th = 0.5: Trm = [5 0 0 10 0 0] × [2 0 0 2 100 200] = [10 0 0 20 100 200].
    assert_eq!(glyphs[0].2, Some([10.0, 0.0, 0.0, 20.0, 100.0, 200.0]));
    // The shift in text space: (0.5·10 + 1)·0.5 = 3; × Tm (scale 2) is 6.
    let e1 = glyphs[1].2.expect("position")[4];
    assert!((e1 - 106.0).abs() < 1e-9, "{e1}");
    // The space of a one-byte code 32 gets Tw (0 here); C is (0.6·10 + 1)·0.5·2 = 7.
    let e2 = glyphs[2].2.expect("position")[4];
    assert!((e2 - 113.0).abs() < 1e-9, "{e2}");
}

/// Type 3: the width is `/Widths` × `FontMatrix[0]` (§9.6.5).
#[test]
fn type3_width_uses_font_matrix() {
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.002 0 0 0.002 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [700] /Resources <<>>>>";
    let page = Page::new(b"0 g BT /T 10 Tf (AA) Tj ET", b"<</Font <</T 14 0 R>>>>")
        .obj(14, font)
        .obj(15, &stream(b"", b"700 0 d0 0 0 500 500 re f"));
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let width = glyphs[0].1.expect("width");
    assert!((width - 1.4).abs() < 1e-12, "{width}");
    let e = glyphs[1].2.expect("position")[4];
    assert!((e - 14.0).abs() < 1e-9, "{e}");
}

/// `Identity-H`: two-byte codes, the widths by `/W` and `/DW` (§9.7.4.3).
#[test]
fn identity_h_widths_from_w() {
    let font = b"<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /Identity-H /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /FontDescriptor 30 0 R /DW 1000 /W [1 [700] 5 7 300]>>]>>";
    let page = Page::new(
        b"BT /F 10 Tf <000100020006> Tj ET",
        b"<</Font <</F 14 0 R>>>>",
    )
    .obj(14, font)
    .obj(30, DESCRIPTOR);
    let (_, sink) = grab(&page.bytes());
    let glyphs = text_shots(&sink);
    let codes: Vec<_> = glyphs.iter().map(|glyph| (glyph.0, glyph.1)).collect();
    assert_eq!(codes, vec![(1, Some(0.7)), (2, Some(1.0)), (6, Some(0.3))]);
}

/// No `/Widths` in Type1 and an unknown CMap (brief S1-41, R5): the width is `None`, the position
/// after the first glyph is unknown, the feature R8; for a CMap also the refusal 'gs draws, we do
/// not'. A known CMap: `/W` by CID (R3).
#[test]
fn unknown_widths_are_none_with_r8_feature() {
    let type1 = b"<</Font <</F <</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>>>>";
    let (outcome, sink) = grab(&Page::new(b"BT /F 10 Tf (AB) Tj ET", type1).bytes());
    let glyphs = text_shots(&sink);
    assert_eq!(glyphs[0].1, None);
    assert!(
        glyphs[0].2.is_some(),
        "the first glyph is at a known position"
    );
    assert_eq!(
        glyphs[1].2, None,
        "after a glyph without a width the position is unknown"
    );
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));

    let type0 = |cmap: &str| {
        format!(
            "<</Font <</F <</Type /Font /Subtype /Type0 /BaseFont /X /Encoding /{cmap} \
             /DescendantFonts [<</Type /Font /Subtype /CIDFontType0 /BaseFont /X /CIDSystemInfo \
             <</Registry (Adobe) /Ordering (Japan1) /Supplement 6>> /W [34 [700]]>>]>>>>>>"
        )
    };
    let unknown = type0("UniAKR-UTF16-H");
    let (outcome, sink) =
        grab(&Page::new(b"BT /F 10 Tf <00410042> Tj ET", unknown.as_bytes()).bytes());
    let glyphs = text_shots(&sink);
    assert!(glyphs.iter().all(|glyph| glyph.1.is_none()), "{glyphs:?}");
    assert!(outcome.features.contains(&Feature::FontProgramMetrics));
    // The CMap refusal is visible to the census (diff review of part 2, M3): 'gs draws, we do not',
    // like the render font refusal (R5; the same place, item 6), not 'ready'.
    assert!(outcome.features.contains(&Feature::TextType0CMapRefused));
    assert_eq!(Feature::TextType0CMapRefused.task(), "font not drawn");

    // UniJIS-UCS2-H: U+0041 → CID 34, U+0042 → CID 35.
    let known = type0("UniJIS-UCS2-H");
    let (outcome, sink) =
        grab(&Page::new(b"BT /F 10 Tf <00410042> Tj ET", known.as_bytes()).bytes());
    let glyphs = text_shots(&sink);
    let got: Vec<_> = glyphs.iter().map(|g| (g.0, g.1)).collect();
    assert_eq!(got, [(34, Some(0.7)), (35, Some(1.0))]);
    assert!(!outcome.features.contains(&Feature::FontProgramMetrics));
    assert!(outcome.features.contains(&Feature::TextType0Predefined));
    assert!(!outcome.features.contains(&Feature::TextType0CMapRefused));
}

const HIDDEN_RES: &[u8] = b"<</Font <</F <</Type /Font /Subtype /TrueType /BaseFont /X /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 30 0 R>>>> /Properties <</oc1 20 0 R>>>>";

fn hidden_page(content: &[u8]) -> Vec<u8> {
    Page::new(content, HIDDEN_RES)
        .obj(30, DESCRIPTOR)
        .obj(20, b"<</Type /OCG /Name (L)>>")
        .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
        .bytes()
}

/// A hidden show shifts the position (ISO 32000-1 §8.11.3.1; gs does not, measurement O1 of S1-12;
/// the standard is stronger than gs: diff review of S1-18 step 4, N2): the width 500 at 10 pt is 5.
/// A hidden `Td` acts.
#[test]
fn hidden_text_moves_position_td_applies() {
    let (_, sink) = grab(&hidden_page(
        b"BT /F 10 Tf 10 10 Td /OC /oc1 BDC (A) Tj EMC (A) Tj ET",
    ));
    let glyphs = text_shots(&sink);
    let visible = glyphs.last().expect("a visible glyph").2.expect("position");
    assert_eq!(visible[4], 15.0, "a hidden Tj shifted");
    let (_, sink) = grab(&hidden_page(
        b"BT /F 10 Tf 10 10 Td /OC /oc1 BDC 30 30 Td EMC (A) Tj ET",
    ));
    let visible = text_shots(&sink)[0].2.expect("position");
    assert_eq!((visible[4], visible[5]), (40.0, 40.0), "a hidden Td works");
}

/// A glyph batch is not more than 65,536 (brief S1-12, item 2).
#[test]
fn text_batches_are_bounded() {
    let mut content = b"BT /F 1 Tf (".to_vec();
    content.extend(std::iter::repeat_n(b'A', 100_000));
    content.extend_from_slice(b") Tj ET");
    let (outcome, sink) = grab(&Page::new(&content, HIDDEN_RES).obj(30, DESCRIPTOR).bytes());
    let sizes: Vec<_> = sink
        .shots
        .iter()
        .filter(|shot| shot.kind == "text")
        .map(|shot| shot.glyphs.len())
        .collect();
    assert_eq!(sizes, vec![65_536, 100_000 - 65_536]);
    assert_eq!(outcome.spent.glyphs, 100_000);
}

// ---- span ----

fn part(index: u32, offset: u64) -> Pos {
    Pos {
        stream: StreamRef::Contents {
            part: index,
            id: ObjId::new(40 + index, 0),
        },
        offset,
    }
}

/// The operands began in the previous `/Contents` part: the operator span is from the first
/// operand.
#[test]
fn span_starts_in_previous_part() {
    let page = Page::parts(&[b"1 0 0 0 k 10 10", b"20 20 re f"], b"<<>>");
    let (_, sink) = grab(&page.bytes());
    let (_, span) = sink
        .operators
        .iter()
        .find(|(name, _)| name == b"re")
        .expect("re");
    assert_eq!(span.from, part(0, 10));
    assert_eq!(span.to, part(1, 8));
}

/// `BI…EI` is one span from `BI` to the end of `EI`.
#[test]
fn inline_image_span_covers_bi_to_ei() {
    let content: &[u8] = b"q 1 0 0 1 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /G ID \x00\x80\xc0\xff EI Q";
    let (_, sink) = grab(&Page::new(content, b"<<>>").bytes());
    let (_, span) = sink
        .operators
        .iter()
        .find(|(name, _)| name == b"BI")
        .expect("BI");
    let bi = content.windows(2).position(|w| w == b"BI").expect("BI") as u64;
    let ei = content.windows(2).position(|w| w == b"EI").expect("EI") as u64 + 2;
    assert_eq!((span.from.offset, span.to.offset), (bi, ei));
}

/// The span of a path: the construction and painting operators, without state operators between
/// them.
#[test]
fn path_spans_skip_state_operators() {
    let content: &[u8] = b"10 10 m 1 0 0 0 k 50 50 l f";
    let (_, sink) = grab(&Page::new(content, b"<<>>").bytes());
    let spans: Vec<_> = paths(&sink)[0]
        .spans
        .iter()
        .map(|span| (span.from.offset, span.to.offset))
        .collect();
    assert_eq!(spans, vec![(0, 7), (18, 25), (26, 27)]);
}

/// The `set_by` of a colour is the span of the `scn` setter.
#[test]
fn color_set_by_points_to_setter() {
    let resources = [
        b"<</ColorSpace <</CSA ".as_slice(),
        &sep("SpotA", "0 1 0 0"),
        b">>>>",
    ]
    .concat();
    let content: &[u8] = b"/CSA cs 0.5 scn 10 10 20 20 re f";
    let (_, sink) = grab(&Page::new(content, &resources).bytes());
    let span = paths(&sink)[0].fill_set_by.expect("set_by");
    assert_eq!((span.from.offset, span.to.offset), (8, 15));
}

// ---- inks ----

/// `inks` skips the repeat of a region with the same input: a form called twice is executed once;
/// `run` twice.
#[test]
fn inks_skips_repeated_scope() {
    let form_body = b"0 g 0 0 1 1 re f 0 0 1 1 re f";
    let page = Page::new(b"/F Do /F Do", b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form(form_body, Some(b"<<>>"), b""));
    let bytes = page.bytes();
    let (run, _) = grab(&bytes);
    let skipped = inks(&bytes).expect("inks");
    let form_operators = 5;
    assert_eq!(run.spent.operators, 2 + 2 * form_operators);
    assert_eq!(skipped.spent.operators, 2 + form_operators);
    assert_eq!(skipped.inks, run.inks);
}

// ---- Transparency: R3 of brief S1-20 ----

/// A snapshot for R3: the transparency state in the drawing and the region fields.
#[derive(Default)]
struct Glass {
    /// (ca, CA, mode, mask present, line width) of each drawing.
    paints: Vec<(f64, f64, Vec<u8>, bool, f64)>,
    /// The caller of a form: (ca, CA, mode, mask present, op).
    callers: Vec<(f64, f64, Vec<u8>, bool, bool)>,
    /// The form and page groups: (`/S /Transparency`, `/CS` present, `/ColorSpace` present).
    groups: Vec<(bool, bool, bool)>,
    /// The masks: (the caller's clip is the whole page, the group: `/S /Transparency`).
    masks: Vec<(bool, Option<bool>)>,
    /// The depth of mask groups: their drawing is not captured.
    in_mask: usize,
    /// (`AIS`, `TK`) of each drawing.
    shapes: Vec<(bool, bool)>,
}

fn blend_name(blend: &ifpdf_model::Object) -> Vec<u8> {
    match blend {
        ifpdf_model::Object::Name(name) => name.as_bytes().to_vec(),
        other => format!("{other:?}").into_bytes(),
    }
}

impl Sink for Glass {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.in_mask > 0 {
            return Flow::Continue;
        }
        let state = paint.state;
        self.shapes
            .push((state.alpha.is_shape, state.text_knockout));
        self.paints.push((
            state.alpha.fill,
            state.alpha.stroke,
            blend_name(&state.blend),
            state.soft_mask.is_some(),
            state.line.width,
        ));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let group = |group: Option<&ifpdf_content::Group>| {
            group.map(|g| (g.transparency, g.space.is_some(), g.color_space.is_some()))
        };
        match scope {
            Scope::Page { group: g } => self.groups.extend(group(*g)),
            Scope::Form {
                group: g, caller, ..
            } => {
                self.groups.extend(group(*g));
                self.callers.push((
                    caller.alpha.fill,
                    caller.alpha.stroke,
                    blend_name(&caller.blend),
                    caller.soft_mask.is_some(),
                    caller.overprint.fill,
                ));
            }
            Scope::SoftMask { clip, group, .. } => {
                self.in_mask += 1;
                self.masks.push((
                    matches!(&***clip, Clip::Page),
                    group.map(|g| g.transparency),
                ));
            }
            _ => {}
        }
        Flow::Continue
    }

    fn leave(&mut self, scope: &Scope<'_>) {
        if matches!(scope, Scope::SoftMask { .. }) {
            self.in_mask -= 1;
        }
    }
}

fn glass(bytes: &[u8]) -> (Outcome, Glass) {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Glass::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    (outcome, sink)
}

const MASK_FORM: &[u8] = b"<</SMask <</S /Luminosity /G 18 0 R>>>>";

fn mask_group() -> Vec<u8> {
    stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency /CS /DeviceGray>> /Resources <<>>",
        b"0.5 g 0 0 100 100 re f",
    )
}

/// A form with a transparency group: inside `ca`, `CA` are 1, Normal, no mask (§11.6.6); the caller
/// is in `Scope::Form`. A form with `/Group /S /Foo` and without a group inherits the state by the
/// standard; the first defines no group (ISO 32000-2 Table 94; brief S1-263 P3-5): no feature
/// `group_subtype`.
#[test]
fn form_group_resets_transparency_state() {
    let page = |group: &[u8]| {
        Page::new(
            b"/E gs /F Do",
            &[
                b"<</ExtGState <</E <</ca 0.5 /CA 0.25 /BM /Multiply /op true /SMask <</S /Luminosity /G 18 0 R>>>>>> /XObject <</F 10 0 R>>>>".as_slice(),
            ]
            .concat(),
        )
        .obj(10, &form(b"0 0 0 1 k 0 0 50 50 re f", Some(b"<<>>"), group))
        .obj(18, &mask_group())
        .bytes()
    };
    let caller = (0.5, 0.25, b"Multiply".to_vec(), true, true);
    let (outcome, sink) = glass(&page(b" /Group <</S /Transparency>>"));
    assert_eq!(sink.callers, vec![caller.clone()]);
    assert_eq!(
        sink.paints,
        vec![(1.0, 1.0, b"Normal".to_vec(), false, 1.0)]
    );
    assert_eq!(sink.groups, vec![(true, false, false)]);
    assert!(outcome.features.contains(&Feature::FormGroup));
    assert!(!outcome.features.contains(&Feature::GroupSubtype));
    for group in [b" /Group <</S /Foo>>".as_slice(), b""] {
        let (outcome, sink) = glass(&page(group));
        assert_eq!(sink.callers, vec![caller.clone()]);
        assert_eq!(
            sink.paints,
            vec![(caller.0, caller.1, caller.2.clone(), true, 1.0)]
        );
        assert!(!outcome.features.contains(&Feature::FormGroup));
        assert!(!outcome.features.contains(&Feature::GroupSubtype));
    }
}

/// `Scope::SoftMask`: the caller's clip at the moment of `gs` and the `/Group` of the mask form (R3
/// item 3); the page and mask groups are any dictionary, `/ColorSpace` separately (item 1).
#[test]
fn mask_scope_and_group_dictionaries() {
    let bytes = |content: &[u8], group: &[u8], page_group: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">>>>"].concat(),
        )
        .obj(
            18,
            &stream(
                &[
                    b"/Type /XObject /Subtype /Form /BBox [0 0 100 100]".as_slice(),
                    group,
                    b" /Resources <<>>",
                ]
                .concat(),
                b"0.5 g 0 0 100 100 re f",
            ),
        )
        .page_extra(page_group)
        .bytes()
    };
    let (_, sink) = glass(&bytes(
        b"10 10 50 50 re W n /E gs",
        b" /Group <</S /Transparency /CS /DeviceGray>>",
        b" /Group <</S /Transparency /ColorSpace /DeviceRGB>>",
    ));
    assert_eq!(sink.masks, vec![(false, Some(true))]);
    assert_eq!(sink.groups, vec![(true, false, true)]);
    let (outcome, sink) = glass(&bytes(
        b"/E gs",
        b" /Group <</S /Foo>>",
        b" /Group <</CS /DeviceRGB>>",
    ));
    assert_eq!(sink.masks, vec![(true, Some(false))]);
    assert_eq!(sink.groups, vec![(false, true, false)]);
    assert!(!outcome.features.contains(&Feature::PageGroup));
    let (_, sink) = glass(&bytes(b"/E gs", b"", b""));
    assert_eq!(sink.masks, vec![(true, None)]);
}

/// ExtGState in the gs parse order: at a wrong key the parse stops, the keys before it in the gs
/// order act, it and later ones do not, the writing order is irrelevant; an unknown `/BM` is the
/// same (R3 item 5).
#[test]
fn extgstate_stops_at_bad_key_in_gs_order() {
    let paint = |keys: &str| {
        let resources = format!("<</ExtGState <</A <</ca 0.3 /BM /Screen>> /E <<{keys}>>>>>>");
        let (outcome, sink) = glass(
            &Page::new(
                b"/A gs /E gs 0 0 0 1 k 0 0 50 50 re f",
                resources.as_bytes(),
            )
            .bytes(),
        );
        let (ca, stroke, blend, _, width) = sink.paints[0].clone();
        (
            ca,
            stroke,
            String::from_utf8(blend).expect("name"),
            width,
            !outcome.repairs.is_empty(),
        )
    };
    // An unknown `/BM` silences `AIS`, `TK` too (`research/22` §16).
    let (_, sink) = glass(
        &Page::new(
            b"/E gs 0 0 0 1 k 0 0 50 50 re f",
            b"<</ExtGState <</E <</TK false /AIS true /BM /Foo>>>>>>",
        )
        .bytes(),
    );
    assert_eq!(sink.shapes, vec![(false, true)]);
    // The writing order is irrelevant.
    for keys in [
        "/LW 7 /BM /Foo /ca 0.5 /CA 0.5",
        "/CA 0.5 /ca 0.5 /BM /Foo /LW 7",
    ] {
        assert_eq!(paint(keys), (0.3, 1.0, "Screen".into(), 7.0, true));
    }
    // A wrong /SA silences /BM, /CA, /ca, but not /LW; a wrong /CA silences /ca, but not /BM.
    assert_eq!(
        paint("/SA 1 /LW 7 /BM /Multiply /ca 0.5"),
        (0.3, 1.0, "Screen".into(), 7.0, true)
    );
    assert_eq!(
        paint("/CA /x /BM /Multiply /ca 0.5"),
        (0.3, 1.0, "Multiply".into(), 1.0, true)
    );
    // Outside [0, 1] is a clamp with a note, the parse goes on; the notes are drawn, not refusing
    // (brief S1-172, D4).
    assert_eq!(
        paint("/ca 1.5 /CA -1"),
        (1.0, 0.0, "Screen".into(), 1.0, true)
    );
    let (outcome, _) = glass(
        &Page::new(
            b"/E gs 0 0 0 1 k 0 0 50 50 re f",
            b"<</ExtGState <</E <</ca 1.5 /CA -1>>>>>>",
        )
        .bytes(),
    );
    let mut texts: Vec<&str> = outcome.repairs.iter().map(|w| w.text.as_str()).collect();
    texts.sort_unstable();
    assert_eq!(
        texts,
        [
            "gs: /CA -1 outside [0, 1]: clamped",
            "gs: /ca 1.5 outside [0, 1]: clamped"
        ]
    );
    assert!(
        outcome
            .repairs
            .iter()
            .all(|warning| outcome.drawn.contains(&warning.text)),
        "{:?}",
        outcome.drawn
    );
    // Without errors everything acts.
    assert_eq!(
        paint("/LW 7 /BM /Multiply /ca 0.5 /CA 0.5"),
        (0.5, 0.5, "Multiply".into(), 7.0, false)
    );
}

/// `/SMask` as the name of a found resource and neither a name nor a dictionary: the key is
/// skipped, the mask is the previous one (class 2); a name without a resource is a parse stop (G).
#[test]
fn soft_mask_by_name_keeps_mask() {
    let run = |second: &str| {
        let resources = format!(
            "<</ExtGState <</M {} /E <<{second} /ca 0.5>>>>>>",
            String::from_utf8_lossy(MASK_FORM)
        );
        let (outcome, sink) = glass(
            &Page::new(
                b"/M gs /E gs 0 0 0 1 k 0 0 50 50 re f",
                resources.as_bytes(),
            )
            .obj(18, &mask_group())
            .bytes(),
        );
        let (ca, _, _, mask, _) = sink.paints[0].clone();
        (ca, mask, codes(&outcome))
    };
    assert_eq!(run("/SMask /M"), (0.5, true, vec!["pdf.content"]));
    assert_eq!(run("/SMask 5"), (0.5, true, vec!["pdf.content"]));
    assert_eq!(run("/SMask /Nope"), (1.0, true, vec!["pdf.gs_repair"]));
    assert_eq!(run("/SMask /None"), (0.5, false, Vec::<&str>::new()));
    // The dictionary is not checked at parse, the parse goes on: an unknown `/S` is a mask
    // (Luminosity), without `/G` there is no mask, the previous one is removed; both: G.
    assert_eq!(
        run("/SMask <</S /Foo /G 18 0 R>>"),
        (0.5, true, vec!["pdf.gs_repair"])
    );
    assert_eq!(
        run("/SMask <</S /Luminosity>>"),
        (0.5, false, vec!["pdf.gs_repair"])
    );
}

/// The features of R3 item 8 and `group_space`: from the input.
#[test]
fn transparency_features() {
    let features = |bytes: Vec<u8>| glass(&bytes).0.features;
    let ext = |keys: &str| format!("<</ExtGState <</E <<{keys}>>>>>>");
    let fill: &[u8] = b"/E gs 0 0 0 1 k 0 0 50 50 re f";
    assert!(
        features(Page::new(fill, ext("/BM /SoftLight").as_bytes()).bytes())
            .contains(&Feature::SoftLight)
    );
    assert!(
        features(Page::new(fill, ext("/BM [/Foo /SoftLight]").as_bytes()).bytes())
            .contains(&Feature::SoftLight)
    );
    // An array: the first known name (R3 item 5).
    assert!(
        features(Page::new(fill, ext("/BM [/Foo /Multiply]").as_bytes()).bytes())
            .contains(&Feature::BlendMode)
    );
    assert!(
        !features(Page::new(fill, ext("/BM [/Foo]").as_bytes()).bytes())
            .contains(&Feature::BlendMode)
    );
    // An image with /SMask: under a state mask a feature, without a mask none.
    let image = |content: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">> /XObject <</Im 11 0 R>>>>"].concat(),
        )
        .obj(18, &mask_group())
        .obj(
            11,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 12 0 R",
                b"\x00",
            ),
        )
        .obj(
            12,
            &stream(
                b"/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray",
                b"\x80",
            ),
        )
        .bytes()
    };
    assert!(features(image(b"/E gs /Im Do")).contains(&Feature::ImageSmaskInMask));
    assert!(!features(image(b"/Im Do")).contains(&Feature::ImageSmaskInMask));
    // A group space without a model: an isolated form group and a page group.
    let group = |form_group: &[u8], page_group: &[u8]| {
        features(
            Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
                .obj(10, &form(b"0 g 0 0 1 1 re f", Some(b"<<>>"), form_group))
                .page_extra(page_group)
                .bytes(),
        )
        .contains(&Feature::GroupSpace)
    };
    let cal = b"[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]";
    let with = |prefix: &[u8], space: &[u8]| [prefix, space, b">>"].concat();
    assert!(group(
        &with(b" /Group <</S /Transparency /I true /CS ", cal),
        b""
    ));
    assert!(!group(&with(b" /Group <</S /Transparency /CS ", cal), b""));
    assert!(!group(
        b" /Group <</S /Transparency /I true /CS /DeviceRGB>>",
        b""
    ));
    assert!(group(
        b"",
        &with(
            b" /Group <</S /Transparency /CS ",
            b"[/Lab <</WhitePoint [0.9505 1 1.089]>>]"
        )
    ));
    assert!(group(
        b"",
        &with(b" /Group <</S /Transparency /ColorSpace ", cal)
    ));
    assert!(!group(b"", b" /Group <</S /Transparency /CS /DeviceRGB>>"));
}

/// `inks` executes mask groups: their features are in the census, as in `run` (R3 item 7). A mask
/// group is drawn in the state taken at `gs` (step 6, `research/27` §18.3 item 6): a repeat with
/// the same state `inks` skips, with another colour of the caller it does not.
#[test]
fn inks_reads_mask_groups() {
    let page = |content: &[u8]| {
        Page::new(
            content,
            &[b"<</ExtGState <</E ", MASK_FORM, b">>>>"].concat(),
        )
        .obj(
            18,
            &stream(
                b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group <</S /Transparency>> /Resources <</Shading <</S 19 0 R>>>>",
                b"/S sh",
            ),
        )
        .obj(
            19,
            b"<</ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>",
        )
        .bytes()
    };
    let same = page(b"0 0 0 1 k /E gs 0 0 50 50 re f /E gs");
    let (run, _) = glass(&same);
    let fast = inks(&same).expect("inks");
    assert!(run.features.contains(&Feature::ShadingAxial));
    assert_eq!(fast.features, run.features);
    // A repeat of a mask group with the same input `inks` skips.
    assert!(fast.spent.operators < run.spent.operators);
    // The caller's colour changed (DeviceGray → DeviceCMYK): the group input is different.
    let other = page(b"/E gs 0 0 0 1 k 0 0 50 50 re f /E gs");
    let (run, _) = glass(&other);
    let fast = inks(&other).expect("inks");
    assert_eq!(fast.features, run.features);
    assert_eq!(fast.spent.operators, run.spent.operators);
}

/// The kinds without a model of S1-20 are the task 'R10+', the compositor features are 'R10' (brief
/// R13, step 4: `missing()` knows 'R10+ (S1-20)'). In part 1 the same kinds temporarily stood under
/// the task R10 (intermediate diff review of S1-20, item 1). `image_smask_in_mask` is 'R10' since
/// step 5a (drawn by the standard); `soft_light` is 'R10' since part 1 of S1-49.
#[test]
fn transparency_features_tasks() {
    let feature = Feature::GroupSubtype;
    assert_eq!(feature.task(), "R10+", "{}", feature.name());
    for feature in [
        Feature::GroupSpace,
        Feature::FormGroup,
        Feature::PageGroup,
        Feature::GsCompositor,
        Feature::ImageSmaskInMask,
        Feature::SoftLight,
    ] {
        assert_eq!(feature.task(), "R10", "{}", feature.name());
    }
}

/// The keys after the place where gs stops the parse are not read: their remarks and the loading of
/// `/Font` do not exist, the outcome is the same as for a dictionary without them, in any writing
/// order; a font not loaded before the stop itself stops the parse at `/Font`, with its own text
/// (`research/22` §16.1–§16.2; intermediate diff review of S1-20, item 5).
#[test]
fn extgstate_keys_after_stop_are_silent() {
    let run = |keys: &str| {
        let resources = format!(
            "<</ExtGState <</M {} /E <<{keys}>>>>>>",
            String::from_utf8_lossy(MASK_FORM)
        );
        glass(
            &Page::new(b"/E gs 0 0 0 1 k 0 0 50 50 re f", resources.as_bytes())
                .obj(18, &mask_group())
                .bytes(),
        )
    };
    let said = |keys: &str| {
        let (outcome, sink) = run(keys);
        let notes: Vec<(&str, String)> = outcome
            .warnings
            .iter()
            .chain(&outcome.repairs)
            .map(|warning| (warning.code, warning.text.clone()))
            .collect();
        (notes, sink.paints[0].0)
    };
    let font = "/Font [<</Type /Font>> 12]";
    for (stop, after) in [
        ("/BM /Foo", "/SMask /M"),
        ("/BM /Foo", "/ca 2"),
        ("/LW /Foo", font),
    ] {
        assert_eq!(
            said(&format!("{stop} {after}")),
            said(stop),
            "{stop} {after}"
        );
        assert_eq!(
            said(&format!("{after} {stop}")),
            said(stop),
            "{after} {stop}"
        );
    }
    // The font loading is visible in what is held (`Spent::held`): without a stop a loadable font
    // costs more than an unloadable one, after a stop the same.
    let held = |keys: &str| run(keys).0.spent.held;
    let widths = "500 ".repeat(1000);
    let loadable = format!(
        "/Font [<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 999 \
         /Widths [{widths}]>> 12]"
    );
    let unloadable = loadable.replace("/Subtype /Type1 ", "");
    assert!(held(&loadable) > held(&unloadable));
    assert_eq!(
        held(&format!("/LW /Foo {loadable}")),
        held(&format!("/LW /Foo {unloadable}"))
    );
    // The font is not loaded, no stop before it: a stop at `/Font`, `ca` does not act.
    let (notes, ca) = said(&format!("{font} /ca 0.5"));
    assert_eq!(ca, 1.0);
    assert!(
        notes
            .iter()
            .any(|(code, text)| *code == "pdf.gs_repair" && text.contains("/Font")),
        "{notes:?}"
    );
}

// ---- Brief S1-15, R10 ----

/// The state at drawing: the line width, the stroke adjustment, the overprint (fill, stroke, OPM).
type Snapshot = (f64, Option<bool>, (bool, bool, u8));

#[derive(Default)]
struct States(Vec<Snapshot>);

impl Sink for States {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        self.0.push((
            state.line.width,
            state.stroke_adjust,
            (
                state.overprint.fill,
                state.overprint.stroke,
                state.overprint.mode,
            ),
        ));
        Flow::Continue
    }
}

fn states(dict: &str) -> (Outcome, Vec<Snapshot>) {
    let resources = format!("<</ExtGState <</E {dict}>>>>");
    let bytes = Page::new(b"/E gs 0 0 1 1 re f", resources.as_bytes()).bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = States::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    (outcome, sink.0)
}

/// `/OPM` in the gs parse order (`research/22` §16.1, measurement 225 of 225; brief S1-15, R10 item
/// 9 in the coordinator's replacement): a wrong `/OPM` stops the parse: the keys before it in the
/// gs order (`LW`, `OP`, `op`) act, `/OPM` and later ones (`SA`) do not, in whatever order they are
/// written; the complaint is a repair.
#[test]
fn opm_stops_extgstate_in_gs_order() {
    for dict in [
        "<</SA false /OPM 2 /OP true /LW 3>>",
        "<</LW 3 /OP true /OPM 2 /SA false>>",
        "<</OPM 1.5 /LW 3 /SA false /OP true>>",
        "<</OPM /x /SA false /OP true /LW 3>>",
    ] {
        let (outcome, shots) = states(dict);
        assert_eq!(shots, [(3.0, None, (true, true, 0))], "{dict}");
        assert!(
            outcome
                .repairs
                .iter()
                .any(|repair| repair.text.contains("/OPM is neither 0 nor 1")),
            "{dict}: {:?}",
            outcome.repairs
        );
    }
    // `/op` before `/OPM`: acts, `OP` sets only the stroke.
    let (_, shots) = states("<</OPM 2 /op false /OP true>>");
    assert_eq!(shots, [(1.0, None, (false, true, 0))]);
}

/// `/OPM` is an integer by the low 32 bits, `1.0` comes with a `pdf.content` record (`research/22`
/// §16.2, measurement).
#[test]
fn opm_integer_rules() {
    for (dict, content) in [
        ("<</OP true /OPM 4294967297 /SA false>>", false),
        ("<</OP true /OPM 1.0 /SA false>>", true),
        ("<</OP true /OPM 1 /SA false>>", false),
    ] {
        let (outcome, shots) = states(dict);
        assert_eq!(shots, [(1.0, Some(false), (true, true, 1))], "{dict}");
        assert!(outcome.repairs.is_empty(), "{dict}: {:?}", outcome.repairs);
        let has = outcome
            .warnings
            .iter()
            .any(|warning| warning.code == "pdf.content");
        assert_eq!(has, content, "{dict}");
    }
}

/// The capacity S (`research/23` §1.1; brief S1-15, R10 item 2): the empty name, `N`, `No`, `Non`
/// are included; the exact process names, `None`, `All` are not; it is counted at a first `All`
/// too. The empty name, `N`, `No`, `Non` are spot colourants (S1-50 Ts5a, ISO 32000-2 §8.6.6.4).
#[test]
fn capacity_counts_like_gs() {
    let names = ["", "N", "No", "Non", "SpotA", "None", "All", "Cyan", "cyan"];
    let mut spaces = String::new();
    for (index, name) in names.iter().enumerate() {
        spaces.push_str(&format!(
            " /S{index} {}",
            String::from_utf8_lossy(&sep(name, "1 0 0 0"))
        ));
    }
    let resources = format!("<</ColorSpace <<{spaces}>>>>");
    // The registration of SpotA: the capacity is empty, N, No, Non, SpotA, cyan.
    let outcome = inks(&Page::new(b"/S4 cs 1 scn 0 0 1 1 re f", resources.as_bytes()).bytes())
        .expect("colourants");
    assert_eq!(outcome.inks.capacity, Some(6));
    assert_eq!(spots(&outcome), ["SpotA"]);
    // Only `All`: the capacity is counted, no spot colourants.
    let outcome = inks(&Page::new(b"/S6 cs 0.5 scn 0 0 1 1 re f", resources.as_bytes()).bytes())
        .expect("colourants");
    assert_eq!(outcome.inks.capacity, Some(6));
    assert!(outcome.inks.all);
    assert!(outcome.inks.spots.is_empty());
    // The empty name, `N`, `No`, `Non` are registered as spot colourants; `None` is not.
    let content = b"/S0 cs 1 scn /S1 cs 1 scn /S2 cs 1 scn /S3 cs 1 scn /S5 cs 1 scn 0 0 1 1 re f";
    let outcome = inks(&Page::new(content, resources.as_bytes()).bytes()).expect("colourants");
    assert_eq!(spots(&outcome), ["", "N", "No", "Non"]);
    assert_eq!(outcome.inks.capacity, Some(6));
}

/// S1-50 Ts5a (ISO 32000-2 §8.6.6.4: the special names are only `All` and `None`): a Separation
/// with an empty name, `N`, `No`, `Non` and DeviceN components with such names are spot colourants,
/// there is no `pdf.gs_reading` note about them (the difference from gs is carried by the Ts5 kind
/// count of the render). The former rows of the set `table` are `sep_empty_name`, `sep_n`,
/// `sep_no`, `sep_non`, `devn_none_prefixes`.
#[test]
fn none_prefix_names_are_inks() {
    let f1 = "<</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1>>";
    for (spaces, content, want) in [
        (
            format!("[/Separation /N /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["N"],
        ),
        (
            format!("[/Separation /No /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["No"],
        ),
        (
            format!("[/Separation /Non /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec!["Non"],
        ),
        (
            format!("[/Separation / /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec![""],
        ),
        (
            format!("[/Separation /None /DeviceCMYK {f1}]"),
            "/X cs 0.5 scn",
            vec![],
        ),
        (
            "[/DeviceN [/No /Non] /DeviceCMYK 10 0 R]".to_string(),
            "/X cs 1 1 scn",
            vec!["No", "Non"],
        ),
        (
            "[/DeviceN [/None /N] /DeviceCMYK 10 0 R]".to_string(),
            "/X cs 1 1 scn",
            vec!["N"],
        ),
    ] {
        let mut page = Page::new(
            format!("{content} 10 10 20 20 re f").as_bytes(),
            format!("<</ColorSpace <</X {spaces}>>>>").as_bytes(),
        );
        page.objects.insert(
            10,
            stream(
                b"/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
                b"{ pop pop 0 0 0 1 }",
            ),
        );
        let bytes = page.bytes();
        let outcome = inks(&bytes).expect("colourants");
        assert_eq!(spots(&outcome), want, "{spaces}");
        let (outcome, _) = run(&bytes);
        assert!(
            !outcome
                .warnings
                .iter()
                .any(|warning| warning.code == "pdf.gs_reading"),
            "{spaces}: {:?}",
            outcome.warnings
        );
    }
}

/// Transfer (brief S1-15, R10 item 10, measurement P1; the coordinator's answer 1): the effective
/// `/TR2`, and without it `/TR`, with a function is the feature `transfer` (`R5+`); `/Identity`,
/// `/TR2 /Default` are not; `/TR2` overrides `/TR` (`research/22` §16.1); after a wrong `/OPM` the
/// transfer is not read (§16.1); `/TR /Default` is a gs complaint, not a feature, drawn as without
/// the key (brief S1-172, D5: a refusing repair only under the stop reading).
#[test]
fn transfer_feature() {
    let f = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>";
    for (dict, transfer, repaired) in [
        (format!("<</TR {f}>>"), true, false),
        (format!("<</TR2 {f}>>"), true, false),
        (format!("<</TR [{f} {f} {f} {f}]>>"), true, false),
        (format!("<</TR /Identity /TR2 {f}>>"), true, false),
        (format!("<</TR {f} /TR2 /Identity>>"), false, false),
        (format!("<</TR {f} /TR2 /Default>>"), false, false),
        ("<</TR /Identity>>".to_string(), false, false),
        ("<</TR2 /Default>>".to_string(), false, false),
        ("<</TR /Default>>".to_string(), false, false),
        (format!("<</OPM 2 /TR {f}>>"), false, true),
        // Intermediate diff review of S1-15, item 4: an array without a function is not a transfer;
        // a stop at `/LC` before `/TR`.
        (
            "<</TR [/Identity /Identity /Identity /Identity]>>".to_string(),
            false,
            false,
        ),
        (
            format!("<</TR [/Identity {f} /Default /Identity]>>"),
            true,
            false,
        ),
        (format!("<</LC 5 /TR {f}>>"), false, true),
        (format!("<</TR [{f} {f} {f}]>>"), false, true),
        (format!("<</TR [{f} {f} {f} /Foo]>>"), false, true),
    ] {
        let (outcome, _) = states(&dict);
        assert_eq!(
            outcome.features.contains(&Feature::Transfer),
            transfer,
            "{dict}"
        );
        // Since brief S1-263 (P5-3) the repair is skipped with its note drawn, not refusing.
        let noted = outcome
            .repairs
            .iter()
            .any(|warning| outcome.drawn.contains(&warning.text));
        assert!(noted || !repaired, "{dict}");
        assert!(outcome.refused.is_empty(), "{dict}");
    }
    assert_eq!(Feature::Transfer.task(), "R5+");
}

/// Parse stops on device parameters (`research/22` §16.2; intermediate diff review of S1-15, item
/// 4, the reviewer's measurement): a wrong type of `BG`, `BG2`, `UCR`, `UCR2`, a function not with
/// one output, `/HT` with a name other than `/Default`: the keys after them in the gs order (`SA`)
/// do not act, those before them (`LW`) do; the complaint is a repair. An invalid name is a
/// complaint without a stop.
#[test]
fn device_params_stop_like_gs() {
    let two = "<</FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [1 1] /N 1>>";
    let one = "<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>";
    for (value, stops, repaired) in [
        ("/BG2 5".to_string(), true, true),
        ("/BG 5".to_string(), true, true),
        ("/UCR (x)".to_string(), true, true),
        ("/HT /Foo".to_string(), true, true),
        (format!("/BG {two}"), true, true),
        (format!("/UCR2 {two}"), true, true),
        (format!("/BG {one}"), false, false),
        ("/BG2 /Default".to_string(), false, false),
        ("/BG /Default".to_string(), false, true),
        ("/UCR2 /Foo".to_string(), false, true),
        ("/HT /Default".to_string(), false, false),
        ("/HT 5".to_string(), false, true),
        // `BG` with `BG2` is not read at all.
        ("/BG 5 /BG2 /Default".to_string(), false, false),
    ] {
        let (outcome, shots) = states(&format!("<</LW 3 {value} /SA false>>"));
        let adjust = if stops { None } else { Some(false) };
        assert_eq!(shots, [(3.0, adjust, (false, false, 0))], "{value}");
        assert_eq!(
            !outcome.repairs.is_empty(),
            repaired,
            "{value}: {:?}",
            outcome.repairs
        );
    }
}

/// The first registration of the spot colourants of an Indexed base (R10 item 11): the copy of the
/// base is one per registration, all its spot colourants share one `Arc` (intermediate diff review
/// of S1-15, item 6); the components are in name order.
#[test]
fn indexed_base_copied_once_per_registration() {
    let resources = b"<</ColorSpace <</I [/Indexed [/DeviceN [/SpotA /SpotB /SpotC] /DeviceCMYK \
        <</FunctionType 2 /Domain [0 1 0 1 0 1] /C0 [0 0 0 0] /C1 [1 0 0 0] /N 1>>] 1 \
        <000000ffffff>]>>>>";
    let bytes = Page::new(b"/I cs 1 sc 0 0 1 1 re f", resources).bytes();
    let outcome = inks(&bytes).expect("inks");
    assert_eq!(spots(&outcome), ["SpotA", "SpotB", "SpotC"]);
    let first: Vec<_> = outcome
        .inks
        .first
        .iter()
        .map(|first| first.as_ref().expect("the first registration"))
        .collect();
    assert!(matches!(
        &*first[0].space,
        ifpdf_content::ColorSpace::DeviceN { .. }
    ));
    for (k, entry) in first.iter().enumerate() {
        assert!(std::sync::Arc::ptr_eq(&entry.space, &first[0].space), "{k}");
        assert_eq!(entry.component, k);
    }
}

/// S1-95 P2, K0 `annot_rect_n`: an annotation `/Rect` that is null, or refers to an undefined
/// object, is the absent key (ISO 32000-2 §7.3.7, §7.3.10). Three arms of one read give one
/// answer: the events and warning codes of the annotation without `/Rect` (the missing reference
/// adds its `pdf.missing_object`), no `pdf.gs_repair`.
///
/// Catches: a null `/Rect` read as "not 4 numbers" (a gs repair, the annotation not drawn).
#[test]
fn null_or_missing_annotation_rect_is_absent() {
    let arm = |rect: &str| {
        let annotation =
            format!("<< /Type /Annot /Subtype /Square {rect} /F 4 /AP << /N 12 0 R >> >>");
        let bytes = Page::new(b"0 0 5 5 re f", b"<< >>")
            .obj(11, annotation.as_bytes())
            .obj(12, &form(b"0.5 g 0 0 50 50 re f", Some(b"<< >>"), b""))
            .page_extra(b" /Annots [11 0 R]")
            .bytes();
        let (outcome, sink) = run(&bytes);
        assert!(
            outcome.repairs.is_empty() && !outcome.features.contains(&Feature::GsRepair),
            "{rect}: {:?}",
            outcome.repairs
        );
        (format!("{:?}", sink.events), codes(&outcome))
    };
    let (events, absent) = arm("");
    assert!(events.contains("Enter(\"annotation\")"), "{events}");
    let (null_events, null) = arm("/Rect null");
    assert_eq!(null_events, events);
    assert_eq!(null, absent);
    let (missing_events, missing) = arm("/Rect 9 0 R");
    assert_eq!(missing_events, events);
    let mut want = absent;
    want.push("pdf.missing_object");
    want.sort_unstable();
    assert_eq!(missing, want);
}

// ---- S1-102: the gs reading is off by default ----

/// T7 (brief S1-102, D4): the content of `exp_forms` and a page calling a form with `/XXXDecode`
/// (measure `s1102_kinds`), each run by an interpreter with the default options, keep today's
/// outcome: the `pdf.gs_repair` skip (a word in exponent form is an unknown operator) and the
/// page error `pdf.unsupported`. Catches the gs reading on by default: every conversion and check
/// would read K5 and K6 as gs silently.
#[test]
fn gs_reading_is_off_by_default() {
    let exponent = Page::new(b"1 0 0 0 k .6e2 1E+1 3.e1 3000e-2 re f", b"<<>>").bytes();
    let (outcome, _) = run(&exponent);
    assert!(
        has(&outcome, "pdf.gs_repair", "unknown operator .6e2: skipped"),
        "{:?}",
        outcome.repairs
    );
    // `re` is left short of operands by the unknown exponent words: the drawn skip of S1-153 D4
    // is the only drawn note (a K5 or K6 shape read as gs would add none of its own here, but it
    // would feed `re` its operands and drop this note).
    // Since brief S1-263 (P5-3) the unknown words are drawn notes too (none refuses).
    assert_eq!(
        outcome.drawn,
        vec![
            "unknown operator .6e2: skipped".to_string(),
            "unknown operator 1E+1: skipped".to_string(),
            "unknown operator 3.e1: skipped".to_string(),
            "unknown operator 3000e-2: skipped".to_string(),
            "too few operands for re: operator skipped".to_string(),
        ]
    );
    let form = Page::new(
        b"/X1 Do 1 0 0 0 k 60 60 30 30 re f",
        b"<< /XObject << /X1 5 0 R >> >>",
    )
    .obj(
        5,
        &form(b"0 0 0 1 k 10 10 30 30 re f", None, b" /Filter /XXXDecode"),
    )
    .bytes();
    let mut sink = Recorder::default();
    let error = run_with(&form, Options::default(), &mut sink).expect_err("the page fails");
    assert_eq!(error.kind, ifpdf_model::ErrorKind::Unsupported, "{error}");
    assert!(error.message.contains("/XXXDecode"), "{error}");
}

/// Brief S1-263 P5-3 (measure `p5`, `tfint` = `tfnone`): `Tf` of a `/Font` entry that is not a
/// dictionary gives the outcome of a missing entry: no refused note, the same notes and paints.
/// Catches the `Tf` arm back to the page refusal.
#[test]
fn tf_of_a_non_dictionary_is_a_missing_font() {
    let show = b"BT /F1 12 Tf 10 10 Td (A) Tj ET".as_slice();
    let integer = Page::new(show, b"<< /Font << /F1 9 0 R >> >>")
        .obj(9, b"7")
        .bytes();
    let missing = Page::new(show, b"<< /Font << >> >>").bytes();
    let (got, seen) = run(&integer);
    let (want, twin) = run(&missing);
    let texts = |outcome: &Outcome| {
        let notes = outcome.warnings.iter().chain(&outcome.repairs);
        notes
            .map(|note| (note.code, note.text.clone()))
            .collect::<Vec<_>>()
    };
    assert!(got.refused.is_empty(), "{:?}", got.repairs);
    assert_eq!(texts(&got), texts(&want));
    assert_eq!(seen.paints, twin.paints);
}

/// `/UseCMap` of a CMap stream dictionary (S1-296 measures `s296`, `s296b`, `s296c`): an unknown
/// name, a number, the stream itself and a stream without a mapping are read as no base, noted; a
/// cycle of two is refused; a chain of 128 streams, each stating the same code space, is read, one
/// of 129 is over the limit, also when another font has read its bases before. Catches the stream
/// itself and a cycle confused, repeated code spaces counted, a wrong limit, and a chain built from
/// its tail past the limit, which a code lookup recurses along.
#[test]
fn use_cmap_of_the_dictionary() {
    let map = |base: &str, records: &str| {
        let body = format!(
            "begincmap 1 begincodespacerange <0000> <FFFF> endcodespacerange {records} endcmap"
        );
        stream(format!("/Type /CMap {base}").as_bytes(), body.as_bytes())
    };
    let own = "1 begincidchar <0024> 36 endcidchar";
    // The first stream is object 40, the font shown; the one set before it has object `before`.
    let shown_after = |before: u32, streams: Vec<Vec<u8>>| {
        let font = |encoding: u32| {
            format!(
                "<</Type /Font /Subtype /Type0 /BaseFont /X /Encoding {encoding} 0 R /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /X /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> /FontDescriptor 30 0 R /DW 1000 /W [36 [700]]>>]>>"
            )
        };
        let streams: Vec<_> = (40..).zip(streams).collect();
        let content = b"BT /B 10 Tf /F 10 Tf <0024> Tj ET";
        let page = Page::new(content, b"<</Font <</F 14 0 R /B 15 0 R>>>>")
            .obj(14, font(40).as_bytes())
            .obj(15, font(before).as_bytes())
            .obj(30, DESCRIPTOR)
            .objs(&streams);
        let (outcome, sink) = grab(&page.bytes());
        let glyphs = text_shots(&sink);
        let codes: Vec<_> = glyphs.iter().map(|glyph| (glyph.0, glyph.1)).collect();
        (outcome, codes, sink.fault)
    };
    let shown = |streams| shown_after(40, streams);
    let read = vec![(36, Some(0.7))];
    let junk = stream(b"/Type /CMap", b"no map");
    for (name, streams) in [
        ("is unknown", vec![map("/UseCMap /NoSuchCMap-H", own)]),
        (
            "is neither a name nor a stream",
            vec![map("/UseCMap 5", own)],
        ),
        ("is the stream itself", vec![map("/UseCMap 40 0 R", own)]),
        (
            "is a stream that maps no code",
            vec![map("/UseCMap 41 0 R", own), junk],
        ),
    ] {
        let (outcome, codes, fault) = shown(streams);
        assert_eq!((codes, fault), (read.clone(), None), "{name}");
        let note = format!("{name} (ISO 32000-2 9.7.5.3): read without it");
        assert!(
            has(&outcome, "pdf.gs_repair", &note),
            "{:?}",
            outcome.repairs
        );
    }
    let (_, _, fault) = shown(vec![
        map("/UseCMap 41 0 R", own),
        map("/UseCMap 40 0 R", own),
    ]);
    assert_eq!(fault, Some(CMapFaultKind::Cycle));
    let chain = |hops: u32, before: u32| {
        let bases = (1..=hops).map(|hop| map(&format!("/UseCMap {} 0 R", 40 + hop), ""));
        shown_after(before, bases.chain([map("", own)]).collect())
    };
    let (_, codes, fault) = chain(128, 40);
    assert_eq!((codes, fault), (read, None));
    for before in [40, 41] {
        let (_, _, fault) = chain(129, before);
        assert_eq!(fault, Some(CMapFaultKind::Limit), "after {before}");
    }
}

/// S1-315, T7: an `/OC` that is null, a missing object or no dictionary hides nothing, on a form at
/// `Do`, an annotation and an appearance stream: the paints of the page without the key.
#[test]
fn oc_absent_or_no_dictionary() {
    // `carrier` 0: the form, 1: the annotation, 2: the appearance stream; 9 is a free entry.
    let page = |carrier: usize, oc: &str| {
        let own = |at: usize| match at == carrier {
            true => format!(" {oc}"),
            false => String::new(),
        };
        Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
            .obj(
                10,
                &form(b"0.1 g 0 0 5 5 re f", Some(b"<<>>"), own(0).as_bytes()),
            )
            .obj(
                7,
                format!(
                    "<</Type /Annot /Subtype /Stamp /F 4 /Rect [20 20 30 30] /AP <</N 8 0 R>>{}>>",
                    own(1)
                )
                .as_bytes(),
            )
            .obj(
                8,
                &form(b"0.2 g 0 0 5 5 re f", Some(b"<<>>"), own(2).as_bytes()),
            )
            .obj(20, b"<</Type /OCG /Name (L)>>")
            .page_extra(b" /Annots [7 0 R]")
            .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
            .bytes()
    };
    for (carrier, other) in [(0, "pdf.gs_repair"), (1, "pdf.oc"), (2, "pdf.gs_repair")] {
        let (without, plain) = grab(&page(carrier, ""));
        assert_eq!(plain.shots.len(), 2, "the form and the appearance");
        for (oc, code) in [
            ("/OC null", None),
            ("/OC 9 0 R", Some("pdf.missing_object")),
            ("/OC [20 0 R]", Some(other)),
        ] {
            let (outcome, sink) = grab(&page(carrier, oc));
            let name = format!("carrier {carrier}, {oc}");
            assert_eq!(
                format!("{:?}", sink.shots),
                format!("{:?}", plain.shots),
                "{name}"
            );
            let expected: Vec<_> = codes(&without).into_iter().chain(code).collect();
            assert_eq!(codes(&outcome), expected, "{name}");
        }
    }
}

/// S1-315, T8: two OCMDs with one `/OCGs` and `/P` and their own `/VE` are read apart.
#[test]
fn ocmds_differ_by_expression() {
    let bytes = Page::new(
        b"/OC /a BDC 0 0 5 5 re f EMC /OC /b BDC 0 0 5 5 re f EMC",
        b"<</Properties <</a 21 0 R /b 22 0 R>>>>",
    )
    .obj(20, b"<</Type /OCG /Name (L)>>")
    .obj(21, b"<</Type /OCMD /OCGs 23 0 R /VE [/And 20 0 R]>>")
    .obj(22, b"<</Type /OCMD /OCGs 23 0 R /VE [/Not 20 0 R]>>")
    .obj(23, b"[20 0 R]")
    .catalog_extra(b" /OCProperties <</OCGs [20 0 R] /D <</OFF [20 0 R]>>>>")
    .bytes();
    let (_, sink) = grab(&bytes);
    let visible: Vec<_> = sink.shots.iter().map(|shot| shot.visible).collect();
    assert_eq!(visible, [false, true]);
}
