//! K11 — real callers: 18 rows verbatim from the sources, only files substituted. The gate: our
//! code 0 — the output as gs (names, number of files and frames, W × H; for `pdfwrite` pages and
//! boxes; for `inkcov` — the number of coverage lines); our code 1 — `Error: <code>:` from the
//! 'Expectation' column; a crash — red. The gs expectations are recorded from a live run of gs
//! 10.08.0 (the `gsref` manifest); on macOS the test checks them against gs live.
//!

mod common;

#[path = "../examples/compat_stand/check.rs"]
mod check;

use std::path::Path;

use check::{Kind, Sheet};
use common::{bin, call, dir, pdf, raw_pdf, stream};

const GS: &str = gsref::manifest::DEFAULT_GS;

/// Our outcome by the 'Expectation' column: `Zero` — only (a); `Column` — one of the row codes
/// (`Row::codes`, shared with the stand) or (a).
#[derive(Clone, Copy, Debug)]
enum Want {
    Zero,
    Column,
}

#[path = "../examples/compat_stand/rows.rs"]
mod rows;

use rows::{ROWS, Row};

/// A case: row × inputs and our outcome by the 'Expectation' column.
struct Case {
    row: &'static str,
    inputs: &'static [&'static str],
    want: Want,
}

const CASES: &[Case] = &[
    case("1", &["cmyk.pdf"], Want::Zero),
    case("1", &["link.pdf"], Want::Column),
    case("2", &["cmyk.pdf"], Want::Zero),
    case("3", &["cmyk.pdf"], Want::Zero),
    case("4", &["rgb.pdf"], Want::Column),
    case("5", &["rgb.pdf"], Want::Column),
    case("6", &["rgb.pdf"], Want::Column),
    case("7 pnggray", &["rgb.pdf"], Want::Column),
    case("7 pngmono", &["rgb.pdf"], Want::Column),
    case("8", &["rgb.pdf"], Want::Column),
    case("9", &["cmyk.pdf"], Want::Column),
    case("10", &["cmyk.pdf"], Want::Column),
    case("11", &["cmyk.pdf"], Want::Column),
    case("12", &["cmyk.pdf", "rgb.pdf", "p3.pdf"], Want::Zero),
    case("13", &["cmyk.pdf"], Want::Column),
    case("14", &["p12.pdf"], Want::Zero),
    case("14", &["p3.pdf"], Want::Column),
    // Only `k` fills: conversion to gray — code 0, output as gs.
    case("15", &["cmyk.pdf"], Want::Zero),
    case("16", &["cmyk.pdf"], Want::Column),
    case("17", &["cmyk.pdf"], Want::Zero),
    case("18", &["cmyk.pdf"], Want::Zero),
];

const fn case(row: &'static str, inputs: &'static [&'static str], want: Want) -> Case {
    Case { row, inputs, want }
}

/// Synthetics: CMYK of two pages with a CropBox; `/Link` without `/AP`; RGB; 12 and 3 pages; a
/// PS of one space; the dummy `x3def.ps`.
fn inputs(d: &Path) {
    let page = |content: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /CropBox [10 10 110 60] /Contents {content} 0 R >>"
        )
    };
    let cmyk = raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page(5),
        page(6),
        stream("", "0 1 0 0 k 20 20 50 20 re f"),
        stream("", "0 0 0 1 k 30 15 40 30 re f"),
    ]);
    let files: [(&str, Vec<u8>); 7] = [
        ("cmyk.pdf", cmyk),
        ("link.pdf", common::annot_pdf(Some(4), "Link", false)),
        ("rgb.pdf", pdf(&["1 0 0 rg 0 0 36 36 re f"])),
        ("p12.pdf", pdf(&["0 0 0 1 k 0 0 9 9 re f"; 12])),
        ("p3.pdf", pdf(&["0 0 0 1 k 0 0 9 9 re f"; 3])),
        ("space.ps", b" ".to_vec()),
        ("x3def.ps", b"%!PS\n".to_vec()),
    ];
    for (name, bytes) in files {
        std::fs::write(d.join(name), bytes).expect("input");
    }
}

/// Outcome of a side: code, output files by name (frames; `pdfwrite` pages), coverage
/// lines, the code of our error.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    code: i32,
    files: Vec<(String, Vec<(u32, u32)>)>,
    sheets: Vec<Sheet>,
    drawn: Vec<bool>,
    lines: usize,
    error: Option<String>,
}

/// A coverage line: four numbers at the start.
fn coverage_lines(out: &[u8]) -> usize {
    String::from_utf8_lossy(out)
        .lines()
        .filter(|l| {
            let w: Vec<&str> = l.split_whitespace().take(4).collect();
            w.len() == 4 && w.iter().all(|x| x.parse::<f64>().is_ok())
        })
        .count()
}

fn side(program: &Path, row: &Row, case: &Case, inp: &Path, work: &Path) -> Seen {
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).expect("side folder");
    let file = |name: &str| inp.join(name).display().to_string();
    let args: Vec<String> = row
        .args
        .iter()
        .map(|a| {
            let mut a = (*a).to_owned();
            for (k, name) in case.inputs.iter().enumerate() {
                let key = if k == 0 {
                    "{in}".to_owned()
                } else {
                    format!("{{in{}}}", k + 1)
                };
                a = a.replace(&key, &file(name));
            }
            a.replace("{ps}", &file("space.ps"))
                .replace("{x3}", &file("x3def.ps"))
        })
        .collect();
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let o = call(program, &refs, work);
    let code = o.status.code().unwrap_or_else(|| {
        panic!(
            "{} row {}: the process has no exit code",
            program.display(),
            row.n
        )
    });
    let (_, kind) = check::device_kind(row.device).expect("the device is in the table");
    let mut names: Vec<String> = std::fs::read_dir(work)
        .expect("side folder")
        .map(|e| {
            e.expect("record")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    let mut seen = Seen {
        code,
        files: Vec::new(),
        sheets: Vec::new(),
        drawn: Vec::new(),
        lines: coverage_lines(&o.stdout),
        error: String::from_utf8_lossy(&o.stderr)
            .lines()
            .find_map(|l| l.strip_prefix("Error: "))
            .and_then(|r| r.split_once(':'))
            .map(|(c, _)| c.to_owned()),
    };
    for name in names {
        let bytes = std::fs::read(work.join(&name)).expect("output file");
        if kind == Kind::Pdf {
            seen.sheets
                .extend(check::sheets(&bytes).unwrap_or_default());
            seen.drawn
                .extend(check::drawing(&bytes).unwrap_or_default());
            seen.files.push((name, Vec::new()));
        } else {
            let frames = check::frames(kind, &bytes).unwrap_or_default();
            seen.files.push((name, frames));
        }
    }
    seen
}

/// 'gs gave an output'.
fn gave_output(s: &Seen, device: &str) -> bool {
    s.code == 0
        && match device {
            "inkcov" | "ink_cov" => s.lines > 0,
            "pdfwrite" => s.drawn.iter().any(|d| *d),
            _ => !s.files.is_empty(),
        }
}

//
fn same_output(a: &Seen, b: &Seen) -> bool {
    a.files == b.files
        && a.lines == b.lines
        && a.sheets.len() == b.sheets.len()
        && a.sheets.iter().zip(&b.sheets).all(|(x, y)| x.near(y))
}

/// gs expectation (live run of gs 10.08.0): code, files with frames, the number of `pdfwrite`
/// pages and their Media, Crop from the MediaBox origin, coverage lines.
struct Gs {
    code: i32,
    files: &'static [(&'static str, &'static [(u32, u32)])],
    pages: &'static [([f64; 4], [f64; 4])],
    /// `pdfwrite` pages with drawing (item 5).
    drawn: bool,
    lines: usize,
}

const M: [f64; 4] = [0.0, 0.0, 200.0, 100.0];
const C: [f64; 4] = [10.0, 10.0, 110.0, 60.0];
const S: [f64; 4] = [0.0, 0.0, 72.0, 36.0];

/// In `CASES` order.
const GS_SEEN: &[Gs] = &[
    raster(&[("magick-o1", &[(200, 100)]), ("magick-o2", &[(200, 100)])]),
    raster(&[("magick-o1", &[(72, 36)])]),
    raster(&[("magick-o1", &[(100, 50)])]),
    raster(&[("magick-o1", &[(200, 100)]), ("magick-o2", &[(200, 100)])]),
    raster(&[("magick-o1", &[(72, 36)])]),
    raster(&[("magick-o1", &[(72, 36)])]),
    raster(&[("out.png", &[(300, 150)])]),
    raster(&[("out.png", &[(300, 150)])]),
    raster(&[("out.png", &[(300, 150)])]),
    raster(&[("out.png", &[(300, 150)])]),
    written("out.pdf", &[(M, C), (M, C)], true),
    written("out-x3.pdf", &[(M, C), (M, C)], true),
    written("out.pdf", &[(M, C), (M, C)], true),
    written(
        "output.pdf",
        &[(M, C), (M, C), (S, S), (S, S), (S, S), (S, S)],
        true,
    ),
    written("output.pdf", &[(M, C), (M, C)], true),
    written(
        "output.pdf",
        &[(S, S), (S, S), (S, S), (S, S), (S, S), (S, S)],
        true,
    ),
    // An input shorter than `FirstPage`: an empty page without drawing is not an output (item 5).
    written("output.pdf", &[(LETTER, LETTER)], false),
    written("output.pdf", &[(M, C), (M, C)], true),
    // `<</Orientation 1>> setpagedevice`: the page is rotated.
    written("output.pdf", &[(R, RC), (R, RC)], true),
    Gs {
        code: 0,
        files: &[],
        pages: &[],
        drawn: true,
        lines: 2,
    },
    raster(&[
        ("out1(Black).tif", &[(833, 417)]),
        ("out1(Cyan).tif", &[(833, 417)]),
        ("out1(Magenta).tif", &[(833, 417)]),
        ("out1(Yellow).tif", &[(833, 417)]),
        ("out1.tif", &[(833, 417)]),
        ("out2(Black).tif", &[(833, 417)]),
        ("out2(Cyan).tif", &[(833, 417)]),
        ("out2(Magenta).tif", &[(833, 417)]),
        ("out2(Yellow).tif", &[(833, 417)]),
        ("out2.tif", &[(833, 417)]),
    ]),
];

const LETTER: [f64; 4] = [0.0, 0.0, 612.0, 792.0];
const R: [f64; 4] = [0.0, 0.0, 100.0, 200.0];
const RC: [f64; 4] = [40.0, 10.0, 90.0, 110.0];

const fn raster(files: &'static [(&'static str, &'static [(u32, u32)])]) -> Gs {
    Gs {
        code: 0,
        files,
        pages: &[],
        drawn: true,
        lines: 0,
    }
}

const fn written(name: &'static str, pages: &'static [([f64; 4], [f64; 4])], drawn: bool) -> Gs {
    let files: &'static [(&'static str, &'static [(u32, u32)])] = match name.as_bytes() {
        b"out.pdf" => &[("out.pdf", &[])],
        b"out-x3.pdf" => &[("out-x3.pdf", &[])],
        _ => &[("output.pdf", &[])],
    };
    Gs {
        code: 0,
        files,
        pages,
        drawn,
        lines: 0,
    }
}

fn recorded(g: &Gs) -> Seen {
    Seen {
        code: g.code,
        files: g
            .files
            .iter()
            .map(|(n, f)| ((*n).to_owned(), f.to_vec()))
            .collect(),
        sheets: g
            .pages
            .iter()
            .map(|(m, c)| Sheet {
                boxes: [*m, *c, *c, *c, *c],
                rotate: 0,
                unit: 1.0,
            })
            .collect(),
        drawn: vec![g.drawn; g.pages.len()],
        lines: g.lines,
        error: None,
    }
}

fn with_gs() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("PDFE_GSREF_SKIP").is_none_or(|v| v != "1")
}

#[test]
fn k11_callers() {
    let d = dir("p6a_callers");
    let inp = d.join("in");
    std::fs::create_dir_all(&inp).expect("inputs folder");
    inputs(&inp);
    let live = with_gs();
    if live {
        gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    } else {
        eprintln!("k11_callers: the check against gs is skipped — gs only on macOS");
    }
    assert_eq!(GS_SEEN.len(), CASES.len(), "a gs record for every case");
    let print = std::env::var_os("S147_CALLERS_PRINT").is_some();
    let mut red = Vec::new();
    for (k, case) in CASES.iter().enumerate() {
        let row = ROWS.iter().find(|r| r.n == case.row).expect("row");
        let label = format!("строка {} на {:?}", row.n, case.inputs);
        let gs = if live {
            let g = side(Path::new(GS), row, case, &inp, &d.join(format!("gs{k}")));
            if print {
                eprintln!("{label}: gs {g:?}");
            }
            {
                let r = recorded(&GS_SEEN[k]);
                if g.code != r.code || g.drawn != r.drawn || !same_output(&g, &r) {
                    red.push(format!("{label}: gs {g:?} ≠ record {r:?}"));
                }
            }
            g
        } else {
            recorded(&GS_SEEN[k])
        };
        let ours = side(&bin(), row, case, &inp, &d.join(format!("o{k}")));
        if print {
            eprintln!("{label}: ours {ours:?}");
        }
        let gave = gave_output(&gs, row.device);
        let matched = ours.code == 0 && gave && same_output(&ours, &gs);
        let ok = match (ours.code, case.want) {
            (0, _) if !gave => true,
            (0, _) => matched,
            (1, Want::Column) => ours
                .error
                .as_deref()
                .is_some_and(|c| row.codes.contains(&c)),
            (1, Want::Zero) if !gave => ours.error.is_some(),
            _ => false,
        };
        if !ok {
            red.push(format!("{label}: ours {ours:?}; gs {gs:?}"));
        }
    }
    assert!(red.is_empty(), "K11:\n{}", red.join("\n"));
}
