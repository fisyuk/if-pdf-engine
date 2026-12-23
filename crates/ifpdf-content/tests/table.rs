//! The first test checks the interpreter against the table row; the second checks the table rows
//! against a `gs tiffsep` run (macOS only, skipped at `PDFE_GSREF_SKIP=1`), read from the gsref
//! cache of gs text runs: gs runs only on a miss.
//!
//!
//!
//!
//! Catches: an interpreter outcome (colourants, drop, class, warnings with the stream and place)
//! ≠ the measured table row, and a table row gone stale against gs; axes: the table — the
//! interpreter path the row exercises; the form resources rule (standard, gs) — the lookup of
//! `/Resources`.
mod common;

use common::Sections;
use common::cases::{self, Case, Class};
use common::*;
use ifpdf_content::{Interpreter, Options, Outcome};
use ifpdf_model::ObjId;

/// The W/E expectation of a Gp row: `stream inherited a resource` only in warnings.
const W: Sections = Sections {
    warnings: true,
    errors: false,
};

/// The mark of the two notes of class Gp.
const K15: &str = "the stream inherited a resource; drawn repaired";

/// The first position of `needle` in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len())
        .position(|window| window == needle)
}

/// The Type 3 procedure objects in execution order: the stream of the first operator after entry
/// into the glyph.
fn glyph_procs(sink: &Recorder) -> Vec<u32> {
    let mut out = Vec::new();
    let mut waiting = false;
    for event in &sink.events {
        match event {
            Event::Enter("glyph") => waiting = true,
            Event::Operator { span, .. } if waiting => {
                out.push(span.from.stream.id().num);
                waiting = false;
            }
            _ => {}
        }
    }
    out
}

/// The widths and both chains: the widths of the visible glyphs are as in the row; the positions
/// are known in both chains or in neither; the gs origin shift (24.8) between neighbouring
/// glyphs equals the exact one to within the truncation by terms and the rounding (3/256).
///
fn chains(case: &Case, sink: &Recorder) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(expected) = &case.widths {
        let got: Vec<Option<f64>> = sink.glyphs.iter().map(|glyph| glyph.1).collect();
        if &got != expected {
            problems.push(format!("ширины {got:?}, ждали {expected:?}"));
        }
        for glyph in &sink.glyphs {
            if glyph.2.is_some() != glyph.3.is_some() {
                problems.push(format!(
                    "the chains differ in whether the position is known: {glyph:?}"
                ));
            }
        }
        for pair in sink.glyphs.windows(2) {
            let (Some(a), Some(b), Some(ga), Some(gb)) =
                (pair[0].2, pair[1].2, pair[0].3, pair[1].3)
            else {
                continue;
            };
            for axis in 0..2 {
                let exact = b[4 + axis] - a[4 + axis];
                let gs = (gb.origin[axis] - ga.origin[axis]) as f64 / 256.0;
                if (exact - gs).abs() > 3.0 / 256.0 {
                    problems.push(format!(
                        "shift along the axis {axis}: exact {exact}, gs {gs}"
                    ));
                }
            }
        }
    }
    if let Some(expected) = &case.procs {
        let got = glyph_procs(sink);
        if &got != expected {
            problems.push(format!("Type 3 procedures {got:?}, expected {expected:?}"));
        }
    }
    problems
}

/// `run` and `inks` of the first page and the run sink; `gs_rule`: a form without its own
/// `/Resources` by the gs rule.
fn both_with_sink(case: &Case, gs_rule: bool) -> (Outcome, Outcome, Recorder) {
    let doc = open(&case.bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Recorder::default();
    let run = interpreter
        .run(&page, &mut sink)
        .unwrap_or_else(|error| panic!("{}: run: {error:?}", case.name));
    assert_eq!(
        sink.depth, 0,
        "{}: each enter is closed by leave",
        case.name
    );
    let inks = interpreter
        .inks(&page)
        .unwrap_or_else(|error| panic!("{}: inks: {error:?}", case.name));
    (run, inks, sink)
}

/// The deviations of a row from the table; an empty list: the row agrees.
fn check(case: &Case, run: &Outcome, inks: &Outcome) -> Vec<String> {
    let mut problems = Vec::new();
    let got: Vec<&[u8]> = run.inks.spots.iter().map(|name| name.as_bytes()).collect();
    // A 'by the standard' row: its own colourants, otherwise the gs measurement. A gs limit not
    // repeated: its own colourants too.
    //
    let (want, of) = match (case.class, &case.own_spots) {
        (Class::Std | Class::Limit, Some(own)) => {
            if *own == case.spots {
                problems.push(String::from(
                    "own colourants equal the gs measurement: the row is outdated",
                ));
            }
            (own, "own")
        }
        (Class::Std | Class::Limit, None) => {
            problems.push(format!("class {:?} without own_spots", case.class));
            (&case.spots, "by the measurement")
        }
        _ => (&case.spots, "by the measurement"),
    };
    if got != *want {
        problems.push(format!(
            "краски {:?}, {of} {:?}",
            got.iter()
                .map(|n| String::from_utf8_lossy(n))
                .collect::<Vec<_>>(),
            want.iter()
                .map(|n| String::from_utf8_lossy(n))
                .collect::<Vec<_>>()
        ));
    }
    // A gs limit not repeated: gs drops (`case.drop`), the engine does not.
    let drop = case.drop && case.class != Class::Limit;
    if case.class == Class::Limit && !case.drop {
        problems.push(String::from("class Limit without the gs drop"));
    }
    if run.inks.dropped.is_empty() == drop {
        problems.push(format!("drop {:?}, expected {drop}", run.inks.dropped));
    }
    if inks.inks != run.inks {
        problems.push(format!("inks {:?} ≠ run {:?}", inks.inks, run.inks));
    }
    let has = |code: &str| {
        run.warnings
            .iter()
            .chain(&run.repairs)
            .any(|warning| warning.code == code)
    };
    // Gp: a drawn `pdf.gs_repair` with the text of a name taken from the calling stream, its
    // text in `drawn`; any other entry of `repairs` is another kind.
    let gp = |warning: &&ifpdf_model::Warning| {
        warning.code == "pdf.gs_repair"
            && warning.text.contains(K15)
            && run.drawn.contains(&warning.text)
    };
    let accepted = run.repairs.iter().any(|warning| gp(&warning));
    let other = run.repairs.iter().any(|warning| !gp(&warning));
    let ok = match case.class {
        Class::One => !has("pdf.content") && !has("pdf.gs_reading") && !accepted && !other,
        Class::OneNe => has("pdf.gs_reading") && !other,
        Class::Two | Class::A => has("pdf.content") && !accepted && !other,
        Class::G => other,
        Class::P => has("pdf.gs_limit") && !other,
        Class::Accepted => accepted && !other,
        Class::Std => has("pdf.by_standard") && !other,
        Class::StdG => !has("pdf.content") && !has("pdf.gs_reading") && !accepted && !other,
        Class::Limit => has("pdf.gs_limit") && !other,
    };
    if !ok {
        problems.push(format!(
            "class {:?}: warnings {:?}, repairs {:?}",
            case.class, run.warnings, run.repairs
        ));
    }
    // Gp is only a lookup among the calling forms and the page: in gs it is only in warnings.
    //
    if case.class == Class::Accepted && case.inherited != Some(W) {
        problems.push(format!(
            "Gp with the W/E expectation {:?}, not only W",
            case.inherited
        ));
    }
    for note in &case.notes {
        let offset = note.needle.map(|needle| {
            let data = case
                .streams
                .iter()
                .find(|(object, _)| *object == note.object)
                .map(|(_, data)| data.as_slice())
                .unwrap_or_else(|| panic!("{}: no stream {}", case.name, note.object));
            find(data, needle)
                .unwrap_or_else(|| panic!("{}: no place in the stream {}", case.name, note.object))
        });
        let found = run.warnings.iter().chain(&run.repairs).any(|warning| {
            warning.code == note.code
                && warning.text.contains(note.text)
                && warning.object == Some(ObjId::new(note.object, 0))
                && (offset.is_none() || warning.offset == offset)
        });
        if !found {
            problems.push(format!(
                "нет {} «{}» в {} у {:?}: {:?} {:?}",
                note.code, note.text, note.object, offset, run.warnings, run.repairs
            ));
        }
    }
    problems
}

/// Rows with the gs rule: by the measurement, the Ts6 count 0; by the standard the ones that left
/// ([`cases::FORM_RESOURCES_ROWS`]) by the page, the Ts6 count > 0 exactly for the marked.
///
#[test]
fn rows_follow_the_tables() {
    let mut failed = Vec::new();
    let all = cases::all();
    eprintln!("rows_follow_the_tables: rows {}", all.len());
    for row in cases::FORM_RESOURCES_ROWS {
        assert!(
            all.iter().any(|case| case.name == row.0),
            "the Ts6 row {} is not in the tables",
            row.0
        );
    }
    for (gs_rule, rows) in [(true, cases::all()), (false, cases::all_standard())] {
        for case in &rows {
            let (run, inks, sink) = both_with_sink(case, gs_rule);
            let mut problems = check(case, &run, &inks);
            problems.extend(chains(case, &sink));
            let gone = cases::FORM_RESOURCES_ROWS
                .iter()
                .any(|row| row.0 == case.name && row.4);
            let counted = run.form_resources_differs > 0;
            if counted != (gone && !gs_rule)
                || inks.form_resources_differs != run.form_resources_differs
            {
                problems.push(format!(
                    "the Ts6 count run {} inks {}, the one that left {gone}",
                    run.form_resources_differs, inks.form_resources_differs
                ));
            }
            if !problems.is_empty() {
                failed.push(format!(
                    "{} {} (gs rule {gs_rule}): {}",
                    case.table,
                    case.name,
                    problems.join("; ")
                ));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "rows {}, differ {}:\n{}",
        all.len(),
        failed.len(),
        failed.join("\n")
    );
}

/// A fresh `gs tiffsep`: the colourants in order, the drop, the complaints and the code by class.
#[test]
fn rows_match_ghostscript() {
    if !gs_ready("rows_match_ghostscript") {
        return;
    }
    let cache = cache();
    let mut failed = Vec::new();
    let all = cases::all();
    eprintln!("rows_match_ghostscript: rows {}", all.len());
    for case in &all {
        let gs = tiffsep_cached(&cache, &case.bytes);
        let mut problems = Vec::new();
        let expected: Vec<Vec<u8>> = case.spots.iter().map(|name| name.to_vec()).collect();
        if gs.spots != expected {
            problems.push(format!(
                "gs colourants {:?}",
                gs.spots
                    .iter()
                    .map(|n| String::from_utf8_lossy(n).into_owned())
                    .collect::<Vec<_>>()
            ));
        }
        if gs.skipping() != case.drop {
            problems.push(format!("gs drop {}", gs.skipping()));
        }
        let silent = !gs.complains() && !gs.skipping();
        let class_ok = match case.class {
            Class::One | Class::OneNe | Class::Two | Class::Std => silent && gs.code == 0,
            Class::A | Class::G | Class::Accepted | Class::StdG | Class::Limit => {
                !silent && gs.code == 0
            }
            Class::P => gs.code != 0,
        };
        if !class_ok {
            problems.push(format!(
                "class {:?}: gs code {}, complaints {:?}",
                case.class, gs.code, gs.messages
            ));
        }
        if let Some(expected) = case.inherited
            && gs.inherited() != expected
        {
            problems.push(format!(
                "W/E: gs {:?}, by the measurement {expected:?}; summary {:?}",
                gs.inherited(),
                gs.messages
            ));
        }
        if !problems.is_empty() {
            failed.push(format!(
                "{} {}: {}",
                case.table,
                case.name,
                problems.join("; ")
            ));
        }
    }
    let stats = cache.stats();
    eprintln!(
        "rows_match_ghostscript: gs runs {}, cache hits {}",
        stats.gs_runs, stats.hits
    );
    assert!(
        failed.is_empty(),
        "rows {}, differ from gs {}:\n{}",
        all.len(),
        failed.len(),
        failed.join("\n")
    );
}
