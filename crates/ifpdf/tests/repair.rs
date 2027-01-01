//! The CLI reads a broken input as gs mode. The cases are
//! `ifpdf_cos::testing::broken::cases::all()`; the call is `ifpdf::run` in process, the files are
//! in a temporary test folder.
mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::{dir, synth};
use ifpdf::GsEnv;
use ifpdf_cos::testing::broken::cases;
use ifpdf_model::{Bytes, Document, Layout, Limits, Repair, RepairKind, SaveOptions};

/// Cases without `%PDF-` in the header window: `input.not_pdf` on any `pdfwrite` line.
const NOT_PDF: [&str; 5] = [
    "head_missing",
    "head_junk_2k_abs",
    "head_win_1024",
    "head_win_1025",
    "head_tok_1025",
];

/// The end of every repair hint.
const COPY: &str = "-sDEVICE=pdfwrite can then write a repaired copy: ifpdf --repair \
                    -sDEVICE=pdfwrite -o <copy.pdf> <file>";
/// The start of the command-line hint of an input that does not open.
const CLI_HINT_HEAD: &str = "; it may read with --repair";
/// The command-line hint, without and with `-dPDFSTOPONERROR` before the input.
const CLI_HINT: &str = "; it may read with --repair, and -sDEVICE=pdfwrite can then write a \
                        repaired copy: ifpdf --repair -sDEVICE=pdfwrite -o <copy.pdf> <file>";
const CLI_HINT_STOP: &str = "; it may read with --repair and without -dPDFSTOPONERROR, and \
                             -sDEVICE=pdfwrite can then write a repaired copy: ifpdf --repair \
                             -sDEVICE=pdfwrite -o <copy.pdf> <file>";

/// Cases the `pdfwrite` check under `-dPDFSTOPONERROR` refuses: code 1, no file,
/// `pdf.malformed`, where the API oracle writes; the repair lines stay the oracle's.
const CONTENT_STOP: [&str; 1] = [
    // `/Contents` of page 2 refers to a missing object: gs `pdfwrite` with the switch exits 1.
    //
    "ref_missing_contents",
];

/// A page tree read past a defect: with the switch the stop check refuses as gs stops, without it
/// the tree is mended: a `/Kids` item that refers to a missing object, one that leads back to the
/// root, one without a `/Type`, one that does not read (with `--repair`), a `/Count` that does
/// not fit.
const KIDS_STOP: [&str; 6] = [
    "kids_missing_ref",
    "kids_cycle",
    "page_no_type",
    "dupok_zero3",
    "count_more",
    "count_less",
];

/// `/Contents 7 0 R` of page 2 under `/Size 7`, no entry, its body in a gap: the reference reads
/// null in every reading (ISO 32000-2 7.3.10), so with the switch the stop check refuses as for
/// any missing `/Contents`. The departure of D4: gs rebuilds the table and reads the body. Under
/// the switch gs was measured on `fr_above`, a similar shape (a resource `999 0 R`), where it
/// exits 1 for its own reason; on this file `TO MEASURE`.
///
const D4_STOP: [&str; 1] = ["ref_body_noentry"];

/// The default gs mode: the default kinds.
fn safe() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()))
}

/// `-dPDFSTOPONERROR` without `--repair`: the default kinds of the 'STOP' column.
fn stop() -> Repair {
    Repair::only(safe().kinds().filter(|kind| kind.stop()))
}

/// `-dPDFSTOPONERROR --repair`: all kinds of the 'STOP' column.
fn stop_repair() -> Repair {
    Repair::only(Repair::gs().kinds().filter(|kind| kind.stop()))
}

struct Ran {
    code: i32,
    out: Vec<u8>,
    err: String,
}

fn run_env(args: &[&str], env: &GsEnv) -> Ran {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = ifpdf::run(&args, env, &mut &b""[..], &mut out, &mut err);
    Ran {
        code,
        out,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn run(args: &[&str]) -> Ran {
    run_env(args, &GsEnv::default())
}

fn path(p: &Path) -> &str {
    p.to_str().expect("UTF-8 path")
}

/// The `Warning: pdf.repair_*` lines of stderr.
fn repair_lines(err: &str) -> Vec<&str> {
    err.lines()
        .filter(|line| line.starts_with("Warning: pdf.repair_"))
        .collect()
}

/// The codes of the `Warning: pdf.repair_*` lines in order.
fn repair_codes(err: &str) -> Vec<&str> {
    repair_lines(err)
        .iter()
        .filter_map(|line| line.strip_prefix("Warning: ")?.split(": ").next())
        .collect()
}

/// The codes of `repair_warnings()` of the document: one each, in `RepairKind` order.
fn kinds_of(doc: &Document) -> Vec<&'static str> {
    let warnings = doc.repair_warnings();
    RepairKind::ALL
        .iter()
        .map(|kind| kind.code())
        .filter(|code| warnings.iter().any(|w| w.code == *code))
        .collect()
}

/// Oracle (a): open with the set, write `Auto` without cleaning. The result is bytes or an error
/// code and the repair codes of the document after the write (opening failed — empty).
fn oracle(data: &[u8], repair: Repair) -> (Result<Vec<u8>, &'static str>, Vec<&'static str>) {
    let mut doc = match Document::open_with(Bytes::from(data.to_vec()), &Limits::default(), repair)
    {
        Ok(doc) => doc,
        Err(e) => return (Err(e.kind.code()), Vec::new()),
    };
    // The command line mends the page tree before it writes and, when a skipped `/Kids` item left
    // it, writes without the unreachable.
    let dropped = !doc.null_kids().is_empty();
    if let Err(e) = doc.drop_null_kids() {
        return (Err(e.kind.code()), Vec::new());
    }
    let saved = doc.save(&SaveOptions {
        layout: Layout::Auto,
        strip_unreachable: dropped,
        ..SaveOptions::default()
    });
    let codes = kinds_of(&doc);
    (
        saved.map(|s| s.bytes.to_vec()).map_err(|e| e.kind.code()),
        codes,
    )
}

fn case(name: &str) -> Vec<u8> {
    cases::all()
        .into_iter()
        .find(|(case, _)| *case == name)
        .map(|(_, data)| data)
        .unwrap_or_else(|| panic!("no case {name}"))
}

/// Write the cases into a folder: `<name>.pdf`.
fn write_cases(d: &Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let p = d.join(format!("{name}.pdf"));
            std::fs::write(&p, case(name)).expect("input");
            p
        })
        .collect()
}

/// `pdfwrite` with keys before the input: code, stderr, the output file.
fn pdfwrite(keys: &[&str], input: &Path, out: &Path) -> (Ran, Option<Vec<u8>>) {
    let _ = std::fs::remove_file(out);
    let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", path(out)];
    args.extend_from_slice(keys);
    args.push(path(input));
    let ran = run(&args);
    let file = std::fs::read(out).ok();
    (ran, file)
}

/// Check (a): each case, four `pdfwrite` lines against the API oracle.
#[test]
fn pdfwrite_against_api() {
    let d = dir("s161-a");
    let lines: [(&[&str], Repair); 4] = [
        (&[], safe()),
        (&["--repair"], Repair::gs()),
        (&["-dPDFSTOPONERROR"], stop()),
        (&["-dPDFSTOPONERROR", "--repair"], stop_repair()),
    ];
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        let input = d.join("in.pdf");
        std::fs::write(&input, &data).expect("input");
        for (keys, repair) in &lines {
            let (ran, file) = pdfwrite(keys, &input, &d.join("out.pdf"));
            let mut fail = |what: String| failures.push(format!("{name} {keys:?}: {what}"));
            // No writer, transfer or refusal text names another program, a library or an
            // internal label.
            for line in common::foreign_lines(&ran.err) {
                fail(format!("a foreign name or label: {line}"));
            }
            if NOT_PDF.contains(&name) {
                if ran.code != 1 || file.is_some() || !ran.err.contains("Error: input.not_pdf: ") {
                    fail(format!("expected input.not_pdf: {} {}", ran.code, ran.err));
                }
                continue;
            }
            let (expected, codes) = oracle(&data, *repair);
            let switch = keys.contains(&"-dPDFSTOPONERROR");
            let kids_stop = switch && KIDS_STOP.contains(&name);
            let d4_stop = switch && D4_STOP.contains(&name);
            let stops = switch && CONTENT_STOP.contains(&name) || kids_stop || d4_stop;
            match expected {
                Ok(_) if stops => {
                    if ran.code != 1
                        || file.is_some()
                        || !ran.err.contains("Error: pdf.malformed: ")
                        || kids_stop && !ran.err.contains("; under -dPDFSTOPONERROR reading stops here")
                        || d4_stop
                            && !ran.err.contains(
                                "page 2: /Contents refers to a missing object 7 0; under -dPDFSTOPONERROR reading stops here",
                            )
                    {
                        fail(format!(
                            "expected the check's pdf.malformed: {} {}",
                            ran.code, ran.err
                        ));
                    }
                }
                Ok(bytes) => {
                    if ran.code != 0 || file.as_deref() != Some(&bytes[..]) {
                        fail(format!(
                            "expected code 0 and the oracle bytes: {} {}",
                            ran.code, ran.err
                        ));
                    }
                }
                Err(code) => {
                    let line = format!("Error: {code}: ");
                    if ran.code != 1 || file.is_some() || !ran.err.contains(&line) {
                        fail(format!("ждали {line}: {} {}", ran.code, ran.err));
                    }
                    // An input that does not open as malformed ends its error with one repair hint
                    // without `--repair`, and gets no command-line hint with it.
                    let opens =
                        Document::open_with(Bytes::from(data.clone()), &Limits::default(), *repair)
                            .is_ok();
                    if code == "pdf.malformed" && !opens {
                        let error = ran.err.lines().find(|l| l.starts_with(&line)).unwrap_or("");
                        let cli = if switch { CLI_HINT_STOP } else { CLI_HINT };
                        let hinted = if keys.contains(&"--repair") {
                            !error.contains(CLI_HINT_HEAD)
                        } else {
                            error.ends_with(COPY)
                                && error.matches(COPY).count() == 1
                                && (!error.contains(CLI_HINT_HEAD) || error.ends_with(cli))
                        };
                        if !hinted {
                            fail(format!("the repair hint: {error}"));
                        }
                    }
                }
            }
            if repair_codes(&ran.err) != codes {
                fail(format!(
                    "lines {:?}, oracle {codes:?}",
                    repair_codes(&ran.err)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The matcher of [`common::foreign_lines`] takes the label shapes of the `Prog` rule, on the label
/// rows of its T1 table; a work name without a colon is no label. The rows of its other labels
/// alone are not taken: `Prog` passes them as whitespace-free keys, a run-time text line is never
/// one.
#[test]
fn foreign_label_shapes() {
    let hits = [
        "rows before it (K20)",
        "kept (E8, E9)",
        "brief S1-252 says",
        "R5+: kind",
        "page 1: gs-repair: gs_repair (x)",
        "the integer part is taken (M8, class 2)",
        "a (M8, see (x)) b",
        "nothing is drawn (SG8)",
        "the part needs 2.x (T6 a)",
        "glyphs overlap: queue line 10",
        "Pattern colour (tasks R9, R10)",
        "see research/25 §13",
    ];
    let not_hits = ["R9 approximate", "a (Table 87) b", "(ISO 32000-2 8.9.7)"];
    for (texts, hit) in [(&hits[..], true), (&not_hits[..], false)] {
        for text in texts {
            let line = format!("Warning: pdf.content: {text}");
            assert_eq!(!common::foreign_lines(&line).is_empty(), hit, "{line}");
        }
    }
}

/// Every case under the four switch lines of [`pdfwrite_against_api`] on one raster device at
/// `-r9`, in process: no stderr line (content and render notes, refusals) names another program,
/// an embedded library or an internal label. The cases are shared out to a few threads, each with
/// its own files, to stay under 10 s in a debug build.
///
#[test]
fn raster_texts_name_no_program() {
    let d = dir("s1255-raster");
    let lines: [&[&str]; 4] = [
        &[],
        &["--repair"],
        &["-dPDFSTOPONERROR"],
        &["-dPDFSTOPONERROR", "--repair"],
    ];
    let all = cases::all();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let start = std::time::Instant::now();
    let failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|w| {
                let (all, d) = (&all, &d);
                s.spawn(move || {
                    let input = d.join(format!("in{w}.pdf"));
                    let out = d.join(format!("out{w}_%d.png"));
                    let mut failures = Vec::new();
                    for (name, data) in all.iter().skip(w).step_by(workers) {
                        std::fs::write(&input, data).expect("input");
                        for keys in lines {
                            let mut args = vec!["-q", "-sDEVICE=png16m", "-r9", "-o", path(&out)];
                            args.extend_from_slice(keys);
                            args.push(path(&input));
                            let ran = run(&args);
                            failures.extend(
                                common::foreign_lines(&ran.err)
                                    .into_iter()
                                    .map(|line| format!("{name} {keys:?}: {line}")),
                            );
                        }
                    }
                    failures
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("worker"))
            .collect()
    });
    eprintln!(
        "raster half: {} cases, {workers} threads, {} ms",
        all.len(),
        start.elapsed().as_millis()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The `inkcov` coverage lines on stdout.
fn inkcov(input: &Path) -> Ran {
    run(&["-q", "-sDEVICE=inkcov", "-o", "-", path(input)])
}

/// Check (b): without keys, `--repair`, STOP by inputs (G15, G16), the header,
/// `nullpage`, two inputs.
#[test]
fn named_cases() {
    let d = dir("s161-b");
    let names = [
        "ok",
        "len_short",
        "dup_broken",
        "head_junk_abs",
        "xref_entry19",
        "xref_obj0_n",
        "stream_cr",
        "gen_mismatch",
        "gen_entry1_body0",
        "xref_one_bad",
        "no_endobj_dict_ok",
        "xref_zero_off",
    ];
    let files = write_cases(&d, &names);
    let file = |name: &str| &files[names.iter().position(|n| *n == name).expect("case")];
    let out = d.join("out.pdf");

    // Without keys.
    let (ran, written) = pdfwrite(&[], file("len_short"), &out);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(written.is_some());
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_length"]);
    let (short, ok) = (inkcov(file("len_short")), inkcov(file("ok")));
    assert_eq!((short.code, ok.code), (0, 0), "{} {}", short.err, ok.err);
    assert_eq!(short.out, ok.out, "inkcov: len_short against ok");
    // Raster: repair lines only by the end line.
    assert_eq!(
        repair_codes(&short.err),
        ["pdf.repair_length"],
        "{}",
        short.err
    );

    let (ran, written) = pdfwrite(&[], file("dup_broken"), &out);
    assert_eq!(ran.code, 1);
    assert!(written.is_none());
    let error = ran
        .err
        .lines()
        .find(|l| l.starts_with("Error: "))
        .unwrap_or("");
    assert!(error.starts_with("Error: pdf.malformed: "), "{}", ran.err);
    assert!(error.contains("duplicate"), "{error}");
    // The `dup_broken` table is shifted (cause 4 of R3): rebuild, then the choice of the body —
    // the lines `xref` and `duplicate` (the full set of codes — by the R3 rules).
    let (ran, _) = pdfwrite(&["--repair"], file("dup_broken"), &out);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(
        repair_codes(&ran.err),
        ["pdf.repair_xref", "pdf.repair_duplicate"]
    );

    // STOP. A refusal — with the oracle's error code at the STOP set.
    let stop_error = |name: &str| {
        let code = oracle(&case(name), stop()).0.expect_err("STOP: refusal");
        format!("Error: {code}: ")
    };
    // `size_small` is not here: `pdfwrite_against_api` checks the same input under the switch.
    let stop_ok = [
        "ok",
        "head_junk_abs",
        "xref_entry19",
        "xref_obj0_n",
        "stream_cr",
        "gen_mismatch",
        "gen_entry1_body0",
    ];
    for name in stop_ok {
        let (ran, written) = pdfwrite(&["-dPDFSTOPONERROR"], file(name), &out);
        assert!(ran.code == 0 && written.is_some(), "{name}: {}", ran.err);
    }
    for name in [
        "len_short",
        "xref_one_bad",
        "no_endobj_dict_ok",
        "xref_zero_off",
    ] {
        let (ran, written) = pdfwrite(&["-dPDFSTOPONERROR"], file(name), &out);
        assert!(
            ran.code == 1 && written.is_none() && ran.err.contains(&stop_error(name)),
            "{name}: {}",
            ran.err
        );
    }

    // G15: any value and the `-s` form.
    for key in [
        "-dPDFSTOPONERROR=false",
        "-dPDFSTOPONERROR=0",
        "-sPDFSTOPONERROR=x",
    ] {
        let (ran, written) = pdfwrite(&[key], file("len_short"), &out);
        assert!(
            ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
            "{key}: {}",
            ran.err
        );
    }
    let (ran, written) = pdfwrite(&["-sPDFSTOPONERROR=x"], file("ok"), &out);
    assert!(ran.code == 0 && written.is_some(), "-s…=x ok: {}", ran.err);

    // G16: the key applies to the inputs after it.
    let w = ["-q", "-sDEVICE=pdfwrite", "-o", path(&out)];
    let two = |first: &Path, second: &Path| {
        let _ = std::fs::remove_file(&out);
        let mut args = w.to_vec();
        args.extend([path(first), "-dPDFSTOPONERROR", path(second)]);
        (run(&args), std::fs::read(&out).ok())
    };
    let (ran, written) = two(file("ok"), file("len_short"));
    assert!(
        ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
        "{}",
        ran.err
    );
    let (ran, written) = two(file("len_short"), file("ok"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let pages = |bytes: Vec<u8>| {
        Document::open_with(Bytes::from(bytes), &Limits::default(), Repair::gs())
            .expect("opening")
            .page_count()
    };
    assert_eq!(
        pages(written.expect("output")),
        pages(case("len_short")) + pages(case("ok"))
    );
    let _ = std::fs::remove_file(&out);
    let env = GsEnv {
        options: Some("-dPDFSTOPONERROR".into()),
        device: None,
    };
    let mut args = w.to_vec();
    args.push(path(file("len_short")));
    let ran = run_env(&args, &env);
    assert!(
        ran.code == 1 && !out.exists() && ran.err.contains(&stop_error("len_short")),
        "GS_OPTIONS: {}",
        ran.err
    );
    let (ran, written) = two(file("len_short"), file("len_short"));
    assert!(
        ran.code == 1 && written.is_none() && ran.err.contains(&stop_error("len_short")),
        "{}",
        ran.err
    );
    let before: Vec<&str> = ran
        .err
        .lines()
        .take_while(|l| !l.starts_with("Error: "))
        .collect();
    let before = before.join("\n");
    assert_eq!(repair_codes(&before), ["pdf.repair_length"], "{}", ran.err);
    assert!(ran.err.contains("Error: "), "{}", ran.err);
    // The input is open, page selection failed: its lines are before `Error:`.
    //
    let _ = std::fs::remove_file(&out);
    let mut args = w.to_vec();
    args.extend(["-sPageList=9", path(file("len_short"))]);
    let ran = run(&args);
    assert!(ran.code == 1 && !out.exists(), "{}", ran.err);
    let (before, error) = ran
        .err
        .split_once("Error: ")
        .unwrap_or_else(|| panic!("no Error: {}", ran.err));
    assert!(error.starts_with("pages."), "{}", ran.err);
    assert_eq!(repair_codes(before), ["pdf.repair_length"], "{}", ran.err);

    // The header: `%PDF-` begins in the window of 1,024 bytes.
    let head = |junk: usize| {
        let mut data = vec![b'x'; junk - 1];
        data.push(b'\n');
        data.extend(case("ok"));
        let p = d.join(format!("head{junk}.pdf"));
        std::fs::write(&p, data).expect("input");
        pdfwrite(&[], &p, &out).0
    };
    let ran = head(1023);
    assert_eq!(ran.code, 0, "1023: {}", ran.err);
    let ran = head(1024);
    assert!(
        ran.code == 1 && ran.err.contains("Error: input.not_pdf: "),
        "1024: {}",
        ran.err
    );

    // `nullpage`.
    let null = |p: &Path| run(&["-q", "-sDEVICE=nullpage", path(p)]);
    let ran = null(file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let label = path(file("xref_zero_off"));
    let lines = repair_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    assert!(
        lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: "))
            && !lines[0].contains("page"),
        "{}",
        lines[0]
    );
    // Raster: one end line, without page lines.
    let ran = inkcov(file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let lines = repair_lines(&ran.err);
    assert!(
        lines.len() == 1
            && lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: ")),
        "{}",
        ran.err
    );
    // Colour proof: the same repair lines as `nullpage`.
    let png = d.join("proof.png");
    let proof = run(&[
        "-q",
        "-sDEVICE=png16m",
        "-difPDFProof",
        "-o",
        path(&png),
        path(file("xref_zero_off")),
    ]);
    let ran_null = null(file("xref_zero_off"));
    assert_eq!(proof.code, 0, "{}", proof.err);
    assert_eq!(
        repair_lines(&proof.err),
        repair_lines(&ran_null.err),
        "{}",
        proof.err
    );
    synth(&d);
    let ran = null(&d.join("brokenxref.pdf"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_xref"]);
    let ran = null(&d.join("bad.pdf"));
    assert_eq!(ran.code, 1);
    let bad = path(&d.join("bad.pdf")).to_owned();
    assert!(
        ran.err.contains(&format!("Error: pdf.malformed: {bad}")),
        "{}",
        ran.err
    );

    // Two inputs on `pdfwrite`.
    let both = |first: &Path, second: &Path| {
        let _ = std::fs::remove_file(&out);
        let mut args = w.to_vec();
        args.extend([path(first), path(second)]);
        run(&args)
    };
    let ran = both(file("len_short"), file("len_short"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(repair_codes(&ran.err), ["pdf.repair_length"; 2]);
    let ran = both(file("ok"), file("xref_zero_off"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let lines = repair_lines(&ran.err);
    assert_eq!(lines.len(), 1, "{}", ran.err);
    assert!(
        lines[0].starts_with(&format!("Warning: pdf.repair_xref_zero: {label}: ")),
        "{}",
        lines[0]
    );

    // `--repair` anywhere and in `GS_OPTIONS`; not the exact word — `switch.unknown`.
    let mut args = w.to_vec();
    args.extend([path(file("dup_broken")), "--repair"]);
    assert_eq!(run(&args).code, 0);
    let env = GsEnv {
        options: Some("--repair".into()),
        device: None,
    };
    let mut args = w.to_vec();
    args.push(path(file("dup_broken")));
    assert_eq!(run_env(&args, &env).code, 0);
    for key in ["--repair=gs", "--repairs"] {
        let (ran, _) = pdfwrite(&[key], file("ok"), &out);
        assert!(
            ran.code == 1 && ran.err.contains("Error: switch.unknown: "),
            "{key}: {}",
            ran.err
        );
    }
}

/// `info` via the API: code, JSON and notes.
fn info_api(data: &[u8], repair: Repair) -> (i32, String, String) {
    //
    let doc =
        match Document::open_gs_reading(Bytes::from(data.to_vec()), &Limits::default(), repair) {
            Ok(doc) => doc,
            Err(e) => return (1, String::new(), e.kind.code().to_owned()),
        };
    match ifpdf_info::info(&doc, &ifpdf_info::Limits::default()) {
        Ok(report) => {
            let mut json = serde_json::to_string_pretty(&report.data).expect("JSON");
            json.push('\n');
            let notes: String = report
                .notes
                .iter()
                .map(|n| format!("Warning: {}: {}\n", n.code, n.text))
                .collect();
            (0, json, notes)
        }
        Err(e) => (1, String::new(), e.kind.code().to_owned()),
    }
}

fn file_repairs(out: &[u8]) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_slice(out).expect("JSON");
    serde_json::from_value(json["file"]["repairs"].clone()).expect("file.repairs")
}

/// Check (v): `info` on every case against the API; `--repair` before and after the file; parsing.
#[test]
fn info_against_api() {
    let d = dir("s161-v");
    let input = d.join("in.pdf");
    let f = path(&input);
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        std::fs::write(&input, &data).expect("input");
        let lines: [(Vec<&str>, Repair); 3] = [
            (vec!["info", f], safe()),
            (vec!["info", "--repair", f], Repair::gs()),
            (vec!["info", f, "--repair"], Repair::gs()),
        ];
        for (args, repair) in lines {
            let ran = run(&args);
            let (code, json, notes) = info_api(&data, repair);
            let same = if code == 0 {
                ran.code == 0 && ran.out == json.as_bytes() && ran.err == notes
            } else {
                ran.code == 1 && ran.err.starts_with(&format!("Error: {notes}: "))
            };
            if !same {
                failures.push(format!("{name} {args:?}: {} {}", ran.code, ran.err));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let files = write_cases(&d, &["ok", "len_short", "xref_zero_off", "dup_broken"]);
    let repairs = |p: &Path| {
        let ran = run(&["info", path(p)]);
        assert_eq!(ran.code, 0, "{}", ran.err);
        (file_repairs(&ran.out), ran.err)
    };
    assert_eq!(repairs(&files[1]).0, ["pdf.repair_length"]);
    assert_eq!(repairs(&files[2]).0, ["pdf.repair_xref_zero"]);
    let (ok, err) = repairs(&files[0]);
    assert!(
        ok.is_empty() && !err.contains("pdf.repair_"),
        "{ok:?} {err}"
    );
    let ran = run(&["info", path(&files[3])]);
    assert!(
        ran.code == 1 && ran.err.starts_with("Error: pdf.malformed: "),
        "{}",
        ran.err
    );
    // As in (b): rebuild and the choice of the body; the order is `file.repairs` of `ifpdf_info`.
    let ran = run(&["info", "--repair", path(&files[3])]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(
        file_repairs(&ran.out),
        ["pdf.repair_duplicate", "pdf.repair_xref"]
    );

    let ok = path(&files[0]);
    for args in [
        vec!["info", "--repair"],
        vec!["info", "--repair", "gs", ok],
        vec!["info", "--repair", "safe", ok],
        vec!["info", ok, "--repair", "gs"],
        vec!["info", "--repair", ok, "--repair"],
    ] {
        let ran = run(&args);
        assert!(
            ran.code == 1 && ran.err.starts_with("Error: cli.usage: "),
            "{args:?}: {}",
            ran.err
        );
    }
    for args in [vec!["info", "--repairs"], vec!["info", "--repair=gs"]] {
        let ran = run(&args);
        assert!(
            ran.code == 1 && ran.err.starts_with("Error: input.not_found: "),
            "{args:?}: {}",
            ran.err
        );
    }
}

/// Check (g): the (a) line without keys and `info` twice — the same code, stdout, stderr and bytes.
#[test]
fn deterministic() {
    let d = dir("s161-g");
    let input = d.join("in.pdf");
    let mut failures = Vec::new();
    for (name, data) in cases::all() {
        std::fs::write(&input, &data).expect("input");
        let once = || {
            let (ran, file) = pdfwrite(&[], &input, &d.join("out.pdf"));
            let info = run(&["info", path(&input)]);
            (
                ran.code, ran.out, ran.err, file, info.code, info.out, info.err,
            )
        };
        if once() != once() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

/// An object stream whose Flate data breaks with no object lost prints its one
/// `pdf.flate_broken` line on the devices that take the opening warnings from `opening_notes`,
/// with code 0 and no repair line; on `pdfwrite` the older opening code of the family prints too
/// (the twin whose data ends early, `pdf.flate_truncated`).
#[test]
fn opening_warnings_by_device() {
    use cases::{objstm_broken, objstm_raw};
    let d = dir("s1111-t2");
    let res: &[u8] = b"<< /ProcSet [/PDF] >>";
    let lines = |err: &str, start: &str| err.lines().filter(|l| l.starts_with(start)).count();
    let broken = [(9, res), (10, b"90 ".as_slice())];
    let input = d.join("ov_int_brk_sp.pdf");
    let data = objstm_broken(&broken, objstm_raw(&broken).len(), true);
    std::fs::write(&input, data).expect("input");
    for device in ["nullpage", "txtwrite", "pdfwrite"] {
        // `pdfwrite` writes a file per page of the two: the line is one per input, not per output.
        let paged = device == "pdfwrite";
        let out = d.join(if paged { "out%d.pdf" } else { "out" });
        let device = format!("-sDEVICE={device}");
        let ran = run(&["-q", &device, "-o", path(&out), path(&input)]);
        assert_eq!(ran.code, 0, "{device}: {}", ran.err);
        let broken = lines(&ran.err, "Warning: pdf.flate_broken: ");
        assert_eq!(broken, 1, "{device}: {}", ran.err);
        assert!(repair_lines(&ran.err).is_empty(), "{device}: {}", ran.err);
        assert!(
            !paged || d.join("out2.pdf").exists(),
            "{device}: two outputs"
        );
    }
    let ended = [(9, res), (10, b"90".as_slice())];
    let input = d.join("ov_int_trunc.pdf");
    let data = objstm_broken(&ended, objstm_raw(&ended).len(), false);
    std::fs::write(&input, data).expect("input");
    let (ran, _) = pdfwrite(&[], &input, &d.join("out.pdf"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let truncated = lines(&ran.err, "Warning: pdf.flate_truncated: ");
    assert_eq!(truncated, 1, "{}", ran.err);
}

/// A warning of the file stands once for the input on the devices that draw a page a call, one of a
/// page once for each page: two pages in an object stream cut in its padding, and the same with
/// both content streams cut, all three under one code.
#[test]
fn a_warning_of_the_file_stands_once() {
    let d = dir("s1438-once");
    // A stored block that is not the last, then the end (RFC 1950, 2.2; RFC 1951, 3.2.4).
    let cut = |data: &[u8]| {
        let len = u16::try_from(data.len()).expect("a short block");
        let mut out = vec![0x78, 0x01, 0x00];
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(data);
        out
    };
    let members: [(u32, &[u8]); 2] = [(9, b"<< /ProcSet [/PDF] >>"), (10, b"90")];
    let content = |number: u32| {
        let data = cut(b"0 0 9 9 re f\n");
        let head = format!(
            "<< /Filter /FlateDecode /Length {} >>\nstream\n",
            data.len()
        );
        let body = [head.as_bytes(), &data, b"\nendstream"].concat();
        (number, 0, body)
    };
    let objstm = |raw: &[u8]| (cut(raw), String::from(" /Filter /FlateDecode"));
    for (name, contents, of_pages) in [
        ("file", vec![], 0),
        ("pages", vec![content(5), content(6)], 1),
    ] {
        let data = cases::structural(&members, &contents, &objstm, cases::FLATE_XREF, b"");
        let input = d.join(format!("{name}.pdf"));
        std::fs::write(&input, data).expect("input");
        let out = d.join("o%d.tif");
        let args = ["-q", "-sDEVICE=tiff32nc", "-r20", "-o"];
        let ran = run(&[&args[..], &[path(&out), path(&input)]].concat());
        assert_eq!(ran.code, 0, "{name}: {}", ran.err);
        let code = "Warning: pdf.flate_truncated: ";
        let lines: Vec<&str> = (ran.err.lines()).filter(|l| l.starts_with(code)).collect();
        assert_eq!(lines.len(), 1 + 2 * of_pages, "{name}: {}", ran.err);
        for page in ["page 1: ", "page 2: "] {
            let named = lines.iter().filter(|l| l.contains(page)).count();
            assert_eq!(named, of_pages, "{name}, {page}: {}", ran.err);
        }
    }
}

//
//
fn sized(objs: &[(u32, Vec<u8>)], size: u32) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = std::collections::BTreeMap::new();
    let mut sorted: Vec<_> = objs.iter().collect();
    sorted.sort_by_key(|(num, _)| *num);
    for (num, body) in sorted {
        offsets.insert(*num, out.len());
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let last = offsets.keys().max().copied().unwrap_or(0);
    let at = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", last + 1).as_bytes());
    for num in 0..=last {
        let entry = match offsets.get(&num) {
            Some(offset) => format!("{offset:010} 00000 n\r\n"),
            None => String::from("0000000000 65535 f\r\n"),
        };
        out.extend_from_slice(entry.as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n").as_bytes(),
    );
    out
}

/// A page of the two-page base of `s1133_m`, with `/Resources << >>` unless `extra` has one.
fn sz_page(extra: &str) -> Vec<u8> {
    let resources = if extra.contains("/Resources") {
        ""
    } else {
        " /Resources << >>"
    };
    format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {extra}{resources} >>")
        .into_bytes()
}

/// A stream; with `bad` the data is Flate with its adler32 inverted, with `Some(false)` Flate with
/// the right sum.
fn sz_stream(data: &[u8], extra: &str, flate: Option<bool>) -> Vec<u8> {
    let (data, extra) = match flate {
        Some(bad) => {
            let mut z = ifpdf_cos::testing::zlib(data);
            if bad {
                let start = z.len().saturating_sub(4);
                for byte in &mut z[start..] {
                    *byte ^= 0xFF;
                }
            }
            (z, format!("/Filter /FlateDecode {extra}"))
        }
        None => (data.to_vec(), extra.to_owned()),
    };
    common::stream_bytes(&extra, &data)
}

/// The base of `s1133_m`: page 1 draws cyan and yellow, page 2 magenta; `extra` replaces or adds.
fn sz_base(p2: &str, kids: &str, extra: Vec<(u32, Vec<u8>)>) -> Vec<(u32, Vec<u8>)> {
    let mut objs = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!("<< /Type /Pages /Kids {kids} /Count 2 >>").into_bytes(),
        ),
        (3, sz_page("/Contents 5 0 R")),
        (4, sz_page(p2)),
        (
            5,
            sz_stream(
                b"1 0 0 0 k 10 10 40 40 re f 0 0 1 0 k 50 50 40 40 re f",
                "",
                None,
            ),
        ),
        (6, sz_stream(b"0 1 0 0 k 10 10 80 80 re f", "", None)),
    ];
    for (num, body) in extra {
        objs.retain(|(n, _)| *n != num);
        objs.push((num, body));
    }
    objs
}

/// `tiff32nc` at 36 ppi with the keys into the page files `out-%d.tif` of the folder `out`: code,
/// stderr, the page files in order (none written: `None`).
fn tiff(keys: &[&str], input: &Path, out: &Path) -> (Ran, Option<Vec<Vec<u8>>>) {
    let page = |n: usize| out.join(format!("out-{n}.tif"));
    for n in 1..=4 {
        let _ = std::fs::remove_file(page(n));
    }
    let template = out.join("out-%d.tif");
    let mut args = vec!["-q", "-sDEVICE=tiff32nc", "-r36", "-o", path(&template)];
    args.extend_from_slice(keys);
    args.push(path(input));
    let ran = run(&args);
    let pages: Vec<Vec<u8>> = (1..=4).map_while(|n| std::fs::read(page(n)).ok()).collect();
    (ran, (!pages.is_empty()).then_some(pages))
}

/// Under `-dPDFSTOPONERROR` an object above `/Size` with an in-use entry is missing (ISO 32000-2
/// Table 15) and never stops, as gs never stops on it; Flate data with a wrong adler32 is read
/// whole by the repair kind `adler32` in every consumer, with its end line. One raster device: the
/// read and the stop path are shared.
#[test]
fn stop_read_above_size_and_adler32() {
    let d = dir("s1133-t3");
    let out = d.clone();
    let form = || {
        sz_stream(
            b"0 0 0 1 k 0 0 10 10 re f",
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] ",
            None,
        )
    };
    let k8 = || vec![(8, sz_stream(b"0 0 0 1 k 0 0 10 10 re f", "", None))];
    let do_x = || (6, sz_stream(b"/X Do", "", None));
    let above: Vec<(&str, Vec<u8>)> = vec![
        ("size_small", case("size_small")),
        (
            "sz_arr",
            sized(&sz_base("/Contents [8 0 R 6 0 R]", "[3 0 R 4 0 R]", k8()), 7),
        ),
        (
            "sz_kids",
            sized(
                &sz_base(
                    "/Contents 6 0 R",
                    "[3 0 R 8 0 R]",
                    vec![(8, sz_page("/Contents 6 0 R"))],
                ),
                7,
            ),
        ),
        (
            "sz_annot",
            sized(
                &sz_base(
                    "/Contents 6 0 R /Annots [8 0 R]",
                    "[3 0 R 4 0 R]",
                    vec![
                        (
                            8,
                            b"<< /Type /Annot /Subtype /Square /Rect [0 0 100 100] /F 4 /AP << /N 9 0 R >> >>"
                                .to_vec(),
                        ),
                        (9, form()),
                    ],
                ),
                7,
            ),
        ),
        (
            "sz_form",
            sized(
                &sz_base(
                    "/Contents 6 0 R /Resources << /XObject << /X 8 0 R >> >>",
                    "[3 0 R 4 0 R]",
                    vec![do_x(), (8, form())],
                ),
                7,
            ),
        ),
        (
            "sz_cat",
            sized(
                &sz_base(
                    "/Contents 6 0 R /Resources << /XObject 8 0 R >>",
                    "[3 0 R 4 0 R]",
                    vec![do_x(), (8, b"<< /X 9 0 R >>".to_vec()), (9, form())],
                ),
                7,
            ),
        ),
        (
            "sz_res",
            sized(
                &sz_base(
                    "/Contents 6 0 R /Resources 8 0 R",
                    "[3 0 R 4 0 R]",
                    vec![
                        do_x(),
                        (8, b"<< /XObject << /X 9 0 R >> >>".to_vec()),
                        (9, form()),
                    ],
                ),
                7,
            ),
        ),
        (
            "sz_formres",
            sized(
                &sz_base(
                    "/Contents 6 0 R /Resources << /XObject << /X 7 0 R >> >>",
                    "[3 0 R 4 0 R]",
                    vec![
                        do_x(),
                        (
                            7,
                            sz_stream(
                                b"/Im Do",
                                "/Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                                 /Resources 9 0 R ",
                                None,
                            ),
                        ),
                        (9, b"<< /XObject << /Im 10 0 R >> >>".to_vec()),
                        (10, form()),
                    ],
                ),
                8,
            ),
        ),
    ];
    let mut failures = Vec::new();
    for (name, data) in &above {
        let input = d.join(format!("{name}.pdf"));
        std::fs::write(&input, data).expect("input");
        let (plain, plain_out) = tiff(&[], &input, &out);
        let (stopped, stopped_out) = tiff(&["-dPDFSTOPONERROR"], &input, &out);
        if plain.code != 0 || stopped.code != 0 || plain_out.is_none() || plain_out != stopped_out {
            failures.push(format!(
                "{name}: codes {} {}, the same raster {}: {}",
                plain.code,
                stopped.code,
                plain_out.is_some() && plain_out == stopped_out,
                stopped.err
            ));
        }
        let gs_notes = match *name {
            "sz_arr" | "sz_kids" => ["pdf.beyond_gs", "pdf.gs_repair"].as_slice(),
            "sz_form" | "sz_formres" => ["pdf.gs_repair"].as_slice(),
            _ => continue,
        };
        if !plain.err.contains("pdf.by_standard")
            || gs_notes.iter().any(|code| plain.err.contains(code))
        {
            failures.push(format!(
                "{name}: expected pdf.by_standard and none of {gs_notes:?}: {}",
                plain.err
            ));
        }
    }

    // Flate rows, with the switch: each against its twin with the right sum.
    let badsum = case("flate_badsum");
    let mut wrong = ifpdf_cos::testing::zlib(ifpdf_cos::testing::broken::C1);
    let right = wrong.clone();
    if let Some(last) = wrong.last_mut() {
        *last ^= 0xFF;
    }
    let at = badsum
        .windows(wrong.len())
        .position(|window| window == wrong.as_slice())
        .expect("the wrong sum data of flate_badsum");
    let mut twin = badsum.clone();
    twin.splice(at..at + right.len(), right);
    let font = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ifpdf-font/fonts/liberation-2.1.5/LiberationSerif-Bold.ttf"),
    )
    .expect("font");
    let image = [255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255u8];
    let flate = |bad: bool| -> Vec<(&str, Vec<u8>)> {
        let z = Some(bad);
        vec![
            (
                "fl_image",
                sized(
                    &sz_base(
                        "/Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >>",
                        "[3 0 R 4 0 R]",
                        vec![
                            (6, sz_stream(b"q 80 0 0 80 10 10 cm /Im Do Q", "", None)),
                            (
                                7,
                                sz_stream(
                                    &image,
                                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 \
                                     /ColorSpace /DeviceCMYK /BitsPerComponent 8 ",
                                    z,
                                ),
                            ),
                        ],
                    ),
                    8,
                ),
            ),
            (
                "fl_font",
                sized(
                    &sz_base(
                        "/Contents 6 0 R /Resources << /Font << /F1 7 0 R >> >>",
                        "[3 0 R 4 0 R]",
                        vec![
                            (
                                6,
                                sz_stream(b"0 0 0 1 k BT /F1 80 Tf 10 20 Td (A) Tj ET", "", None),
                            ),
                            (
                                7,
                                b"<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSerif-Bold \
                                  /FirstChar 65 /LastChar 65 /Widths [722] /Encoding /WinAnsiEncoding \
                                  /FontDescriptor 8 0 R >>"
                                    .to_vec(),
                            ),
                            (
                                8,
                                b"<< /Type /FontDescriptor /FontName /LiberationSerif-Bold /Flags 34 \
                                  /FontBBox [-182 -303 1084 1007] /ItalicAngle 0 /Ascent 891 \
                                  /Descent -216 /CapHeight 662 /StemV 140 /FontFile2 9 0 R >>"
                                    .to_vec(),
                            ),
                            (
                                9,
                                sz_stream(&font, &format!("/Length1 {} ", font.len()), z),
                            ),
                        ],
                    ),
                    10,
                ),
            ),
            (
                "fl_func",
                sized(
                    &sz_base(
                        "/Contents 6 0 R /Resources << /Shading << /Sh 7 0 R >> >>",
                        "[3 0 R 4 0 R]",
                        vec![
                            (6, sz_stream(b"/Sh sh", "", None)),
                            (
                                7,
                                b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 0 100 0] \
                                  /Function 8 0 R >>"
                                    .to_vec(),
                            ),
                            (
                                8,
                                sz_stream(
                                    &[0, 0, 0, 0, 0, 255, 0, 0],
                                    "/FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1 0 1] \
                                     /Size [2] /BitsPerSample 8 ",
                                    z,
                                ),
                            ),
                        ],
                    ),
                    9,
                ),
            ),
        ]
    };
    let rows = [("flate_badsum", badsum, twin)].into_iter().chain(
        flate(true)
            .into_iter()
            .zip(flate(false))
            .map(|((name, bad), (_, good))| (name, bad, good)),
    );
    for (name, bad, good) in rows {
        let (bad_in, good_in) = (
            d.join(format!("{name}.pdf")),
            d.join(format!("{name}_ok.pdf")),
        );
        std::fs::write(&bad_in, &bad).expect("input");
        std::fs::write(&good_in, &good).expect("input");
        let (ran, raster) = tiff(&["-dPDFSTOPONERROR"], &bad_in, &out);
        let (twin, twin_raster) = tiff(&["-dPDFSTOPONERROR"], &good_in, &out);
        // The repair is printed once, as the end line (a consumer's own note would repeat it).
        let named: Vec<&str> = ran
            .err
            .lines()
            .filter(|line| line.contains("pdf.repair_adler32"))
            .collect();
        let lines = named.len();
        if ran.code != 0
            || twin.code != 0
            || raster.is_none()
            || raster != twin_raster
            || lines != 1
            || !named[0].starts_with("Warning: pdf.repair_adler32:")
        {
            failures.push(format!(
                "{name}: codes {} {}, the same raster {}, adler32 lines {lines}: {}",
                ran.code,
                twin.code,
                raster.is_some() && raster == twin_raster,
                ran.err
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A mended `/Count` throws nothing out: an object nothing refers to stays.
#[test]
fn a_mended_count_keeps_the_unreachable() {
    let d = dir("s1392-count");
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 5 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
        "(alone)",
    ]
    .map(String::from);
    let input = d.join("in.pdf");
    std::fs::write(&input, common::raw_pdf(&objs)).expect("input");
    let (ran, file) = pdfwrite(&[], &input, &d.join("out.pdf"));
    assert_eq!(ran.code, 0, "{}", ran.err);
    let out = common::raws(&file.expect("output"));
    assert!(
        out.values()
            .any(|body| body.windows(7).any(|part| part == b"(alone)")),
        "{out:?}"
    );
}

/// A document of 0 pages takes the path of `pages.none`: a raster device warns and exits 0 as gs
/// does, `pdfwrite` refuses.
#[test]
fn a_document_without_pages() {
    let d = dir("s1392-empty");
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
    ]
    .map(String::from);
    let input = d.join("in.pdf");
    std::fs::write(&input, common::raw_pdf(&objs)).expect("input");
    let raster = d.join("out-%d.tif");
    let ran = run(&["-q", "-sDEVICE=tiff32nc", "-o", path(&raster), path(&input)]);
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(ran.err.contains("Warning: pages.none: "), "{}", ran.err);
    let (ran, file) = pdfwrite(&[], &input, &d.join("out.pdf"));
    assert_eq!(ran.code, 1, "{}", ran.err);
    assert!(ran.err.contains("Error: pages.none: "), "{}", ran.err);
    assert!(file.is_none());
}
