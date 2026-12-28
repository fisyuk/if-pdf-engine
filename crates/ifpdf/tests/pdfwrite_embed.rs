//! `pdfwrite`, font embedding: the keys `-dEmbedAllFonts`, `-dEmbedSubstituteFonts`,
//! `-dSubsetFonts`, page selection, the report lines R6, the output version, an embedding
//! error. The test writes the synthetics; the link of the CLI with the library is held by K1
//! (CLI bytes = the `ifpdf_font::embed::run` path).

mod common;

use std::ffi::OsString;
use std::path::Path;

use common::{bin, call, dir, page_pdf, raw_pdf, raws, stream};
use ifpdf::gs::exec::repair_set;
use ifpdf::{GsEnv, run};
use ifpdf_font::embed::{self, Embed, Unavailable};
use ifpdf_model::{Bytes, Document, Layout, Limits, SaveOptions, Version};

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

fn write(d: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(d.join(name), bytes).expect("synthetics");
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn has(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// Stderr lines that begin with `prefix`.
fn count(err: &str, prefix: &str) -> usize {
    err.lines().filter(|l| l.starts_with(prefix)).count()
}

/// The input label in the CLI lines is the path as in the command line.
fn label(d: &Path, name: &str) -> String {
    format!("{}/{name}", d.to_str().expect("UTF-8 path"))
}

/// `/FirstChar 32 /LastChar 126 /Widths [w …]`.
fn widths(w: u32) -> String {
    let list: Vec<String> = (32..=126).map(|_| w.to_string()).collect();
    format!("/FirstChar 32 /LastChar 126 /Widths [{}]", list.join(" "))
}

fn desc(name: &str, flags: u32) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [-200 -300 1200 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -250 /CapHeight 700 /StemV 80 >>"
    )
}

/// The smallest CID of `Adobe-Japan1` whose Unicode list has `u`.
fn cid_of(u: u32) -> u32 {
    let lists = ifpdf_font::cidtable::lists(b"Japan1").expect("Japan1");
    (0..0x1_0000u32)
        .find(|&c| lists.get(c).is_some_and(|x| x.contains(&u)))
        .expect("CID")
}

/// `mix.pdf`: page 1 — `/TrueType /Arial` without a program (WinAnsi, `/Widths`), `/Type1
/// /Helvetica` without a program, Type0 `Identity-H` with a non-embedded descendant
/// `Adobe-Japan1`; page 2 — `/TrueType /Georgia` without a program, only on it.
fn mix() -> Vec<u8> {
    let codes: String = [cid_of(0x4E00), cid_of(0x65E5), cid_of(0x672C)]
        .iter()
        .map(|c| format!("{c:04X}"))
        .collect();
    let one = format!(
        "BT /F1 24 Tf 10 150 Td (Hamburgefonts) Tj ET \
         BT /F2 24 Tf 10 100 Td (Hamburgefonts) Tj ET \
         BT /F3 24 Tf 10 50 Td <{codes}> Tj ET"
    );
    let two = "BT /F4 24 Tf 10 100 Td (Hamburgefonts) Tj ET";
    let page = |fonts: &str, contents: u32| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents {contents} 0 R \
             /Resources << /Font << {fonts} >> >> >>"
        )
    };
    raw_pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_owned(),
        page("/F1 7 0 R /F2 8 0 R /F3 9 0 R", 5),
        page("/F4 12 0 R", 6),
        stream("", &one),
        stream("", two),
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding {} \
             /FontDescriptor 13 0 R >>",
            widths(600)
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        "<< /Type /Font /Subtype /Type0 /BaseFont /TestMincho /Encoding /Identity-H \
         /DescendantFonts [10 0 R] >>"
            .to_owned(),
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestMincho /CIDSystemInfo << \
         /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 11 0 R /DW 1000 >>"
            .to_owned(),
        "<< /Type /FontDescriptor /FontName /TestMincho /Flags 4 /FontBBox [0 -120 1000 880] \
         /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>"
            .to_owned(),
        // Widths wider than the substitute: there is no fitting (T12), the font is embedded.
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Georgia /Encoding /WinAnsiEncoding {} \
             /FontDescriptor 14 0 R >>",
            widths(1000)
        ),
        desc("Arial", 32),
        desc("Georgia", 34),
    ])
}

/// One page with the font `/F1` = object 5.
fn one_font(font: &str, show: &str) -> Vec<u8> {
    page_pdf(
        &format!("BT /F1 12 Tf 2 2 Td {show} Tj ET"),
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[font.to_owned()],
    )
}

fn helv() -> Vec<u8> {
    one_font(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "(Hi)",
    )
}

/// The library path (K1): opening as the CLI without repair keys, `embed::run` in gs mode
/// (R2), version not below 1.2 (R5), a write with the copy parameters without keys.
fn library(input: &[u8]) -> Vec<u8> {
    library_with(input, false)
}

/// [`library`] with whole programs or subsets.
fn library_with(input: &[u8], whole: bool) -> Vec<u8> {
    let mut doc = Document::open_with(
        Bytes::from(input.to_vec()),
        &Limits::default(),
        repair_set(false, false),
    )
    .expect("opening");
    let order = Embed::new(
        embed::STANDARD_14.iter().map(|n| n.to_vec()).collect(),
        Unavailable::Keep,
    )
    .with_whole(whole);
    embed::run(&mut doc, &order, &embed::Limits::default()).expect("embedding");
    doc.require_version(Version { major: 1, minor: 2 });
    let options = SaveOptions {
        layout: Layout::Auto,
        strip_unreachable: false,
        ..SaveOptions::default()
    };
    doc.save(&options).expect("record").bytes.to_vec()
}

/// Output fonts by `ifpdf-info`: the font dictionary number and whether embedded. By number, not by
/// name: an embedded one gets the substitute `/BaseFont` (T5).
fn fonts(bytes: &[u8]) -> Vec<(u32, bool)> {
    let doc = common::open(bytes);
    let info = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).expect("info");
    info.data
        .fonts
        .iter()
        .filter_map(|f| {
            let num = f.object.as_deref()?.split(' ').next()?.parse().ok()?;
            Some((num, f.embedded))
        })
        .collect()
}

/// Whether the font with number `num` is embedded (`None` — there is no such font in the output).
fn embedded(bytes: &[u8], num: u32) -> Option<bool> {
    fonts(bytes)
        .into_iter()
        .find(|(n, _)| *n == num)
        .map(|(_, e)| e)
}

// Font numbers of `mix.pdf`.
const ARIAL: u32 = 7;
const HELVETICA: u32 = 8;
const TYPE0: u32 = 9;
const GEORGIA: u32 = 12;

/// The output without embedding keys (a copy, S-3).
fn plain(d: &Path, input: &str) -> Vec<u8> {
    let r = pdfwrite(d, &["-o", "{d}/plain.pdf", input]);
    assert_eq!(r.code, 0, "{}", r.err);
    read(d, "plain.pdf")
}

/// K1. `-dEmbedAllFonts=true` on `mix.pdf`: Arial, Georgia and Type0 are embedded, Helvetica is
/// not; the bytes are the library path; two processes — the same bytes. Rollback '`never` is empty'
/// — Helvetica is embedded.
#[test]
fn k1_embed_all_fonts() {
    let d = dir("pe-k1");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/mix.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = read(&d, "o.pdf");
    for num in [ARIAL, GEORGIA, TYPE0] {
        assert_eq!(embedded(&out, num), Some(true), "{num}: {:?}", fonts(&out));
    }
    assert_eq!(embedded(&out, HELVETICA), Some(false), "{:?}", fonts(&out));
    assert!(out == library(&input), "CLI bytes ≠ the library path");
    // Two processes — the same bytes (principle 5).
    let mut runs = Vec::new();
    for name in ["a.pdf", "b.pdf"] {
        let path = label(&d, name);
        let o = call(
            &bin(),
            &[
                "-q",
                "-sDEVICE=pdfwrite",
                "-dEmbedAllFonts=true",
                "-o",
                &path,
                &label(&d, "mix.pdf"),
            ],
            &d,
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        runs.push(read(&d, name));
    }
    assert!(
        runs[0] == runs[1] && runs[0] == out,
        "two processes — different bytes"
    );
}

/// K2. `-dEmbedSubstituteFonts=true` and `-dEmbedAllFonts=false` — the K1 bytes; the line
/// `pdfwrite.embed_all_fonts` — exactly one for `=false`, none for others; with `%d` — two files,
/// one line (rollback 'equal lines are not merged').
#[test]
fn k2_substitute_and_all_false() {
    let d = dir("pe-k2");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let k1 = library(&input);
    const LINE: &str = "Warning: pdfwrite.embed_all_fonts: ";
    for (switch, lines) in [
        ("-dEmbedSubstituteFonts=true", 0),
        ("-dEmbedAllFonts=false", 1),
        ("-dEmbedAllFonts=true", 0),
    ] {
        let r = pdfwrite(&d, &[switch, "-o", "{d}/o.pdf", "{d}/mix.pdf"]);
        assert_eq!(r.code, 0, "{switch}: {}", r.err);
        assert!(read(&d, "o.pdf") == k1, "{switch}: bytes ≠ K1");
        assert_eq!(count(&r.err, LINE), lines, "{switch}: {}", r.err);
    }
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=false", "-o", "{d}/p%d.pdf", "{d}/mix.pdf"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(count(&r.err, LINE), 1, "{}", r.err);
    assert!(!d.join("p3.pdf").exists());
    let (p1, p2) = (read(&d, "p1.pdf"), read(&d, "p2.pdf"));
    assert_eq!(embedded(&p1, ARIAL), Some(true), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, TYPE0), Some(true), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, HELVETICA), Some(false), "{:?}", fonts(&p1));
    assert_eq!(embedded(&p1, GEORGIA), None, "{:?}", fonts(&p1));
    assert_eq!(fonts(&p2), vec![(GEORGIA, true)]);
}

/// K3. Cancellation and order (§5): the last `-dEmbedSubstituteFonts=false` cancels embedding
/// in any order with `-dEmbedAllFonts=true`; for `-dEmbedSubstituteFonts` the last
/// value applies.
#[test]
fn k3_cancel_and_order() {
    let d = dir("pe-k3");
    let input = mix();
    write(&d, "mix.pdf", &input);
    let copy = plain(&d, "{d}/mix.pdf");
    let k1 = library(&input);
    for (args, want) in [
        (
            ["-dEmbedAllFonts=true", "-dEmbedSubstituteFonts=false"],
            &copy,
        ),
        (
            ["-dEmbedSubstituteFonts=false", "-dEmbedAllFonts=true"],
            &copy,
        ),
        (
            [
                "-dEmbedSubstituteFonts=true",
                "-dEmbedSubstituteFonts=false",
            ],
            &copy,
        ),
        (
            [
                "-dEmbedSubstituteFonts=false",
                "-dEmbedSubstituteFonts=true",
            ],
            &k1,
        ),
    ] {
        let r = pdfwrite(&d, &[args[0], args[1], "-o", "{d}/o.pdf", "{d}/mix.pdf"]);
        assert_eq!(r.code, 0, "{args:?}: {}", r.err);
        assert!(read(&d, "o.pdf") == *want, "{args:?}");
    }
    // After the first input gs does not apply `-dEmbedSubstituteFonts` and embeds: the
    // cancellation does not act there — code 0, `switch.ignored`, the output as without it.
    //
    let base = ["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/mix.pdf"];
    let r = pdfwrite(&d, &base);
    assert_eq!(r.code, 0, "{}", r.err);
    let want = read(&d, "o.pdf");
    std::fs::remove_file(d.join("o.pdf")).unwrap();
    let mut late = base.to_vec();
    late.push("-dEmbedSubstituteFonts=false");
    let r = pdfwrite(&d, &late);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.err
            .contains("Warning: switch.ignored: -dEmbedSubstituteFonts=false"),
        "{}",
        r.err
    );
    assert!(
        read(&d, "o.pdf") == want,
        "the output is not as without the key"
    );
}

/// K4. Page selection: a font only on a non-selected page is not embedded and not written
/// (T8); font programs — 2.
#[test]
fn k4_selected_pages() {
    let d = dir("pe-k4");
    write(&d, "mix.pdf", &mix());
    let r = pdfwrite(
        &d,
        &[
            "-dLastPage=1",
            "-dEmbedAllFonts=true",
            "-o",
            "{d}/o.pdf",
            "{d}/mix.pdf",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let out = read(&d, "o.pdf");
    assert!(!has(&out, "Georgia"), "Georgia in the output");
    assert_eq!(embedded(&out, ARIAL), Some(true), "{:?}", fonts(&out));
    assert_eq!(embedded(&out, TYPE0), Some(true), "{:?}", fonts(&out));
    // The program stream — with `/Length1` (`Prepared::apply`); there are none in the input.
    let programs = raws(&out)
        .values()
        .filter(|raw| has(raw, "/Length1"))
        .count();
    assert_eq!(programs, 2);
}

/// K5. `-dSubsetFonts=false` at embedding writes whole programs (before: a line `switch.ignored`
/// and subsets): the bytes of the library path, no tag in the names of the simple fonts, no line,
/// `-difPDFStrict` passes; `true` after it gives the subsets again. The glyphs and the raster of a
/// whole program: `ifpdf-font`, `whole_programs_are_shared`. Without embedding or without targets
/// — no action.
#[test]
fn k5_subset_fonts_false() {
    let d = dir("pe-k5");
    let input = mix();
    write(&d, "mix.pdf", &input);
    write(&d, "helv.pdf", &helv());
    for (keys, whole) in [
        (vec!["-dSubsetFonts=false"], true),
        (vec!["-difPDFStrict", "-dSubsetFonts=false"], true),
        (vec!["-dSubsetFonts=false", "-dSubsetFonts=true"], false),
    ] {
        let mut all = vec!["-dEmbedAllFonts=true"];
        all.extend(&keys);
        all.extend(["-o", "{d}/o.pdf", "{d}/mix.pdf"]);
        let r = pdfwrite(&d, &all);
        assert_eq!((r.code, r.err.as_str()), (0, ""), "{keys:?}");
        let out = read(&d, "o.pdf");
        assert!(out == library_with(&input, whole), "{keys:?}: other bytes");
        for name in ["LiberationSans", "LiberationSerif"] {
            let untagged =
                has(&out, &format!("/BaseFont /{name}")) || has(&out, &format!("/BaseFont/{name}"));
            assert_eq!(untagged, whole, "{keys:?}: {name}");
        }
    }
    // Without targets (only Helvetica) and without embedding — a copy, no line.
    for (args, file) in [
        (
            vec!["-dEmbedAllFonts=true", "-dSubsetFonts=false"],
            "helv.pdf",
        ),
        (vec!["-dSubsetFonts=false"], "mix.pdf"),
    ] {
        let input = format!("{{d}}/{file}");
        let copy = plain(&d, &input);
        let mut all = args.clone();
        all.extend(["-o", "{d}/o.pdf", &input]);
        let r = pdfwrite(&d, &all);
        assert_eq!(r.code, 0, "{args:?} {file}: {}", r.err);
        assert!(read(&d, "o.pdf") == copy, "{args:?} {file}: not a copy");
        assert_eq!(count(&r.err, "Warning:"), 0, "{args:?} {file}: {}", r.err);
    }
}

/// K6. The R6 lines with `-dEmbedAllFonts=true`, each case on its own file; code 0.
#[test]
fn k6_report_lines() {
    let d = dir("pe-k6");
    // A symbolic TrueType without `/Encoding` (`wingdings_symbolic_truetype` P1); the descriptor is
    // object 6 (`page_pdf` writes objects from number 5).
    let wingdings = page_pdf(
        "BT /F1 12 Tf 2 2 Td (abg l\\341\\250) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FontDescriptor 6 0 R >>"
                .to_owned(),
            desc("Wingdings", 4),
        ],
    );
    let direct = page_pdf(
        "BT /F9 12 Tf 2 2 Td (Ham) Tj ET",
        "/Font << /F9 << /Type /Font /Subtype /TrueType /BaseFont /Wingdings \
         /FontDescriptor 5 0 R >> >>",
        "",
        "",
        &[desc("Wingdings", 4)],
    );
    let acro = page_pdf(
        "BT /F1 12 Tf 2 2 Td (Ham) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "/AcroForm << /Fields [] /DR << /Font << /Arial 5 0 R >> >> >>",
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Arial >>".to_owned()],
    );
    let notdef = page_pdf(
        "BT /F1 12 Tf 2 2 Td (ab\\177c) Tj ET",
        "/Font << /F1 5 0 R >>",
        "",
        "",
        &[
            format!(
                "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FirstChar 0 \
                 /LastChar 255 /Widths [{}] /FontDescriptor 6 0 R >>",
                vec!["1000"; 256].join(" ")
            ),
            desc("Wingdings", 4),
        ],
    );
    let cases: [(&str, Vec<u8>, Option<String>); 5] = [
        (
            "wingdings.pdf",
            wingdings,
            Some(
                "Warning: transform.embed_symbolic: {l}: font Wingdings: symbolic font embedded \
                 with a Latin substitute"
                    .to_owned(),
            ),
        ),
        (
            "direct.pdf",
            direct,
            Some(
                "Warning: transform.embed_symbolic: {l}: font Wingdings: symbolic font embedded \
                 with a Latin substitute"
                    .to_owned(),
            ),
        ),
        (
            "acro.pdf",
            acro,
            Some(
                "Warning: transform.embed_acroform: {l}: font Arial: also used by /AcroForm /DR"
                    .to_owned(),
            ),
        ),
        (
            "notdef.pdf",
            notdef,
            Some(
                "Warning: transform.embed_notdef: {l}: font Wingdings: codes drawn as .notdef: \
                 <7F>"
                    .to_owned(),
            ),
        ),
        ("helv.pdf", helv(), None),
    ];
    for (name, bytes, line) in cases {
        write(&d, name, &bytes);
        let input = format!("{{d}}/{name}");
        let r = pdfwrite(&d, &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", &input]);
        assert_eq!(r.code, 0, "{name}: {}", r.err);
        match line {
            Some(line) => {
                let line = line.replace("{l}", &label(&d, name));
                assert!(r.err.lines().any(|l| l == line), "{name}: {}", r.err);
            }
            None => assert!(!r.err.contains("transform.embed"), "{name}: {}", r.err),
        }
    }
}

/// K7. Version: if anything is embedded — not below 1.2 (R5).
#[test]
fn k7_version() {
    let d = dir("pe-k7");
    let arial = one_font(
        &format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding {} >>",
            widths(600)
        ),
        "(Hi)",
    );
    for (have, want) in [("1.0", "%PDF-1.2"), ("1.7", "%PDF-1.7")] {
        let mut input = arial.clone();
        input[5..8].copy_from_slice(have.as_bytes());
        write(&d, "in.pdf", &input);
        let r = pdfwrite(
            &d,
            &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/in.pdf"],
        );
        assert_eq!(r.code, 0, "{have}: {}", r.err);
        let out = read(&d, "o.pdf");
        assert!(out.starts_with(want.as_bytes()), "{have}: {:?}", &out[..8]);
        assert_eq!(embedded(&out, 5), Some(true), "{have}: {:?}", fonts(&out));
    }
}

/// K8. Embedding error: the font dictionary is written as a stream — code 1, `Error:` with the code
/// once, no file; without the key — a copy, code 0.
#[test]
fn k8_error() {
    let d = dir("pe-k8");
    write(
        &d,
        "bad.pdf",
        &one_font(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Length 0 >>\nstream\n\nendstream",
            "(Hi)",
        ),
    );
    let r = pdfwrite(
        &d,
        &["-dEmbedAllFonts=true", "-o", "{d}/o.pdf", "{d}/bad.pdf"],
    );
    assert_eq!(r.code, 1, "{}", r.err);
    let head = format!("Error: transform.embed_pdf: {}: ", label(&d, "bad.pdf"));
    assert!(r.err.starts_with(&head), "{}", r.err);
    assert_eq!(r.err.matches("transform.embed_pdf").count(), 1, "{}", r.err);
    assert!(!d.join("o.pdf").exists(), "file written");
    let r = pdfwrite(&d, &["-o", "{d}/o.pdf", "{d}/bad.pdf"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(d.join("o.pdf").exists());
}
