//! Line numbers by the gs reading, gs cap and join codes, an integer as a real, ExtGState: the gs
//! order and a stop at the first wrong key, the feature `stroke_pattern`. The expectations are
//! relations: the same as `Real::gs`, the same as another path to the same state (another writing
//! order, a dictionary of only the acting keys).
//!
mod common;

use common::*;
use ifpdf_content::{Feature, Flow, Interpreter, Options, Outcome, Paint, PaintKind, Sink};
use ifpdf_model::{Object, Real};

/// The state of the line and related keys at path drawing.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    width: f64,
    cap: u8,
    join: u8,
    miter: f64,
    dash: (Vec<f64>, f64),
    adjust: Option<bool>,
    flatness: f64,
    overprint: (bool, bool, u8),
    stroke_alpha: f64,
}

#[derive(Default)]
struct Lines(Vec<Line>);

impl Sink for Lines {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { .. } = &paint.kind {
            let s = paint.state;
            self.0.push(Line {
                width: s.line.width,
                cap: s.line.cap,
                join: s.line.join,
                miter: s.line.miter,
                dash: (s.line.dash.array.clone(), s.line.dash.phase),
                adjust: s.stroke_adjust,
                flatness: s.flatness,
                overprint: (s.overprint.stroke, s.overprint.fill, s.overprint.mode),
                stroke_alpha: s.alpha.stroke,
            });
        }
        Flow::Continue
    }
}

fn run_page(page: Page) -> (Outcome, Vec<Line>, Outcome) {
    let bytes = page.bytes();
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut sink = Lines::default();
    let outcome = interpreter.run(&page, &mut sink).unwrap();
    let inks = interpreter.inks(&page).unwrap();
    (outcome, sink.0, inks)
}

/// The state of the first stroke after `content` with the dictionary `/G0`.
fn with_ext(content: &[u8], g0: &str) -> (Outcome, Line) {
    let resources = format!("<</ExtGState <</G0 {g0}>>>>");
    let (outcome, mut lines, _) = run_page(Page::new(content, resources.as_bytes()));
    (outcome, lines.remove(0))
}

fn line(content: &[u8]) -> (Outcome, Line) {
    with_ext(content, "<<>>")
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
    f64::from(real.gs().0)
}

const PATH: &[u8] = b" 0 0 m 10 10 l S";

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

// ---- R10 item 1: numbers by the gs reading ----

#[test]
fn line_numbers_read_like_gs() {
    let (outcome, l) = line(&cat(&[
        b"0.070588235 w 1.000000001 M [0.33333333 0.1] 0.70000001 d",
        PATH,
    ]));
    assert_eq!(l.width, gs("0.070588235"));
    assert_eq!(l.miter, gs("1.000000001"));
    assert_eq!(
        l.dash,
        (vec![gs("0.33333333"), gs("0.1")], gs("0.70000001"))
    );
    assert!(outcome.repairs.is_empty());
    // The same numbers as ExtGState keys.
    let (_, e) = with_ext(
        &cat(&[b"/G0 gs", PATH]),
        "<</LW 0.070588235 /ML 1.000000001 /D [[0.33333333 0.1] 0.70000001]>>",
    );
    assert_eq!((e.width, e.miter, &e.dash), (l.width, l.miter, &l.dash));
    // `/LW` by modulus, silently, as `w` by modulus.
    let (outcome, e) = with_ext(&cat(&[b"/G0 gs", PATH]), "<</LW -6>>");
    let (_, w) = line(&cat(&[b"-6 w", PATH]));
    assert_eq!(e.width, w.width);
    assert!(outcome.warnings.is_empty() && outcome.repairs.is_empty());
}

// ---- R10 items 2–4: cap and join codes ----

#[test]
fn gs_cap_and_join_codes() {
    for (content, cap, join) in [(&b"3 J"[..], 3, 0), (b"3 j", 0, 3), (b"4 j", 0, 4)] {
        let (outcome, l) = line(&cat(&[content, PATH]));
        assert_eq!((l.cap, l.join), (cap, join));
        assert!(has(&outcome, "pdf.content", "an extension (class 2)"));
        assert!(outcome.repairs.is_empty());
    }
    for (g0, cap, join) in [
        ("<</LC 3>>", 3, 0),
        ("<</LJ 3>>", 0, 3),
        ("<</LJ 4>>", 0, 4),
    ] {
        let (outcome, l) = with_ext(&cat(&[b"/G0 gs", PATH]), g0);
        assert_eq!((l.cap, l.join), (cap, join), "{g0}");
        assert!(
            has(&outcome, "pdf.content", "an extension (class 2)"),
            "{g0}"
        );
        assert!(outcome.repairs.is_empty(), "{g0}");
    }
    // Outside the range, fractional: the operator is skipped (the previous value).
    for content in [&b"2 J 4 J"[..], b"2 J 1.5 J", b"2 J -1 J"] {
        let (outcome, l) = line(&cat(&[content, PATH]));
        assert_eq!(l.cap, 2, "{}", String::from_utf8_lossy(content));
        assert!(!outcome.repairs.is_empty());
    }
    for content in [&b"2 j 5 j"[..], b"2 j 2.5 j"] {
        let (outcome, l) = line(&cat(&[content, PATH]));
        assert_eq!(l.join, 2);
        assert!(!outcome.repairs.is_empty());
    }
}

/// An integer written as a real is as an integer, with a warning (class A).
#[test]
fn integral_real_is_integer() {
    for (real, int) in [(&b"1.0 J"[..], &b"1 J"[..]), (b"2.0 j", b"2 j")] {
        let (outcome, a) = line(&cat(&[real, PATH]));
        let (quiet, b) = line(&cat(&[int, PATH]));
        assert_eq!(a, b);
        assert!(has(&outcome, "pdf.content", "an integer written as a real"));
        assert!(outcome.repairs.is_empty() && quiet.warnings.is_empty());
    }
    for (real, int) in [("<</LC 1.0>>", "<</LC 1>>"), ("<</LJ 2.0>>", "<</LJ 2>>")] {
        let (outcome, a) = with_ext(&cat(&[b"/G0 gs", PATH]), real);
        let (_, b) = with_ext(&cat(&[b"/G0 gs", PATH]), int);
        assert_eq!(a, b);
        assert!(has(&outcome, "pdf.content", "an integer written as a real"));
        assert!(outcome.repairs.is_empty());
    }
    // The low 32 bits of a dictionary integer.
    let (_, a) = with_ext(
        &cat(&[b"/G0 gs", PATH]),
        "<</LC 4294967297 /LJ 4294967298>>",
    );
    let (_, b) = with_ext(&cat(&[b"/G0 gs", PATH]), "<</LC 1 /LJ 2>>");
    assert_eq!(a, b);
}

// ---- R10 item 5: the dash ----

#[test]
fn negative_dash_phase_is_accepted() {
    let (outcome, l) = line(&cat(&[b"[4 2] -1 d", PATH]));
    assert_eq!(l.dash, (vec![4.0, 2.0], -1.0));
    assert!(outcome.warnings.is_empty() && outcome.repairs.is_empty());
    let (outcome, e) = with_ext(&cat(&[b"/G0 gs", PATH]), "<</D [[4 2] -1]>>");
    assert_eq!(e.dash, l.dash);
    assert!(outcome.repairs.is_empty());
    // A negative element, all zeros: skipped, the previous dash.
    for content in [&b"[1 1] 0 d [3 -1] 0 d"[..], b"[1 1] 0 d [0 0] 0 d"] {
        let (outcome, l) = line(&cat(&[content, PATH]));
        assert_eq!(l.dash, (vec![1.0, 1.0], 0.0));
        assert!(has_repair(&outcome, "dash"));
    }
    // Extra elements of `/D` are not read (§16.2).
    let (_, a) = with_ext(&cat(&[b"/G0 gs", PATH]), "<</D [[6 3] 0 7]>>");
    let (_, b) = with_ext(&cat(&[b"/G0 gs", PATH]), "<</D [[6 3] 0]>>");
    assert_eq!(a, b);
}

fn has_repair(outcome: &Outcome, text: &str) -> bool {
    outcome.repairs.iter().any(|w| w.text.contains(text))
}

// ---- R10 item 6: the gs order and the stop ----

/// Keys in the gs order with a right and a wrong value; visible in the state.
const KEYS: [(&str, &str, &str); 9] = [
    ("LW", "2", "/Foo"),
    ("LC", "1", "5"),
    ("LJ", "1", "7"),
    ("ML", "1.5", "0.5"),
    ("D", "[[6 3] 0]", "[[0 0] 0]"),
    ("OPM", "1", "2"),
    ("FL", "5", "/x"),
    ("SA", "false", "5"),
    ("CA", "0.5", "/x"),
];

fn dict(items: &[(&str, &str)]) -> String {
    let body: Vec<String> = items.iter().map(|(k, v)| format!("/{k} {v}")).collect();
    format!("<<{}>>", body.join(" "))
}

/// A wrong key among right ones: the keys before it in the gs order act: the same state as a
/// dictionary of only them, in any writing order; the parse is a repair.
#[test]
fn ext_state_stops_at_first_invalid_in_gs_order() {
    let content = cat(&[b"/G0 gs", PATH]);
    for bad in 0..KEYS.len() {
        let items: Vec<(&str, &str)> = KEYS
            .iter()
            .enumerate()
            .map(|(i, (k, good, wrong))| (*k, if i == bad { *wrong } else { *good }))
            .collect();
        let prefix: Vec<(&str, &str)> = KEYS[..bad].iter().map(|(k, g, _)| (*k, *g)).collect();
        let (_, expected) = with_ext(&content, &dict(&prefix));
        for order in [items.clone(), items.iter().rev().copied().collect()] {
            let (outcome, got) = with_ext(&content, &dict(&order));
            assert_eq!(got, expected, "{}", dict(&order));
            assert!(
                has_repair(&outcome, "ExtGState parsing stops"),
                "{}",
                dict(&order)
            );
        }
    }
    // Only `LW 4` acts.
    let (_, a) = with_ext(&content, "<</CA 0.5 /SA false /LC 5 /LW 4>>");
    let (_, b) = with_ext(&content, "<</LW 4>>");
    assert_eq!(a, b);
    // All right: all act, without a repair.
    let all: Vec<(&str, &str)> = KEYS.iter().map(|(k, g, _)| (*k, *g)).collect();
    let (outcome, l) = with_ext(&content, &dict(&all));
    assert!(outcome.repairs.is_empty());
    assert_eq!((l.width, l.cap, l.join, l.miter), (2.0, 1, 1, 1.5));
    assert_eq!(
        (l.adjust, l.flatness, l.stroke_alpha),
        (Some(false), 5.0, 0.5)
    );
}

/// The key links: `/OP` without a `/op` key sets `op` too; a `/op` key in the dictionary, even a
/// wrong one, does not. With `BG2` the `BG` key is not read (it does not stop).
#[test]
fn ext_state_key_links() {
    let content = cat(&[b"/G0 gs", PATH]);
    let (_, l) = with_ext(&content, "<</OP true>>");
    assert_eq!((l.overprint.0, l.overprint.1), (true, true));
    let (outcome, l) = with_ext(&content, "<</OP true /op 5 /FL 5>>");
    assert_eq!((l.overprint.0, l.overprint.1), (true, false));
    assert_eq!(l.flatness, 1.0);
    assert!(has_repair(&outcome, "ExtGState parsing stops"));
    let (outcome, l) = with_ext(&content, "<</BG 5 /BG2 /Default /FL 5>>");
    assert_eq!(l.flatness, 5.0);
    assert!(!has_repair(&outcome, "ExtGState parsing stops"));
}

/// `/LC 3`, `/LJ 4` and `/D` with an extra element act in gs, `/ML 0.5` and a dash of zeros stop
/// the parse: a transparency key after them does not act.
///
#[test]
fn line_keys_against_transparency_keys() {
    let content = cat(&[b"/G0 gs", PATH]);
    let (outcome, l) = with_ext(&content, "<</LC 3 /LJ 4 /D [[4 2] 0 7] /CA 0.5>>");
    assert_eq!(
        (l.cap, l.join, l.dash.clone()),
        (3, 4, (vec![4.0, 2.0], 0.0))
    );
    assert_eq!(l.stroke_alpha, 0.5);
    assert!(outcome.repairs.is_empty());
    assert!(has(&outcome, "pdf.content", "an extension (class 2)"));
    for stop in ["/ML 0.5", "/D [[0 0] 0]"] {
        let (outcome, l) = with_ext(&content, &format!("<<{stop} /CA 0.5>>"));
        assert_eq!(l.stroke_alpha, 1.0, "{stop}");
        assert!(has_repair(&outcome, "ExtGState parsing stops"));
    }
}

// ---- R10 item 8: a stroke by a pattern ----

#[test]
fn stroke_pattern_feature() {
    let shading = b"<</PatternType 2 /Shading <</ShadingType 2 /ColorSpace /DeviceGray \
        /Coords [0 0 10 0] /Function <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>>>>>>";
    let resources = b"<</Pattern <</P1 10 0 R>>>>";
    for (content, expected) in [
        (&b"/Pattern CS /P1 SCN 0 0 m 10 10 l S"[..], true),
        (b"/Pattern CS /P1 SCN 0 0 10 10 re B", true),
        (b"/Pattern cs /P1 scn 0 0 10 10 re f", false),
        (b"/Pattern CS /P1 SCN 0 0 10 10 re f", false),
        (b"0 0 m 10 10 l S", false),
    ] {
        let (run, _, inks) = run_page(Page::new(content, resources).obj(10, shading));
        let text = String::from_utf8_lossy(content);
        assert_eq!(
            run.features.contains(&Feature::StrokePattern),
            expected,
            "{text}"
        );
        assert_eq!(
            inks.features.contains(&Feature::StrokePattern),
            expected,
            "{text}"
        );
    }
    assert_eq!(Feature::StrokePattern.task(), "stroke-pattern");
    assert_eq!(Feature::StrokePattern.name(), "stroke_pattern");
    // R10 item 7: since step 4 'R4'.
    assert_eq!(Feature::Stroke.task(), "R4");
}
