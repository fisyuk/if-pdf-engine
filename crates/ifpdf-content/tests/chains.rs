//! Reference chains, loops and single-reference members as the content run reads them: an XObject
//! entry, the page's own `/Resources`, and a chain under a key the content run reads itself (an
//! ExtGState value, a form's `/Matrix`). Page 1 `[0 0 100 60]`, page 2 the subject; a chain is 20
//! -> 21 -> end, a loop 20 -> 21 -> 20, a member is member 10 of the object stream 7. No render:
//! the run's outcome and paints say what is drawn.
//!
mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use common::{Recorder, build, stream};
use ifpdf_content::{Feature, Interpreter, Options, Outcome, PaintKind};
use ifpdf_model::{Bytes, Document, Error, GS_STOP, Limits, ObjId, Repair};

const BOX: &str = "/MediaBox [0 0 100 60]";
const CONTENT: &str =
    "0 0 0 0.2 k 0 0 2000 2000 re f 0 0 0 1 k 0 0 10 10 re f 0 0 0 0.5 k 30 20 10 10 re f";
const X0: &str = "<< /XObject << /X0 5 0 R >> >>";
const LOOP: [(u32, &str); 2] = [(20, "21 0 R"), (21, "20 0 R")];
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 2000 2000]";

fn pg(own: &str, res: &str, contents: &str) -> Vec<u8> {
    format!("<< /Type /Page /Parent 2 0 R /Resources {res} /Contents {contents} {own} >>")
        .into_bytes()
}

/// The content 4, the form 5, the stream 6 (`/X0 Do`) and the stream 24 (`/X0 Do` and then the
/// content of 4).
fn base() -> BTreeMap<u32, Vec<u8>> {
    let after = format!("/X0 Do {CONTENT}");
    BTreeMap::from([
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (4, stream(b"", CONTENT.as_bytes())),
        (5, stream(FORM.as_bytes(), CONTENT.as_bytes())),
        (6, stream(b"", b"/X0 Do")),
        (24, stream(b"", after.as_bytes())),
    ])
}

fn with(mut bodies: BTreeMap<u32, Vec<u8>>, more: &[(u32, &str)]) -> BTreeMap<u32, Vec<u8>> {
    for (number, body) in more {
        bodies.insert(*number, body.as_bytes().to_vec());
    }
    bodies
}

/// `two` of `s1125_gen.py`: page 1 is 10, page 2 is 11.
fn two(res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        b"<< /Type /Pages /Kids [10 0 R 11 0 R] /Count 2 >>".to_vec(),
    );
    bodies.insert(10, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(11, pg(BOX, res, contents));
    build(&with(bodies, more), b"")
}

/// `two_os` of `s1125_gen.py`: page 1 is 3, page 2 is 12, the member 10 of the object stream 7 is
/// `member`; the cross-reference is a stream.
fn two_os(member: &str, res: &str, contents: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mut bodies = base();
    bodies.insert(
        2,
        b"<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 >>".to_vec(),
    );
    bodies.insert(3, pg(BOX, "<< >>", "4 0 R"));
    bodies.insert(12, pg(BOX, res, contents));
    let mut bodies = with(bodies, more);
    let header = "10 0 ";
    bodies.insert(
        7,
        format!(
            "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{header}{member}\nendstream",
            header.len(),
            header.len() + member.len()
        )
        .into_bytes(),
    );
    let xref = bodies.keys().max().copied().unwrap_or(12) as usize + 1;
    // Rows of `/W [1 4 2]`: the type, the offset or the object stream, the generation or index.
    let row = |kind: u8, field: usize, last: u16| {
        let mut row = vec![kind];
        row.extend(u32::try_from(field).expect("small").to_be_bytes());
        row.extend(last.to_be_bytes());
        row
    };
    let mut rows = vec![row(0, 0, 0); xref + 1];
    rows[0] = row(0, 0, 65535);
    rows[10] = row(2, 7, 0);
    let mut out = b"%PDF-1.7\n".to_vec();
    for (number, body) in &bodies {
        rows[*number as usize] = row(1, out.len(), 0);
        out.extend(format!("{number} 0 obj\n").as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    rows[xref] = row(1, at, 0);
    let data = rows.concat();
    out.extend(
        format!(
            "{xref} 0 obj\n<< /Type /XRef /Size {} /W [1 4 2] /Root 1 0 R /Length {} >>\nstream\n",
            xref + 1,
            data.len()
        )
        .as_bytes(),
    );
    out.extend(&data);
    out.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").as_bytes());
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Reading {
    Default,
    Gs,
    Stop,
}

/// The run of page 2 and its paints.
fn run(bytes: &[u8], reading: Reading) -> Result<(Outcome, u64), Error> {
    let mut sink = Recorder::default();
    let outcome = run_into(bytes, reading, &mut sink)?;
    Ok((outcome, sink.paints))
}

/// The run of page 2 and its printable annotations into `sink`.
fn run_into(bytes: &[u8], reading: Reading, sink: &mut Recorder) -> Result<Outcome, Error> {
    let bytes = Bytes::from(bytes.to_vec());
    let limits = Limits::default();
    let doc = match reading {
        Reading::Default => Document::open(bytes, &limits),
        Reading::Gs => Document::open_gs_reading(bytes, &limits, Repair::off()),
        Reading::Stop => Document::open_gs_reading_stop(bytes, &limits, Repair::off()),
    }?;
    // The printable annotations run too.
    let options = Options {
        annotations: ifpdf_model::AnnotationChoice::Print,
        ..Options::default()
    };
    let mut interpreter = Interpreter::new(&doc, options)?.value;
    interpreter.set_gs_reading(reading != Reading::Default);
    let page = doc.page(2).expect("page 2")?;
    interpreter.run(&page, sink)
}

/// The line width and the CTM of every path painted on page 2, and the notes of the run.
fn paths(bytes: &[u8], reading: Reading) -> (Vec<(f64, [f64; 6])>, Vec<String>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = seen.clone();
    let mut sink = Recorder {
        check: Some(Box::new(move |paint| {
            if let PaintKind::Path { .. } = paint.kind {
                into.borrow_mut()
                    .push((paint.state.line.width, paint.state.ctm.exact));
            }
        })),
        ..Recorder::default()
    };
    let outcome = run_into(bytes, reading, &mut sink).expect("a run without a refusal");
    let notes = notes(&outcome).into_iter().map(str::to_owned).collect();
    (seen.take(), notes)
}

/// The `pdf.by_standard` notes of the run: the stream that holds each and its text.
fn by_standard(outcome: &Outcome) -> Vec<(Option<ObjId>, &str)> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .filter(|warning| warning.code == "pdf.by_standard")
        .map(|warning| (warning.object, warning.text.as_str()))
        .collect()
}

//
fn chain_note(what: &str, end: u32, tail: &str) -> String {
    format!(
        "standard: {what} refers to object 20 0, whose value is a reference: the value is object \
         {end} 0 at the chain's end (§7.3.10){tail}"
    )
}

const STOPS: &str = "; the keys after it are applied";

fn notes(outcome: &Outcome) -> Vec<&str> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .map(|warning| warning.text.as_str())
        .collect()
}

/// An XObject entry by a chain runs the form at its end; the page's own `/Resources` by a chain
/// holds it.
#[test]
fn chained_entries_and_resources_draw_the_form() {
    let entry = two(
        "<< /XObject << /X0 20 0 R >> >>",
        "6 0 R",
        &[(20, "21 0 R"), (21, "5 0 R")],
    );
    let (outcome, paints) = run(&entry, Reading::Default).unwrap();
    assert_eq!(paints, 3);
    assert!(outcome.repairs.is_empty(), "{:?}", notes(&outcome));
    let resources = two(
        "20 0 R",
        "6 0 R",
        &[(20, "21 0 R"), (21, "22 0 R"), (22, X0)],
    );
    let (_, paints) = run(&resources, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
}

/// D5 (c): the page's own `/Resources` as a member is read as no resources: `Do` is skipped with
/// the name note, the fills after it run.
#[test]
fn member_resources_skip_the_name_and_run_on() {
    let bytes = two_os("21 0 R", "10 0 R", "24 0 R", &[(21, X0)]);
    let (outcome, paints) = run(&bytes, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
    let notes = notes(&outcome);
    assert!(
        notes
            .iter()
            .any(|text| text.contains("read as no resources")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|text| text.starts_with("Do: ")),
        "{notes:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair), "{notes:?}");
    // A page-level Pattern name in the same resources (`memo.rs`, `null_of`): the name note, the
    // fills after it run.
    let pattern = String::from_utf8(stream(
        b"",
        format!("/Pattern cs /P0 scn {CONTENT}").as_bytes(),
    ))
    .unwrap();
    let bytes = two_os("21 0 R", "10 0 R", "25 0 R", &[(21, X0), (25, &pattern)]);
    let (outcome, paints) = run(&bytes, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
    let named = crate::notes(&outcome);
    assert!(
        named.iter().any(|text| text.starts_with("scn: ")),
        "{named:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair), "{named:?}");
}

/// The `/Resources` the page inherits from the root as a member is read as no resources under the
/// gs reading: `Do` is skipped with the name note, the fills after it run, the page does not
/// refuse. Catches the run's own `/Resources` read refusing.
#[test]
fn member_inherited_resources_skip_the_name_and_run_on() {
    let root = "<< /Type /Pages /Kids [3 0 R 12 0 R] /Count 2 /Resources 10 0 R >>";
    let page = format!("<< /Type /Page /Parent 2 0 R /Contents 24 0 R {BOX} >>");
    let bytes = two_os(
        "21 0 R",
        "<< >>",
        "24 0 R",
        &[(2, root), (12, &page), (21, X0)],
    );
    let (outcome, paints) = run(&bytes, Reading::Gs).unwrap();
    assert_eq!(paints, 3);
    let notes = notes(&outcome);
    assert!(
        notes
            .iter()
            .any(|text| text.ends_with("read as no resources")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|text| text.starts_with("Do: ")),
        "{notes:?}"
    );
}

/// D5 (d): a member or a loop as the XObject entry of a page content stream skips `Do`, drawn
/// under the gs reading, refusing under its stop variant and in the default reading; in a form
/// it is not drawn.
#[test]
fn an_unusable_xobject_entry_skips_do() {
    let member = two_os("5 0 R", "<< /XObject << /X0 10 0 R >> >>", "24 0 R", &[]);
    let cycle = two("<< /XObject << /X0 20 0 R >> >>", "24 0 R", &LOOP);
    for (bytes, refusal) in [
        (
            &member,
            "compressed object of /ObjStm is a single reference",
        ),
        (&cycle, "loops at object 20 0"),
    ] {
        let (outcome, paints) = run(bytes, Reading::Gs).unwrap();
        assert_eq!(paints, 3);
        assert!(!outcome.features.contains(&Feature::GsRepair));
        assert!(
            outcome
                .drawn
                .iter()
                .any(|text| text.ends_with("Do /X0 is skipped")),
            "{:?}",
            outcome.drawn
        );
        let (outcome, _) = run(bytes, Reading::Stop).unwrap();
        assert!(outcome.features.contains(&Feature::GsRepair));
        assert!(
            outcome
                .repairs
                .iter()
                .any(|note| note.text.ends_with(GS_STOP))
        );
        let error = run(bytes, Reading::Default).unwrap_err();
        assert!(error.message.contains(refusal), "{error}");
    }
    let calls = format!("{FORM} /Resources << /XObject << /X0 10 0 R >> >>");
    let form = String::from_utf8(stream(calls.as_bytes(), b"/X0 Do")).unwrap();
    let page = two_os(
        "5 0 R",
        "<< /XObject << /F0 30 0 R >> >>",
        "31 0 R",
        &[
            (30, &form),
            (31, "<< /Length 7 >>\nstream\n/F0 Do\nendstream"),
        ],
    );
    // In a form too (it was "a kind not drawn" there).
    let (outcome, _) = run(&page, Reading::Gs).unwrap();
    assert!(
        !outcome.features.contains(&Feature::GsRepair),
        "{:?}",
        notes(&outcome)
    );
}

/// D1 in the content run's own reads (`read::resolve`): an ExtGState `/LW` by a chain of two links
/// is the number at its end, by ISO 32000-2 §7.3.10, in the default and the gs reading. Catches
/// `read::resolve` one link. With one `pdf.by_standard` note at the page's `gs`; `/HT` of the
/// class gs reports; none on `/ca`; of two chained keys the one gs stops at (`/SM` after `/HT` in
/// gs order). An ExtGState shared with a form drawn before the page's `gs`: one note, at the
/// form's `gs`, the first that applies it (it stood at the page's before); N2: `/HT`, `/TK` with
/// gs not applying the value, `/AIS` with P1's text.
///
#[test]
fn a_chained_ext_gstate_value_is_the_value_at_its_end() {
    let content = String::from_utf8(stream(b"", b"/G0 gs 0 0 10 10 re S")).unwrap();
    let bytes = two(
        "<< /ExtGState << /G0 << /LW 20 0 R >> >> >>",
        "30 0 R",
        &[(20, "21 0 R"), (21, "22 0 R"), (22, "7"), (30, &content)],
    );
    let lw = chain_note("ExtGState /LW", 22, STOPS);
    for reading in [Reading::Default, Reading::Gs] {
        let (paths, notes) = paths(&bytes, reading);
        let widths = paths.iter().map(|path| path.0).collect::<Vec<_>>();
        assert_eq!(widths, [7.0], "{notes:?}");
        assert_eq!(notes, [lw.as_str()]);
    }
    let page = |ext: &str, more: &[(u32, &str)]| {
        let res = format!("<< /ExtGState << /G0 {ext} >> >>");
        let mut all = vec![(30, content.as_str())];
        all.extend(more);
        two(&res, "30 0 R", &all)
    };
    let seen = |bytes: &[u8]| {
        let (outcome, _) = run(bytes, Reading::Default).unwrap();
        by_standard(&outcome)
            .into_iter()
            .map(|(object, text)| (object, text.to_owned()))
            .collect::<Vec<_>>()
    };
    let at_page = Some(ObjId::new(30, 0));
    let reports = "";
    // `eg_ht`, `key_ch_ca`.
    let ht = page(
        "<< /HT 20 0 R /ca 0.5 >>",
        &[(20, "21 0 R"), (21, "/Default")],
    );
    let ht_note = chain_note("ExtGState /HT", 21, reports);
    assert_eq!(seen(&ht), [(at_page, ht_note)]);
    let tk = page("<< /TK 20 0 R /ca 0.5 >>", &[(20, "21 0 R"), (21, "false")]);
    let tk_note = chain_note("ExtGState /TK", 21, reports);
    assert_eq!(seen(&tk), [(at_page, tk_note)]);
    let ais = page("<< /AIS 20 0 R /ca 0.5 >>", &[(20, "21 0 R"), (21, "true")]);
    let ais_note = chain_note("ExtGState /AIS", 21, "");
    assert_eq!(seen(&ais), [(at_page, ais_note)]);
    let ca = page("<< /ca 20 0 R >>", &[(20, "21 0 R"), (21, "0.5")]);
    assert_eq!(seen(&ca), []);
    // `/HT` and `/SM` both chained: the note names `/SM`, the first key gs stops at.
    let two_keys = page(
        "<< /HT 20 0 R /SM 40 0 R >>",
        &[
            (20, "21 0 R"),
            (21, "/Default"),
            (40, "41 0 R"),
            (41, "0.02"),
        ],
    );
    let notes = seen(&two_keys);
    assert!(
        notes.len() == 1
            && notes[0].1.contains("ExtGState /SM refers")
            && notes[0].1.ends_with(STOPS),
        "{notes:?}"
    );
    // The ExtGState 42 named by the page's and the form 43's resources, the form drawn first.
    let form = String::from_utf8(stream(
        format!("{FORM} /Resources << /ExtGState << /G0 42 0 R >> >>").as_bytes(),
        b"/G0 gs",
    ))
    .unwrap();
    let shared_content = String::from_utf8(stream(b"", b"/F0 Do /G0 gs 0 0 10 10 re S")).unwrap();
    let shared = two(
        "<< /ExtGState << /G0 42 0 R >> /XObject << /F0 43 0 R >> >>",
        "30 0 R",
        &[
            (20, "21 0 R"),
            (21, "22 0 R"),
            (22, "7"),
            (30, &shared_content),
            (42, "<< /LW 20 0 R >>"),
            (43, &form),
        ],
    );
    assert_eq!(seen(&shared), [(Some(ObjId::new(43, 0)), lw)]);
}

/// An ExtGState key whose value is null or refers to an undefined object is an absent key: the run
/// is that of the ExtGState without it, for every key gs reads, with one `pdf.by_standard` note
/// where gs, which stops there, drops a key after it. Catches the refusal of the page
/// (`gs_repair`), an absent `/op` that holds `/OP` off the fill, an absent `/BG2` that hides `/BG`,
/// and a note where gs draws the same.
#[test]
fn a_null_ext_gstate_key_is_an_absent_key() {
    const KEYS: [&str; 26] = [
        "LW", "LC", "LJ", "ML", "D", "RI", "OP", "op", "OPM", "Font", "BG", "BG2", "UCR", "UCR2",
        "TR", "TR2", "HT", "FL", "SM", "SA", "BM", "SMask", "CA", "ca", "AIS", "TK",
    ];
    let content = String::from_utf8(stream(b"", b"/G0 gs 0 0 10 10 re B")).unwrap();
    let of = |keys: &str| {
        let res = format!("<< /ExtGState << /G0 << {keys} >> >> >>");
        let bytes = two(
            &res,
            "30 0 R",
            &[(20, "null"), (21, "90 0 R"), (30, &content)],
        );
        let states = Rc::new(RefCell::new(Vec::new()));
        let into = states.clone();
        let mut sink = Recorder {
            check: Some(Box::new(move |paint| {
                let state = &paint.state;
                into.borrow_mut().push(format!(
                    "{:?} {:?} {:?}",
                    state.line, state.alpha, state.overprint
                ));
            })),
            ..Recorder::default()
        };
        let outcome = run_into(&bytes, Reading::Default, &mut sink).expect("a run");
        let notes = by_standard(&outcome)
            .into_iter()
            .map(|(_, text)| text.to_owned())
            .collect::<Vec<_>>();
        (states.take(), outcome.features, notes)
    };
    for key in KEYS {
        // The witness: `/TK`, the last key in gs order; `/ca` for `/TK` itself, before it.
        let witness = if key == "TK" { "/ca 0.5" } else { "/TK false" };
        let (states, features, _) = of(witness);
        for value in ["null", "20 0 R", "90 0 R", "21 0 R"] {
            let (got, found, notes) = of(&format!("/{key} {value} {witness}"));
            assert_eq!((&got, &found), (&states, &features), "/{key} {value}");
            // gs goes on at `/SMask` null and at `/HT` but by a reference to a number the file does
            // not list; nothing follows `/TK`.
            let stops = match key {
                "TK" => false,
                "SMask" => value == "90 0 R" || value == "21 0 R",
                "HT" => value == "90 0 R",
                _ => true,
            };
            assert_eq!(notes.len(), usize::from(stops), "/{key} {value}: {notes:?}");
            assert!(
                notes
                    .iter()
                    .all(|text| text.contains(&format!("ExtGState /{key} "))
                        && text.ends_with(STOPS)),
                "/{key} {value}: {notes:?}"
            );
        }
    }
    // Two absent keys: the note is at the first in gs order. An absent `/op` beside `/OP`.
    let (_, _, notes) = of("/SM null /LC null /TK false");
    assert!(notes.len() == 1 && notes[0].contains("/LC"), "{notes:?}");
    let (states, features, _) = of("/OP true");
    let (got, found, notes) = of("/OP true /op null");
    assert_eq!((got, found), (states, features));
    assert!(notes.len() == 1 && notes[0].contains("/op"), "{notes:?}");
    let (_, with_bg, _) = of("/BG /Default");
    assert_eq!(of("/BG /Default /BG2 null").1, with_bg);
}

/// A boolean ExtGState key that refers to the boolean itself, an object of its own: the value is
/// applied, with a note, for gs cannot read it. Catches the silent departure; a number (`/LW`) and
/// a transparency value (`/ca`) by the same reference have none.
#[test]
fn a_boolean_by_a_reference_is_the_boolean() {
    let content = String::from_utf8(stream(b"", b"/G0 gs 0 0 10 10 re B")).unwrap();
    let notes = |keys: &str, value: &str| {
        let res = format!("<< /ExtGState << /G0 << {keys} >> >> >>");
        let bytes = two(&res, "30 0 R", &[(20, value), (30, &content)]);
        let (outcome, _) = run(&bytes, Reading::Default).expect("a run");
        let texts = by_standard(&outcome);
        texts
            .into_iter()
            .map(|(_, text)| text.to_owned())
            .collect::<Vec<_>>()
    };
    for (key, gs) in [
        ("OP", STOPS),
        ("op", STOPS),
        ("SA", STOPS),
        ("AIS", STOPS),
        ("TK", ""),
    ] {
        let text = format!(
            "standard: ExtGState /{key} refers to object 20 0, a boolean: the value is that boolean \
             (§7.3.10){gs}"
        );
        assert_eq!(notes(&format!("/{key} 20 0 R /ca 0.5"), "true"), [text]);
        assert_eq!(notes(&format!("/{key} true /ca 0.5"), "true"), [""; 0]);
    }
    assert_eq!(notes("/ca 20 0 R /LW 20 0 R", "0.5"), [""; 0]);
    // gs reads the boolean of an object stream: no note.
    let packed = two_os(
        "true",
        "<< /ExtGState << /G0 << /OP 10 0 R /ca 0.5 >> >> >>",
        "30 0 R",
        &[(30, &content)],
    );
    let (outcome, _) = run(&packed, Reading::Default).expect("a run");
    assert_eq!(by_standard(&outcome), []);
}

/// D1 in the content run's own reads (`Reads::follow` of the run memory): a form's `/Matrix` by a
/// chain of two links is the array at its end, by ISO 32000-2 §7.3.10: the form is drawn as its
/// twin with that array written in place, in the default and the gs reading. Catches the run
/// memory's `Reads::follow` one level. One `pdf.by_standard` note at the page's `Do` on `/Matrix`
/// and `/BBox`, none on `/Resources`. The form drawn from another form, then by the page: one note,
/// at the other form's `Do`, the first that draws it (it stood at the page's before).
///
#[test]
fn a_chained_form_matrix_is_the_matrix_at_its_end() {
    const MATRIX: &str = "[1 0 0 1 30 20]";
    let form = |matrix: &str| {
        let dict = format!("{FORM} /Matrix {matrix}");
        String::from_utf8(stream(dict.as_bytes(), b"0 0 10 10 re f")).unwrap()
    };
    let chained = two(
        X0,
        "6 0 R",
        &[
            (5, &form("20 0 R")),
            (20, "21 0 R"),
            (21, "22 0 R"),
            (22, MATRIX),
        ],
    );
    let direct = two(X0, "6 0 R", &[(5, &form(MATRIX))]);
    let undrawn = "";
    let matrix = chain_note("a form's /Matrix", 22, undrawn);
    for reading in [Reading::Default, Reading::Gs] {
        let (twin, _) = paths(&direct, reading);
        assert_eq!(twin.len(), 1);
        let (paths, notes) = paths(&chained, reading);
        assert_eq!(paths, twin, "{notes:?}");
        assert_eq!(notes, [matrix.as_str()]);
    }
    let seen = |bytes: &[u8]| {
        let (outcome, _) = run(bytes, Reading::Default).unwrap();
        by_standard(&outcome)
            .into_iter()
            .map(|(object, text)| (object, text.to_owned()))
            .collect::<Vec<_>>()
    };
    let at_page = |number: u32| Some(ObjId::new(number, 0));
    let bbox = String::from_utf8(stream(
        b"/Type /XObject /Subtype /Form /BBox 20 0 R",
        b"0 0 10 10 re f",
    ))
    .unwrap();
    let fbbox = two(
        X0,
        "6 0 R",
        &[(5, &bbox), (20, "21 0 R"), (21, "[0 0 2000 2000]")],
    );
    let bbox_note = chain_note("a form's /BBox", 21, undrawn);
    assert_eq!(seen(&fbbox), [(at_page(6), bbox_note)]);
    let res = String::from_utf8(stream(
        format!("{FORM} /Resources 20 0 R").as_bytes(),
        b"0 0 10 10 re f",
    ))
    .unwrap();
    let fres = two(X0, "6 0 R", &[(5, &res), (20, "21 0 R"), (21, "<< >>")]);
    assert_eq!(seen(&fres), []);
    // The form 5 drawn by `Do` in the form 44, then by the page's `Do`.
    let page = String::from_utf8(stream(b"", b"/F1 Do /X0 Do")).unwrap();
    let outer = String::from_utf8(stream(
        format!("{FORM} /Resources {X0}").as_bytes(),
        b"/X0 Do",
    ))
    .unwrap();
    let nested = two(
        "<< /XObject << /X0 5 0 R /F1 44 0 R >> >>",
        "45 0 R",
        &[
            (5, &form("20 0 R")),
            (20, "21 0 R"),
            (21, "22 0 R"),
            (22, MATRIX),
            (44, &outer),
            (45, &page),
        ],
    );
    assert_eq!(seen(&nested), [(at_page(44), matrix)]);
}

/// What a path paint on page 2 shows: the line width, the fill alpha, the fill components, the dash
/// array, a pattern in the fill, a soft mask.
#[derive(Debug, PartialEq)]
struct Seen {
    width: f64,
    alpha: f64,
    components: Vec<f64>,
    dash: Vec<f64>,
    pattern: bool,
    masked: bool,
}

/// The path paints of page 2 and the run's outcome.
fn seen(bytes: &[u8], reading: Reading) -> Result<(Vec<Seen>, Outcome, u64), Error> {
    let found = Rc::new(RefCell::new(Vec::new()));
    let into = found.clone();
    let mut sink = Recorder {
        check: Some(Box::new(move |paint| {
            if let PaintKind::Path { .. } = paint.kind {
                into.borrow_mut().push(Seen {
                    width: paint.state.line.width,
                    alpha: paint.state.alpha.fill,
                    components: paint.state.fill.components.to_vec(),
                    dash: paint.state.line.dash.array.clone(),
                    pattern: paint.state.fill.pattern.is_some(),
                    masked: paint.state.soft_mask.is_some(),
                });
            }
        })),
        ..Recorder::default()
    };
    let outcome = run_into(bytes, reading, &mut sink)?;
    Ok((found.take(), outcome, sink.paints))
}

/// A note holding `needle` drawn, no refusal flag; the stop variant refuses with `GS_STOP`
/// where `stops`, else draws; the default reading refuses. The paints of the gs reading.
///
fn as_gs(bytes: &[u8], needle: &str, stops: bool) -> (Vec<Seen>, Vec<String>, u64) {
    let (found, outcome, paints) = seen(bytes, Reading::Gs).unwrap();
    let all: Vec<String> = notes(&outcome).into_iter().map(str::to_owned).collect();
    assert!(
        outcome.drawn.iter().any(|text| text.contains(needle)),
        "{needle}: {all:?}"
    );
    assert!(!outcome.features.contains(&Feature::GsRepair), "{all:?}");
    let (_, stop, _) = seen(bytes, Reading::Stop).unwrap();
    let refused = stop.features.contains(&Feature::GsRepair)
        && stop
            .repairs
            .iter()
            .any(|note| note.text.contains(needle) && note.text.ends_with(GS_STOP));
    assert_eq!(refused, stops, "{needle}: {:?}", notes(&stop));
    assert!(run(bytes, Reading::Default).is_err(), "{needle}");
    (found, all, paints)
}

/// A content stream object.
fn body(content: &str) -> String {
    String::from_utf8(stream(b"", content.as_bytes())).unwrap()
}

/// A form object with `extra` in its dictionary.
fn form_with(extra: &str, content: &str) -> String {
    String::from_utf8(stream(
        format!("{FORM} {extra}").as_bytes(),
        content.as_bytes(),
    ))
    .unwrap()
}

const WIT: &str = "0 0 0 1 k 85 45 10 10 re f";

/// An ExtGState entry gs reads as no value skips `gs` (its `/ca 0.5` not applied) and the fill
/// after it runs; the stop variant refuses. Catches the refusal kept, the stop missing and
/// `unusable_entry` reading `/XObject` only.
#[test]
fn an_unusable_ext_gstate_entry_skips_gs() {
    let content = body("/G0 gs 0 0 0 1 k 0 0 10 10 re f");
    let member = two_os(
        "21 0 R",
        "<< /ExtGState << /G0 10 0 R >> >>",
        "30 0 R",
        &[(21, "<< /ca 0.5 >>"), (30, &content)],
    );
    let cycle = two(
        "<< /ExtGState << /G0 20 0 R >> >>",
        "30 0 R",
        &[LOOP[0], LOOP[1], (30, &content)],
    );
    for (bytes, what) in [
        (
            &member,
            "/ExtGState /G0 refers to object 10 0, a compressed object",
        ),
        (
            &cycle,
            "/ExtGState /G0 refers to a reference chain that loops",
        ),
    ] {
        let (found, _, _) = as_gs(bytes, what, true);
        let alpha: Vec<f64> = found.iter().map(|seen| seen.alpha).collect();
        assert_eq!(alpha, [1.0]);
    }
}

/// A ColorSpace entry gs reads as no value is the kind "a colour space that does not parse": `cs`
/// skipped, the CMYK colour set before it fills. Catches the member read as the space or refused.
///
#[test]
fn an_unusable_color_space_entry_keeps_the_colour() {
    let content = body("0 0 0 1 k /C0 cs 1 sc 50 10 30 30 re f");
    let member = two_os(
        "21 0 R",
        "<< /ColorSpace << /C0 10 0 R >> >>",
        "30 0 R",
        &[
            (21, "[/Indexed /DeviceRGB 1 <00FF0000FF00>]"),
            (30, &content),
        ],
    );
    let (found, _, _) = as_gs(&member, "/ColorSpace /C0 refers to object 10 0", true);
    let fills: Vec<&[f64]> = found.iter().map(|seen| &seen.components[..]).collect();
    assert_eq!(fills, [&[0.0, 0.0, 0.0, 1.0][..]]);
}

/// A Pattern entry gs reads as no value leaves the fill with no pattern, and gs never stops on it;
/// a Shading entry skips `sh`, the fill after it drawn, and the stop variant refuses. Catches the
/// stop class taken across categories.
#[test]
fn unusable_pattern_and_shading_entries() {
    const AXIAL: &str = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [50 0 80 0] /Function \
        << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >>";
    let pattern = format!("<< /PatternType 2 /Shading {AXIAL} >>");
    let fill = body(&format!("/Pattern cs /P0 scn 0 0 100 60 re f {WIT}"));
    let member = two_os(
        "21 0 R",
        "<< /Pattern << /P0 10 0 R >> >>",
        "30 0 R",
        &[(21, &pattern), (30, &fill)],
    );
    let (found, _, _) = as_gs(&member, "/Pattern /P0 refers to object 10 0", false);
    assert!(found.iter().all(|seen| !seen.pattern), "{found:?}");
    let shade = body(&format!("q 50 10 30 30 re W n /S0 sh Q {WIT}"));
    let member = two_os(
        "21 0 R",
        "<< /Shading << /S0 10 0 R >> >>",
        "30 0 R",
        &[(21, AXIAL), (30, &shade)],
    );
    let (_, _, paints) = as_gs(&member, "/Shading /S0 refers to object 10 0", true);
    // The twin: the same content without `sh`.
    let twin = two(
        X0,
        "30 0 R",
        &[(30, &body(&format!("q 50 10 30 30 re W n Q {WIT}")))],
    );
    let (_, _, twin) = seen(&twin, Reading::Gs).unwrap();
    assert_eq!(paints, twin);
}

/// An XObject entry gs reads as no value skips `Do` in a form, a Type 3 glyph and a soft mask
/// group, the fill after it inside the stream drawn. The stop variant refuses in the form; in the
/// glyph the page content ends there, with no refusal; in the mask group the soft mask is
/// dropped. Catches the page-level gate kept and a glyph or mask exception to `stop_repair`.
///
#[test]
fn an_unusable_xobject_entry_in_nested_streams() {
    let entry = "<< /XObject << /X1 10 0 R >> >>";
    let nested = form_with(&format!("/Resources {entry}"), &format!("/X1 Do {WIT}"));
    let page = two_os(
        "5 0 R",
        "<< /XObject << /F0 31 0 R >> >>",
        "30 0 R",
        &[(30, &body("/F0 Do")), (31, &nested)],
    );
    let what = "/XObject /X1 refers to object 10 0";
    let (_, _, paints) = as_gs(&page, what, true);
    assert_eq!(paints, 1);
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 60] /FontMatrix [1 0 0 1 0 0] \
         /CharProcs << /a 33 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
         /FirstChar 97 /LastChar 97 /Widths [100] /Resources {entry} >>"
    );
    // The twins: the glyph without `/X1 Do`; the page content up to it (the cut).
    let glyph_page = |glyph: &str, after: &str| {
        let text = body(&format!("BT /T0 1 Tf 0 0 Td (a) Tj ET{after}"));
        two_os(
            "5 0 R",
            "<< /Font << /T0 32 0 R >> >>",
            "30 0 R",
            &[(30, &text), (32, &font), (33, &body(glyph))],
        )
    };
    let page = glyph_page("100 0 d0 /X1 Do 0 0 10 10 re f", &format!(" {WIT}"));
    let (_, _, paints) = as_gs(&page, what, false);
    let skipped = glyph_page("100 0 d0 0 0 10 10 re f", &format!(" {WIT}"));
    assert_eq!(paints, seen(&skipped, Reading::Gs).unwrap().2);
    let (_, stop, paints) = seen(&page, Reading::Stop).unwrap();
    let cut = glyph_page("100 0 d0", "");
    assert_eq!(
        paints,
        seen(&cut, Reading::Gs).unwrap().2,
        "{:?}",
        notes(&stop)
    );
    let group = form_with(
        &format!("/Group << /S /Transparency /CS /DeviceGray >> /Resources {entry}"),
        "1 g 20 10 60 40 re f /X1 Do",
    );
    let page = two_os(
        "5 0 R",
        "<< /ExtGState << /M0 << /SMask << /S /Luminosity /G 34 0 R >> >> >> >>",
        "30 0 R",
        &[
            (30, &body("/M0 gs 0 0 0 1 k 0 0 100 60 re f")),
            (34, &group),
        ],
    );
    let (found, _, _) = as_gs(&page, what, false);
    assert!(found.last().is_some_and(|seen| seen.masked), "{found:?}");
    let (found, stop, _) = seen(&page, Reading::Stop).unwrap();
    assert!(
        found.last().is_some_and(|seen| !seen.masked),
        "{found:?} {:?}",
        notes(&stop)
    );
}

/// A form's `/Resources` gs reads as no value is `<< >>`, its `/X1` then not found; the page's
/// `/XObject` category gs reads as no value is empty, its `/X0` not found; the fill after `Do`
/// drawn, the stop variant refuses. Catches the form's `/Resources` refusing and the category read
/// one level.
#[test]
fn unusable_form_resources_and_xobject_category() {
    let nested = form_with("/Resources 10 0 R", &format!("/X1 Do {WIT}"));
    let page = two_os(
        "21 0 R",
        "<< /XObject << /F0 31 0 R >> >>",
        "30 0 R",
        &[
            (21, "<< /XObject << /X1 5 0 R >> >>"),
            (30, &body("/F0 Do")),
            (31, &nested),
        ],
    );
    let (_, all, paints) = as_gs(&page, "a form's /Resources refers to object 10 0", true);
    assert_eq!(paints, 1);
    assert!(
        all.iter()
            .any(|text| text.contains("resource /XObject /X1 not found")),
        "{all:?}"
    );
    let page = two_os(
        "21 0 R",
        "<< /XObject 10 0 R >>",
        "30 0 R",
        &[
            (21, "<< /X0 5 0 R >>"),
            (30, &body(&format!("/X0 Do {WIT}"))),
        ],
    );
    let (_, all, paints) = as_gs(&page, "/XObject refers to object 10 0", true);
    assert_eq!(paints, 1);
    assert!(
        all.iter()
            .any(|text| text.contains("resource /XObject /X0 not found")),
        "{all:?}"
    );
}

/// An ExtGState `/LW` member that is a single reference to 21 is the width 21, drawn under the
/// stop variant too; a `/LW` loop and a `/D` member stop the gs parse at the key, `/LW 8` before
/// `/D` applied, and the stop variant refuses. Catches the member read as the loop or the reverse
/// and the unknown-`/BM` kind not reused.
///
#[test]
fn unusable_ext_gstate_line_width_and_dash() {
    let stroke = body("/G0 gs 20 40 m 80 40 l S");
    let lw = two_os(
        "21 0 R",
        "<< /ExtGState << /G0 << /LW 10 0 R >> >> >>",
        "30 0 R",
        &[(21, "8"), (30, &stroke)],
    );
    let (found, _, _) = as_gs(&lw, "/LW ExtGState refers to object 10 0", false);
    let widths: Vec<f64> = found.iter().map(|seen| seen.width).collect();
    assert_eq!(widths, [21.0]);
    let cycle = two(
        "<< /ExtGState << /G0 << /LW 20 0 R >> >> >>",
        "30 0 R",
        &[LOOP[0], LOOP[1], (30, &stroke)],
    );
    let (found, _, _) = as_gs(&cycle, "/LW ExtGState refers to a reference chain", true);
    let widths: Vec<f64> = found.iter().map(|seen| seen.width).collect();
    assert_eq!(widths, [1.0]);
    let dash = two_os(
        "21 0 R",
        "<< /ExtGState << /G0 << /LW 8 /D 10 0 R >> >> >>",
        "30 0 R",
        &[(21, "[[6 6] 0]"), (30, &stroke)],
    );
    let (found, _, _) = as_gs(&dash, "/D ExtGState refers to object 10 0", true);
    let lines: Vec<(f64, &[f64])> = found
        .iter()
        .map(|seen| (seen.width, &seen.dash[..]))
        .collect();
    assert_eq!(lines, [(8.0, &[][..])]);
}

/// The `pdf.by_standard` notes of the default reading of page 2: the stream and the text.
fn standard_notes(bytes: &[u8]) -> Vec<(Option<ObjId>, String)> {
    let (outcome, _) = run(bytes, Reading::Default).unwrap();
    by_standard(&outcome)
        .into_iter()
        .map(|(object, text)| (object, text.to_owned()))
        .collect()
}

/// A chained ExtGState `/LW` in a form and a chained form `/Matrix` drawn from a Type 3 glyph: one
/// note each, at the form's `gs` and at the glyph's `Do`. Catches the page-level gate kept.
///
#[test]
fn chain_notes_in_nested_streams() {
    let lw = form_with(
        "/Resources << /ExtGState << /G0 << /LW 20 0 R >> >> >>",
        "/G0 gs 20 40 m 80 40 l S",
    );
    let page = two(
        "<< /XObject << /F0 31 0 R >> >>",
        "30 0 R",
        &[(20, "21 0 R"), (21, "8"), (30, &body("/F0 Do")), (31, &lw)],
    );
    let note = chain_note("ExtGState /LW", 21, STOPS);
    assert_eq!(standard_notes(&page), [(Some(ObjId::new(31, 0)), note)]);
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 60] /FontMatrix [1 0 0 1 0 0] \
        /CharProcs << /a 33 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
        /FirstChar 97 /LastChar 97 /Widths [100] /Resources << /XObject << /X2 34 0 R >> >> >>";
    let square = form_with("/Matrix 20 0 R", "0 0 60 60 re f");
    let page = two(
        "<< /Font << /T0 32 0 R >> >>",
        "30 0 R",
        &[
            (20, "21 0 R"),
            (21, "[0.5 0 0 0.5 0 0]"),
            (30, &body("BT /T0 1 Tf 0 0 Td (a) Tj ET")),
            (32, font),
            (33, &body("100 0 d0 /X2 Do")),
            (34, &square),
        ],
    );
    let note = chain_note("a form's /Matrix", 21, "");
    assert_eq!(standard_notes(&page), [(Some(ObjId::new(33, 0)), note)]);
}

/// An annotation appearance's own `/BBox` and a soft mask group's `/BBox` by a chain: one note
/// each, the drawing as with the value written in place. Catches the two sites apart from the form
/// path.
#[test]
fn chain_notes_of_appearance_and_soft_mask_boxes() {
    let annotated = |bbox: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox {bbox}");
        let ap = String::from_utf8(stream(dict.as_bytes(), b"0 0 20 30 re f")).unwrap();
        let own = format!("{BOX} /Annots [36 0 R]");
        let page = String::from_utf8(pg(&own, "<< >>", "4 0 R")).unwrap();
        let annot =
            "<< /Type /Annot /Subtype /Square /Rect [0 0 60 30] /F 4 /AP << /N 37 0 R >> >>";
        two(
            X0,
            "4 0 R",
            &[
                (11, &page),
                (20, "21 0 R"),
                (21, "[0 0 60 30]"),
                (36, annot),
                (37, &ap),
            ],
        )
    };
    let masked = |bbox: &str| {
        let dict = format!(
            "/Type /XObject /Subtype /Form /BBox {bbox} /Group << /S /Transparency /CS /DeviceGray >>"
        );
        let group = String::from_utf8(stream(dict.as_bytes(), b"1 g 20 10 60 40 re f")).unwrap();
        two(
            "<< /ExtGState << /M0 << /SMask << /S /Luminosity /G 34 0 R >> >> >> >>",
            "30 0 R",
            &[
                (20, "21 0 R"),
                (21, "[0 0 100 60]"),
                (30, &body("/M0 gs 0 0 0 1 k 0 0 100 60 re f")),
                (34, &group),
            ],
        )
    };
    for (chained, direct, what, gs) in [
        (
            annotated("20 0 R"),
            annotated("[0 0 60 30]"),
            "an annotation appearance's /BBox",
            "",
        ),
        (
            masked("20 0 R"),
            masked("[0 0 100 60]"),
            "a soft mask group's /BBox",
            "",
        ),
    ] {
        let notes = standard_notes(&chained);
        assert!(
            notes.len() == 1 && notes[0].1 == chain_note(what, 21, gs),
            "{notes:?}"
        );
        let (paths, _) = paths(&chained, Reading::Default);
        assert_eq!(paths, self::paths(&direct, Reading::Default).0);
    }
}

/// A tiling pattern's `/BBox`, a shading pattern's `/Shading` by a chain: the note at `scn`; a
/// shading's `/Coords`: at `sh`.
#[test]
fn chain_notes_of_patterns_and_shadings() {
    const FUNCTION: &str = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    let axial =
        format!("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords 20 0 R /Function {FUNCTION} >>");
    let tiling = String::from_utf8(stream(
        b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox 20 0 R /XStep 25 /YStep 25",
        b"0 0 10 10 re f",
    ))
    .unwrap();
    let fill = body("/Pattern cs /P0 scn 0 0 100 60 re f");
    let pattern = |extra: &[(u32, &str)]| {
        let mut all = vec![(30, fill.as_str())];
        all.extend(extra);
        two("<< /Pattern << /P0 40 0 R >> >>", "30 0 R", &all)
    };
    let gs = "";
    let at = Some(ObjId::new(30, 0));
    let bbox = pattern(&[(20, "21 0 R"), (21, "[0 0 10 10]"), (40, &tiling)]);
    let note = chain_note("a tiling pattern's /BBox", 21, gs);
    assert_eq!(standard_notes(&bbox), [(at, note)]);
    let plain = axial.replace("20 0 R", "[50 0 80 0]");
    let shading = pattern(&[
        (20, "21 0 R"),
        (21, &plain),
        (40, "<< /PatternType 2 /Shading 20 0 R >>"),
    ]);
    let note = chain_note("a shading pattern's /Shading", 21, gs);
    assert_eq!(standard_notes(&shading), [(at, note)]);
    let shade = two(
        "<< /Shading << /S0 40 0 R >> >>",
        "30 0 R",
        &[
            (20, "21 0 R"),
            (21, "[50 0 80 0]"),
            (30, &body("q 50 10 30 30 re W n /S0 sh Q")),
            (40, &axial),
        ],
    );
    let note = chain_note("a shading's /Coords", 21, "");
    assert_eq!(standard_notes(&shade), [(at, note)]);
}

/// A `/Properties` entry of `BDC /OC` by the chain 20 -> 22, the OCG 22 off in `/D`: hidden as with
/// the entry written as 22, with the `Layers` note that gs reads the content as visible. Catches
/// the entry's end passed to `visible` (no note).
#[test]
fn a_chained_properties_entry_hides_with_the_note() {
    let catalog = "<< /Type /Catalog /Pages 2 0 R \
        /OCProperties << /OCGs [22 0 R] /D << /OFF [22 0 R] >> >> >>";
    let page = |entry: &str| {
        two(
            &format!("<< /Properties << /MC0 {entry} >> >>"),
            "30 0 R",
            &[
                (1, catalog),
                (20, "22 0 R"),
                (22, "<< /Type /OCG /Name (L) >>"),
                (
                    30,
                    &body("/OC /MC0 BDC 0 0 10 10 re f EMC 20 20 10 10 re f"),
                ),
            ],
        )
    };
    let (chained, paints) = run(&page("20 0 R"), Reading::Default).unwrap();
    let (twin, twin_paints) = run(&page("22 0 R"), Reading::Default).unwrap();
    assert_eq!(paints, twin_paints);
    let note = "standard: /OC refers to object 20 0, whose value is a reference: the value is \
                object 22 0 at the chain's end (§7.3.10)";
    let texts = |outcome: &Outcome| -> Vec<String> {
        by_standard(outcome)
            .into_iter()
            .map(|(_, text)| text.to_owned())
            .collect()
    };
    assert_eq!(texts(&chained), [note]);
    assert_eq!(texts(&twin), Vec::<String>::new());
}
