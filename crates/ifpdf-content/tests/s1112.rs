//! S1-112 P1: content gs reads on through. The inputs repeat the cases of the measures of
//! `docs/tasks/S1-112/method` (`s1112_hex`, `s1112_hexend`, `s1112_hexrest`, `s1112_hexmodel`,
//! `s1112_delim`, `s1112_levels`, `s1112_open`); the expectation of a row "as its twin" is the
//! gs outcome of those measures: the page is drawn as the content without the broken token.
mod common;

use common::*;
use ifpdf_content::{
    Feature, Flow, Interpreter, Operator, Options, Outcome, Paint, PaintKind, Scope, Sink,
};

const FONT: &[u8] = b"<< /Font << /H 5 0 R >> >>";
const HELV: &[u8] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
const TEXT: &str = "0 0 0 1 k BT /H 20 Tf 20 100 Td ";
const TAIL: &str = " (AB) Tj ET 1 1 0 0 k 110 110 50 50 re f ";

/// What a run did, without the byte offsets: the operators with their operands, the paints with
/// their glyphs, the entries into nested streams. Two contents that differ by a token the run
/// ignores give the same list.
#[derive(Default)]
struct Seen(Vec<String>);

impl Sink for Seen {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn operator(&mut self, op: &Operator<'_>) -> Flow {
        self.0.push(format!(
            "operator {} {:?} visible {} compat {}",
            String::from_utf8_lossy(op.name),
            op.operands,
            op.visible,
            op.compat
        ));
        Flow::Continue
    }

    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let kind = match &paint.kind {
            PaintKind::Path { .. } => "path".to_string(),
            PaintKind::Text { glyphs, .. } => format!(
                "text {:?}",
                glyphs
                    .iter()
                    .map(|glyph| (glyph.code, glyph.matrix.map(|m| m.exact)))
                    .collect::<Vec<_>>()
            ),
            PaintKind::Image(_) => "image".to_string(),
            PaintKind::Shading { .. } => "shading".to_string(),
        };
        self.0
            .push(format!("paint {kind} visible {}", paint.visible));
        Flow::Continue
    }

    fn enter(&mut self, scope: &Scope<'_>) -> Flow {
        let name = match scope {
            Scope::Page { .. } => "page",
            Scope::Form { .. } => "form",
            _ => "other",
        };
        self.0.push(format!("enter {name}"));
        Flow::Continue
    }
}

/// A page 200 × 200 with the font `/H`; several `parts` are the parts of `/Contents`.
fn page(parts: &[&str]) -> Vec<u8> {
    let parts: Vec<&[u8]> = parts.iter().map(|part| part.as_bytes()).collect();
    Page::parts(&parts, FONT).size(200).obj(5, HELV).bytes()
}

/// The page content `content` that draws the form XObject `/F` (object 9) with the content
/// `inner` wherever it says `/F Do`.
fn with_form(content: &str, inner: &str) -> Vec<u8> {
    Page::new(
        content.as_bytes(),
        b"<< /Font << /H 5 0 R >> /XObject << /F 9 0 R >> >>",
    )
    .size(200)
    .obj(5, HELV)
    .obj(9, &form(inner.as_bytes(), Some(FONT), b""))
    .bytes()
}

/// A run of page 1 with the gs reading `gs`.
fn go(pdf: &[u8], gs: bool) -> (Outcome, Vec<String>) {
    let doc = open(pdf);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("the interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("the page");
    let mut sink = Seen::default();
    let outcome = interpreter
        .run(&page, &mut sink)
        .expect("a run without a refusal");
    (outcome, sink.0)
}

/// Whether the outcome has a `pdf.gs_repair` note with `text`, drawn or refusing as `drawn` says.
fn noted(outcome: &Outcome, text: &str, drawn: bool) -> bool {
    outcome.repairs.iter().any(|note| {
        note.code == "pdf.gs_repair"
            && note.text.contains(text)
            && outcome.drawn.contains(&note.text) == drawn
    })
}

/// Whether the page keeps a refusing kind.
fn refusing(outcome: &Outcome) -> bool {
    outcome.features.contains(&Feature::GsRepair)
        || outcome
            .repairs
            .iter()
            .any(|note| !outcome.drawn.contains(&note.text))
}

/// The page has the drawn notes `texts` and no refusing kind.
fn drawn(outcome: &Outcome, texts: &[&str]) -> bool {
    texts.iter().all(|text| noted(outcome, text, true)) && !refusing(outcome)
}

/// The page has the refusing note `text`.
fn refused(outcome: &Outcome, text: &str) -> bool {
    noted(outcome, text, false) && outcome.features.contains(&Feature::GsRepair)
}

/// The page has the note `text` of a kind that refused the page before brief S1-263 (P5-3:
/// without the stop variant the operator is skipped with its note drawn), and no census flag.
fn skipped(outcome: &Outcome, text: &str) -> bool {
    noted(outcome, text, true) && !outcome.features.contains(&Feature::GsRepair)
}

/// T4 (brief S1-112, D4): an operand fault of `Tj`, `TJ` and too few operands of `"` are a drawn
/// note (measure `s1112_hexend`, `f_*`: gs draws the page as without the operator), at page level
/// and in a form XObject; `'`, the type fault of `"` and any other operator keep the refusing
/// kind (`f_q_*`, `f_dq_name_first`: gs draws otherwise; `Td`: not measured). Outside a text
/// object the fault is drawn the same way and `'` and the type fault of `"` keep "outside a text
/// object" (the coordinator ruling on step 6; measure `s1112_nobt`, `nb_*`). Catches the list
/// widened, the page-level switch used for it, and the check outside a text object lost.
#[test]
fn operand_faults_of_text_showing_operators_are_drawn() {
    const FEW: &str = "too few operands for";
    const KIND: &str = "invalid operand type for";
    const ITEM: &str = "TJ with an element that is neither a string nor a number: skipped";
    let shown: [(&str, &str); 6] = [
        ("Tj", FEW),
        ("5 Tj", KIND),
        ("TJ", FEW),
        ("5 TJ", KIND),
        ("[/N (A)] TJ", ITEM),
        ("3 5 \"", FEW),
    ];
    let kept: [(&str, &str); 4] = [
        ("'", FEW),
        ("5 '", KIND),
        ("/N 5 (A) \"", KIND),
        ("5 Td", FEW),
    ];
    let mut wrong = Vec::new();
    for (case, text) in shown {
        let (outcome, _) = go(&page(&[&format!("{TEXT}{case}{TAIL}")]), false);
        if !drawn(&outcome, &[text]) {
            wrong.push(format!("{case}: {:?}", outcome.repairs));
        }
    }
    let inner = format!("{TEXT}5 Tj{TAIL}");
    let (outcome, _) = go(&with_form("/F Do ", &inner), false);
    if !drawn(&outcome, &[KIND]) {
        wrong.push(format!("5 Tj in a form: {:?}", outcome.repairs));
    }
    let outside = |case: &str| page(&[&format!("0 0 0 1 k /H 20 Tf {case} BT 20 100 Td{TAIL}")]);
    for (case, text) in [("5 Tj", KIND), ("[/N (A)] TJ", ITEM), ("3 5 \"", FEW)] {
        let (outcome, _) = go(&outside(case), false);
        if !drawn(&outcome, &[text]) {
            wrong.push(format!("{case} outside BT: {:?}", outcome.repairs));
        }
    }
    for case in ["5 '", "/N 5 (A) \""] {
        let (outcome, _) = go(&outside(case), false);
        if !skipped(&outcome, "outside a text object: skipped") {
            wrong.push(format!("{case} outside BT: {:?}", outcome.repairs));
        }
    }
    for (case, text) in kept {
        let (outcome, _) = go(&page(&[&format!("{TEXT}{case}{TAIL}")]), false);
        if !skipped(&outcome, text) {
            wrong.push(format!("{case}: {:?}", outcome.repairs));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The notes without those that hold one of `texts`: the code and the text, sorted.
fn others(outcome: &Outcome, texts: &[&str]) -> Vec<(&'static str, String)> {
    let mut notes: Vec<_> = outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|note| !texts.iter().any(|text| note.text.contains(text)))
        .map(|note| (note.code, note.text.clone()))
        .collect();
    notes.sort();
    notes
}

/// "As its twin": the run of `shape` does what the run of `twin`, the content without the broken
/// token, does (the operators with their operands, the paints, the features, the other notes),
/// and has the drawn notes `texts` and no refusing kind.
fn as_twin(shape: &[u8], twin: &[u8], gs: bool, texts: &[&str]) -> Result<(), String> {
    let (got, seen) = go(shape, gs);
    let (want, twin_seen) = go(twin, gs);
    if seen != twin_seen {
        return Err(format!("the run differs: {seen:#?} against {twin_seen:#?}"));
    }
    if !drawn(&got, texts) {
        return Err(format!("notes {:?} drawn {:?}", got.repairs, got.drawn));
    }
    if others(&got, texts) != others(&want, texts) || got.features != want.features {
        return Err(format!(
            "other notes or features differ: {:?} {:?} against {:?} {:?}",
            got.warnings, got.features, want.warnings, want.features
        ));
    }
    Ok(())
}

const CLOSER: &str = "without an opening one: ignored";
const UNKNOWN_RC: &str = "unknown operator }: skipped";
const UNKNOWN_LC: &str = "unknown operator {: skipped";
const FEW_TJ: &str = "too few operands for Tj";

/// T3 (brief S1-112, D1 and D2). Under the gs reading a closing delimiter outside an operand is
/// ignored and the operands before it stay (measure `s1112_delim`: gs draws the page as without
/// the token), at page level, in a form XObject and inside `BX`…`EX`, `}` there too (brief
/// S1-139, D3; measure `s1139_glued`, `bx_close`); `}` after a `{` in its stream is skipped with
/// the operands between them, drawn (`pair_*`, `br_rc*`; brief S1-153, D3 (b)), and ignored after
/// a `{` of another stream (D3 (a)); `{` is a drawn note in every stream (`lc_*`). Without the gs
/// reading `)` and `>` are drawn only with no operand before them. Catches the operands dropped,
/// D1 limited to a level or lost in the compatibility branch, the `}` exception lost, the flag
/// kept run-wide, a repeat of the form skipped.
#[test]
fn closing_delimiters_outside_an_operand_are_ignored() {
    let rect = |token: &str| format!("0 1 1 0 k 20 20 {token} 60 60 re f ");
    let twin = rect("");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    for token in ["]", ">>", "}", ")", ">"] {
        let note = format!("closing delimiter {token} {CLOSER}");
        check(
            token,
            as_twin(&page(&[&rect(token)]), &page(&[&twin]), true, &[&note]),
        );
    }
    check(
        "] in a form",
        as_twin(
            &with_form("/F Do ", &rect("]")),
            &with_form("/F Do ", &twin),
            true,
            &[CLOSER],
        ),
    );
    check(
        "] in BX…EX",
        as_twin(
            &page(&[&format!("BX {} EX", rect("]"))]),
            &page(&[&format!("BX {twin} EX")]),
            true,
            &[CLOSER],
        ),
    );
    check(
        "} in BX…EX",
        as_twin(
            &page(&[&format!("{TEXT}BX (A) }} Tj EX{TAIL}")]),
            &page(&[&format!("{TEXT}BX (A) Tj EX{TAIL}")]),
            true,
            &[CLOSER],
        ),
    );
    // `}` after a `{`: in one stream (skipped), across streams and in a repeat of a form whose
    // first run came before the `{` (ignored).
    let inner = rect("}");
    let after: [(&str, Outcome, &str); 3] = [
        (
            "{ … }",
            go(&page(&["{ 20 20 60 60 } re f "]), true).0,
            UNKNOWN_RC,
        ),
        (
            "{ on the page, } in a form",
            go(&with_form("{ /F Do ", &inner), true).0,
            CLOSER,
        ),
        (
            "/F Do { /F Do in the census",
            {
                let pdf = with_form("/F Do { /F Do ", &inner);
                let doc = open(&pdf);
                let mut interpreter = Interpreter::new(&doc, Options::default())
                    .expect("the interpreter")
                    .value;
                interpreter.set_gs_reading(true);
                let page = doc.page(1).expect("page 1").expect("the page");
                interpreter
                    .census(&page, &mut Seen::default())
                    .expect("a census without a refusal")
            },
            CLOSER,
        ),
    ];
    for (name, outcome, text) in after {
        check(
            name,
            drawn(&outcome, &[text])
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    let open_brace = "0 1 1 0 k 20 20 60 60 re { f ";
    for (name, pdf) in [
        ("{ on the page", page(&[open_brace])),
        ("{ in a form", with_form("/F Do ", open_brace)),
    ] {
        let (outcome, _) = go(&pdf, true);
        check(
            name,
            drawn(&outcome, &[UNKNOWN_LC])
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    // Without the gs reading.
    let (outcome, _) = go(&page(&[") 0 1 1 0 k 20 20 60 60 re f "]), false);
    check(
        ") with no operand, the reading off",
        drawn(&outcome, &["unknown operator ): skipped"])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    for (content, text) in [
        (
            "0 1 1 ) 0 k 20 20 60 60 re f ",
            "unknown operator ): skipped",
        ),
        (
            "0 1 1 > 0 k 20 20 60 60 re f ",
            "unknown operator >: skipped",
        ),
        (rect("]").as_str(), "unknown operator ]: skipped"),
    ] {
        let (outcome, _) = go(&page(&[content]), false);
        check(
            content,
            skipped(&outcome, text)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const FG: &str = "unknown operator fg: read as the operators f g: g skipped without operands";

/// The outcome of page 1 of a document opened with the stop variant of the gs reading.
fn stop_outcome(pdf: &[u8]) -> Outcome {
    let bytes = ifpdf_model::Bytes::from(pdf.to_vec());
    let doc = ifpdf_model::Document::open_gs_reading_stop(
        bytes,
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("the interpreter")
        .value;
    interpreter.set_gs_reading(true);
    let page = doc.page(1).expect("page 1").expect("the page");
    interpreter
        .run(&page, &mut Seen::default())
        .expect("a run without an error")
}

const READ_ON: &str =
    "hexadecimal string with an invalid character: no operand, read on after its bad pair";
const NOT_PARSED: &str = "operand not parsed: invalid character in a hexadecimal string";
const TJ_SKIPPED: &str = "operator Tj skipped: operand not parsed";
const RECT: &str = "20 20 60 60 re f ";

/// T2 (brief S1-139, D2 and D3; measure `s1139_glued`). Under the gs reading a token of operators
/// of Table A.1 written together is read by the shapes of its splits: (a) the one split, every part
/// taking no operands, the stack empty, runs as the parts (the note names the split); (b) a first
/// part taking operands is skipped with the operands before it; (c) a first part taking none and a
/// later one taking some is skipped, refusing with the never-stops mark; (d) splits of two shapes
/// refuse without it. T4 of S1-149 (D3): (a') operands before (a) run the parts, dropped; (a'')
/// `BX` as a part; (e) two parts with operands before them run the first, the second skipped,
/// stopping under the switch; (g) `EIQ` at the end of an unfiltered image as `EI Q`, `EIw` and a
/// filtered image as before; `nBI` refusing; inside `BX`…`EX` (a) is skipped by the standard and
/// never stops. Catches (a') for a two-split or three-part token, `BX`/`EX` parts classed outside
/// `BX`…`EX` inside it, (e) running the second part, (g) accepting an operator that takes
/// operands or `EIQ` in the search, `BI` as a part. `}` after a `{` inside `BX`…`EX` drops the
/// operands, so the `re` after it refuses without the mark. Catches a wrong split (`W*n` read as
/// `W` `*n`), a two-shape token classed by one split, (a) drawn with operands on the stack, (b)
/// keeping its operands, (c) drawn, the S1-130 row 4 flag left on.
#[test]
fn glued_tokens_as_gs() {
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let rect = "0 1 1 0 k 20 20 60 60 re ";
    let blue = " 1 1 0 0 k 110 110 50 50 re f";
    let parts: [(&str, &str, &str, &str); 3] = [
        ("q {rect}fQ{blue}", "q {rect}f Q{blue}", "fQ", "f Q"),
        (
            "q {rect}W*n 0 0 200 200 re f Q",
            "q {rect}W* n 0 0 200 200 re f Q",
            "W*n",
            "W* n",
        ),
        (
            "q q {rect}nQQ{blue}",
            "q q {rect}n Q Q{blue}",
            "nQQ",
            "n Q Q",
        ),
    ];
    for (shape, twin, token, split) in parts {
        let fill = |text: &str| text.replace("{rect}", rect).replace("{blue}", blue);
        let note = format!("unknown operator {token}: read as the operators {split}");
        check(
            token,
            as_twin(
                &page(&[&fill(shape)]),
                &page(&[&fill(twin)]),
                true,
                &[&note],
            ),
        );
    }
    check(
        "reS",
        as_twin(
            &page(&[&format!("0 1 1 0 k 20 20 60 60 reS{blue}")]),
            &page(&[&format!("0 1 1 0 k{blue}")]),
            true,
            &["unknown operator reS: skipped"],
        ),
    );
    check(
        "TjET",
        as_twin(
            &page(&[&format!("{TEXT}(A) TjET{TAIL}")]),
            &page(&[&format!("{TEXT}{TAIL}")]),
            true,
            &["unknown operator TjET: skipped"],
        ),
    );
    // T4 of S1-149 (D3; measure `s1149_a`, `g_*`: gs draws page 1 as page 2, the parts).
    let image = |end: &str, keys: &str| {
        format!("q 100 0 0 100 50 50 cm BI /W 2 /H 2 /BPC 8 /CS /G{keys} ID {end}{blue}")
    };
    let rows: [(&str, String, String, String); 5] = [
        (
            "1 fQ",
            format!("q {rect}1 fQ{blue}"),
            format!("q {rect}f Q{blue}"),
            "unknown operator fQ: read as the operators f Q; the operands before it dropped".into(),
        ),
        (
            "BXq",
            format!("BXq {rect}f Q EX{blue}"),
            format!("BX q {rect}f Q EX{blue}"),
            "unknown operator BXq: read as the operators BX q".into(),
        ),
        (
            "0.5 fg",
            format!("{rect}0.5 fg{blue}"),
            format!("{rect}f{blue}"),
            FG.into(),
        ),
        (
            "Qcm",
            format!("q {rect}f 0.5 0 0 0.5 0 0 Qcm{blue}"),
            format!("q {rect}f Q{blue}"),
            "unknown operator Qcm: read as the operators Q cm: cm skipped without operands".into(),
        ),
        (
            "EIQ",
            image("abcd EIQ", ""),
            image("abcd EI Q", ""),
            "inline image ended by EIQ: read as EI Q".into(),
        ),
    ];
    for (name, shape, twin, note) in rows {
        check(
            name,
            as_twin(&page(&[&shape]), &page(&[&twin]), true, &[&note]),
        );
    }
    let stopped = stop_outcome(&page(&[&format!("{rect}0.5 fg{blue}")]));
    if !refused(&stopped, FG)
        || !stopped
            .repairs
            .iter()
            .any(|n| n.text.ends_with(ifpdf_model::GS_STOP))
    {
        wrong.push(format!("0.5 fg under the switch: {:?}", stopped.repairs));
    }
    // Not `EI`: glued to an operator taking operands (the content goes on right after the W·H
    // bytes, S1-309-P2), and a filtered image, cut as before.
    for (name, content, text) in [
        (
            "EIw",
            image("abcd EIw 1 w", ""),
            "inline image without EI: content read on after its W·H bytes",
        ),
        (
            "> EIQ",
            image("61626364> EIQ", " /F /AHx"),
            "inline image without EI at the end of the stream",
        ),
    ] {
        let (outcome, _) = go(&page(&[&content]), true);
        let mut notes = outcome.warnings.iter().chain(&outcome.repairs);
        let missing = notes.any(|note| note.text.contains(text));
        if !missing || outcome.repairs.iter().any(|n| n.text.contains("ended by")) {
            wrong.push(format!(
                "{name}: {:?} {:?}",
                outcome.warnings, outcome.repairs
            ));
        }
    }
    // Inside `BX`…`EX`: skipped by the standard, never stopping.
    let shape = page(&[&format!("q {rect}BX fQ EX f Q{blue}")]);
    let (got, seen) = go(&shape, true);
    let (_, twin) = go(&page(&[&format!("q {rect}BX EX f Q{blue}")]), true);
    let by_standard = |outcome: &Outcome| {
        outcome.warnings.iter().any(|note| {
            note.code == "pdf.by_standard"
                && note.text
                    == "by the standard (ISO 32000-2 §7.8.2): unknown operator fQ in BX…EX skipped"
        })
    };
    let stopped = stop_outcome(&shape);
    if seen != twin || !by_standard(&got) || refusing(&got) || refusing(&stopped) {
        wrong.push(format!(
            "BX fQ EX: {:?} {:?}",
            got.warnings, stopped.repairs
        ));
    }
    // Refusing: the input, the text of its note, whether it has the never-stops mark.
    let refusing: [(&str, String, &str, bool); 3] = [
        (
            "fill",
            format!("{rect}fill n{blue}"),
            "unknown operator fill: skipped",
            true,
        ),
        (
            "nBI",
            format!("{rect}nBI{blue}"),
            "unknown operator nBI: skipped",
            false,
        ),
        (
            "BTf",
            format!("{rect}BTf{blue}"),
            "unknown operator BTf: skipped",
            false,
        ),
    ];
    // `re` short of operands after a `}` in `BX`…`EX` is drawn since S1-153 D4 (`rc_bx_args`).
    let (outcome, _) = go(
        &page(&[&format!("BX 0 1 1 0 k {{ 20 20 }} 60 60 re f EX{blue}")]),
        true,
    );
    if !drawn(&outcome, &["too few operands for re"]) {
        wrong.push(format!("{{ 20 20 }} in BX…EX: {:?}", outcome.repairs));
    }
    for (name, content, text, lenient) in refusing {
        let (outcome, _) = go(&page(&[&content]), true);
        let marked = outcome.lenient.iter().any(|note| note.contains(text));
        if !skipped(&outcome, text) || marked != lenient {
            wrong.push(format!(
                "{name}: {:?} lenient {:?}",
                outcome.repairs, outcome.lenient
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T2 (brief S1-112, D3). Under the gs reading a hexadecimal string with an invalid character
/// that is itself an operand is no operand, and the content is read on after its bad pair
/// (measures `s1112_hex`, `s1112_hexrest`, `s1112_hexmodel`: gs draws the page as the twin), at
/// page level, in a form XObject and in a later part of `/Contents`; a shape the measures do not
/// cover keeps the refusing note: a string inside an array, a string cut by a boundary of the
/// parts, a step of the rest that runs past the `>` of the string (until S1-165).
/// Without the gs reading R3 of S1-109 stays, for a string the reading closes and no boundary
/// cuts. T7 of S1-160 (D5; measure `s1160_more`, `x_lit2`, `x_arr2`, `x_com2`): a literal string,
/// an array or a comment of the rest past the `>` is read whole, the rest ends there; with the
/// stop variant the page content ends at that step, nothing of the text object shown.
/// T5 of S1-165 (D4; measure `s1165_main`, `hx_*`): a dictionary, a dictionary or a hexadecimal
/// string after the comment, a nested bad string and inline image data are read past the `>`
/// likewise; an unclosed literal string is the rest of the stream; a comment at the end of the
/// stream ends it; a hexadecimal string open at the end of a part is dropped and the next part
/// read on its own. With the stop variant each ends the page content in a text object and
/// refuses outside one. Only a string inside an array and a rest inside an array keep the
/// refusing note.
#[test]
fn bad_hexadecimal_string_is_read_on_through() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let twins: [(&str, String, String, &[&str]); 8] = [
        (
            "after an operand",
            text("(A) <48G5> Tj"),
            text("(A) Tj"),
            &[READ_ON],
        ),
        ("first", text("<48G5> (A) Tj"), text("(A) Tj"), &[READ_ON]),
        (
            "the only operand",
            text("<48G5> Tj"),
            text("Tj"),
            &[READ_ON, FEW_TJ],
        ),
        (
            "a number in the rest",
            text("(A) <G865> Tj"),
            text("(A) 865 > Tj"),
            &[READ_ON],
        ),
        (
            "white space before the >",
            text("(A) <G865 > Tj"),
            text("(A) 865 > Tj"),
            &[READ_ON],
        ),
        (
            "a literal string in the rest",
            text("<G(B)> Tj"),
            text("(B) > Tj"),
            &[READ_ON],
        ),
        (
            "an operator in the rest",
            format!("<48G5 0 1 1 0 k> {RECT}"),
            format!("0 1 1 0 k > {RECT}"),
            &[READ_ON],
        ),
        (
            "an operator in the rest, the last bytes",
            format!("{RECT}<48G5 0 1 1 0 k>"),
            format!("{RECT}0 1 1 0 k >"),
            &[READ_ON],
        ),
    ];
    for (name, shape, twin, notes) in &twins {
        check(name, as_twin(&page(&[shape]), &page(&[twin]), true, notes));
    }
    // D5 of S1-160: read past the `>`; each comment row its text without `<48G5 %> Tj` and the
    // line break (the `>` forgotten, the `5` skipped with its bad pair).
    const PAST: &str = "read past its >";
    let read: [(&str, String, String); 9] = [
        (
            "an array past >",
            text("<G[(B> Tj)] TJ"),
            text("[(B> Tj)] TJ"),
        ),
        (
            "a literal string past >",
            text("(A) <48G ((B>)) > Tj"),
            text("(A) (B>) ) > Tj"),
        ),
        (
            "a comment past >",
            text("(A) <48G5 %> Tj\n(B) Tj"),
            text("(A) (B) Tj"),
        ),
        (
            "a comment past > before an operator",
            text("(A) <48G5 %> Tj\nTj"),
            text("(A) Tj"),
        ),
        (
            "a comment past > before a delimiter",
            text("(A) <48G5 %> Tj\n] Tj"),
            text("(A) ] Tj"),
        ),
        // D4 (a) to (c) of S1-165 (measure `s1165_main`, `hx_dict`, `hx_dictc`, `hx_hexc`,
        // `hx_nest`).
        (
            "a dictionary past >",
            text("(A) <48G 5<</A (>)>> > Tj"),
            text("(A) <</A (>)>> > Tj"),
        ),
        (
            "a dictionary past > after a comment",
            text("(A) <48G5 %> Tj\n<</A 1>> Tj"),
            text("(A) <</A 1>> Tj"),
        ),
        (
            "a hexadecimal string past > after a comment",
            text("(A) <48G5 %> Tj\n<41> Tj"),
            text("(A) <41> Tj"),
        ),
        (
            "a nested bad string",
            text("(A) <G<G5> (B) Tj"),
            text("(A) 5 > (B) Tj"),
        ),
    ];
    for (name, shape, twin) in &read {
        check(
            name,
            as_twin(&page(&[shape]), &page(&[twin]), true, &[READ_ON, PAST]),
        );
        let mut seen = Seen::default();
        let got = run_into(&page(&[shape]), true, true, &mut seen);
        if !cut(&got, PAST) || seen.0.iter().any(|line| line.starts_with("paint")) {
            check(
                &format!("stop, {name}"),
                Err(format!("{:?} {:?}", seen.0, got.repairs)),
            );
        }
    }
    let (_, shape, twin, notes) = &twins[0];
    check(
        "in a form",
        as_twin(
            &with_form("/F Do ", shape),
            &with_form("/F Do ", twin),
            true,
            notes,
        ),
    );
    let tail = |case: &str| format!("{case}{TAIL}");
    check(
        "in the second part",
        as_twin(
            &page(&[TEXT, &tail("(A) <48G5> Tj")]),
            &page(&[TEXT, &tail("(A) Tj")]),
            true,
            notes,
        ),
    );
    // D4 (d), (f), (e), (g) of S1-165 (measure `s1165_main`, `hx_img`, `hx_comend`, `hx_lit`,
    // `hx_cut2`): outside a text object the stop variant refuses.
    const IMAGE: &str = "BI /W 1 /H 1 /BPC 8 /CS /G ID > EI ";
    let outside: [(&str, String, String); 2] = [
        (
            "an inline image past >",
            format!("{RECT}<G {IMAGE}{RECT}"),
            format!("{RECT}{IMAGE}{RECT}"),
        ),
        (
            "a comment past > at the end of the stream",
            format!("{RECT}(A) <48G5 %>"),
            format!("{RECT}(A)"),
        ),
    ];
    for (name, shape, twin) in &outside {
        let shape = page(&[shape]);
        check(
            name,
            as_twin(&shape, &page(&[twin]), true, &[READ_ON, PAST]),
        );
        if !stopped(&stop_outcome(&shape), PAST) {
            check(&format!("stop, {name}"), Err(String::new()));
        }
    }
    let ends: [(&str, Vec<u8>, Vec<u8>, &str); 2] = [
        (
            "an unclosed literal string past >",
            page(&[&format!("{TEXT}<G(B> Tj")]),
            page(&[TEXT]),
            PAST,
        ),
        (
            "cut by a boundary",
            page(&[&format!("{TEXT}<48"), &tail("G5> Tj")]),
            page(&[&tail(TEXT)]),
            "hexadecimal string cut by the end of a /Contents part: dropped",
        ),
    ];
    for (name, shape, twin, note) in &ends {
        let (got, seen) = go(shape, true);
        let (_, twin_seen) = go(twin, true);
        if painted(&seen) != painted(&twin_seen) || !drawn(&got, &[note]) {
            check(name, Err(format!("{seen:#?} {:?}", got.repairs)));
        }
        let mut seen = Seen::default();
        let got = run_into(shape, true, true, &mut seen);
        if !cut(&got, note) || seen.0.iter().any(|line| line.starts_with("paint")) {
            check(
                &format!("stop, {name}"),
                Err(format!("{:?} {:?}", seen.0, got.repairs)),
            );
        }
    }
    // Not read on: the refusing note of the string.
    let kept: [(&str, Vec<u8>); 2] = [
        // S1-127: the array closes before the `>` of its string.
        ("inside an array", page(&[&text("[(A) <G]> (B)] TJ")])),
        (
            "a rest inside an array",
            page(&[&text("[(A) <48G ((B>))>] TJ")]),
        ),
    ];
    for (name, pdf) in &kept {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            skipped(&outcome, NOT_PARSED)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    // Without the gs reading.
    let (outcome, _) = go(&page(&[&text("<48G5> Tj")]), false);
    check(
        "the reading off, the only operand of Tj",
        drawn(&outcome, &[NOT_PARSED, TJ_SKIPPED])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    let off: [(&str, Vec<u8>); 3] = [
        ("<G(B)> Tj", page(&[&text("<G(B)> Tj")])),
        ("(A) <48G5> Tj", page(&[&text("(A) <48G5> Tj")])),
        (
            "<48 | G5> Tj",
            page(&[&format!("{TEXT}<48"), &tail("G5> Tj")]),
        ),
    ];
    for (name, pdf) in &off {
        let (outcome, _) = go(pdf, false);
        check(
            &format!("the reading off, {name}"),
            skipped(&outcome, NOT_PARSED)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const HEX_ITEM: &str = "hexadecimal string with an invalid character inside an array or a dictionary: \
                        no item, read on after its bad pair";
const CLOSED: &str = "operand not parsed: hexadecimal string with an invalid character closed by >> \
                      inside an array";

/// T2 (brief S1-127, D2). Under the gs reading a hexadecimal string with an invalid character
/// inside an array or a dictionary operand is read on by `ifpdf-cos` and the page is drawn as its
/// twin (measures `s1127_inner`, `s1127_levels`: gs draws page 1 as page 2), in a text object, a
/// form XObject and the dictionary of an inline image, the note at the string; `>>` at the `>` of
/// such a string inside the array that is the operand skips the operator (`t_gt_dbl`: gs draws the
/// content without the `TJ`). An operand that a boundary of the `/Contents` parts cuts, and a
/// composite read inside the rest of a string that is itself an operand, keep the refusal; the
/// reading off keeps it everywhere. Catches a page-level gate, the inline image site not switched,
/// its offset not mapped or its buffer without the white space, the cut check off at the run site,
/// the warning mapped before the S1-112 limit of the rest or passed to `Run::note`, and the `>>`
/// failure or its skip note refusing, or the frame not poisoned by it.
#[test]
fn bad_hexadecimal_string_inside_an_array_or_a_dictionary_is_read_on() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let tail = |case: &str| format!("{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let shape = text("[(A) <4Z> <G(B)> (C)] TJ");
    let twin = text("[(A) (B) (C)] TJ");
    check(
        "TJ in a text object",
        as_twin(&page(&[&shape]), &page(&[&twin]), true, &[HEX_ITEM]),
    );
    check(
        "TJ in a form",
        as_twin(
            &with_form("/F Do ", &shape),
            &with_form("/F Do ", &twin),
            true,
            &[HEX_ITEM],
        ),
    );
    let image = |dict: &str| format!("{RECT}BI /W 2 /H 2 /BPC 8 /CS /G {dict}ID abcd EI {RECT}");
    for (name, dict, string) in [
        ("an inline image, /D [<Z1> 0]", "/D [<Z1> 0] ", "<Z1>"),
        ("an inline image, /D <G[1 0]>ID", "/D <G[1 0]>", "<G["),
    ] {
        let content = image(dict);
        let twin = image("/D [1 0] ");
        let mut result = as_twin(&page(&[&content]), &page(&[&twin]), true, &[HEX_ITEM]);
        let (outcome, _) = go(&page(&[&content]), true);
        let offsets: Vec<_> = outcome
            .repairs
            .iter()
            .filter(|note| note.text.contains(HEX_ITEM))
            .map(|note| note.offset)
            .collect();
        if result.is_ok() && offsets != [content.find(string)] {
            result = Err(format!("the note at {offsets:?}"));
        }
        check(name, result);
    }
    check(
        "TJ with >> at the >",
        as_twin(
            &page(&[&text("[(A) <G(B)>> (C)] TJ")]),
            &page(&[&text("")]),
            true,
            &[CLOSED, CLOSER, "operator TJ skipped: operand not parsed"],
        ),
    );
    // Refused: the operand cut by a boundary of the parts.
    let cut: [(&str, Vec<u8>, &str); 2] = [
        (
            "[(A) <4 | Z> (B)] TJ",
            page(&[&format!("{TEXT}[(A) <4"), &tail("Z> (B)] TJ")]),
            NOT_PARSED,
        ),
        (
            "[(A) | <G(B)>> (C)] TJ",
            page(&[&format!("{TEXT}[(A)"), &tail(" <G(B)>> (C)] TJ")]),
            CLOSED,
        ),
    ];
    for (name, pdf, note) in &cut {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            skipped(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    // Refused: an array unclosed at the end of the last part after a read-on (not measured; the
    // diff review of `P1`, item 1), not dropped as class 2.
    let (outcome, _) = go(&page(&[&format!("{RECT}[<4Z> 12")]), true);
    check(
        "RECT [<4Z> 12 at the end",
        skipped(&outcome, NOT_PARSED)
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Refused: an array read inside the rest of a string that is itself the operand.
    let (outcome, _) = go(&page(&[&text("<G[<4Z>]> TJ")]), true);
    let item = outcome
        .repairs
        .iter()
        .any(|note| note.text.contains(HEX_ITEM));
    check(
        "<G[<4Z>]> TJ",
        (skipped(&outcome, NOT_PARSED) && noted(&outcome, READ_ON, true) && !item)
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Without the gs reading.
    let off: [(&str, Vec<u8>, &str); 2] = [
        (
            "[(A) <G(B)> (C)] TJ",
            page(&[&text("[(A) <G(B)> (C)] TJ")]),
            NOT_PARSED,
        ),
        (
            "an inline image, /D [<Z1> 0]",
            page(&[&image("/D [<Z1> 0] ")]),
            "inline image dictionary not parsed",
        ),
    ];
    for (name, pdf, note) in &off {
        let (outcome, _) = go(pdf, false);
        check(
            &format!("the reading off, {name}"),
            skipped(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const UNPAIRED: &str = "dictionary whose items do not pair: dropped";
const UNPAIRED_ITEM: &str =
    "dictionary whose items do not pair inside an array or a dictionary: no item";
const UNPAIRED_IMAGE: &str = "inline image dictionary whose items do not pair: not drawn";
const NO_BMC: &str = "EMC without BMC (class 2)";

/// T2 (brief S1-137, D1 to D4; measures `s1137_twin`, `s1137_skip`: gs draws page 1 as page 2).
/// Under the gs reading a dictionary whose items do not pair is dropped and the content read on
/// after its `>>`: as an operand it is no operand, `BDC` left with only its tag is skipped, the
/// operators beside it run with the operands they have; inside an array or a dictionary it is no
/// item; an inline image with such a dictionary is not drawn, also in a text object (S1-165
/// D3 (b)); at the end of the content it gets
/// the drop note, not class 2. `>>` at the `>` of a bad string in a nested array whose items do
/// not pair drops that array. Refused as before: another operator left without operands, `BDC`
/// with an empty stack at the drop, the operand cut by a boundary of the parts (an array held by a dictionary: S1-149 D2 (b) reads it). Catches the frame poisoned by the drop,
/// the `BDC` flag reaching another operator, not reaching `BDC` or set with an empty stack, the
/// whole operand dropped for a nested drop, the inline site not switched or drawn in a text
/// object, the end branch before the drop, the cut check off, D2 not reaching the run.
#[test]
fn unpaired_dictionary_is_dropped() {
    let text = |case: &str| format!("{TEXT}{case}{TAIL}");
    let mut wrong = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| {
        if let Err(text) = result {
            wrong.push(format!("{name}: {text}"));
        }
    };
    let class2 = |pdf: &[u8], note: &str| {
        let (outcome, _) = go(pdf, true);
        outcome.warnings.iter().any(|warning| warning.text == note)
    };
    let image = |dict: &str| format!("BI /W 2 /H 2 /BPC 8 /CS /G {dict}ID abcd EI ");
    let twins: [(&str, String, String, &[&str]); 7] = [
        (
            "/P << /A >> BDC",
            format!("/P << /A >> BDC {RECT}EMC"),
            format!("{RECT}EMC"),
            &[UNPAIRED, "too few operands for BDC"],
        ),
        (
            "<< /A >> re",
            "<< /A >> 0 0 10 10 re f".into(),
            "0 0 10 10 re f".into(),
            &[UNPAIRED],
        ),
        (
            "<< /A >> beside re",
            "0 0 10 10 << /A >> re f".into(),
            "0 0 10 10 re f".into(),
            &[UNPAIRED],
        ),
        (
            "/P << /A [<< /B >>] >> BDC",
            format!("/P << /A [<< /B >>] >> BDC {RECT}EMC"),
            format!("/P << /A [] >> BDC {RECT}EMC"),
            &[UNPAIRED_ITEM],
        ),
        (
            "TJ in a text object",
            text("[(A) << /B >> (C)] TJ"),
            text("[(A) (C)] TJ"),
            &[UNPAIRED_ITEM],
        ),
        (
            "an inline image with /X",
            format!("{}{RECT}", image("/X ")),
            RECT.into(),
            &[UNPAIRED_IMAGE],
        ),
        (
            "[12 [<G6>> 3]] 0 d",
            "[12 [<G6>> 3]] 0 d 10 10 m 100 100 l S".into(),
            "[12 3] 0 d 10 10 m 100 100 l S".into(),
            &[HEX_ITEM, CLOSER],
        ),
    ];
    for (name, shape, twin, texts) in &twins {
        check(name, as_twin(&page(&[shape]), &page(&[twin]), true, texts));
    }
    let (bdc, nested) = (&twins[0].1, &twins[3].1);
    check(
        "/P << /A >> BDC: EMC without BMC",
        class2(&page(&[bdc]), NO_BMC)
            .then_some(())
            .ok_or_else(|| "no class 2 note".to_owned()),
    );
    check(
        "/P << /A [<< /B >>] >> BDC: no EMC without BMC",
        (!class2(&page(&[nested]), NO_BMC))
            .then_some(())
            .ok_or_else(|| "a class 2 note".to_owned()),
    );
    let end = format!("{RECT}<< /A >>");
    let mut result = as_twin(&page(&[&end]), &page(&[RECT]), true, &[UNPAIRED]);
    if result.is_ok() && class2(&page(&[&end]), "(class 2)") {
        result = Err("a class 2 note".to_owned());
    }
    check("<< /A >> at the end", result);
    // `re` short of operands is drawn since S1-153 D4.
    let (outcome, _) = go(&page(&["0 0 << /A >> 10 re f"]), true);
    check(
        "0 0 << /A >> 10 re f",
        drawn(&outcome, &["too few operands for re"])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // The inline image in a text object is drawn since S1-165 D3 (b).
    let (outcome, _) = go(&page(&[&format!("BT {}ET {RECT}", image("/X "))]), true);
    check(
        "an inline image with /X in a text object",
        drawn(&outcome, &[UNPAIRED_IMAGE])
            .then_some(())
            .ok_or(format!("{:?}", outcome.repairs)),
    );
    // Refused as before.
    let refusals: [(&str, Vec<u8>, &str); 3] = [
        (
            "<< /A >> /P BDC",
            page(&[&format!("<< /A >> /P BDC {RECT}EMC")]),
            "too few operands for BDC",
        ),
        (
            // A `>>` inside the region closes the dictionary before its end (diff review P1,
            // item 3): not measured, refused.
            "an inline image with /X >> inside its dictionary",
            page(&[&format!("{}{RECT}", image("/X >> /Y 1 "))]),
            "inline image dictionary not parsed",
        ),
        (
            "/P << /A | >> BDC",
            page(&["/P << /A", &format!(" >> BDC {RECT}EMC")]),
            "operand not parsed: dictionary whose items do not pair",
        ),
    ];
    for (name, pdf, note) in &refusals {
        let (outcome, _) = go(pdf, true);
        check(
            name,
            skipped(&outcome, note)
                .then_some(())
                .ok_or(format!("{:?}", outcome.repairs)),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T6 (brief S1-149, D1; measures `s1149_end`, `s1149_more` `z_nul_end`: gs draws the page as
/// without the operand, exit 0 with and without `-dPDFSTOPONERROR`). A closed operand that fails
/// as the last token of the content is dropped by the class-2 note of the end of the stream, which
/// names the failure; an unclosed array there keeps the unclosed note. Catches the branch keyed on
/// the position only. Since S1-153 D5 (a) `/A#00` reads as a name under the gs reading: the note of
/// operands without an operator.
#[test]
fn end_of_stream_note_names_the_failure() {
    let fill = "0 1 1 0 k 20 20 60 60 re f ";
    let mut wrong = Vec::new();
    for (tail, text) in [
        (
            "/A#00",
            "operands without an operator at the end of the stream (class 2)",
        ),
        (
            "[1 2",
            "unclosed array or dictionary at the end of the stream dropped (class 2)",
        ),
    ] {
        let (outcome, seen) = go(&page(&[&format!("{fill}{tail}")]), true);
        let (_, twin) = go(&page(&[fill]), true);
        let noted = outcome
            .warnings
            .iter()
            .any(|note| note.code == "pdf.content" && note.text == text);
        if !noted || refusing(&outcome) || seen != twin {
            wrong.push(format!("{tail}: {:?}", outcome.warnings));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const BDC_PROPERTY: &str = "BDC with a property list that is neither a name nor a dictionary (§14.6.2): opened without properties (class 2)";
const DP_PROPERTY: &str =
    "DP with a property list that is neither a name nor a dictionary (§14.6.2): marked (class 2)";
const BDC_TAG: &str =
    "BDC with a tag that is not a name (§14.6.1, Table 352): opened without properties (class 2)";

/// Whether the outcome has the `pdf.content` note `text`.
fn class2(outcome: &Outcome, text: &str) -> bool {
    outcome
        .warnings
        .iter()
        .any(|note| note.code == "pdf.content" && note.text.contains(text))
}

/// T2 (brief S1-149, D2 (a) to (d); measures `s1149_more` `t_dash`, `s1149_a` `s_*`,
/// `s1149_bdc`), gs reading on: a `]` closing a dictionary operand reads as the array of its
/// items with a class-2 note; the `>>` written for it is a stray closer; `BDC` (tag other than
/// `/OC`) and `DP` with an array, number or string property, and `BDC` with an array tag and a
/// number property, run with a class-2 note and a `pdfwrite` stop mark; `/OC` with an array keeps
/// its refusal; the `]` of an inline image dictionary is a stray closer. Catches the reader right
/// but the run refusing `BDC` on its operand type or on a tag that is not a name, the `>>` after
/// the close not classed as a closer, `/OC` swept in, the inline `]` lost between reader and run.
#[test]
fn closers_close_the_innermost_composite() {
    let mut wrong = Vec::new();
    let fill = "0 1 1 0 k 20 20 60 60 re f";
    let paints = |seen: &[String]| -> Vec<String> {
        seen.iter()
            .filter(|line| line.starts_with("paint"))
            .cloned()
            .collect()
    };
    // (a): the dictionary closed by `]` as the array of its items.
    let stroke = "0 0 0 1 K 2 w {dash} 0 d 20 20 m 180 180 l S";
    let (got, seen) = go(&page(&[&stroke.replace("{dash}", "<< 12 3 ]")]), true);
    let (_, twin) = go(&page(&[&stroke.replace("{dash}", "[12 3]")]), true);
    if seen != twin || !class2(&got, ifpdf_cos::lexer::DICT_CLOSED_BY_ARRAY_CLOSE) || refusing(&got)
    {
        wrong.push(format!(
            "<< 12 3 ] 0 d: {:?} {:?}",
            got.warnings, got.repairs
        ));
    }
    // (a) and the stray `>>`, under a hidden layer.
    let hidden = |content: &str| {
        Page::new(content.as_bytes(), b"<< /Properties << /off 6 0 R >> >>")
            .size(200)
            .catalog_extra(b" /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >>")
            .obj(6, b"<< /Type /OCG /Name (Off) >>")
            .bytes()
    };
    let (got, seen) = go(
        &hidden(&format!("/OC /off BDC /P << /A 1 ] >> BDC EMC {fill} EMC")),
        true,
    );
    let (_, twin) = go(
        &hidden(&format!("/OC /off BDC /P << /A 1 >> BDC EMC {fill} EMC")),
        true,
    );
    if paints(&seen) != paints(&twin)
        || paints(&seen) != ["paint path visible false"]
        || !noted(&got, "closing delimiter >> without an opening one", true)
        || !class2(&got, BDC_PROPERTY)
        || refusing(&got)
    {
        wrong.push(format!("/P << /A 1 ] >> BDC: {seen:?} {:?}", got.repairs));
    }
    // (d): run with a class-2 note and the `pdfwrite` mark.
    for (content, text) in [
        (format!("/P [/A 1] BDC {fill} EMC"), BDC_PROPERTY),
        (format!("/P 1 DP {fill}"), DP_PROPERTY),
        (format!("/P [/A] 1 BDC {fill} EMC"), BDC_TAG),
    ] {
        let (got, seen) = go(&page(&[&content]), true);
        let marked = got
            .pdfwrite_stops
            .iter()
            .any(|stop| stop.starts_with(text) && stop.ends_with(ifpdf_model::GS_STOP));
        if !class2(&got, text)
            || refusing(&got)
            || !marked
            || paints(&seen) != ["paint path visible true"]
        {
            wrong.push(format!("{content}: {:?} {:?}", got.warnings, got.repairs));
        }
    }
    let (got, _) = go(&page(&[&format!("/OC [/A] BDC {fill} EMC")]), true);
    if !skipped(&got, "invalid operand type for BDC") || !got.pdfwrite_stops.is_empty() {
        wrong.push(format!("/OC [/A] BDC: {:?}", got.repairs));
    }
    // (c): the `]` of an inline image dictionary.
    let image = |dict: &str| format!("q 100 0 0 100 50 50 cm BI {dict} ID abcd EI Q");
    if let Err(text) = as_twin(
        &page(&[&image("/W 2 /H 2 ] /BPC 8 /CS /G")]),
        &page(&[&image("/W 2 /H 2 /BPC 8 /CS /G")]),
        true,
        &[CLOSER],
    ) {
        wrong.push(format!("inline ]: {text}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The paints and the entries into nested streams of a run.
fn painted(seen: &[String]) -> Vec<String> {
    seen.iter()
        .filter(|line| line.starts_with("paint") || line.starts_with("enter"))
        .cloned()
        .collect()
}

/// Whether the outcome has a refusing note that ends with the stop mark and holds `text`.
fn stopped(outcome: &Outcome, text: &str) -> bool {
    outcome.features.contains(&Feature::GsRepair)
        && outcome
            .repairs
            .iter()
            .any(|note| note.text.contains(text) && note.text.ends_with(ifpdf_model::GS_STOP))
}

/// T6 (brief S1-153, D5; measures `s1153_shapes`, `s1153_more`), gs reading on: a content name
/// holding `#00` is looked up by its bytes before `#00` at `Do` (`n_do_plain`), never finding a
/// key holding `#00` (`n_do_key`: a K4 miss, stopping with the stop variant); a device name
/// compares whole (`n_cs`: no `cs`); an inline image whose `/CS` the resources lack is not drawn
/// and does not refuse (`n_inline_q`, `n_inline_cs`), also without the gs reading; a `#00` name in
/// a `BDC` property list marks the `pdfwrite` stop (`n_bdc_dict`), in a `BMC` tag not
/// (`n_tag`); a name taken from an object compares whole. Catches the cut lookup missing or
/// applied to keys, device names or names from objects; the inline miss refusing; the
/// `pdfwrite` mark missing or given for a tag.
#[test]
fn nul_names_as_gs() {
    const SQUARE: &str = "1 1 0 0 k 20 20 60 60 re f";
    const CUT: &str = "looked up as /F, the bytes before #00";
    let mut wrong = Vec::new();
    let inner = "0 1 1 0 k 50 50 100 100 re f";
    // `Do`: the cut name finds `/F`, drawn as `/F Do`.
    let (got, seen) = go(&with_form("/F#00x Do", inner), true);
    let (_, twin) = go(&with_form("/F Do", inner), true);
    if painted(&seen) != painted(&twin) || !class2(&got, CUT) || refusing(&got) {
        wrong.push(format!("/F#00x Do: {seen:?} {:?}", got.repairs));
    }
    // The key `/F#00x`: never found, a K4 miss.
    let keyed = Page::new(
        format!("/F#00x Do {SQUARE}").as_bytes(),
        b"<< /XObject << /F#00x 9 0 R >> >>",
    )
    .size(200)
    .obj(9, &form(inner.as_bytes(), None, b""))
    .bytes();
    let (got, seen) = go(&keyed, true);
    let (_, twin) = go(&page(&[SQUARE]), true);
    let stop = stop_outcome(&keyed);
    // The note writes the name as the file does, not with a byte 0x00.
    let note = "/XObject /F#00x not found";
    if painted(&seen) != painted(&twin) || refusing(&got) || !stopped(&stop, note) {
        wrong.push(format!(
            "key /F#00x: {seen:?} {:?} {:?}",
            got.repairs, stop.repairs
        ));
    }
    // Without the gs reading the name is skipped with its note (refused before brief S1-263 P5-3).
    let (got, _) = go(&with_form("/F#00x Do", inner), false);
    if !skipped(&got, "#00 in a name") {
        wrong.push(format!(
            "/F#00x Do without the gs reading: {:?}",
            got.repairs
        ));
    }
    // A device name compares whole: no `cs`.
    let (got, seen) = go(
        &page(&[&format!("/DeviceRGB#00x cs 1 0 0 sc {SQUARE}")]),
        true,
    );
    let (_, twin) = go(&page(&[&format!("1 0 0 sc {SQUARE}")]), true);
    if seen != twin || refusing(&got) {
        wrong.push(format!("/DeviceRGB#00x cs: {seen:?} {:?}", got.repairs));
    }
    // An inline image whose `/CS` the resources lack: not drawn, not refused.
    let image =
        |cs: &str| format!("q 100 0 0 100 50 50 cm BI /W 2 /H 2 /BPC 8 /CS {cs} ID abcd EI Q");
    for (cs, gs) in [("/Q", true), ("/G#00", true), ("/Q", false)] {
        let (got, seen) = go(&page(&[&image(cs), SQUARE]), gs);
        let (_, twin) = go(&page(&[SQUARE]), gs);
        if painted(&seen) != painted(&twin) || !drawn(&got, &["the image not drawn"]) {
            wrong.push(format!("/CS {cs} (gs {gs}): {seen:?} {:?}", got.repairs));
        }
    }
    // The `pdfwrite` mark: a property list, not a tag.
    for (content, marks) in [
        (format!("/Span << /Alt#00 (x) >> BDC {SQUARE} EMC"), 1),
        (format!("/T#00 BMC {SQUARE} EMC"), 0),
    ] {
        let (got, seen) = go(&page(&[&content]), true);
        let (_, twin) = go(&page(&[SQUARE]), true);
        let marked = got
            .pdfwrite_stops
            .iter()
            .filter(|stop| stop.ends_with(ifpdf_model::GS_STOP))
            .count();
        if painted(&seen) != painted(&twin) || refusing(&got) || marked != marks {
            wrong.push(format!(
                "{content}: {:?} {:?}",
                got.repairs, got.pdfwrite_stops
            ));
        }
    }
    // A name taken from an object compares whole: `/SMask /M#00x` beside `/M` as `/SMask /Q`.
    let smask = |name: &str| {
        Page::new(
            format!("/E gs {SQUARE}").as_bytes(),
            b"<< /ExtGState << /E 6 0 R /M 7 0 R >> >>",
        )
        .size(200)
        .obj(
            6,
            format!("<< /Type /ExtGState /SMask {name} >>").as_bytes(),
        )
        .obj(7, b"<< /Type /ExtGState /CA 0.5 >>")
        .bytes()
    };
    let (got, seen) = go(&smask("/M#00x"), true);
    let (want, twin) = go(&smask("/Q"), true);
    if seen != twin || !skipped(&got, "no such resource") || !skipped(&want, "no such resource") {
        wrong.push(format!("/SMask /M#00x: {:?}", got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether the outcome has a drawn note that holds `text` and ends with the cut mark.
fn cut(outcome: &Outcome, text: &str) -> bool {
    outcome.repairs.iter().any(|note| {
        note.text.contains(text)
            && note.text.ends_with(ifpdf_model::GS_CUT)
            && outcome.drawn.contains(&note.text)
    })
}

/// T3 (brief S1-153, D1; measures `s1153_shapes`, `s1153_mark`), gs reading on: `'` with too few
/// operands or a non-string operand performs `T*` (`q_int`, `q_none`); `"` whose string and second
/// operands fit and whose first does not sets the character spacing only (`dq_aw_name`), any other
/// type fault skips it (`dq_ac_name`); each drawn, inside a text object and after `ET` (`o_q`,
/// `o_dq`). With the stop variant the fault ends the page content inside a text object and stops
/// outside one (`o_q`, `o_tj`). Without the gs reading `'` refuses as before. Catches `T*` not
/// run; the word spacing or the line set by (b); the refusal outside a text object kept; a fault
/// class left drawn; the path without the gs reading changed.
#[test]
fn text_operand_faults_as_gs() {
    let mut wrong = Vec::new();
    // `(A B)` after the shape, in a font with widths: the glyph positions after the first are
    // known, so the character and word spacing of a `"` show in them.
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 90 \
         /Widths [{}] >>",
        "500 ".repeat(59)
    );
    let page = |content: &str| {
        Page::parts(&[content.as_bytes()], FONT)
            .size(200)
            .obj(5, font.as_bytes())
            .bytes()
    };
    let inside = |middle: &str| page(&format!("{TEXT}24 TL (X) Tj {middle} (A B) Tj{TAIL}"));
    for (shape, twin, text) in [
        ("5 '", "T*", "invalid operand type for ': read as T*"),
        ("'", "T*", "too few operands for ': read as T*"),
        (
            "/N 5 (A) \"",
            "5 Tc",
            "the character spacing set from its second operand",
        ),
        (
            "3 /N (A) \"",
            "",
            "invalid operand type for \": operator skipped",
        ),
    ] {
        let (got, seen) = go(&inside(shape), true);
        let (_, want) = go(&inside(twin), true);
        if painted(&seen) != painted(&want) || !drawn(&got, &[text]) {
            wrong.push(format!("{shape}: {seen:?} {:?}", got.repairs));
        }
    }
    // After `ET`: read by the text operators as inside.
    let after = |middle: &str| {
        page(&format!(
            "{TEXT}24 TL (X) Tj ET {middle} BT 20 60 Td (A B) Tj ET"
        ))
    };
    for (shape, twin, text) in [
        ("5 ' (B) Tj", "T* (B) Tj", "read as T*"),
        (
            "/N 5 (A) \"",
            "5 Tc",
            "the character spacing set from its second operand",
        ),
    ] {
        let (got, seen) = go(&after(shape), true);
        let (_, want) = go(&after(twin), true);
        if painted(&seen) != painted(&want) || !drawn(&got, &[text]) {
            wrong.push(format!("after ET {shape}: {seen:?} {:?}", got.repairs));
        }
    }
    // The stop variant: a cut inside a text object, a stop outside one.
    for (shape, text) in [
        ("5 '", "read as T*"),
        ("Tj", "too few operands for Tj"),
        ("[/N (A)] TJ", "neither a string nor a number"),
    ] {
        let got = stop_outcome(&inside(shape));
        if !cut(&got, text) {
            wrong.push(format!("stop, {shape} inside: {:?}", got.repairs));
        }
    }
    for (shape, text) in [("5 '", "read as T*"), ("Tj", "too few operands for Tj")] {
        let got = stop_outcome(&after(shape));
        if !stopped(&got, text) {
            wrong.push(format!("stop, {shape} after ET: {:?}", got.repairs));
        }
    }
    // Without the gs reading `'` is skipped with its note (refused before brief S1-263 P5-3).
    let (got, _) = go(&inside("5 '"), false);
    if !skipped(&got, "invalid operand type for ': operator skipped") {
        wrong.push(format!("5 ' without the gs reading: {:?}", got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether every note of the outcome is class 2 or a reader warning, none refusing or stopping.
fn quiet(outcome: &Outcome) -> bool {
    outcome.repairs.is_empty() && !outcome.features.contains(&Feature::GsRepair)
}

/// T4 (brief S1-153, D2; measures `s1153_shapes`, `s1153_mark`, `s1149_end`), gs reading on: an
/// opening `[` or `<<` before an operator is a mark: the operands before it are dropped
/// (`u_la_args`), the operators after it run (`u_la_path`), a `]` makes an array of the operands
/// then on the stack (`u_la_wrap`: `k` skipped; `u_la_dash`: `[] 0 d`; `u_la_close`: class 2 only,
/// no stop), `>>` with operands refuses (not measured), an unknown operator drops the mark
/// (`z_word`: the `]` after it a stray closer). The mark lives in its stream; inside `BX`…`EX`
/// nothing changes. Catches the operands before the mark kept; the closer classed as stray; no
/// wrap or no `[]`; no reset at an unknown operator; the count kept run-wide; `BX`…`EX` swept in.
#[test]
fn opening_delimiters_read_as_marks() {
    const RED: &str = "1 0 0 rg 20 20 60 60 re f";
    const MARK: &str = "read as a mark (class 2)";
    let mut wrong = Vec::new();
    // The operands before the mark dropped: `re` is short of operands.
    let (got, seen) = go(&page(&["0 1 1 0 k 20 20 [ 60 60 re f"]), true);
    let (_, twin) = go(&page(&["0 1 1 0 k 20 20 60 60 f"]), true);
    if painted(&seen) != painted(&twin) || !class2(&got, MARK) {
        wrong.push(format!("20 20 [ 60 60 re f: {seen:?} {:?}", got.warnings));
    }
    // A mark closed by `]` with nothing on the stack: class 2 only, no stop.
    let shape = page(&["[ 0 1 1 0 k 20 20 60 60 re f ]"]);
    let (got, seen) = go(&shape, true);
    let (_, twin) = go(&page(&["0 1 1 0 k 20 20 60 60 re f"]), true);
    let stop = stop_outcome(&shape);
    if seen != twin || !quiet(&got) || !quiet(&stop) || !class2(&got, "closes the opening") {
        wrong.push(format!(
            "[ … ]: {seen:?} {:?} {:?}",
            got.warnings, stop.repairs
        ));
    }
    // The wrap: `k` with an array is skipped; `[]` sets a solid dash.
    for (shape, twin) in [
        (
            format!("[ {RED} 1 1 0 0 ] k 30 30 20 20 re f"),
            format!("{RED} 30 30 20 20 re f"),
        ),
        (
            format!("[5 5] 0 d [ {RED} ] 0 d 0 0 0 1 K 10 10 m 190 10 l S"),
            format!("[5 5] 0 d {RED} [] 0 d 0 0 0 1 K 10 10 m 190 10 l S"),
        ),
    ] {
        let (got, seen) = go(&page(&[&shape]), true);
        let (_, want) = go(&page(&[&twin]), true);
        if seen != want || refusing(&got) {
            wrong.push(format!("{shape}: {seen:?} {:?}", got.repairs));
        }
    }
    // `>>` with operands: not measured, skipped with its note (refused before brief S1-263 P5-3).
    let (got, _) = go(&page(&[&format!("<< {RED} 1 1 0 0 >>")]), true);
    if !skipped(&got, "with operands: not measured") {
        wrong.push(format!("<< … >> with operands: {:?}", got.repairs));
    }
    // An unknown operator drops the mark: the `]` after it is a stray closer.
    let shape = page(&[&format!("{RED} [1 foo]")]);
    let (got, _) = go(&shape, true);
    let stop = stop_outcome(&shape);
    if refusing(&got) || !class2(&got, MARK) || !stopped(&stop, CLOSER) {
        wrong.push(format!("[1 foo]: {:?} {:?}", got.repairs, stop.repairs));
    }
    // The mark lives in its stream: the `]` of the form is a stray closer.
    let square = "30 30 20 20 re f";
    let (_, seen) = go(
        &with_form("[ /F Do", &format!("1 1 0 0 ] k {square}")),
        true,
    );
    let (_, twin) = go(&with_form("/F Do", &format!("1 1 0 0 k {square}")), true);
    if seen != twin {
        wrong.push(format!("[ /F Do: {seen:?} against {twin:?}"));
    }
    // Inside `BX`…`EX` as before: the opening is an operand not parsed.
    let (got, _) = go(&page(&[&format!("BX [ f EX {RED}")]), true);
    if class2(&got, MARK) || !skipped(&got, "operand not parsed: unknown word 'f'") {
        wrong.push(format!("BX [ f EX: {:?} {:?}", got.warnings, got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T5 (brief S1-153, D3, D4; measures `s1153_shapes`, `s1153_more`), gs reading on: `{` and `}`
/// pair only within one stream (`b_form_close`: the `}` of the form ignored, its operands kept); a
/// `}` after a `{` in its stream is skipped with the operands before it, drawn, and never stops
/// (`b_pair_ops`; `b_rc_k`: the `k` after it short of operands is that operator's fault); `re`
/// with too few operands is skipped, drawn, and stops with the stop variant (`re_few`). Catches
/// the run-wide flag kept; `}` still refused; `re` few still refused or never stopping.
#[test]
fn braces_pair_within_a_stream() {
    const SQUARE: &str = "30 30 20 20 re f";
    let mut wrong = Vec::new();
    let (_, seen) = go(
        &with_form("{ /F Do", &format!("0 1 }} 1 0 k {SQUARE}")),
        true,
    );
    let (_, twin) = go(&with_form("/F Do", &format!("0 1 1 0 k {SQUARE}")), true);
    if seen != twin {
        wrong.push(format!("{{ /F Do: {seen:?} against {twin:?}"));
    }
    // `}` after `{`: the operands before it dropped, `k` short of them.
    let shape = page(&[&format!("{{ 0 1 }} 1 0 k {SQUARE}")]);
    let (got, seen) = go(&shape, true);
    let (_, twin) = go(&page(&[SQUARE]), true);
    let stop = stop_outcome(&shape);
    let brace = "unknown operator }: skipped";
    if seen != twin
        || !drawn(&got, &[brace, "too few operands for k"])
        || !noted(&stop, brace, true)
        || !stopped(&stop, "too few operands for k")
    {
        wrong.push(format!(
            "{{ 0 1 }} 1 0 k: {seen:?} {:?} {:?}",
            got.repairs, stop.repairs
        ));
    }
    // `re` with too few operands.
    for (shape, twin) in [
        (
            format!("0 1 1 0 k {{ 20 20 60 60 }} re f {SQUARE}"),
            format!("0 1 1 0 k {{ 20 20 60 60 }} f {SQUARE}"),
        ),
        (format!("20 20 60 re f {SQUARE}"), format!("f {SQUARE}")),
    ] {
        let (got, seen) = go(&page(&[&shape]), true);
        let (_, twin) = go(&page(&[&twin]), true);
        let stop = stop_outcome(&page(&[&shape]));
        if seen != twin
            || !drawn(&got, &["too few operands for re"])
            || !stopped(&stop, "too few operands for re")
        {
            wrong.push(format!(
                "{shape}: {seen:?} {:?} {:?}",
                got.repairs, stop.repairs
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A run of page 1 with the gs reading, its stop variant as `stop` says, in a thread with the
/// default stack of 2 MiB: a recursion without bound overflows it.
fn small_stack(pdf: Vec<u8>, stop: bool) -> Result<Outcome, ifpdf_model::Error> {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let bytes = ifpdf_model::Bytes::from(pdf);
            let limits = ifpdf_model::Limits::default();
            let doc = if stop {
                ifpdf_model::Document::open_gs_reading_stop(
                    bytes,
                    &limits,
                    ifpdf_model::Repair::off(),
                )
            } else {
                ifpdf_model::Document::open(bytes, &limits)
            }
            .expect("the file opens");
            let mut interpreter = Interpreter::new(&doc, Options::default())
                .expect("the interpreter")
                .value;
            interpreter.set_gs_reading(true);
            let page = doc.page(1).expect("page 1").expect("the page");
            interpreter.run(&page, &mut Seen::default())
        })
        .expect("the thread")
        .join()
        .expect("no panic")
}

/// The security review of S1-153 step 4 (the coordinator ruling): the marks of D2 nest operand
/// values no deeper than the reader does (`Options::limits.operands.depth`). 100 000 `[` or `<<`
/// before `0 0 m` fail the page in the reader (`pdf.limit`, as before D2); `[ 0 0 m` or
/// `<< 0 0 m` repeated 100 000 times and as many `]` give notes, refusing at the depth, with the
/// stop mark under the stop variant. A mark beyond the depth is not kept and a `]` that would
/// nest an array beyond it builds nothing: one level less passes. Catches a stack overflow by
/// nested marks or by the drop of their arrays, and a bound other than the reader's.
#[test]
fn marks_nest_no_deeper_than_the_reader() {
    const DEEP: &str = "operand not parsed: PDF value is nested too deeply";
    const CLOSES: &str = "closes the opening read as a mark";
    let depth = Options::default().limits.operands.depth;
    let mut wrong = Vec::new();
    for opener in ["[", "<<"] {
        let shape = format!("{}0 0 m", opener.repeat(100_000));
        match small_stack(page(&[&shape]), false) {
            Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => {}
            other => wrong.push(format!("{opener} × 100 000: {other:?}")),
        }
        let shape = format!(
            "{}{}0 0 m",
            format!("{opener} 0 0 m ").repeat(100_000),
            "] ".repeat(100_000)
        );
        let got = small_stack(page(&[&shape]), false);
        let stop = small_stack(page(&[&shape]), true);
        let fine = matches!(&got, Ok(got) if skipped(got, DEEP))
            && matches!(&stop, Ok(stop) if stopped(stop, DEEP));
        if !fine {
            wrong.push(format!("{opener} 0 0 m × 100 000: {got:?} {stop:?}"));
        }
    }
    // The open marks: `depth` of them kept, one more skipped with its note (brief S1-263 P5-3).
    for (marks, deep) in [(depth, false), (depth + 1, true)] {
        let shape = format!("{}0 0 m", "[ 0 0 m ".repeat(marks));
        match small_stack(page(&[&shape]), false) {
            Ok(got) if noted(&got, DEEP, true) == deep => {}
            other => wrong.push(format!("{marks} open marks: {other:?}")),
        }
    }
    // The array a `]` builds: an item of `depth - 1` levels passes, of `depth` levels is skipped
    // with its note (brief S1-263 P5-3).
    for (levels, deep) in [(depth - 1, false), (depth, true)] {
        let item = format!("{}{}", "[".repeat(levels), "]".repeat(levels));
        let shape = format!("[ 0 0 m {item} ] 0 0 m");
        match small_stack(page(&[&shape]), false) {
            Ok(got) if noted(&got, DEEP, true) == deep && class2(&got, CLOSES) != deep => {}
            other => wrong.push(format!("an item of {levels} levels: {other:?}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The fill colour components of every path paint.
#[derive(Default)]
struct Fills(Vec<Vec<f64>>);

impl Sink for Fills {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if let PaintKind::Path { .. } = paint.kind {
            self.0.push(paint.state.fill.components.to_vec());
        }
        Flow::Continue
    }
}

/// A run of page 1 of `pdf` into `sink`: the gs reading as `gs` says, the stop variant of the
/// document (`-dPDFSTOPONERROR`) as `stop` says.
fn run_into(pdf: &[u8], gs: bool, stop: bool, sink: &mut dyn Sink) -> Outcome {
    let bytes = ifpdf_model::Bytes::from(pdf.to_vec());
    let limits = ifpdf_model::Limits::default();
    let doc = if stop {
        ifpdf_model::Document::open_gs_reading_stop(bytes, &limits, ifpdf_model::Repair::off())
    } else {
        ifpdf_model::Document::open(bytes, &limits)
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("the interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("the page");
    interpreter
        .run(&page, sink)
        .expect("a run without an error")
}

/// The fill colours of the paths of page 1 of `pdf` under the gs reading, and the outcome.
fn fills(pdf: &[u8]) -> (Outcome, Vec<Vec<f64>>) {
    let mut sink = Fills::default();
    let outcome = run_into(pdf, true, false, &mut sink);
    (outcome, sink.0)
}

const SQUARE: &str = " 30 30 20 20 re f";

/// T3 (brief S1-160, D1; measures `s1160_main`, `g_num_*`; `s1160_more`, `g_e1f`;
/// `s1160_words`, `s1160_place`), gs reading on: a number glued to an operator runs as the number
/// and the operator, with one drawn note (`g_num_re`, `g_num_f`), stopping with the stop variant;
/// glued operators after the number run as their parts (`g_num_fq`); an unknown word after the
/// number is skipped with its operands (`g_num_xk`: `k` then short of operands); `.` is 0 with a
/// class 2 note and never stops; `0.5-` is 0.5 and stops. Without the gs reading, inside
/// `BX`…`EX` and with an open mark as before. Catches the word after the number not dispatched,
/// the number not pushed, a silent row stopping or a stopping row silent, the gates lost.
#[test]
fn number_words_as_gs() {
    let mut wrong = Vec::new();
    let one = |content: &str| page(&[content]);
    for (shape, twin, text) in [
        (
            "0 1 1 0 k 20 20 60 60re f",
            "0 1 1 0 k 20 20 60 60 re f",
            "word 60re read as the number 60 and the word re",
        ),
        (
            "0 1 1 0 k 20 20 60 60 re 1f n",
            "0 1 1 0 k 20 20 60 60 re 1 f n",
            "word 1f read as the number 1 and the word f",
        ),
    ] {
        if let Err(error) = as_twin(&one(shape), &one(twin), true, &[text]) {
            wrong.push(format!("{shape}: {error}"));
        }
        let stop = stop_outcome(&one(shape));
        if !stopped(&stop, text) {
            wrong.push(format!("stop, {shape}: {:?}", stop.repairs));
        }
    }
    let texts = [
        "word 1fQ read as the number 1 and the word fQ",
        "read as the operators f Q",
    ];
    if let Err(error) = as_twin(
        &one("q 0 1 1 0 k 20 20 60 60 re 1fQ"),
        &one("q 0 1 1 0 k 20 20 60 60 re f Q"),
        true,
        &texts,
    ) {
        wrong.push(format!("1fQ: {error}"));
    }
    // The colours: `0x` skips `x` with its operands, then `k` is short of operands.
    for (shape, twin) in [
        (
            format!("0 0 0 1 k 0 1 1 0x k{SQUARE}"),
            format!("0 0 0 1 k{SQUARE}"),
        ),
        (
            format!("0 1 1 0 k 0 0 0 . k{SQUARE}"),
            format!("0 1 1 0 k 0 0 0 0 k{SQUARE}"),
        ),
        (
            format!("0 0 0 0.5- k{SQUARE}"),
            format!("0 0 0 0.5 k{SQUARE}"),
        ),
    ] {
        let (got, colours) = fills(&one(&shape));
        let (_, want) = fills(&one(&twin));
        if colours != want || refusing(&got) {
            wrong.push(format!("{shape}: {colours:?} {:?}", got.repairs));
        }
    }
    let (got, _) = go(&one(&format!("0 1 1 0 k 0 0 0 . k{SQUARE}")), true);
    let stop = stop_outcome(&one(&format!("0 1 1 0 k 0 0 0 . k{SQUARE}")));
    if !class2(&got, "word . read as 0 (class 2)") || !quiet(&stop) {
        wrong.push(format!(". k: {:?} {:?}", got.warnings, stop.repairs));
    }
    let stop = stop_outcome(&one(&format!("0 0 0 0.5- k{SQUARE}")));
    if !stopped(&stop, "word 0.5- read as the number 0.5") {
        wrong.push(format!("stop, 0.5- k: {:?}", stop.repairs));
    }
    // As before: without the gs reading, inside `BX`…`EX`, with an open mark.
    let (got, _) = go(&one("0 1 1 0 k 20 20 60 60 re 1f n"), false);
    if !skipped(&got, "unknown operator 1f: skipped") {
        wrong.push(format!("1f without the gs reading: {:?}", got.repairs));
    }
    let (got, _) = go(&one(&format!("BX 1f EX{SQUARE}")), true);
    if !class2(&got, "unknown operator 1f in BX…EX skipped") || refusing(&got) {
        wrong.push(format!("BX 1f EX: {:?} {:?}", got.warnings, got.repairs));
    }
    let (got, _) = go(&one(&format!("[0 0 0 .] k{SQUARE}")), true);
    if !skipped(&got, "unknown operator .: skipped") {
        wrong.push(format!("[0 0 0 .] k: {:?}", got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether the outcome has a note with the code `code` that holds `text`.
fn coded(outcome: &Outcome, code: &str, text: &str) -> bool {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .any(|note| note.code == code && note.text.contains(text))
}

/// T4 (brief S1-160, D2, D3; measures `s1160_main`, `l_k`, `r_big`; `s1160_more`, `r_k`, `r_mid`,
/// `r_tj2`), gs reading on: an integer of 31 digits is a `k` component of at least 1, with the
/// drawn D2 note and the read limit note, stopping with the stop variant; an operand holding a
/// reference beyond 4294967299 is dropped with the operands before it and the next operator runs
/// on the operands after it, or is short of them; with the stop variant in a text object the page
/// content ends there, before any glyph of the `TJ`. Catches the next operator still skipped (the
/// poisoned frame), the operands before kept, the reading not resumed after the array, the stop
/// missing.
#[test]
fn long_integers_and_far_references_as_gs() {
    let mut wrong = Vec::new();
    let one = |content: &str| page(&[content]);
    let long = format!("1{} 0 0 0 k{SQUARE}", "0".repeat(30));
    // The state keeps the components as read; the drawing clamps them to the range 0.0 to 1.0 of
    // ISO 32000-2 8.6.4.4, as gs draws `l_k` (cyan of the twin `1 0 0 0 k`).
    let clamped = |colours: Vec<Vec<f64>>| -> Vec<Vec<f64>> {
        colours
            .into_iter()
            .map(|colour| colour.into_iter().map(|c| c.clamp(0.0, 1.0)).collect())
            .collect()
    };
    let (got, colours) = fills(&one(&long));
    let (_, want) = fills(&one(&format!("1 0 0 0 k{SQUARE}")));
    let colours = clamped(colours);
    if colours != want
        || !drawn(&got, &["integer out of i64 range: read as a real"])
        || !coded(
            &got,
            "pdf.gs_limit",
            "|integer part| ≥ 2^31 (real) or above 2^32 − 1 (integer)",
        )
    {
        wrong.push(format!(
            "{long}: {colours:?} {:?} {:?}",
            got.repairs, got.warnings
        ));
    }
    let stop = stop_outcome(&one(&long));
    if !stopped(&stop, "integer out of i64 range") {
        wrong.push(format!("stop, {long}: {:?}", stop.repairs));
    }
    const FAR: &str = "beyond 4294967299 in content: the operand dropped";
    for (shape, twin) in [
        ("[1 4294967300 R] 0 1 1 0 k", "0 1 1 0 k"),
        ("0 1 1 0 [1 4294967300 R] k", ""),
        ("[1 4294967300 R 0 1 1 0] k", ""),
    ] {
        let (got, colours) = fills(&one(&format!("{shape}{SQUARE}")));
        let (_, want) = fills(&one(&format!("{twin}{SQUARE}")));
        if colours != want || !noted(&got, FAR, true) {
            wrong.push(format!("{shape}: {colours:?} {:?}", got.repairs));
        }
        let stop = stop_outcome(&one(&format!("{shape}{SQUARE}")));
        if !stopped(&stop, FAR) {
            wrong.push(format!("stop, {shape}: {:?}", stop.repairs));
        }
    }
    let mut seen = Seen::default();
    let shape = one(&format!("{TEXT}[(A) 1 4294967300 R (B)] TJ{TAIL}"));
    let got = run_into(&shape, true, true, &mut seen);
    if !cut(&got, FAR) || seen.0.iter().any(|line| line.starts_with("paint")) {
        wrong.push(format!("stop, TJ: {:?} {:?}", seen.0, got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T5 (brief S1-160, D4; measures `s1160_more`, `d_name`, `d_few0`, `d_few1`; `s1160_main`,
/// `z0`), gs reading on: `d` with a dash item that is not a number or with too few operands is
/// skipped, the stroke keeps the dash before it, drawn, refused with the stop mark under the stop
/// variant; the item faults also without the gs reading. Catches a `d` fault left refusing, the
/// dash changed, the gate wrongly put on the gs reading.
#[test]
fn dash_faults_as_gs() {
    let mut wrong = Vec::new();
    const LINE: &str = " 0 0 0 1 K 10 10 m 190 10 l S";
    const ITEM: &str = "dash is not made of numbers: skipped";
    const FEW: &str = "too few operands for d: operator skipped";
    let twin = page(&[&format!("[6 6] 0 d{LINE}")]);
    for (fault, text, without) in [
        ("[/A 3] 0 d", ITEM, true),
        ("0 d", FEW, false),
        ("d", FEW, false),
        ("[0 0 R] 0 d", ITEM, true),
    ] {
        let shape = page(&[&format!("[6 6] 0 d {fault}{LINE}")]);
        let readings: &[bool] = if without { &[true, false] } else { &[true] };
        for &gs in readings {
            if let Err(error) = as_twin(&shape, &twin, gs, &[text]) {
                wrong.push(format!("{fault}, gs reading {gs}: {error}"));
            }
        }
        let stop = stop_outcome(&shape);
        if !stopped(&stop, text) {
            wrong.push(format!("stop, {fault}: {:?}", stop.repairs));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T6 (brief S1-160, D6; measure `s1160_more`, `s_nul`, `s_last`, `s_form`, `s_first`): with the
/// stop variant a `TJ` with an item that is neither a string nor a number inside a text object
/// shows the items before it as `TJ` shows them, then the page content ends, in the page and in
/// a form XObject; without the stop variant nothing of the array is shown; a bad first item shows
/// nothing. Catches no partial show, a show without the switch, the displacement or the text
/// position of the shown items lost (the second glyph's matrix).
#[test]
fn tj_items_before_a_bad_item_under_the_switch() {
    let mut wrong = Vec::new();
    // The font of `text_operand_faults_as_gs`: its widths give the glyphs an advance.
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 90 \
         /Widths [{}] >>",
        "500 ".repeat(59)
    );
    let on_page = |content: &str| {
        Page::parts(&[content.as_bytes()], FONT)
            .size(200)
            .obj(5, font.as_bytes())
            .bytes()
    };
    let in_form = |inner: &str| {
        Page::new(
            b"q /F Do Q 1 1 0 0 k 110 110 50 50 re f",
            b"<< /Font << /H 5 0 R >> /XObject << /F 9 0 R >> >>",
        )
        .size(200)
        .obj(5, font.as_bytes())
        .obj(9, &form(inner.as_bytes(), Some(FONT), b""))
        .bytes()
    };
    let shape = format!("{TEXT}[(A) -200 (B) /C] TJ (D) Tj ET{TAIL}");
    let twin = format!("{TEXT}[(A) -200 (B)] TJ ET");
    for (place, pdf, want) in [
        ("page", on_page(&shape), on_page(&twin)),
        ("form", in_form(&shape), in_form(&twin)),
    ] {
        let mut seen = Seen::default();
        let got = run_into(&pdf, true, true, &mut seen);
        let (_, want) = go(&want, true);
        let want: Vec<String> = painted(&want)
            .into_iter()
            .filter(|line| line.starts_with("paint text"))
            .collect();
        let glyphs: Vec<String> = painted(&seen.0)
            .into_iter()
            .filter(|line| line.starts_with("paint"))
            .collect();
        if glyphs != want || want.is_empty() || !cut(&got, TJ_BAD) {
            wrong.push(format!(
                "{place}: {glyphs:?} against {want:?} {:?}",
                got.repairs
            ));
        }
    }
    // Without the stop variant: nothing of the array, `D` shown.
    let (got, seen) = go(&on_page(&shape), true);
    let (_, want) = go(&on_page(&format!("{TEXT}(D) Tj ET{TAIL}")), true);
    if painted(&seen) != painted(&want) || !noted(&got, TJ_BAD, true) {
        wrong.push(format!("without the switch: {seen:?} {:?}", got.repairs));
    }
    // A bad first item: no glyph, the cut.
    let mut seen = Seen::default();
    let got = run_into(
        &on_page(&format!("{TEXT}[/C (A)] TJ (D) Tj ET{TAIL}")),
        true,
        true,
        &mut seen,
    );
    if seen.0.iter().any(|line| line.starts_with("paint")) || !cut(&got, TJ_BAD) {
        wrong.push(format!("[/C (A)]: {:?} {:?}", seen.0, got.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const TJ_BAD: &str = "TJ with an element that is neither a string nor a number: skipped";

/// The path operator faults of D1 of S1-165 (measure `s1165_main`, `p_*`): the fault, the
/// operator and whether it has too few operands.
const PATH_FAULTS: &[(&str, &str, bool)] = &[
    ("m", "m", true),
    ("5 m", "m", true),
    ("l", "l", true),
    ("5 l", "l", true),
    ("c", "c", true),
    ("1 2 3 4 5 c", "c", true),
    ("5 v", "v", true),
    ("1 2 3 v", "v", true),
    ("1 2 3 y", "y", true),
    ("100 /A m", "m", false),
    ("(A) 20 l", "l", false),
    ("<</A 1>> 20 l", "l", false),
    ("1 2 3 4 null 6 c", "c", false),
    ("[1] 2 3 4 v", "v", false),
    ("1 2 true 4 y", "y", false),
];

/// The note of a path operator fault of [`PATH_FAULTS`].
fn path_fault_text(name: &str, few: bool) -> String {
    if few {
        format!("too few operands for {name}: operator skipped")
    } else {
        format!("invalid operand type for {name}: operator skipped")
    }
}

/// T1 (brief S1-165, D1; measure `s1165_main`, `p_*`, `pt_c1`, `pt_m1`, `pt_c5`): `m`, `l`, `c`,
/// `v`, `y` with too few operands or an operand that is not a number are skipped with their
/// operands: the path runs as its twin without the fault, with one drawn note, with and without
/// the gs reading; with the stop variant the note refuses with the stop mark, and inside a text
/// object it ends the page content there. Catches an operator left refusing, its operands left to
/// the next `l`, the switch put on the gs reading.
#[test]
fn path_operand_faults_as_gs() {
    let mut wrong = Vec::new();
    let twin = page(&["0 0 0 1 k 20 20 m 100 20 l 60 100 l h f"]);
    for &(fault, name, few) in PATH_FAULTS {
        let text = path_fault_text(name, few);
        let shape = page(&[&format!("0 0 0 1 k 20 20 m 100 20 l {fault} 60 100 l h f")]);
        for gs in [true, false] {
            if let Err(error) = as_twin(&shape, &twin, gs, &[&text]) {
                wrong.push(format!("{fault}, gs reading {gs}: {error}"));
            }
            let (outcome, _) = go(&shape, gs);
            if outcome.repairs.len() != 1 {
                wrong.push(format!("{fault}, gs reading {gs}: {:?}", outcome.repairs));
            }
        }
        if !stopped(&stop_outcome(&shape), &text) {
            wrong.push(format!("stop, {fault}"));
        }
        let in_text = page(&[&format!("{TEXT}{fault}{TAIL}")]);
        let outcome = stop_outcome(&in_text);
        if !cut(&outcome, &text) || refusing(&outcome) {
            wrong.push(format!("text object, {fault}: {:?}", outcome.repairs));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const BI_TEXT: &str = "BI inside a text object: executed (class 2)";

/// T4 (brief S1-165, D3; measures `s1165_main`, `ii_hex`; `s1165_more`, `ii_odd_txt`,
/// `ii_key_txt` and its twin), gs reading on: a valid inline image inside a text object is
/// executed with a class 2 note and does not refuse, also with the stop variant; one whose
/// dictionary does not pair (`/F` with no value, `/F <48G5>`) is not drawn and the glyphs after
/// its `EI` are shown, and with the stop variant it refuses rather than ends the page content;
/// `<48G5>` at a key position draws the image and refuses with the stop variant. Catches a cut
/// where gs exits 1, the unpaired image drawn, the class 2 kind left refusing.
#[test]
fn inline_images_in_a_text_object() {
    const IMG: &str = "BI /W 1 /H 1 /BPC 8 /CS /G {} ID x EI";
    let image = |dict: &str| page(&[&format!("{TEXT}{}{TAIL}", IMG.replace("{}", dict))]);
    let mut wrong = Vec::new();
    let valid = image("");
    let (outcome, seen) = go(&valid, true);
    let images = |seen: &[String]| seen.iter().filter(|line| line.contains("image")).count();
    if !class2(&outcome, BI_TEXT) || refusing(&outcome) || images(&seen) != 1 {
        wrong.push(format!(
            "valid: {:?} {:?}",
            outcome.warnings, outcome.repairs
        ));
    }
    let outcome = stop_outcome(&valid);
    if !class2(&outcome, BI_TEXT) || refusing(&outcome) {
        wrong.push(format!("valid, stop: {:?}", outcome.repairs));
    }
    let twin = page(&[&format!("{TEXT}{TAIL}")]);
    let (_, twin_seen) = go(&twin, true);
    for dict in ["/F", "/F <48G5>"] {
        let shape = image(dict);
        let (outcome, seen) = go(&shape, true);
        if painted(&seen) != painted(&twin_seen) || !drawn(&outcome, &[UNPAIRED_IMAGE]) {
            wrong.push(format!("{dict}: {seen:#?} {:?}", outcome.repairs));
        }
        let outcome = stop_outcome(&shape);
        if !stopped(&outcome, UNPAIRED_IMAGE) || cut(&outcome, UNPAIRED_IMAGE) {
            wrong.push(format!("{dict}, stop: {:?}", outcome.repairs));
        }
    }
    let key = image("<48G5>");
    let (outcome, seen) = go(&key, true);
    if images(&seen) != 1 || !drawn(&outcome, &[HEX_ITEM]) {
        wrong.push(format!("key: {seen:#?} {:?}", outcome.repairs));
    }
    let outcome = stop_outcome(&key);
    if !stopped(&outcome, HEX_ITEM) || cut(&outcome, HEX_ITEM) {
        wrong.push(format!("key, stop: {:?}", outcome.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T3 (brief S1-165, D2; measures `s1165_main`, `kq_*`, `pl_i401`; `s1165_more`, `pl_i512`), gs
/// reading on: a valid number token of 301 characters keeps its value (§7.3.3) with one
/// `pdf.gs_limit` note and no stop; an unsigned integer token of 401 characters beyond the f64
/// range is read as what follows its first 256 characters (0) and stops with the stop variant; one
/// of 512 characters is no operand, leaving `re` short. Catches the standard value lost, a stop
/// on a valid number, the rest not pushed, an empty rest pushed as an operand.
#[test]
fn long_number_tokens_in_content() {
    let mut wrong = Vec::new();
    let limits = |outcome: &Outcome| {
        outcome
            .warnings
            .iter()
            .chain(&outcome.repairs)
            .filter(|note| note.code == "pdf.gs_limit")
            .count()
    };
    let half = format!("0.5{}", "0".repeat(298));
    let shape = page(&[&format!("0 0 0 {half} k{SQUARE}")]);
    let (outcome, colours) = fills(&shape);
    if colours != [vec![0.0, 0.0, 0.0, 0.5]] || limits(&outcome) != 1 || refusing(&outcome) {
        wrong.push(format!("k: {colours:?} {:?}", outcome.warnings));
    }
    if refusing(&stop_outcome(&shape)) {
        wrong.push("k, stop".to_owned());
    }
    let rect = |x: &str| page(&[&format!("0 0 0 1 k {x} 0 0.5 1 re f")]);
    let shape = rect(&format!("1{}", "0".repeat(400)));
    let (outcome, seen) = go(&shape, true);
    let (_, twin) = go(&rect("0"), true);
    if seen != twin
        || !drawn(
            &outcome,
            &["number token of 401 characters beyond the f64 range"],
        )
    {
        wrong.push(format!("401: {seen:#?} {:?}", outcome.repairs));
    }
    if !stopped(&stop_outcome(&shape), "the rest read as 0") {
        wrong.push("401, stop".to_owned());
    }
    let shape = rect(&format!("1{}", "0".repeat(511)));
    let (outcome, seen) = go(&shape, true);
    let short = seen.iter().any(|line| line.starts_with("operator re"));
    if short || !drawn(&outcome, &["no operand", "too few operands for re"]) {
        wrong.push(format!("512: {seen:#?} {:?}", outcome.repairs));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// zlib of `data` in stored blocks (RFC 1950, RFC 1951 3.2.4), with its adler32.
fn zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = data.chunks(65535).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        out.push(u8::from(index + 1 == chunks.len()));
        let length = chunk.len() as u16;
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&(!length).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&(b << 16 | a).to_be_bytes());
    out
}

/// zlib of `data` in one stored block that is not the last (a full flush point), then a block of
/// the reserved type 3 (RFC 1951, 3.2.3: an error).
fn reserved(data: &[u8]) -> Vec<u8> {
    let mut out = zlib(data);
    out.truncate(out.len() - 4);
    out[2] = 0;
    out.push(0x07);
    out
}

/// PNG rows of `columns` bytes of `data`, each with the tag `tag(row)` (RFC 2083 6: 0 None, 1
/// Sub with one byte per pixel); the last row may be short.
fn png_rows(data: &[u8], columns: usize, tag: impl Fn(usize) -> u8) -> Vec<u8> {
    let mut out = Vec::new();
    for (index, row) in data.chunks(columns).enumerate() {
        let tag = tag(index);
        out.push(tag);
        let mut left = 0u8;
        for byte in row {
            out.push(if tag == 1 {
                byte.wrapping_sub(left)
            } else {
                *byte
            });
            left = *byte;
        }
    }
    out
}

/// A run of page 1 of `pdf` with the gs reading `gs` and the stop variant `stop`; a refusal is
/// the error.
fn try_run(pdf: &[u8], gs: bool, stop: bool) -> Result<(Outcome, Vec<String>), ifpdf_model::Error> {
    let bytes = ifpdf_model::Bytes::from(pdf.to_vec());
    let limits = ifpdf_model::Limits::default();
    let doc = if stop {
        ifpdf_model::Document::open_gs_reading_stop(bytes, &limits, ifpdf_model::Repair::off())
    } else {
        ifpdf_model::Document::open(bytes, &limits)
    }
    .expect("the file opens");
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("the interpreter")
        .value;
    interpreter.set_gs_reading(gs);
    let page = doc.page(1).expect("page 1").expect("the page");
    let mut sink = Seen::default();
    let outcome = interpreter.run(&page, &mut sink)?;
    Ok((outcome, sink.0))
}

/// The page with the content stream of dictionary `dict` and data `data`, or the page that draws
/// it as the form `/F` (`form`) as many times as `draws`.
fn encoded(dict: &str, data: &[u8], form: bool, draws: usize) -> Vec<u8> {
    if form {
        let inner = stream(
            format!("/Type /XObject /Subtype /Form /BBox [0 0 200 200] {dict}").as_bytes(),
            data,
        );
        Page::new(&b"/F Do ".repeat(draws), b"<< /XObject << /F 9 0 R >> >>")
            .size(200)
            .obj(9, &inner)
            .bytes()
    } else {
        Page::new(b"", b"<<>>")
            .size(200)
            .obj(4, &stream(dict.as_bytes(), data))
            .bytes()
    }
}

const BEFORE: &str = "the bytes decoded before it read";

/// T6 (brief S1-165, D5; measures `s1165_main`, `cf_pngtail`, `cf_flbad`, `cf_png5`,
/// `cf_flform`; S1-96 `content_png_tail`), gs reading on, every stream under 8 KiB (one inflate
/// call): content in PNG Sub rows whose last row is partial runs whole with a drawn note and no
/// stop; a row tag 5 runs the operators of the rows before it, and a reserved block after a
/// stored one the operators before it, each with a note that refuses with the stop variant, on
/// the page and in a form; a form drawn twice has the note twice. Without the gs reading the
/// partial row is dropped and the other two refuse; a bad zlib header, a chain and an LZW error
/// refuse as before. Catches the tail dropped, the prefix discarded, the stop missing, the header
/// fault, a chain or another filter swept in.
#[test]
fn content_decode_faults_as_gs() {
    let mut wrong = Vec::new();
    let first = b"0 0 0 1 k 20 20 60 60 re f ";
    let second = b"1 1 0 0 k 110 110 50 50 re f";
    let twin = |form: bool| {
        try_run(&encoded("", first, form, 1), true, false)
            .unwrap()
            .1
    };
    // (a) The partial last row.
    let tail = png_rows(first, 10, |_| 1);
    let parms = "/Filter /FlateDecode /DecodeParms << /Predictor 11 /Columns 10 >>";
    for form in [false, true] {
        let pdf = encoded(parms, &zlib(&tail), form, 1);
        match try_run(&pdf, true, false) {
            Ok((outcome, seen))
                if seen == twin(form) && drawn(&outcome, &["incomplete last predictor row"]) => {}
            other => wrong.push(format!("tail, form {form}: {other:?}")),
        }
        if !matches!(try_run(&pdf, true, true), Ok((outcome, _)) if !refusing(&outcome)) {
            wrong.push(format!("tail, form {form}, stop"));
        }
        match try_run(&pdf, false, false) {
            Ok((outcome, seen))
                if !refusing(&outcome)
                    && painted(&seen).iter().all(|l| !l.starts_with("paint")) => {}
            other => wrong.push(format!("tail, form {form}, gs reading off: {other:?}")),
        }
    }
    // (b) A row tag 5 and a reserved block.
    // Row 0 is `first` (27 bytes), row 1 the start of `second` with the tag 5.
    let rows = png_rows(&[first.as_slice(), second].concat()[..54], 27, |row| {
        5 * row as u8
    });
    let faults = [
        (
            "tag 5",
            parms.replace("10", "27"),
            zlib(&rows),
            "PNG predictor algorithm tag is 5",
        ),
        (
            "reserved",
            "/Filter /FlateDecode".to_owned(),
            reserved(first),
            "unreadable FlateDecode",
        ),
    ];
    for (name, dict, data, fault) in &faults {
        for form in [false, true] {
            let pdf = encoded(dict, data, form, 1);
            match try_run(&pdf, true, false) {
                Ok((outcome, seen)) if seen == twin(form) && drawn(&outcome, &[fault, BEFORE]) => {}
                other => wrong.push(format!("{name}, form {form}: {other:?}")),
            }
            match try_run(&pdf, true, true) {
                Ok((outcome, _)) if stopped(&outcome, fault) => {}
                other => wrong.push(format!("{name}, form {form}, stop: {other:?}")),
            }
            if try_run(&pdf, false, false).is_ok() {
                wrong.push(format!("{name}, form {form}, gs reading off"));
            }
        }
        let twice = encoded(dict, data, true, 2);
        let count = try_run(&twice, true, false).map(|(outcome, _)| {
            outcome
                .repairs
                .iter()
                .filter(|note| note.text.contains(BEFORE))
                .count()
        });
        if !matches!(count, Ok(2)) {
            wrong.push(format!("{name}, twice: {count:?}"));
        }
    }
    // As before: a bad zlib header, a chain, an LZW error.
    let mut header = zlib(first);
    header[1] = 0x02;
    let hex: String = reserved(first)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    let mut bits = 0u64;
    for code in [256u64, 65, 500, 257] {
        bits = bits << 9 | code;
    }
    let lzw = (bits << 4).to_be_bytes()[3..].to_vec();
    let before: [(&str, &str, Vec<u8>); 3] = [
        ("header", "/Filter /FlateDecode", header),
        (
            "chain",
            "/Filter [/ASCIIHexDecode /FlateDecode]",
            format!("{hex}>").into_bytes(),
        ),
        ("lzw", "/Filter /LZWDecode", lzw),
    ];
    for (name, dict, data) in &before {
        if try_run(&encoded(dict, data, false, 1), true, false).is_ok() {
            wrong.push(format!("{name}: not refused"));
        }
    }
    // A form `Do` in a text object: the stop variant cuts at its note, nothing of the form drawn
    // (diff review P1 of S1-165, DR9).
    let inner = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 200 200] /Filter /FlateDecode",
        &reserved(first),
    );
    let pdf = Page::new(b"BT /F Do ET", b"<< /XObject << /F 9 0 R >> >>")
        .size(200)
        .obj(9, &inner)
        .bytes();
    match try_run(&pdf, true, true) {
        Ok((_, seen)) if painted(&seen).iter().all(|l| !l.starts_with("paint")) => {}
        other => wrong.push(format!("reserved, form in a text object, stop: {other:?}")),
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// T9 (brief S1-165, D8; measure `s1165_main`, `uf_foo`, `uf_arr`, `uf_arr2`), beside T6: a form
/// whose `/Filter` is `/FooDecode`, `[/XXXDecode]` or `[/FlateDecode /XXXDecode]` is skipped with
/// the K6 note under the gs reading, refusing with the stop variant; `/DCTDecode` and a `/Crypt`
/// that D1 of S1-159 does not read (`/Name /StdCF`; a `/Crypt` with no `/Name` reads as
/// `/Identity` there) on a form, and the same filters without the gs reading, refuse as before.
/// Catches an unknown name left refusing, an array item missed, codec or `/Crypt` forms swept in.
#[test]
fn forms_with_unknown_filters_as_gs() {
    let mut wrong = Vec::new();
    const K6: &str = "the form is not drawn";
    for (filter, name) in [
        ("/FooDecode", "FooDecode"),
        ("[/XXXDecode]", "XXXDecode"),
        ("[/FlateDecode /XXXDecode]", "XXXDecode"),
    ] {
        let pdf = encoded(
            &format!("/Filter {filter}"),
            b"0 0 0 1 k 0 0 9 9 re f",
            true,
            1,
        );
        let text = format!("Do: form with filter /{name}: {K6}");
        match try_run(&pdf, true, false) {
            Ok((outcome, seen))
                if drawn(&outcome, &[&text])
                    && painted(&seen).iter().all(|l| !l.starts_with("paint")) => {}
            other => wrong.push(format!("{filter}: {other:?}")),
        }
        match try_run(&pdf, true, true) {
            Ok((outcome, _)) if stopped(&outcome, &text) => {}
            other => wrong.push(format!("{filter}, stop: {other:?}")),
        }
        if try_run(&pdf, false, false).is_ok() {
            wrong.push(format!("{filter}, gs reading off"));
        }
    }
    for filter in ["/DCTDecode", "/Crypt /DecodeParms << /Name /StdCF >>"] {
        let pdf = encoded(
            &format!("/Filter {filter}"),
            b"0 0 0 1 k 0 0 9 9 re f",
            true,
            1,
        );
        if try_run(&pdf, true, false).is_ok() {
            wrong.push(format!("{filter}: not refused"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
