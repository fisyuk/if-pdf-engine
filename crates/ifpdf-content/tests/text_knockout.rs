//! `TK` set by `gs` inside a text object is ignored (ISO 32000-2 §9.3.8: it "shall be
//! ignored between the BT and ET operators"); other keys of the same `ExtGState` act. Gs
//! mode applies it at once (measurement t5). The contents are the t5 scenes of that script
//! with an embedded TrueType font.
mod common;

use common::*;
use ifpdf_content::{Flow, Interpreter, Options, Outcome, Paint, PaintKind, Sink};

const SANS: &[u8] = include_bytes!("../../ifpdf-font/tests/fixtures/pdfetest-sans.ttf");

/// `/A`: `ca 0.5`; `/N`: `TK false`; `/Y`: `TK true`; `/NA`: `TK false` and `ca 0.25`.
const RESOURCES: &[u8] = b"<</Font <</F 10 0 R>> /ExtGState <</A <</ca 0.5>> /N <</TK false>> \
/Y <</TK true>> /NA <</TK false /ca 0.25>>>>>>";

/// (`TK`, `ca`) of every text show and of every path paint, in order.
#[derive(Default)]
struct Shows {
    text: Vec<(bool, f64)>,
    path: Vec<(bool, f64)>,
}

impl Sink for Shows {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let state = paint.state;
        let shot = (state.text_knockout, state.alpha.fill);
        match paint.kind {
            PaintKind::Text { .. } => self.text.push(shot),
            PaintKind::Path { .. } => self.path.push(shot),
            _ => {}
        }
        Flow::Continue
    }
}

fn scene(content: &[u8]) -> Vec<u8> {
    Page::new(content, RESOURCES)
        .obj(
            10,
            b"<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 73 \
/LastChar 73 /Widths [278] /FontDescriptor 11 0 R>>",
        )
        .obj(
            11,
            b"<</Type /FontDescriptor /FontName /PdfeTestSans /Flags 32 /FontBBox [-200 -300 \
1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 /CapHeight 700 /StemV 80 /FontFile2 12 0 R>>",
        )
        .obj(12, &stream(b"", SANS))
        .bytes()
}

fn shows(content: &[u8], gs_mode: bool) -> (Outcome, Shows) {
    let bytes = scene(content);
    let doc = open(&bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_gs_mode(gs_mode);
    let page = doc.page(1).expect("page 1").expect("page reads");
    let mut sink = Shows::default();
    let outcome = interpreter.run(&page, &mut sink).expect("run");
    (outcome, sink)
}

/// The t5 scenes plus a path fill after `ET`, which shows the state after the text object.
const T5_OUT: &[u8] = b"/A gs /N gs BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET 0 0 5 5 re f";
const T5_IN: &[u8] = b"/A gs BT /N gs /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET 0 0 5 5 re f";
const T5_AFTER: &[u8] = b"/A gs BT /N gs ET BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET 0 0 5 5 re f";
const T5_DEF: &[u8] = b"/A gs BT /F 100 Tf -27.8 Tc 30 10 Td (II) Tj ET 0 0 5 5 re f";
const T5_MID: &[u8] = b"/A gs BT /F 100 Tf -27.8 Tc 30 10 Td (I) Tj /N gs (I) Tj ET 0 0 5 5 re f";

/// (name, content, `TK` at each show, `TK` after `ET`, `tk_in_text`).
type Case = (&'static str, &'static [u8], &'static [bool], bool, u64);
/// (name, content, `TK` at each show, `TK` after `ET`) in gs mode.
type GsCase = (&'static str, &'static [u8], &'static [bool], bool);

#[test]
fn standard_keeps_the_bt_value() {
    // (content, `TK` at each show, `TK` after `ET`, `tk_in_text`); the `BT` value is the
    // initial `true` (§8.4 table 51) except t5_out, where `/N` comes before `BT`.
    let cases: [Case; 5] = [
        ("t5_out", T5_OUT, &[false], false, 0),
        ("t5_in", T5_IN, &[true], true, 1),
        ("t5_after", T5_AFTER, &[true], true, 1),
        ("t5_def", T5_DEF, &[true], true, 0),
        ("t5_mid", T5_MID, &[true, true], true, 1),
    ];
    for (name, content, at_shows, after, count) in cases {
        let (outcome, sink) = shows(content, false);
        let tk: Vec<bool> = sink.text.iter().map(|shot| shot.0).collect();
        assert_eq!(tk, at_shows, "{name}: TK at shows");
        assert_eq!(sink.path.len(), 1, "{name}");
        assert_eq!(sink.path[0].0, after, "{name}: TK after ET");
        assert_eq!(outcome.tk_in_text, count, "{name}: tk_in_text");
    }
}

#[test]
fn same_value_inside_bt_is_not_counted() {
    let (outcome, sink) = shows(
        b"/A gs /N gs BT /N gs /F 100 Tf 30 10 Td (I) Tj ET BT /Y gs ET",
        false,
    );
    assert_eq!(sink.text, [(false, 0.5)]);
    // `/Y` differs from the `BT` value (false): counted once.
    assert_eq!(outcome.tk_in_text, 1);
    let (outcome, _) = shows(b"BT /Y gs /F 100 Tf 30 10 Td (I) Tj ET", false);
    assert_eq!(outcome.tk_in_text, 0, "TK true inside BT with TK true");
}

#[test]
fn other_keys_of_the_same_ext_gstate_apply() {
    let (outcome, sink) = shows(
        b"BT /NA gs /F 100 Tf 30 10 Td (I) Tj ET 0 0 5 5 re f",
        false,
    );
    assert_eq!(
        sink.text,
        [(true, 0.25)],
        "ca applies inside BT, TK does not"
    );
    assert_eq!(sink.path, [(true, 0.25)], "after ET: ca stays, TK stays");
    assert_eq!(outcome.tk_in_text, 1);
}

#[test]
fn gs_mode_applies_at_once() {
    let cases: [GsCase; 5] = [
        ("t5_out", T5_OUT, &[false], false),
        ("t5_in", T5_IN, &[false], false),
        ("t5_after", T5_AFTER, &[false], false),
        ("t5_def", T5_DEF, &[true], true),
        ("t5_mid", T5_MID, &[true, false], false),
    ];
    for (name, content, at_shows, after) in cases {
        let (outcome, sink) = shows(content, true);
        let tk: Vec<bool> = sink.text.iter().map(|shot| shot.0).collect();
        assert_eq!(tk, at_shows, "{name}: TK at shows, gs mode");
        assert_eq!(sink.path[0].0, after, "{name}: TK after ET, gs mode");
        assert_eq!(outcome.tk_in_text, 0, "{name}: gs mode count");
    }
}
