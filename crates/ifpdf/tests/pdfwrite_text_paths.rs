//! `pdfwrite -dNoOutputFonts`: text to outlines in gs mode, the last value of the key, a
//! key after an input, a conversion refusal, `Report` warnings, `%d`. Inputs are the
//! `ifpdf-text-paths` synthetics (`cases.pdf`, the case page by `cases.txt`;
//! `unembedded.pdf`). Untouched objects are checked by `ifpdf-text-paths` (`synthetic`).

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use common::{dir, open};
use ifpdf::{GsEnv, run};
use ifpdf_cos::Entry as XrefEntry;
use ifpdf_model::{Body, Document, ObjId, Object, Put, SaveOptions};
use ifpdf_text_paths::{Invisible, TextPaths, Unembedded};

/// The outcome of an in-process run.
struct Ran {
    code: i32,
    err: String,
}

/// `gs -q -sDEVICE=pdfwrite …` in process; `{d}` in the arguments is the test folder.
fn pdfwrite(d: &Path, args: &[&str]) -> Ran {
    let dir = d.to_str().expect("UTF-8 path");
    let mut all: Vec<OsString> = vec!["-q".into(), "-sDEVICE=pdfwrite".into()];
    all.extend(args.iter().map(|a| OsString::from(a.replace("{d}", dir))));
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &all,
        &GsEnv::default(),
        &mut std::io::empty(),
        &mut out,
        &mut err,
    );
    Ran {
        code,
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ifpdf-text-paths/tests/fixtures")
        .join(name)
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The first and last pages of the case `name` by the line order of `cases.txt` (pages in a row,
/// as the fixture script writes).
fn pages(name: &str) -> (usize, usize) {
    let text = std::fs::read_to_string(fixture("cases.txt")).expect("cases.txt");
    let mut first = 1;
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let mut parts = line.splitn(3, '|');
        let case = parts.next().expect("name");
        let count: usize = parts.next().expect("pages").parse().expect("number");
        if case == name {
            return (first, first + count - 1);
        }
        first += count;
    }
    panic!("no case {name}");
}

/// Page selection keys of the case.
fn select(name: &str) -> [String; 2] {
    let (first, last) = pages(name);
    [format!("-dFirstPage={first}"), format!("-dLastPage={last}")]
}

/// `cases.pdf` without the catalog `/AcroForm` — in `{d}/cases.pdf`. `/AcroForm` holds the widget
/// of the case `annot-shared` (an appearance `/D` with text — an unexecuted holder, R7): with it
/// the font of the widget stays reachable in the output of any page (as `only` of the tests of
/// `ifpdf-text-paths`).
fn cases(d: &Path) {
    let bytes = std::fs::read(fixture("cases.pdf")).expect("cases.pdf");
    let mut doc = open(&bytes);
    let root = doc
        .store()
        .trailer()
        .get(b"Root")
        .and_then(Object::as_ref_id)
        .expect("/Root");
    doc.batch(|batch| {
        batch.edit(root, |put| {
            if let Put::Object(Object::Dict(catalog)) = put {
                catalog.remove(b"AcroForm");
            }
            Ok(())
        })
    })
    .expect("catalog edit");
    let saved = doc.save(&SaveOptions::default()).expect("record");
    std::fs::write(d.join("cases.pdf"), saved.bytes.as_ref()).expect("input");
}

/// Font dictionaries in the value (deep): `/Type /Font`, `/FontDescriptor`, `/FontFile*`.
fn walk(o: &Object, fonts: &mut usize) {
    match o {
        Object::Array(a) => a.iter().for_each(|v| walk(v, fonts)),
        Object::Dict(d) => {
            let font = matches!(
                d.get(b"Type").and_then(Object::as_name),
                Some(b"Font" | b"FontDescriptor")
            ) || d.iter().any(|(k, _)| k.as_bytes().starts_with(b"FontFile"));
            if font {
                *fonts += 1;
            }
            d.iter().for_each(|(_, v)| walk(v, fonts));
        }
        _ => {}
    }
}

/// Output fonts by `ifpdf_model` objects: the dictionaries `/Type /Font`, `/FontDescriptor`,
/// dictionaries with a `/FontFile*` reference and the font program streams (direct dictionaries
/// too).
fn fonts(bytes: &[u8]) -> usize {
    let doc = open(bytes);
    let file = doc.store().file().expect("file");
    let mut count = 0;
    for (&number, entry) in &file.index().entries {
        let id = match entry {
            XrefEntry::Direct { r#gen, .. } => ObjId::new(number, *r#gen),
            XrefEntry::Packed { .. } => ObjId::new(number, 0),
            _ => continue,
        };
        let Some(parsed) = doc.get(id).expect("object") else {
            continue;
        };
        match &parsed.body {
            Body::Object(o) => walk(o, &mut count),
            Body::Stream(s) => {
                let program = s.dict.contains_key(b"Length1")
                    || matches!(
                        s.dict.get(b"Subtype").and_then(Object::as_name),
                        Some(b"Type1C" | b"CIDFontType0C" | b"OpenType")
                    );
                if program {
                    count += 1;
                }
                s.dict.iter().for_each(|(_, v)| walk(v, &mut count));
            }
        }
    }
    count
}

/// The `pdfwrite` output of the pages of case `case` with the keys `keys`: code 0, the file bytes.
fn out(d: &Path, case: &str, keys: &[&str]) -> Vec<u8> {
    let [first, last] = select(case);
    let mut args: Vec<&str> = keys.to_vec();
    args.extend([
        first.as_str(),
        last.as_str(),
        "-o",
        "{d}/o.pdf",
        "{d}/cases.pdf",
    ]);
    let _ = std::fs::remove_file(d.join("o.pdf"));
    let r = pdfwrite(d, &args);
    assert_eq!(r.code, 0, "{case} {keys:?}: {}", r.err);
    read(d, "o.pdf")
}

/// The `ifpdf-render` plates of page 1 of the document, 72 ppi.
fn plates_72(doc: &Document) -> ifpdf_render::Plates {
    let mut options = ifpdf_render::Options::default();
    options.ppi = 72;
    let page = doc.page(1).expect("page").expect("readable");
    ifpdf_render::render(doc, &page, &options)
        .expect("render")
        .plates
}

/// `fill`: code 0, no fonts; the output plates equal the plates of `ifpdf_text_paths::run` in
/// gs mode on the output without the key of the same page (two paths to one answer).
#[test]
fn fill() {
    let d = dir("s155-fill");
    cases(&d);
    let plain = out(&d, "fill", &[]);
    assert!(fonts(&plain) > 0, "without the key the font stays");
    let outlined = out(&d, "fill", &["-dNoOutputFonts"]);
    assert_eq!(fonts(&outlined), 0, "fonts in the output");
    let mut doc = open(&plain);
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    ifpdf_text_paths::run(&mut doc, &plan, &ifpdf_text_paths::Limits::default())
        .expect("conversion by the library");
    assert!(
        plates_72(&open(&outlined)) == plates_72(&doc),
        "the plates of the CLI output and of the library run diverge"
    );
}

/// `invisible`: mode 3 is removed (`Invisible::Drop`), code 0.
#[test]
fn invisible() {
    let d = dir("s155-invisible");
    cases(&d);
    let outlined = out(&d, "invisible", &["-dNoOutputFonts"]);
    assert_eq!(fonts(&outlined), 0, "fonts in the output");
}

/// `tr-ctx` (one form in two text modes): a conversion refusal — code 1, one code in the line, no
/// file.
#[test]
fn refused_tr_ctx() {
    let d = dir("s155-tr-ctx");
    cases(&d);
    let [first, last] = select("tr-ctx");
    let r = pdfwrite(
        &d,
        &[
            "-dNoOutputFonts",
            &first,
            &last,
            "-o",
            "{d}/o.pdf",
            "{d}/cases.pdf",
        ],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    // Earlier the errors were only `Warning:` lines of the page selection (`edit.page_widgets`).
    let line = r
        .err
        .lines()
        .find(|l| !l.starts_with("Warning: "))
        .expect("error line");
    assert!(
        line.starts_with("Error: transform.text_context: "),
        "{}",
        r.err
    );
    assert_eq!(line.matches("transform.").count(), 1, "{line}");
    assert!(line.contains("/cases.pdf: "), "input label: {line}");
    assert!(!d.join("o.pdf").exists(), "file written");
}

/// A key repeat on `fill`: the last value applies.
#[test]
fn last_value() {
    let d = dir("s155-last");
    cases(&d);
    let plain = out(&d, "fill", &[]);
    let outlined = out(&d, "fill", &["-dNoOutputFonts"]);
    assert_ne!(plain, outlined);
    for keys in [
        &["-dNoOutputFonts=false"][..],
        &["-dNoOutputFonts", "-dNoOutputFonts=false"],
        &["-dNoOutputFonts=true", "-dNoOutputFonts=false"],
    ] {
        assert!(
            out(&d, "fill", keys) == plain,
            "{keys:?}: not as without the key"
        );
    }
    for keys in [
        &["-dNoOutputFonts", "-dNoOutputFonts"][..],
        &["-dNoOutputFonts=false", "-dNoOutputFonts"],
        &["-dNoOutputFonts=false", "-dNoOutputFonts=true"],
    ] {
        assert!(
            out(&d, "fill", keys) == outlined,
            "{keys:?}: not as with the key"
        );
    }
}

/// `-dNoOutputFonts` after the first input is not applied: code 0, `switch.ignored`, the
/// output byte for byte as without the key.
#[test]
fn after_input() {
    let d = dir("s155-after");
    cases(&d);
    let [first, last] = select("fill");
    let base = [first.as_str(), &last, "-o", "{d}/o.pdf", "{d}/cases.pdf"];
    let r = pdfwrite(&d, &base);
    assert_eq!(r.code, 0, "{}", r.err);
    let want = read(&d, "o.pdf");
    std::fs::remove_file(d.join("o.pdf")).unwrap();
    let mut late = base.to_vec();
    late.push("-dNoOutputFonts");
    let r = pdfwrite(&d, &late);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .starts_with("Warning: switch.ignored: -dNoOutputFonts\n"),
        "{}",
        r.err
    );
    assert_eq!(r.err.matches("switch.ignored").count(), 1, "{}", r.err);
    assert!(
        read(&d, "o.pdf") == want,
        "the output is not as without the key"
    );
}

/// `unembedded.pdf`: code 0, a substitution warning; two calls of `run` — the same bytes.
#[test]
fn unembedded() {
    let d = dir("s155-unembedded");
    std::fs::copy(fixture("unembedded.pdf"), d.join("u.pdf")).expect("input");
    let mut runs = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let target = format!("{{d}}/{name}");
        let r = pdfwrite(&d, &["-dNoOutputFonts", "-o", &target, "{d}/u.pdf"]);
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(
            r.err
                .lines()
                .any(|l| l.starts_with("Warning: transform.text_substituted: ")
                    && l.contains("/u.pdf: ")),
            "{}",
            r.err
        );
        runs.push(read(&d, name));
    }
    assert!(runs[0] == runs[1], "two calls — different bytes");
    assert_eq!(fonts(&runs[0]), 0, "fonts in the output");
}

/// `shared-res` (two pages, a common `/Resources`) with `%d`: `run` on the document of each
/// file — there are no fonts in both.
#[test]
fn per_page() {
    let d = dir("s155-per-page");
    cases(&d);
    let [first, last] = select("shared-res");
    let r = pdfwrite(
        &d,
        &[
            "-dNoOutputFonts",
            &first,
            &last,
            "-o",
            "{d}/p%d.pdf",
            "{d}/cases.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    for name in ["p1.pdf", "p2.pdf"] {
        assert_eq!(fonts(&read(&d, name)), 0, "{name}: fonts in the output");
    }
    assert!(!d.join("p3.pdf").exists());
}
