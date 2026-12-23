//! The features `stroke` and `intent` (R2), `i` and an unknown rendering intent (R14), numbers by
//! the gs reading (R15). The expectations are relations: the same as `Real::gs` of `ifpdf-cos`, the
//! same as another path to the same state.
mod common;

use common::*;
use ifpdf_content::{
    Clip, Feature, Flow, Interpreter, Options, Outcome, Paint, PaintKind, Segment, Sink,
};
use ifpdf_model::{Object, Real};

/// A snapshot of the state at path drawing.
#[derive(Clone, Debug, PartialEq)]
struct Shot {
    segments: Vec<Segment>,
    fill: Vec<f64>,
    flatness: f64,
    intent: Vec<u8>,
    width: f64,
    exact: [f64; 6],
    gs: [f32; 6],
    /// The path of the top clip node.
    clip: Vec<Segment>,
    /// The flattening tolerance of the top clip node.
    clip_flatness: Option<f64>,
}

#[derive(Default)]
struct Shots(Vec<Shot>);

impl Sink for Shots {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { path, .. } = &paint.kind {
            let state = paint.state;
            self.0.push(Shot {
                segments: path.segments.clone(),
                fill: state.fill.components.to_vec(),
                flatness: state.flatness,
                intent: state.intent.as_bytes().to_vec(),
                width: state.line.width,
                exact: state.ctm.exact,
                gs: state.ctm.gs,
                clip: match &*state.clip {
                    Clip::Path { path, .. } => path.segments.clone(),
                    _ => Vec::new(),
                },
                clip_flatness: match &*state.clip {
                    Clip::Path { flatness, .. } => Some(*flatness),
                    _ => None,
                },
            });
        }
        Flow::Continue
    }
}

fn shots(content: &[u8], resources: &[u8]) -> (Outcome, Vec<Shot>, Outcome) {
    let bytes = Page::new(content, resources).bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    let inks = interpreter.inks(&page).unwrap();
    (outcome, sink.0, inks)
}

fn shot(content: &[u8]) -> Shot {
    shots(content, b"<<>>").1.remove(0)
}

/// The real of a token by the gs reading through `ifpdf-cos`.
fn gs(lexeme: &str) -> f64 {
    let bytes = Page::new(b"", b"<<>>")
        .page_extra(format!("/X {lexeme}").as_bytes())
        .bytes();
    let doc = open(&bytes);
    let page = doc.page(1).unwrap().unwrap();
    let Some(Object::Real(real)) = page.dict().get(b"X") else {
        panic!("{lexeme}")
    };
    let real: &Real = real;
    let (value, beyond) = real.gs();
    assert!(!beyond);
    f64::from(value)
}

// ---- R2: census features ----

#[test]
fn stroke_feature_marks_visible_stroke_only() {
    for (content, stroke) in [
        (&b"0 0 10 10 re f"[..], false),
        (b"0 0 10 10 re f*", false),
        (b"0 0 10 10 re n", false),
        (b"0 0 10 10 re W n", false),
        (b"0 0 10 10 re S", true),
        (b"0 0 m 10 10 l s", true),
        (b"0 0 10 10 re B", true),
        (b"0 0 10 10 re B*", true),
        (b"0 0 10 10 re b", true),
        (b"0 0 10 10 re b*", true),
    ] {
        let (run, _, inks) = shots(content, b"<<>>");
        let text = String::from_utf8_lossy(content);
        assert_eq!(run.features.contains(&Feature::Stroke), stroke, "{text}");
        assert_eq!(inks.features.contains(&Feature::Stroke), stroke, "{text}");
    }
    // Since step 4 the stroke is ready (R4).
    assert_eq!(Feature::Stroke.task(), "R4");
    assert_eq!(Feature::Stroke.name(), "stroke");
}

/// A stroke in a hidden layer is not a feature: 'a visible stroke' (R2). The same layer switched on
/// is a feature.
#[test]
fn hidden_stroke_is_not_a_feature() {
    for (off, stroke) in [(&b" /OFF [20 0 R]"[..], false), (b"", true)] {
        let bytes = Page::new(
            b"/OC /oc1 BDC 0 0 10 10 re S EMC",
            b"<</Properties <</oc1 20 0 R>>>>",
        )
        .obj(20, b"<</Type /OCG /Name (Layer)>>")
        .catalog_extra(&[&b" /OCProperties <</OCGs [20 0 R] /D <<"[..], off, b">>>>"].concat())
        .bytes();
        let doc = open(&bytes);
        let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
        let page = doc.page(1).unwrap().unwrap();
        let outcome = interpreter.inks(&page).unwrap();
        assert_eq!(outcome.features.contains(&Feature::Stroke), stroke);
    }
}

#[test]
fn intent_feature_from_ri_and_ext_state() {
    let resources = b"<</ExtGState <</P <</RI /Perceptual>> /B <</RI /Bogus>> /N <</LW 2>>>>>>";
    for (content, intent) in [
        (&b"0 0 10 10 re f"[..], false),
        (b"/N gs 0 0 10 10 re f", false),
        (b"/Saturation ri 0 0 10 10 re f", true),
        (b"/Bogus ri 0 0 10 10 re f", true),
        (b"/P gs 0 0 10 10 re f", true),
        (b"/B gs 0 0 10 10 re f", true),
    ] {
        let (run, _, inks) = shots(content, resources);
        let text = String::from_utf8_lossy(content);
        assert_eq!(run.features.contains(&Feature::Intent), intent, "{text}");
        assert_eq!(inks.features.contains(&Feature::Intent), intent, "{text}");
    }
    assert_eq!(Feature::Intent.task(), "R4");
}

//
//
#[test]
fn new_features_come_last() {
    let all = Feature::ALL;
    //
    assert_eq!(
        &all[all.len() - 3..],
        &[Feature::Stroke, Feature::Intent, Feature::StrokePattern]
    );
    assert_eq!(all[all.len() - 4], Feature::InkDrop);
}

// ---- R14 ----

/// `i` greater than 1 is as `1 i`; less is as is; `/FL` is not clamped to one.
#[test]
fn flatness_above_one_is_one() {
    let resources = b"<</ExtGState <</F <</FL 5>>>>>>";
    let flat = |content: &[u8]| shots(content, resources).1.remove(0).flatness;
    assert_eq!(flat(b"2 i 0 0 1 1 re f"), flat(b"1 i 0 0 1 1 re f"));
    assert_eq!(flat(b"100 i 0 0 1 1 re f"), flat(b"1 i 0 0 1 1 re f"));
    assert_eq!(flat(b"0.5 i 0 0 1 1 re f"), gs("0.5"));
    assert_eq!(flat(b"/F gs 0 0 1 1 re f"), 5.0);
    assert_eq!(flat(b"0 0 1 1 re f"), 1.0);
}

/// An unknown name in `ri` and `/RI` is `RelativeColorimetric`, a reset, not the previous one; the
/// other ExtGState keys act (decision 2026-11-28, item 3).
#[test]
fn unknown_intent_resets_to_relative() {
    let resources = b"<</ExtGState <</B <</RI /Bogus /LW 3>>>>>>";
    let take = |content: &[u8]| shots(content, resources);
    let (outcome, shots, _) = take(b"/Perceptual ri /Bogus ri 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"RelativeColorimetric");
    assert!(has(&outcome, "pdf.content", "unknown rendering intent ri"));
    assert!(outcome.repairs.is_empty());
    let (outcome, shots, _) = take(b"/Perceptual ri /B gs 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"RelativeColorimetric");
    assert_eq!(shots[0].width, 3.0);
    assert!(has(&outcome, "pdf.content", "unknown rendering intent /RI"));
    assert!(outcome.repairs.is_empty());
    let (_, shots, _) = take(b"/AbsoluteColorimetric ri 0 0 1 1 re f");
    assert_eq!(shots[0].intent, b"AbsoluteColorimetric");
}

// ---- R15: numbers by the gs reading ----

#[test]
fn path_color_and_cm_numbers_read_like_gs() {
    let shot = shot(
        b"1 0 0 1 0.070588235 0 cm 0.261699855 g 0.070588235 1000010.97 m \
          10 10 l 1 2 3 4 5.000000001 6 c 0.3 0.7 2.000000001 3 re f",
    );
    let (a, b, c) = (gs("0.070588235"), gs("1000010.97"), gs("5.000000001"));
    assert_eq!(
        shot.segments,
        vec![
            Segment::Move(a, b),
            Segment::Line(10.0, 10.0),
            Segment::Curve(1.0, 2.0, 3.0, 4.0, c, 6.0),
            Segment::Rect(gs("0.3"), gs("0.7"), gs("2.000000001"), 3.0),
        ]
    );
    assert_eq!(shot.fill, vec![gs("0.261699855")]);
    // The exact matrix is by the standard, the gs chain is by the gs reading.
    assert_eq!(shot.exact[4], 0.070588235);
    assert_eq!(f64::from(shot.gs[4]), a);
    assert_ne!(shot.gs[4], 0.070588235f64 as f32);
}

/// Beyond the gs reading limit: the exact value and `pdf.gs_limit`; the integer 2³² − 1 is exact
/// and silent.
#[test]
fn beyond_gs_reading_is_exact_with_warning() {
    for (content, value, limit) in [
        (
            &b"3000000000.5 0 m 10 10 l 0 10 l f"[..],
            3_000_000_000.5,
            true,
        ),
        (b"4294967296 0 m 10 10 l 0 10 l f", 4_294_967_296.0, true),
        (b"4294967295 0 m 10 10 l 0 10 l f", 4_294_967_295.0, false),
        (b"-4294967295 0 m 10 10 l 0 10 l f", -4_294_967_295.0, false),
    ] {
        let (outcome, shots, _) = shots(content, b"<<>>");
        let text = String::from_utf8_lossy(content);
        assert_eq!(shots[0].segments[0], Segment::Move(value, 0.0), "{text}");
        assert_eq!(
            has(
                &outcome,
                "pdf.gs_limit",
                "|integer part| ≥ 2^31 (real) or above 2^32 − 1 (integer)"
            ),
            limit,
            "{text}"
        );
    }
}

/// The `/Matrix` and `/BBox` of a form are by the gs reading, as `cm` and `re` (R15).
#[test]
fn form_matrix_reads_like_cm() {
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10.000000001 10] \
          /Matrix [1 0 0 1 0.070588235 0]",
        b"0 0 1 1 re f",
    );
    let bytes = Page::new(b"/F Do", b"<</XObject <</F 10 0 R>>>>")
        .obj(10, &form)
        .bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    interpreter.run(&page, &mut sink).unwrap();
    let direct = shot(b"1 0 0 1 0.070588235 0 cm 0 0 1 1 re f");
    assert_eq!(sink.0[0].gs, direct.gs);
    assert_eq!(sink.0[0].exact, direct.exact);
    assert_eq!(
        sink.0[0].clip,
        vec![Segment::Rect(0.0, 0.0, gs("10.000000001"), 10.0)]
    );
}

/// A clip node carries the flattening tolerance of the moment when the clip was set: for `W n` the
/// state at `n`, for a form BBox the state at `Do`; a later `i` does not change it.
///
#[test]
fn clip_node_keeps_flatness_of_its_moment() {
    let resources = b"<</ExtGState <</F <</FL 5>>>>>>";
    // The last event is a fill; the first one for `W n` is the clip path itself.
    let last = |content: &[u8]| shots(content, resources).1.pop().unwrap();
    let s = last(b"0.5 i 0 0 9 9 re W n 0.25 i 0 0 1 1 re f");
    assert_eq!((s.clip_flatness, s.flatness), (Some(gs("0.5")), gs("0.25")));
    let s = last(b"/F gs 0 0 9 9 re W n 1 i 0 0 1 1 re f");
    assert_eq!((s.clip_flatness, s.flatness), (Some(5.0), 1.0));
    assert_eq!(last(b"0 0 1 1 re f").clip_flatness, None);
    let form = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
        b"1 i 0 0 1 1 re f",
    );
    let bytes = Page::new(b"0.3 i /X Do", b"<</XObject <</X 10 0 R>>>>")
        .obj(10, &form)
        .bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Shots::default();
    interpreter.run(&page, &mut sink).unwrap();
    assert_eq!(sink.0[0].clip_flatness, Some(gs("0.3")));
    assert_eq!(sink.0[0].flatness, 1.0);
}
