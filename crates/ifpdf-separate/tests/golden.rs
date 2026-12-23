//! Determinism. Two runs and four threads — the same bytes of files and report; `golden.tsv` — the
//! sha256 of every output of the synthetics of all formats and bit depths, compared everywhere, in
//! CI too.
//!
//!
//!
//! Regenerating the file — only `PDFE_SEPARATE_REGEN=1` on macOS after green A3 and A4:
//!
//! ```sh
//! PDFE_SEPARATE_REGEN=1 cargo test -p ifpdf-separate --test golden
//! ```

#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/synthetic/cases.rs"]
mod cases;
#[allow(dead_code)]
#[path = "../../ifpdf-render/tests/color/cases.rs"]
mod color_cases;
#[path = "../../ifpdf-color/tests/common/mod.rs"]
mod colorkit;
#[path = "../../ifpdf-render/tests/common/mod.rs"]
mod common;
mod util;

use cases::Expect;
use ifpdf_model::BoxKind;
use util::*;

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden.tsv");

/// Sets: format and bit depth.
const SETS: [(&str, u32); 5] = [
    ("tiff", 8),
    ("tiff", 16),
    ("png", 8),
    ("png", 16),
    ("jpeg", 8),
];

/// A golden file case: the line name, the PDF, the resolution and the ticket box.
#[derive(Clone)]
struct Case {
    name: String,
    pdf: Vec<u8>,
    ppi: u32,
    page_box: BoxKind,
}

//
//
//
fn chosen() -> Vec<Case> {
    let families = ["A", "Г-", "К-", "З-", "О-", "Ч-"];
    let all = cases::all();
    let mut out: Vec<Case> = families
        .iter()
        .map(|f| {
            let case = all
                .iter()
                .find(|c| c.name.starts_with(f) && matches!(c.expect, Expect::Match))
                .unwrap_or_else(|| panic!("no case of the family {f}"));
            Case {
                name: case.name.clone(),
                pdf: case.pdf.clone(),
                ppi: case.ppis[0],
                page_box: case.page_box,
            }
        })
        .collect();
    let color = color_cases::all();
    for f in ["§10-", "КП-", "Ф-", "И-", "П-", "О-", "Р-"] {
        let case = color
            .iter()
            .find(|c| {
                c.name.starts_with(f)
                    && c.set == common::Set::Gsref
                    && c.expect == color_cases::Expect::Match
            })
            .unwrap_or_else(|| panic!("no colour case of the family {f}"));
        out.push(Case {
            name: format!("цвет {}", case.name),
            pdf: case.pdf.clone(),
            ppi: 72,
            page_box: BoxKind::Media,
        });
    }
    out
}

/// API options of a case: the composite — at 8 bit.
fn options(case: &Case, format: &str, bits: u32) -> sep::Options {
    sep::Options {
        ppi: case.ppi,
        bits: bits_of(bits),
        format: format_of(format),
        page_box: case.page_box,
        composite: bits == 8,
        // The names (a) in the sets are a means of the alternate path
        // (`common::NAMES_MEANS`).
        unavailable: common::names_means(),
        ..Default::default()
    }
}

/// File lines: case, format, bit depth, file, sha256.
fn rows(run: &Run, case: &Case, format: &str, bits: u32) -> Vec<String> {
    assert_ne!(
        run.outcome.status,
        Status::Error,
        "{}: {}",
        case.name,
        error_text(run)
    );
    run.outputs
        .iter()
        .map(|o| {
            format!(
                "{}\t{format}\t{bits}\t{}\t{}",
                case.name,
                o.name,
                gsref::hex(&gsref::sha256(&o.bytes))
            )
        })
        .collect()
}

/// The JSON result and outputs: name, bytes.
type Fingerprint = (String, Vec<(String, Vec<u8>)>);

/// The report and outputs of one run: for comparing runs.
fn fingerprint(run: &Run) -> Fingerprint {
    (
        serde_json::to_string(&run.outcome).unwrap(),
        run.outputs
            .iter()
            .map(|o| (o.name.clone(), o.bytes.clone()))
            .collect(),
    )
}

#[test]
fn golden_hashes() {
    let engine = engine();
    let mut lines = Vec::new();
    for case in chosen() {
        for (format, bits) in SETS {
            let run = run(&engine, options(&case, format, bits), &case.pdf);
            lines.extend(rows(&run, &case, format, bits));
        }
    }
    let text = format!(
        "# sha256 выходов separate на синтетике и синтетике цвета. \
         Пересчёт — PDFE_SEPARATE_REGEN=1 на macOS.\n{}\n",
        lines.join("\n")
    );
    if std::env::var_os("PDFE_SEPARATE_REGEN").is_some_and(|v| v == "1") {
        if !cfg!(target_os = "macos") {
            panic!("regeneration — only on macOS");
        }
        std::fs::write(FILE, &text).unwrap();
        eprintln!("golden.tsv: {} lines written", lines.len());
        return;
    }
    let file = std::fs::read_to_string(FILE).expect("golden.tsv");
    let want: Vec<&str> = file.lines().filter(|l| !l.starts_with('#')).collect();
    let got: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    let differ: Vec<String> = want
        .iter()
        .zip(&got)
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("файл {a}\nвышло {b}"))
        .collect();
    assert!(
        differ.is_empty() && want.len() == got.len(),
        "golden.tsv: {} lines differ (lines {} and {}):\n{}",
        differ.len(),
        want.len(),
        got.len(),
        differ.join("\n")
    );
}

/// Two runs in a row and four threads — the same bytes of files and report.
#[test]
fn two_runs_and_four_threads_agree() {
    let engine = engine();
    let cases = chosen();
    let two_pages = pdf(&[
        page("0 0 30 20", "0.2 0.4 0.6 0.8 k 2 2 20 10 re f"),
        page("0 0 20 30", "0.5 g 1 1 m 19 5 l 10 29 l h f"),
    ]);
    for (format, bits) in SETS {
        let ticket = sep::Options {
            ppi: 72,
            format: format_of(format),
            bits: bits_of(bits),
            composite: bits == 8,
            ..Default::default()
        };
        let first = fingerprint(&run(&engine, ticket.clone(), &two_pages));
        let second = fingerprint(&run(&engine, ticket.clone(), &two_pages));
        assert_eq!(first, second, "{format} {bits}");
        let threads: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|k| {
                    let case = &cases[(3 * k) % cases.len()];
                    let engine = &engine;
                    let two_pages = &two_pages;
                    let ticket = ticket.clone();
                    scope.spawn(move || {
                        (
                            fingerprint(&run(engine, ticket.clone(), two_pages)),
                            fingerprint(&run(engine, self::options(case, format, bits), &case.pdf)),
                        )
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (k, (two, case_run)) in threads.iter().enumerate() {
            assert_eq!(*two, first, "{format} {bits}: thread {k}");
            let case = &cases[(3 * k) % cases.len()];
            let alone = fingerprint(&run(&engine, self::options(case, format, bits), &case.pdf));
            assert_eq!(
                *case_run, alone,
                "{format} {bits}: thread {k}, {}",
                case.name
            );
        }
    }
}
