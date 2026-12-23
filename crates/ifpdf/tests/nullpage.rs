//! K10 — `nullpage` against gs on the step 0 synthetics (codes and the presence of an error) and
//! the duplicate of the error in stdout. gs — by the `gsref` path and manifest, only on macOS;
//! without gs — the check against the recorded expectation (P1 step 0, Table A; part P1, Tables
//! E and G).

mod common;

use std::path::Path;

use common::{bin, call, dir, raw_pdf, synth};

/// gs of the stands: the same path as `gsref`.
const GS: &str = gsref::manifest::DEFAULT_GS;

/// gs is checked only on macOS (the `gsref` path and manifest).
fn without_gs(test: &str) -> bool {
    let skip =
        !cfg!(target_os = "macos") || std::env::var_os("PDFE_GSREF_SKIP").is_some_and(|v| v == "1");
    if skip {
        eprintln!("{test}: skipped — gs only on macOS");
    }
    skip
}

/// A case: arguments; gs — the code and whether there is an error in stdout (measurement); our code
/// and whether there is an error (stderr and the duplicate in stdout).
struct Case {
    args: &'static [&'static str],
    gs: (i32, bool),
    ours: (i32, bool),
}

const N: &[&str] = &["-q", "-sDEVICE=nullpage", "-o", "/dev/null"];

fn cases() -> Vec<Case> {
    let with = |tail: &'static [&'static str], gs, ours| Case {
        args: tail,
        gs,
        ours,
    };
    vec![
        // Table A: `nullpage` — 0, nothing.
        with(&["two.pdf"], (0, false), (0, false)),
        // A broken file: gs — 0 and `**** Error` in stdout; ours — 1 (R7).
        with(&["bad.pdf"], (0, true), (1, true)),
        // A broken xref: gs repairs silently, code 0; ours — a repair with the line
        // `Warning: pdf.repair_xref`, code 0.
        with(&["brokenxref.pdf"], (0, false), (0, false)),
        // No file: 1 in both.
        with(&["nosuch.pdf"], (1, true), (1, true)),
        // A dummy `-f` before the input — no action.
        with(&["-fsp.ps", "one.pdf"], (0, false), (0, false)),
        // Table E: no second input — 1 in both.
        with(&["one.pdf", "nosuch.pdf"], (1, true), (1, true)),
        // Table E: `FirstPage > LastPage` — 0; gs has a line in stdout, we have a warning.
        with(
            &["-dFirstPage=3", "-dLastPage=1", "three.pdf"],
            (0, false),
            (0, false),
        ),
        // Table E: output kind keys on `nullpage` — no action.
        with(
            &["-r72.5", "-dNoUserUnit", "one.pdf"],
            (0, false),
            (0, false),
        ),
        // Table G: the profile is missing or is not ICC — gs 255 (`OutputICCProfile`) and 1
        // (`Default*Profile`); ours 1 (R10: there are no codes except 0 and 1).
        with(
            &["-sOutputICCProfile=missing.icc", "one.pdf"],
            (255, true),
            (1, true),
        ),
        with(
            &["-sOutputICCProfile=junk.icc", "one.pdf"],
            (255, true),
            (1, true),
        ),
        with(
            &["-sDefaultCMYKProfile=missing.icc", "one.pdf"],
            (1, true),
            (1, true),
        ),
        with(
            &["-sDefaultRGBProfile=junk.icc", "one.pdf"],
            (1, true),
            (1, true),
        ),
        // Table G: `FirstPage` below 1 — all pages, gs — `**** Error` in stdout and code
        // 0; ours — a warning. `LastPage` below 1 — no pages, code 0.
        with(&["-dFirstPage=0", "three.pdf"], (0, true), (0, false)),
        with(&["-dLastPage=0", "three.pdf"], (0, false), (0, false)),
    ]
}

fn args(case: &Case) -> Vec<&'static str> {
    N.iter().chain(case.args).copied().collect()
}

/// An error in stdout: `**** Error`, `Error:`, `Unrecoverable error` (any case).
fn has_error(o: &std::process::Output) -> bool {
    String::from_utf8_lossy(&o.stdout)
        .to_ascii_lowercase()
        .contains("error")
}

/// Our side by the recorded expectation: the code; the error in stderr and its duplicate in stdout.
#[test]
fn nullpage_ours() {
    let d = dir("k10-ours");
    synth(&d);
    for case in cases() {
        let a = args(&case);
        let o = call(&bin(), &a, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        let got = (o.status.code().unwrap_or(-1), err.contains("Error: "));
        assert_eq!(got, case.ours, "{a:?}: {err}");
        assert_eq!(has_error(&o), case.ours.1, "{a:?}: duplicate in stdout");
    }
    // Without `-q` — the banner and progress lines in stdout.
    let o = call(&bin(), &["-sDEVICE=nullpage", "two.pdf"], &d);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!(
            "{}\nProcessing pages 1 through 2.\nPage 1\nPage 2\n",
            ifpdf::banner()
        )
    );
    // `-dNODISPLAY` and `nullpage` without `-o` — 0 (Table A).
    for a in [
        &["-q", "-dNODISPLAY", "two.pdf"][..],
        &["-q", "-sDEVICE=nullpage", "two.pdf"],
    ] {
        assert_eq!(call(&bin(), a, &d).status.code(), Some(0), "{a:?}");
    }
    //
    let o = call(
        &bin(),
        &[
            "-q",
            "-sDEVICE=nullpage",
            "-dFirstPage=3",
            "-dLastPage=1",
            "three.pdf",
        ],
        &d,
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "Warning: pages.none: no pages selected\n"
    );
    // The ICC profile of the engine — code 0 (a positive control of Table G).
    let icc = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-color/profiles/ISOcoated_v2_bas.ICC")
        .display()
        .to_string();
    let key = format!("-sOutputICCProfile={icc}");
    let o = call(&bin(), &["-q", "-sDEVICE=nullpage", &key, "one.pdf"], &d);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// gs by the recorded expectation: if the expectation diverges from gs, the recorded one is stale.
#[test]
fn nullpage_gs() {
    if without_gs("nullpage_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    let d = dir("k10-gs");
    synth(&d);
    for case in cases() {
        let a = args(&case);
        let o = call(Path::new(GS), &a, &d);
        let got = (o.status.code().unwrap_or(-1), has_error(&o));
        assert_eq!(
            got,
            case.gs,
            "gs {a:?}: {}",
            String::from_utf8_lossy(&o.stdout)
        );
    }
}

/// The error duplicate (R10): with `-o file` the line is in stdout; with `-o -` and with
/// `-sstdout=%stderr` it is not there.
#[test]
fn error_duplicate() {
    let d = dir("dub");
    synth(&d);
    let run = |a: &[&str]| call(&bin(), a, &d);
    let o = run(&["-q", "-sDEVICE=nullpage", "-o", "out", "bad.pdf"]);
    let line = String::from_utf8_lossy(&o.stderr)
        .lines()
        .next()
        .unwrap_or("")
        .to_owned();
    assert!(line.starts_with("Error: pdf.malformed: bad.pdf"), "{line}");
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("**** {line}\n"));
    for a in [
        &["-q", "-sDEVICE=nullpage", "-o", "-", "bad.pdf"][..],
        &["-q", "-sDEVICE=nullpage", "-o-", "bad.pdf"],
        &[
            "-sstdout=%stderr",
            "-sDEVICE=nullpage",
            "-o",
            "out",
            "bad.pdf",
        ],
    ] {
        let o = run(a);
        assert_eq!(o.status.code(), Some(1), "{a:?}");
        assert!(
            o.stdout.is_empty(),
            "{a:?}: {}",
            String::from_utf8_lossy(&o.stdout)
        );
        assert!(String::from_utf8_lossy(&o.stderr).contains("Error: pdf.malformed"));
    }
    // `-sstdout=%stderr` without `-q`: the banner is in stderr.
    let o = run(&["-sstdout=%stderr", "-sDEVICE=nullpage", "two.pdf"]);
    assert!(o.stdout.is_empty());
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&ifpdf::banner()));
}

/// An `@`-file case: the files of the `@`-files, arguments; gs and ours — the code, the banner in
/// stdout, the error in stdout, stdout is empty (Table G).
struct Streamed {
    args: &'static [&'static str],
    gs: (i32, bool, bool, bool),
    ours: (i32, bool, bool, bool),
}

/// The `@`-files of Table G: `-q`; `-sstdout=%stderr`; output to stdout.
const ARGS_FILES: [(&str, &str); 3] = [
    ("q.txt", "-q -sDEVICE=nullpage\n"),
    ("e.txt", "-sstdout=%stderr -sDEVICE=nullpage\n"),
    ("o.txt", "-q -sDEVICE=inkcov -r72 -o -\n"),
];

fn streamed() -> Vec<Streamed> {
    let with = |args, gs, ours| Streamed { args, gs, ours };
    vec![
        // `-q` from an `@`-file: no banner.
        with(
            &["@q.txt", "two.pdf"],
            (0, false, false, false),
            (0, false, false, true),
        ),
        // `-q` from an `@`-file and an error: only the error in stdout (ours — a duplicate, R10).
        with(
            &["@q.txt", "bad.pdf"],
            (0, false, true, false),
            (1, false, true, false),
        ),
        // `-sstdout=%stderr` from an `@`-file: stdout is empty, the banner and the error are in
        // stderr.
        with(
            &["@e.txt", "bad.pdf"],
            (0, false, false, true),
            (1, false, false, true),
        ),
        // `-o -` from an `@`-file: only data in stdout — the `inkcov` line (P3), as in gs.
        with(
            &["@o.txt", "one.pdf"],
            (0, false, false, false),
            (0, false, false, false),
        ),
    ]
}

fn streams_dir(name: &str) -> std::path::PathBuf {
    let d = dir(name);
    synth(&d);
    for (file, text) in ARGS_FILES {
        std::fs::write(d.join(file), text).expect("@-file");
    }
    d
}

fn look(o: &std::process::Output, banner: &str) -> (i32, bool, bool, bool) {
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).contains(banner),
        has_error(o),
        o.stdout.is_empty(),
    )
}

/// Stream keys from an `@`-file: our side by the recorded expectation.
///
#[test]
fn args_file_streams_ours() {
    let d = streams_dir("streams-ours");
    for case in streamed() {
        let a = case.args;
        let o = call(&bin(), a, &d);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(look(&o, &ifpdf::banner()), case.ours, "{a:?}: {err}");
    }
    // Without `-q` and with `-sstdout=%stderr` from an `@`-file the banner is in stderr.
    let o = call(&bin(), &["@e.txt", "bad.pdf"], &d);
    assert!(String::from_utf8_lossy(&o.stderr).starts_with(&ifpdf::banner()));
}

/// gs by the recorded expectation.
#[test]
fn args_file_streams_gs() {
    if without_gs("args_file_streams_gs") {
        return;
    }
    gsref::manifest::verify(Path::new(GS)).expect("gs manifest");
    let d = streams_dir("streams-gs");
    for case in streamed() {
        let o = call(Path::new(GS), case.args, &d);
        assert_eq!(
            look(&o, "Ghostscript"),
            case.gs,
            "gs {:?}: {}",
            case.args,
            String::from_utf8_lossy(&o.stdout)
        );
    }
}

/// Objects 5 and 6 are two print annotations with the form 7.
///
///
fn item_pdf(page: &str, kids: &str, count: u32) -> Vec<u8> {
    item_pdf_with("", "4 0 R", page, kids, count)
}

/// [`item_pdf`] with the keys of the catalog after `/Pages` and the value of `/Contents`.
fn item_pdf_with(catalog: &str, contents: &str, page: &str, kids: &str, count: u32) -> Vec<u8> {
    let stream = |dict: &str, data: &str| {
        format!(
            "<< {dict} /Length {} >>\nstream\n{data}\nendstream",
            data.len()
        )
    };
    let annot = |rect: &str| {
        format!("<< /Type /Annot /Subtype /Square /Rect [{rect}] /F 4 /AP << /N 7 0 R >> >>")
    };
    let objs = [
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [3 0 R{kids}] /Count {count} >>"),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} {page} >>"
        ),
        stream("", "0 1 1 0 k 0 0 50 50 re f"),
        annot("50 50 100 100"),
        annot("50 0 100 50"),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 50 50]",
            "0 1 1 0 k 0 0 50 50 re f",
        ),
        String::from("null"),
    ];
    // One more row in the table, for object 9: a free entry of generation 1. The edits stand
    // after the `xref` keyword, so `startxref` holds.
    let pdf = String::from_utf8(raw_pdf(&objs)).expect("ASCII");
    pdf.replace("xref\n0 9\n", "xref\n0 10\n")
        .replace("trailer\n", "0000000000 00001 f \ntrailer\n")
        .replace("/Size 9 ", "/Size 10 ")
        .into_bytes()
}

/// The opens of the command line. A raster-class device and `info` read a null array item as gs
/// reads it (`an_n_mid`, `kids_m_last`); `pdfwrite` converts and keeps the default reading,
/// which skips a `/Kids` item and drops it from the output.
///
#[test]
fn null_items_by_device() {
    let d = dir("null_items");
    std::fs::write(
        d.join("an_n_mid.pdf"),
        item_pdf("/Annots [5 0 R null 6 0 R]", "", 1),
    )
    .expect("input");
    std::fs::write(d.join("kids_m_last.pdf"), item_pdf("", " 9 0 R", 2)).expect("input");
    let run = |args: &[&str]| {
        let out = call(&bin(), args, &d);
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, _, err) = run(&["-q", "-sDEVICE=nullpage", "-o", "/dev/null", "an_n_mid.pdf"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("pdf.gs_repair"), "{err}");
    // The note of the page tree is an opening warning: not silent on these two devices.
    // `txtwrite` writes its output: a file of the test folder, since `/dev/null` is no path
    // on Windows.
    for device in ["-sDEVICE=nullpage", "-sDEVICE=txtwrite"] {
        let (code, _, err) = run(&["-q", device, "-o", "kids_m_last.out", "kids_m_last.pdf"]);
        assert_eq!(code, Some(0), "{device}: {err}");
        assert!(err.contains("pdf.gs_repair"), "{device}: {err}");
    }
    let (code, _, err) = run(&[
        "-q",
        "-sDEVICE=pdfwrite",
        "-o",
        "out.pdf",
        "kids_m_last.pdf",
    ]);
    assert_eq!(code, Some(0), "{err}");
    let bytes = std::fs::read(d.join("out.pdf")).expect("output");
    let doc = ifpdf_model::Document::open(bytes.into(), &ifpdf_model::Limits::default())
        .expect("the output opens");
    assert_eq!(doc.page_count(), 1);
    assert!(doc.null_kids().is_empty());
    let notes: Vec<&str> = doc
        .warnings()
        .iter()
        .filter(|w| w.text.contains("/Kids"))
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(notes, Vec::<&str>::new());
    let (code, out, err) = run(&["info", "kids_m_last.pdf"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("\"page_count\": 1"), "{out}");
}

/// A raster run that edits its document before it draws (`-dBlackVector`, which repaints the
/// coloured fills of the files, and `-dNoUserUnit`) reads a null item of `/Annots`
/// (`an_n_mid`), a trailing null item of `/Contents` and a trailing missing item of `/Kids`
/// (read at the open and again when the view is rebuilt after the edit) as gs reads them: code
/// 0, `pdf.gs_repair`, and the raster of the control file without the item under the same key.
/// The notes of the `/OutputIntents` read of `-dUsePDFX3Profile` reach stderr.
#[test]
fn null_items_with_the_keys_that_edit_before_drawing() {
    let d = dir("null_items_edit");
    let unit = "/UserUnit 2";
    for (name, bytes) in [
        (
            "an_n_mid.pdf",
            item_pdf(&format!("{unit} /Annots [5 0 R null 6 0 R]"), "", 1),
        ),
        (
            "an_ctl.pdf",
            item_pdf(&format!("{unit} /Annots [5 0 R 6 0 R]"), "", 1),
        ),
        (
            "ci_n_last.pdf",
            item_pdf_with("", "[4 0 R null]", unit, "", 1),
        ),
        ("ci_ctl.pdf", item_pdf_with("", "[4 0 R]", unit, "", 1)),
        ("kids_m_last.pdf", item_pdf(unit, " 9 0 R", 2)),
        ("kids_ctl.pdf", item_pdf(unit, "", 1)),
        (
            "oi_n_only.pdf",
            item_pdf_with("/OutputIntents [null]", "4 0 R", "", "", 1),
        ),
    ] {
        std::fs::write(d.join(name), bytes).expect("input");
    }
    // The run and the bytes of its raster; the output name is the same for every run.
    let run = |key: &str, input: &str| {
        let args = [
            "-q",
            "-sDEVICE=tiff32nc",
            "-r72",
            key,
            "-o",
            "out.tif",
            input,
        ];
        let out = call(&bin(), &args, &d);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(0), "{key} {input}: {err}");
        (std::fs::read(d.join("out.tif")).expect("the raster"), err)
    };
    for key in ["-dBlackVector", "-dNoUserUnit"] {
        for (input, control) in [
            ("an_n_mid.pdf", "an_ctl.pdf"),
            ("ci_n_last.pdf", "ci_ctl.pdf"),
            ("kids_m_last.pdf", "kids_ctl.pdf"),
        ] {
            let (raster, err) = run(key, input);
            assert!(err.contains("pdf.gs_repair"), "{key} {input}: {err}");
            let (expected, err) = run(key, control);
            assert!(!err.contains("pdf.gs_repair"), "{key} {control}: {err}");
            assert!(raster == expected, "{key} {input}: the raster of {control}");
        }
    }
    let (_, err) = run("-dUsePDFX3Profile", "oi_n_only.pdf");
    assert!(
        err.contains("pdf.gs_repair") && err.contains("/OutputIntents"),
        "{err}"
    );
}

/// A PDF of the objects `objs` by number; the numbers between them are free entries.
fn numbered(objs: &[(u32, String)]) -> Vec<u8> {
    let size = objs.iter().map(|(n, _)| n + 1).max().unwrap_or(1);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![None; size as usize];
    for (n, body) in objs {
        offsets[*n as usize] = Some(out.len());
        out.extend_from_slice(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets.into_iter().skip(1) {
        let entry = match offset {
            Some(o) => format!("{o:010} 00000 n \n"),
            None => String::from("0000000000 00001 f \n"),
        };
        out.extend_from_slice(entry.as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The catalog 1, the root 2 with the keys `root`, the content 4 and the objects `more`.
fn tree_pdf(root: &str, more: &[(u32, &str)]) -> Vec<u8> {
    let mark = "0 g 0 0 20 20 re f";
    let mut objs = vec![
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
        (2, format!("<< /Type /Pages {root} >>")),
        (
            4,
            format!("<< /Length {} >>\nstream\n{mark}\nendstream", mark.len()),
        ),
    ];
    objs.extend(more.iter().map(|(n, body)| (*n, String::from(*body))));
    numbered(&objs)
}

/// A page tree node under the root 2 with the page 3 as its only kid and the keys `keys`.
fn node(keys: &str) -> String {
    format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 {keys} >>")
}

/// A page under the node `parent` with the keys `keys`, empty resources and the content 4.
fn leaf(parent: u32, keys: &str) -> String {
    format!("<< /Type /Page /Parent {parent} 0 R {keys} /Resources << >> /Contents 4 0 R >>")
}

/// The gs command line reads a page tree as gs 10.08 draws it (`s1119_more`, `s1119_rev`): the
/// selection is the run of a repeated page, a page with a null `/MediaBox` item leaves the
/// selection after the run without renumbering the others, and `-dPDFSTOPONERROR` before the
/// input opens the stop variant. Page sizes from the PNG header at 9 ppi: 60 × 100 pt → 8 × 13,
/// 100 × 100 → 13 × 13.
#[test]
fn page_tree_as_gs_draws_it() {
    let d = dir("page_tree_as_gs");
    let (n11, n12, n13) = (
        node("/MediaBox [0 0 100 60]"),
        node("/MediaBox [0 0 60 100]"),
        node("/MediaBox [0 0 80 80]"),
    );
    let p3 = leaf(11, "");
    let rp3_media = tree_pdf(
        "/Kids [11 0 R 12 0 R 13 0 R] /Count 3",
        &[(3, &p3), (11, &n11), (12, &n12), (13, &n13)],
    );
    let (q3, q10, q13) = (
        leaf(2, "/MediaBox [0 0 100 100]"),
        leaf(2, "/MediaBox [0 0 null 60]"),
        leaf(2, "/MediaBox [0 0 60 100]"),
    );
    let mi_n_mid = tree_pdf(
        "/Kids [3 0 R 10 0 R 13 0 R] /Count 3",
        &[(3, &q3), (10, &q10), (13, &q13)],
    );
    let (m11, m12) = (
        node("/MediaBox [0 0 null 60]"),
        node("/MediaBox [0 0 60 100]"),
    );
    let rp_mi_first = tree_pdf(
        "/Kids [11 0 R 12 0 R] /Count 2",
        &[(3, &p3), (11, &m11), (12, &m12)],
    );
    for (name, bytes) in [
        ("rp3_media", rp3_media),
        ("mi_n_mid", mi_n_mid),
        ("rp_mi_first", rp_mi_first),
        ("kids_n_mid", item_pdf("", " null 3 0 R", 2)),
        (
            "ci_n_mid",
            item_pdf_with("", "[4 0 R null 4 0 R]", "", "", 1),
        ),
    ] {
        std::fs::write(d.join(format!("{name}.pdf")), bytes).expect("input");
    }
    // The exit code and the sizes of the files written, in page order.
    let run = |out: &str, keys: &[&str], input: &str| {
        let pattern = format!("{out}_%d.png");
        let mut args = vec!["-q", "-sDEVICE=pnggray", "-r9", "-o", pattern.as_str()];
        args.extend_from_slice(keys);
        let file = format!("{input}.pdf");
        args.push(file.as_str());
        let o = call(&bin(), &args, &d);
        let mut sizes = Vec::new();
        for n in 1.. {
            let Ok(b) = std::fs::read(d.join(format!("{out}_{n}.png"))) else {
                break;
            };
            let at = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("4 bytes"));
            sizes.push((at(16), at(20)));
        }
        (
            o.status.code(),
            sizes,
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (tall, square) = ((8, 13), (13, 13));
    let (code, sizes, err) = run("rp3_23", &["-dFirstPage=2", "-dLastPage=3"], "rp3_media");
    assert_eq!((code, sizes), (Some(0), vec![tall, tall]), "{err}");
    let (code, sizes, err) = run("mi_all", &[], "mi_n_mid");
    assert_eq!((code, sizes), (Some(0), vec![square, tall]), "{err}");
    assert_eq!(err.matches("pdf.gs_repair").count(), 1, "{err}");
    let (code, sizes, err) = run("mi_3", &["-dFirstPage=3", "-dLastPage=3"], "mi_n_mid");
    assert_eq!((code, sizes), (Some(0), vec![tall]), "{err}");
    let (code, sizes, err) = run("rp_mi", &[], "rp_mi_first");
    assert_eq!((code, sizes), (Some(0), vec![]), "{err}");
    // Page 2 alone takes its own path: the run first, then the skip (`p2`: 60 × 100).
    let (code, sizes, err) = run("rp_mi_2", &["-dFirstPage=2", "-dLastPage=2"], "rp_mi_first");
    assert_eq!((code, sizes), (Some(0), vec![tall]), "{err}");
    let stop = ["-dPDFSTOPONERROR"];
    for (input, want) in [("kids_n_mid", 1), ("ci_n_mid", 1), ("rp3_media", 0)] {
        let (code, _, err) = run(&format!("stop_{input}"), &stop, input);
        assert_eq!(code, Some(want), "{input}: {err}");
    }
}

/// The command-line `pdfwrite` leaves out a selected page whose `/MediaBox` has a null item, by
/// the run of the selection, with the note the raster prints, as gs 10.08 `pdfwrite` leaves it out
/// (`s1147_pw`: `mi_n_mid` pages 1 and 3; `rp_mi_first` page 2 alone written, both pages left out
/// of the whole selection); where every selected page leaves, the refusal of an empty selection
/// (R8) follows the notes; under `-dPDFSTOPONERROR` the page refuses.
#[test]
fn pdfwrite_leaves_out_pages_gs_does_not_draw() {
    let d = dir("pdfwrite_gs_skip");
    let mi_n_mid = tree_pdf(
        "/Kids [3 0 R 10 0 R 13 0 R] /Count 3",
        &[
            (3, &leaf(2, "/MediaBox [0 0 100 100]")),
            (10, &leaf(2, "/MediaBox [0 0 null 60]")),
            (13, &leaf(2, "/MediaBox [0 0 60 100]")),
        ],
    );
    let rp_mi_first = tree_pdf(
        "/Kids [11 0 R 12 0 R] /Count 2",
        &[
            (3, &leaf(11, "")),
            (11, &node("/MediaBox [0 0 null 60]")),
            (12, &node("/MediaBox [0 0 60 100]")),
        ],
    );
    for (name, bytes) in [("mi_n_mid", mi_n_mid), ("rp_mi_first", rp_mi_first)] {
        std::fs::write(d.join(format!("{name}.pdf")), bytes).expect("input");
    }
    // The exit code, the media boxes of the file written (`None`: no file), the lines of the note
    // of a page gs does not draw and the standard error.
    let run = |out: &str, keys: &[&str], input: &str| {
        let file = format!("{out}.pdf");
        let mut args = vec!["-q", "-sDEVICE=pdfwrite", "-o", file.as_str()];
        args.extend_from_slice(keys);
        let input = format!("{input}.pdf");
        args.push(input.as_str());
        let o = call(&bin(), &args, &d);
        let boxes = std::fs::read(d.join(&file)).ok().map(|bytes| {
            let doc = ifpdf_model::Document::open(bytes.into(), &ifpdf_model::Limits::default())
                .expect("output opens");
            (1..=doc.page_count())
                .map(|n| {
                    let m = doc.page(n).expect("page").expect("readable").media_box();
                    [m.left, m.bottom, m.right, m.top]
                })
                .collect::<Vec<_>>()
        });
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        let notes: Vec<String> = err
            .lines()
            .filter(|line| line.contains("the page is not drawn"))
            .map(str::to_owned)
            .collect();
        (o.status.code(), boxes, notes, err)
    };
    let (square, tall) = ([0.0, 0.0, 100.0, 100.0], [0.0, 0.0, 60.0, 100.0]);
    // (a) Pages 1 and 3 of their own boxes, one note for page 2.
    let (code, boxes, notes, err) = run("mi", &[], "mi_n_mid");
    assert_eq!((code, boxes), (Some(0), Some(vec![square, tall])), "{err}");
    assert_eq!(notes.len(), 1, "{err}");
    assert!(notes[0].contains("page 2:"), "{err}");
    // (b) Page 2 alone takes its own path: the run of the selection decides.
    let pages = ["-dFirstPage=2", "-dLastPage=2"];
    let (code, boxes, notes, err) = run("rp_2", &pages, "rp_mi_first");
    assert_eq!((code, boxes), (Some(0), Some(vec![tall])), "{err}");
    assert!(notes.is_empty(), "{err}");
    // (c) Both pages take node 11's box: no page left, the notes before the refusal.
    let (code, boxes, notes, err) = run("rp", &[], "rp_mi_first");
    assert_eq!((code, boxes), (Some(1), None), "{err}");
    assert_eq!(notes.len(), 2, "{err}");
    assert!(
        notes[0].contains("page 1:") && notes[1].contains("page 2:"),
        "{err}"
    );
    let refusal = err.find("Error: pages.none").expect("the refusal");
    assert!(err.find(&notes[1]).is_some_and(|at| at < refusal), "{err}");
    // (d) Under -dPDFSTOPONERROR the page refuses.
    let (code, boxes, _, err) = run("rp_stop", &["-dPDFSTOPONERROR"], "rp_mi_first");
    assert_eq!((code, boxes), (Some(1), None), "{err}");
    let error = err
        .lines()
        .find(|line| line.starts_with("Error:"))
        .unwrap_or_else(|| panic!("no error line: {err}"));
    assert!(
        error.contains("pdf.malformed") && error.contains("page 1"),
        "{err}"
    );
    assert!(!error.contains("pages.none"), "{err}");
}

/// The exit code, the page sizes in pixels of the PNG files written in output order and the
/// standard error of `pnggray` at 9 ppi with the keys `keys` over the inputs `inputs` in `d`.
fn pnggray(
    d: &Path,
    out: &str,
    keys: &[&str],
    inputs: &[&str],
) -> (Option<i32>, Vec<(u32, u32)>, String) {
    let pattern = format!("{out}_%d.png");
    let mut args = vec!["-q", "-sDEVICE=pnggray", "-r9", "-o", pattern.as_str()];
    args.extend_from_slice(keys);
    let files: Vec<String> = inputs.iter().map(|input| format!("{input}.pdf")).collect();
    args.extend(files.iter().map(String::as_str));
    let o = call(&bin(), &args, d);
    let mut sizes = Vec::new();
    for n in 1.. {
        let Ok(b) = std::fs::read(d.join(format!("{out}_{n}.png"))) else {
            break;
        };
        let at = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("4 bytes"));
        sizes.push((at(16), at(20)));
    }
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    (o.status.code(), sizes, err)
}

/// The gs command line gives a page with no `/MediaBox` the current page size: the start size of
/// the size keys before the first input (`-sPAPERSIZE` ignored beside a POINTS key), the box the
/// device took on the previous page (`-dUseCropBox`, `-dNoUserUnit`), and the start again on each
/// input (`s1122_size`, `s1122_start`, `s1122_inputs`). Each size is that of a control file of the
/// expected box drawn the same way.
#[test]
fn page_with_no_media_box_on_the_command_line() {
    let d = dir("no_media_box");
    let page = |own: &str| {
        format!("<< /Type /Page /Parent 2 0 R {own} /Resources << >> /Contents 4 0 R >>")
    };
    let doc = |owns: &[&str]| {
        let kids: Vec<String> = (0..owns.len()).map(|i| format!("{} 0 R", 10 + i)).collect();
        let root = format!("/Kids [{}] /Count {}", kids.join(" "), owns.len());
        let bodies: Vec<(u32, String)> = (10..).zip(owns).map(|(n, own)| (n, page(own))).collect();
        let more: Vec<(u32, &str)> = bodies.iter().map(|(n, b)| (*n, b.as_str())).collect();
        tree_pdf(&root, &more)
    };
    let boxed = "/MediaBox [0 0 100 60]";
    let crop = format!("{boxed} /CropBox [10 10 60 50]");
    let uup = format!("{boxed} /UserUnit 2");
    for (name, owns) in [
        ("n1", vec![""]),
        ("n1f", vec!["", boxed]),
        ("n2_crop", vec![crop.as_str(), ""]),
        ("n2_uup", vec![uup.as_str(), ""]),
        ("c_a4", vec!["/MediaBox [0 0 595 842]"]),
        ("c_300x792", vec!["/MediaBox [0 0 300 792]"]),
        ("c_100x60", vec![boxed]),
    ] {
        std::fs::write(d.join(format!("{name}.pdf")), doc(&owns)).expect("input");
    }
    let sized = |out: &str, keys: &[&str], inputs: &[&str]| {
        let (code, sizes, err) = pnggray(&d, out, keys, inputs);
        assert_eq!(code, Some(0), "{out}: {err}");
        (sizes, err)
    };
    let a4 = ["-sPAPERSIZE=a4"];
    let (sizes, err) = sized("a4", &a4, &["n1"]);
    assert_eq!(sizes, sized("a4_c", &a4, &["c_a4"]).0, "{err}");
    assert_eq!(err.matches("pdf.gs_repair").count(), 1, "{err}");
    let keyed = ["-sPAPERSIZE=a4", "-dDEVICEWIDTHPOINTS=300"];
    let (sizes, err) = sized("a4w", &keyed, &["n1"]);
    assert_eq!(sizes, sized("a4w_c", &keyed, &["c_300x792"]).0, "{err}");

    let (sizes, err) = sized("crop", &["-dUseCropBox"], &["n2_crop"]);
    assert_eq!(sizes.len(), 2, "{err}");
    assert_eq!(sizes[1], sizes[0], "{err}");

    let (sizes, err) = sized("twice", &[], &["n1f", "n1f"]);
    assert_eq!(sizes.len(), 4, "{err}");
    assert_eq!(sizes[2], sizes[0], "{err}");

    let no_uu = ["-dNoUserUnit"];
    let (sizes, err) = sized("nuu", &no_uu, &["n2_uup"]);
    let (control, _) = sized("nuu_c", &no_uu, &["c_100x60"]);
    assert_eq!(sizes, [control[0], control[0]], "{err}");
}

/// The decreasing list is walked on `nullpage` only; `tiff32nc` keeps `pages.list`, exit 1.
///
///
#[test]
fn decreasing_page_list_on_nullpage_only() {
    let d = dir("s1150-t5");
    let pages: Vec<String> = (1..=6)
        .map(|n| format!("0 0 0 1 k 10 10 {} 20 re f", 10 * n))
        .collect();
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    std::fs::write(d.join("six.pdf"), common::pdf(&pages)).expect("input");
    let null = call(
        &bin(),
        &[
            "-q",
            "-sDEVICE=nullpage",
            "-o",
            "/dev/null",
            "-sPageList=6,2",
            "six.pdf",
        ],
        &d,
    );
    let null_err = String::from_utf8_lossy(&null.stderr);
    assert_eq!(null.status.code(), Some(0), "{null_err}");
    let tiff = call(
        &bin(),
        &[
            "-q",
            "-sDEVICE=tiff32nc",
            "-o",
            "six.tif",
            "-sPageList=6,2",
            "six.pdf",
        ],
        &d,
    );
    let tiff_err = String::from_utf8_lossy(&tiff.stderr);
    assert!(
        tiff.status.code() == Some(1) && tiff_err.contains("pages.list"),
        "{:?} {tiff_err}",
        tiff.status.code()
    );
}
