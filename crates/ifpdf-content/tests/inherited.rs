//! A name that is not in the `/Resources` of the stream. The mask value in ours and in gs (the
//! mask gives no spot colourants, so pixels), the count of lookup steps into operators and the
//! memory of misses. The bombs are `#[ignore]`: `cargo test --release -p ifpdf-content --test
//! inherited -- --ignored --nocapture`.
mod common;

#[path = "../../ifpdf-cos/tests/cpu_time/mod.rs"]
mod cpu_time;

use std::time::Duration;

use common::cases;
use common::*;
use ifpdf_content::{Interpreter, Options, Outcome};
use ifpdf_model::{Error, ErrorKind, ObjId};

/// The `/Fw` bodies: the page has white on a quarter of the width, the caller on three quarters;
/// the areas differ, and the sum of the Black plate tells them apart.
const PAGE_FW: &[u8] = b"1 g 0 0 25 100 re f";
const CALLER_FW: &[u8] = b"1 g 0 0 75 100 re f";

/// The stream objects whose operators were executed inside soft mask regions.
fn streams_in_masks(sink: &Recorder) -> Vec<ObjId> {
    let mut depth = 0usize;
    let mut found = Vec::new();
    for event in &sink.events {
        match event {
            Event::Enter("mask") => depth += 1,
            Event::Leave("mask") => depth -= 1,
            Event::Operator { span, .. } if depth > 0 => found.push(span.from.stream.id()),
            _ => {}
        }
    }
    found
}

/// A run of the first page; `gs_rule`: a form without its own `/Resources` by the gs rule.
///
fn run_rule(bytes: &[u8], gs_rule: bool) -> Recorder {
    let doc = open(bytes);
    let mut interpreter = Interpreter::new(&doc, Options::default())
        .expect("interpreter")
        .value;
    interpreter.set_form_resources_gs(gs_rule);
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let mut sink = Recorder::default();
    interpreter.run(&page, &mut sink).expect("run");
    sink
}

/// The value in ours: inside the mask region the operators of the stream of the `/Fw` that gs finds
/// were executed (with the gs rule), and none of the other; by the standard for the rows of
/// [`cases::FORM_RESOURCES_ROWS`] it is the `/Fw` of the page.
#[test]
fn mask_takes_the_value_gs_takes() {
    let rows = cases::mask_rows(PAGE_FW, CALLER_FW);
    eprintln!("mask_takes_the_value_gs_takes: rows {}", rows.len());
    let mut failed = Vec::new();
    for gs_rule in [true, false] {
        for (case, _, fw) in &rows {
            let gone = cases::FORM_RESOURCES_ROWS
                .iter()
                .any(|row| row.0 == case.name);
            let fw = if gone && !gs_rule { fw.other() } else { *fw };
            let sink = run_rule(&case.bytes, gs_rule);
            let streams = streams_in_masks(&sink);
            let ran = |object: u32| streams.contains(&ObjId::new(object, 0));
            if !ran(fw.object()) || ran(fw.other().object()) {
                failed.push(format!(
                    "{} (правило gs {gs_rule}): ждём /Fw {}, потоки в маске {streams:?}",
                    case.name,
                    fw.object()
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The control: the same file, where the `/Fw` of the object `object` lies in the own resources of
/// the group and the group draws it itself.
fn control(page: &Page, object: u32) -> Vec<u8> {
    let resources = format!("<</XObject <</Fw {object} 0 R>>>>");
    page.clone()
        .obj(
            20,
            &cases::mask_group(Some(resources.as_bytes()), b"/Fw Do"),
        )
        .bytes()
}

/// The ink amount of the Black plate of a fresh `gs tiffsep`.
fn black(pdf: &[u8], temp: &Temp, name: &str) -> u64 {
    let gs = tiffsep(pdf, &temp.0, name);
    assert_eq!(gs.code, 0, "{name}: gs code {}, {:?}", gs.code, gs.messages);
    plate_ink(&temp.0.join(format!("{name}-p1(Black).tif")))
}

/// The value in gs is the relation 'variant = control': the sum of the Black plate of the variant
/// equals the sum of the control with the expected `/Fw` and is not equal to the sum of the control
/// with the other.
#[test]
fn gs_takes_the_expected_mask() {
    if !gs_ready("gs_takes_the_expected_mask") {
        return;
    }
    let temp = Temp::new("inherited");
    let rows = cases::mask_rows(PAGE_FW, CALLER_FW);
    eprintln!("gs_takes_the_expected_mask: rows {}", rows.len());
    let mut failed = Vec::new();
    for (case, page, fw) in &rows {
        let variant = black(&case.bytes, &temp, case.name);
        let expected = black(
            &control(page, fw.object()),
            &temp,
            &format!("{}-expected", case.name),
        );
        let other = black(
            &control(page, fw.other().object()),
            &temp,
            &format!("{}-other", case.name),
        );
        eprintln!(
            "{}: Black — variant {variant}, control {expected}, the other {other}",
            case.name
        );
        if variant != expected || variant == other {
            failed.push(format!(
                "{}: вариант {variant}, контроль с /Fw {} — {expected}, с другой — {other}",
                case.name,
                fw.object()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

// ---- a repeat in `inks` ----

/// `/ColorSpace <</CSA …>>` with the spot colourant `name`.
fn spot_space(name: &str, c1: &str) -> String {
    format!(
        "/ColorSpace <</CSA {}>>",
        String::from_utf8_lossy(&sep(name, c1))
    )
}

/// Ya8 (`measure.py`, `P8a`): one cell `<<>>`, `scn` on the page without a name, drawing in G1 (B)
/// and G2 (C).
fn cell_twice() -> Vec<u8> {
    let cell = stream(
        b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources <<>>",
        b"/CSA cs 1 scn 0 0 5 5 re f",
    );
    Page::new(
        b"/Pattern cs /P1 scn /G1 Do /G2 Do",
        b"<< /Pattern <</P1 12 0 R>> /XObject <</G1 31 0 R /G2 32 0 R>>>>",
    )
    .obj(12, &cell)
    .obj(
        31,
        &form(
            b"10 10 30 30 re f",
            Some(format!("<<{}>>", spot_space("SpotB", "1 0 0 0")).as_bytes()),
            b"",
        ),
    )
    .obj(
        32,
        &form(
            b"50 50 30 30 re f",
            Some(format!("<<{}>>", spot_space("SpotC", "0 0 1 0")).as_bytes()),
            b"",
        ),
    )
    .bytes()
}

/// A glyph `<<>>` shown in the form X without a name; X is called by G1 (B) and G2 (C), the page
/// has no name.
fn glyph_through_form() -> Vec<u8> {
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>";
    let caller = |spot: &str, c1: &str| {
        form(
            b"/X Do",
            Some(format!("<<{} /XObject <</X 30 0 R>>>>", spot_space(spot, c1)).as_bytes()),
            b"",
        )
    };
    Page::new(b"/G1 Do /G2 Do", b"<</XObject <</G1 31 0 R /G2 32 0 R>>>>")
        .obj(
            30,
            &form(
                b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
                Some(b"<</Font <</T3 14 0 R>>>>"),
                b"",
            ),
        )
        .obj(14, font)
        .obj(
            15,
            &stream(b"", b"1000 0 d0 /CSA cs 1 scn 0 0 800 800 re f"),
        )
        .obj(31, &caller("SpotB", "1 0 0 0"))
        .obj(32, &caller("SpotC", "0 0 1 0"))
        .bytes()
}

/// Change 4 through the frames of a cell and a glyph: the cell key goes to `never`, the feature
/// passes through the glyph frame to the form: `inks` = `run`; the page refuses (G). A relation
/// of two paths to one answer, gs is not needed.
#[test]
fn repeats_through_cell_and_glyph_keep_inks_equal_to_run() {
    for (name, bytes) in [
        ("cell_twice", cell_twice()),
        ("glyph_through_form", glyph_through_form()),
    ] {
        let (run, _) = run(&bytes);
        let skipped = inks(&bytes).expect("inks");
        assert!(!run.repairs.is_empty(), "{name}: {:?}", run.warnings);
        assert_eq!(
            spots(&run),
            ["SpotB", "SpotC"],
            "{name}: the run colourants by the frame at the moment of execution"
        );
        assert_eq!(skipped.inks, run.inks, "{name}");
    }
}

// ---- operators and memory ----

/// The chain 'page → `k` forms with their own resources → the cell P1 → the cell P2 `<<>>`'; P2
/// asks for `n` missing names.
fn chain_to_cell(k: usize, n: usize) -> Vec<u8> {
    let mut page = Page::new(b"/F0 Do", b"<</XObject <</F0 100 0 R>>>>");
    for index in 0..k {
        let number = 100 + index as u32;
        let (body, resources) = if index + 1 < k {
            (
                format!("/F{} Do", index + 1),
                format!("<</XObject <</F{} {} 0 R>>>>", index + 1, number + 1),
            )
        } else {
            (
                "/Pattern cs /P1 scn 0 0 1 1 re f".to_string(),
                "<</Pattern <</P1 200 0 R>>>>".to_string(),
            )
        };
        page = page.obj(
            number,
            &form(body.as_bytes(), Some(resources.as_bytes()), b""),
        );
    }
    let tiling = |resources: &[u8], body: &[u8]| {
        stream(
            &[
                b"/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources ".as_slice(),
                resources,
            ]
            .concat(),
            body,
        )
    };
    let names: String = (0..n).map(|name| format!("/M{name} cs ")).collect();
    page.obj(
        200,
        &tiling(
            b"<</Pattern <</P2 201 0 R>>>>",
            b"/Pattern cs /P2 scn 0 0 1 1 re f",
        ),
    )
    .obj(201, &tiling(b"<<>>", names.as_bytes()))
    .bytes()
}

/// R3: every lookup step beyond its own resources is an operator, with a context repeat too. Per
/// name: the page step at P2, the frame P1, the page step behind P1, `k` form frames, the page
/// frame.
#[test]
fn every_search_step_counts_as_operator() {
    for (k, n) in [(1, 1), (3, 10), (5, 7)] {
        let (outcome, sink) = run(&chain_to_cell(k, n));
        // Own operators by streams: the `Do` of the page and `k − 1` forms; the last form and P1
        // have `cs`, `scn`, `re`, `f`; P2 has `n` skipped `cs`.
        let own = (1 + (k - 1) + 4 + 4 + n) as u64;
        let walked = (n * (k + 4)) as u64;
        assert_eq!(
            outcome.spent.operators,
            own + walked,
            "k={k} n={n}: {:?}",
            outcome.spent
        );
        // A skipped operator gives no `Operator` event.
        assert_eq!(
            outcome.spent.operators - sink.operators,
            (n * (k + 5)) as u64,
            "k={k} n={n}: {:?}, events {}",
            outcome.spent,
            sink.operators
        );
    }
}

/// A Type 3 glyph `<<>>` asks for `count` different missing names.
fn glyph_missing(count: usize) -> Vec<u8> {
    let names: String = (0..count).map(|name| format!("/N{name} cs ")).collect();
    let font = b"<</Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs <</g 15 0 R>> /Encoding <</Type /Encoding /Differences [65 /g]>> /FirstChar 65 /LastChar 65 /Widths [1000] /Resources <<>>>>";
    Page::new(
        b"0 g BT /T3 20 Tf 10 10 Td (A) Tj ET",
        b"<</ColorSpace <</A /DeviceGray>> /Font <</T3 14 0 R>>>>",
    )
    .obj(14, font)
    .obj(
        15,
        &stream(b"", &[b"1000 0 d0 ".as_slice(), names.as_bytes()].concat()),
    )
    .bytes()
}

/// R3: the misses of the page steps and of the callers are not remembered: what is held does not
/// grow with the number of different missing names.
#[test]
fn page_step_misses_are_not_remembered() {
    let (few, _) = run(&glyph_missing(10));
    let (many, _) = run(&glyph_missing(1000));
    assert_eq!(few.spent.held, many.spent.held);
}

// ---- bombs ----

/// `run` and `inks` of the first page with the thread CPU time of each (`cpu_time`).
fn timed(bytes: &[u8], options: Options) -> [(Result<Outcome, Error>, Duration); 2] {
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, options).expect("interpreter").value;
    let page = doc.page(1).expect("page 1").expect("the page is readable");
    let (run_time, run) = cpu_time::spent(|| interpreter.run(&page, &mut ifpdf_content::NoSink));
    let (inks_time, inks) = cpu_time::spent(|| interpreter.inks(&page));
    [(run, run_time), (inks, inks_time)]
}

/// A chain of `length` forms, the last but one has `/CSA`, the last `<<>>` does `/CSA cs`
/// `searches` times; the content of the last is Flate-compressed.
fn deep_chain(length: u32, searches: usize) -> Vec<u8> {
    let mut page = Page::new(b"/F Do", b"<</XObject <</F 100 0 R>>>>");
    for index in 0..length - 1 {
        let space = if index + 2 == length {
            "/ColorSpace <</CSA /DeviceGray>> "
        } else {
            ""
        };
        let resources = format!("<<{space}/XObject <</F {} 0 R>>>>", 101 + index);
        page = page.obj(
            100 + index,
            &form(b"/F Do", Some(resources.as_bytes()), b""),
        );
    }
    let content = "/CSA cs ".repeat(searches);
    let last = stream(
        b"/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources <<>> /Filter /FlateDecode",
        &ifpdf_cos::testing::zlib(content.as_bytes()),
    );
    page.obj(100 + length - 1, &last).bytes()
}

/// The depth of the bomb chain (rollback 6 of P3: a walk of the frames up to the page at every
/// lookup). A pass over a frame is hundreds of times cheaper than a finding, and the ratio
/// 'rollback / fix' does not depend on the number of findings, only on the depth: with 1,000 forms
/// the rollback added to 0.5 s only 0.14 s, with 10,000 6.4 s, with 30,000 22 s against 0.8 s
/// (release). The depth is beyond the default nesting limit; the limit is raised only here.
///
const DEEP: u32 = 30_000;

/// The mark 'took from the callers' is O(1) per lookup. A deep chain and 10^6 findings at the
/// nearest frame: `run` and `inks` are `Ok`, each under 2 s.
#[test]
#[ignore]
fn deep_chain_with_a_million_finds() {
    let bytes = deep_chain(DEEP, 1_000_000);
    let options = || {
        let mut options = Options::default();
        options.limits.depth = DEEP as usize + 24;
        options
    };
    // The least of `cpu_time::ROUNDS` thread-CPU samples of each: the bound is 2 × the idle
    // time, too close for one wall-clock sample on a loaded machine.
    let mut rounds: Vec<_> = (0..cpu_time::ROUNDS)
        .map(|_| timed(&bytes, options()))
        .collect();
    let least: [Duration; 2] = std::array::from_fn(|index| {
        rounds
            .iter()
            .filter_map(|round| round.get(index).map(|(_, time)| *time))
            .min()
            .expect("rounds")
    });
    let last = rounds.pop().expect("rounds");
    for ((label, (result, _)), time) in ["run", "inks"].into_iter().zip(last).zip(least) {
        let outcome = result.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        eprintln!(
            "deep_chain_with_a_million_finds: {label} {:.3} s, operators {}",
            time.as_secs_f64(),
            outcome.spent.operators
        );
        assert!(
            has(&outcome, "pdf.gs_repair", "taken from the calling stream"),
            "{label}"
        );
        assert!(time < Duration::from_secs(2), "{label}: {time:?}");
    }
}

/// A fan of 40 levels, the leaf `<<>>` takes the name from the page: the outcome of each form
/// depends on the callers, a repeat in `inks` is not skipped, and `inks`, like `run`, hits the
/// operator limit (a key with a chain of contexts is rejected).
#[test]
#[ignore]
fn fan_of_forty_levels_with_inherited_leaf() {
    let mut page = Page::new(
        b"/F0 Do",
        b"<</ColorSpace <</CSA /DeviceGray>> /XObject <</F0 100 0 R>>>>",
    );
    for level in 0..40u32 {
        let (body, resources): (&[u8], String) = if level + 1 < 40 {
            (
                b"/N Do /N Do",
                format!("<</XObject <</N {} 0 R>>>>", 101 + level),
            )
        } else {
            (b"/CSA cs 0 0 1 1 re f", "<<>>".to_string())
        };
        page = page.obj(100 + level, &form(body, Some(resources.as_bytes()), b""));
    }
    for (label, (result, time)) in ["run", "inks"]
        .into_iter()
        .zip(timed(&page.bytes(), Options::default()))
    {
        eprintln!(
            "fan_of_forty_levels_with_inherited_leaf: {label} {:.3} s",
            time.as_secs_f64()
        );
        let error = result.expect_err(label);
        assert_eq!(error.kind, ErrorKind::Limit, "{label}: {error:?}");
        assert!(
            error.message.contains("operator limit"),
            "{label}: {error:?}"
        );
    }
}
