//! Font embedding, part 1 — simple fonts.

mod embed;

use std::collections::BTreeSet;

use embed::*;
use ifpdf_font::embed::{Class, Limits, Reason, Report, UNAVAILABLE, Unavailable, prepare, run};
use ifpdf_model::{ObjId, Object};

const HAMBURG: &str = "(Hamburgefonts) Tj";
const SANS: &str = "LiberationSans-Regular.ttf";
const SERIF: &str = "LiberationSerif-Regular.ttf";

//
#[derive(Clone, Copy, PartialEq)]
enum Tol {
    /// 0 pixels.
    Exact,
    /// '`hmtx` changed' (T4): differing ≤ 0.3 colourant; with the lever '`hmtx` of the source' — 0.
    Hmtx,
    /// 'Chain shift' (T3): 0 far ones.
    Chain,
}

/// What to check for a case.
struct Case<'a> {
    name: &'a str,
    input: Vec<u8>,
    tol: Tol,
    /// (b): gs draws the input differently (`/Differences`, the 'by the standard' class, §1
    /// conclusion 5).
    gs: bool,
    /// (v): `Some` — the expected output text instead of equality with the input.
    text: Option<String>,
    /// (v) is judged.
    pdftext: bool,
    /// (g): `ToUnicode` was there or was written (T6) — `uni yes`; the class 'symbolic without
    /// `/Encoding`' — `uni no`.
    tounicode: bool,
    source: &'a str,
    notdef: &'a [u8],
    empty: &'a [u8],
}

impl<'a> Case<'a> {
    fn new(name: &'a str, input: Vec<u8>) -> Self {
        Case {
            name,
            input,
            tol: Tol::Exact,
            gs: true,
            text: None,
            pdftext: true,
            tounicode: true,
            source: SANS,
            notdef: &[],
            empty: &[],
        }
    }
}

fn judge(name: &str, side: &str, tol: Tol, rows: &[(u32, u64, u64, u64)]) {
    for &(ppi, n, far, ink) in rows {
        match tol {
            Tol::Exact => assert_eq!(n, 0, "{name}: {side} {ppi} ppi"),
            Tol::Chain => assert_eq!(far, 0, "{name}: {side} {ppi} ppi, distant"),
            Tol::Hmtx => assert!(
                n as f64 <= 0.3 * ink as f64,
                "{name}: {side} {ppi} ppi, differing {n} at colourant {ink}"
            ),
        }
    }
}

/// Checks (a)–(e) of a case; the output and the report.
fn check(case: &Case<'_>, order: &ifpdf_font::embed::Embed) -> (Vec<u8>, Report) {
    let (output, report) = embed(&case.input, order);
    assert!(
        !report.embedded.is_empty(),
        "{}: nothing embedded",
        case.name
    );
    // (a)
    judge(
        case.name,
        "(а)",
        case.tol,
        &engine_diff(&case.input, &output),
    );
    if case.tol == Tol::Hmtx {
        let limits = Limits {
            keep_hmtx: true,
            ..Limits::default()
        };
        let (kept, _) = embed_with(&case.input, order, &limits);
        judge(
            case.name,
            "(a) hmtx original",
            Tol::Exact,
            &engine_diff(&case.input, &kept),
        );
    }
    // (g) through the engine's info.
    let doc = open(&output);
    let info = ifpdf_info::info(&doc, &ifpdf_info::Limits::default()).expect("info");
    for e in &report.embedded {
        let id = format!("{} 0", num(e));
        let font = info
            .data
            .fonts
            .iter()
            .find(|f| f.object.as_deref() == Some(id.as_str()))
            .expect("font in info");
        assert!(
            font.embedded && font.subset,
            "{}: (g) info {font:?}",
            case.name
        );
    }
    if !external_ready(case.name) {
        return (output, report);
    }
    // (b)
    if case.gs {
        judge(
            case.name,
            "(б)",
            case.tol,
            &gs_diff(case.name, &case.input, &output),
        );
    }
    // (v)
    let text_out = pdftotext(case.name, "out", &output);
    match &case.text {
        _ if !case.pdftext => {}
        Some(expected) => assert_eq!(&text_out, expected, "{}: (v)", case.name),
        None => assert_eq!(
            text_out,
            pdftotext(case.name, "in", &case.input),
            "{}: (v)",
            case.name
        ),
    }
    // (g) through pdffonts.
    let bases: Vec<String> = report
        .embedded
        .iter()
        .map(|e| base_font(&output, num(e)))
        .collect();
    let rows = pdffonts(case.name, &output);
    for base in &bases {
        assert!(
            rows.iter().any(|r| &r.0 == base),
            "{}: (g) no {base} in pdffonts {rows:?}",
            case.name
        );
    }
    let uni = if case.tounicode { "yes" } else { "no" };
    for row in rows.into_iter().filter(|r| bases.contains(&r.0)) {
        assert_eq!(row.2, "yes", "{}: (g) {row:?}", case.name);
        assert_eq!(row.3, "yes", "{}: (g) {row:?}", case.name);
        assert_eq!(row.4, uni, "{}: (g) {row:?}", case.name);
        assert!(row.1 == "TrueType", "{}: (g) {row:?}", case.name);
    }
    // (d)
    let mut args = check_args(&report, case.source);
    for e in &report.embedded {
        if !case.notdef.is_empty() {
            let codes: Vec<String> = case.notdef.iter().map(u8::to_string).collect();
            args.push(format!("--notdef={}:{}", num(e), codes.join(",")));
        }
        if !case.empty.is_empty() {
            let codes: Vec<String> = case.empty.iter().map(u8::to_string).collect();
            args.push(format!("--empty={}:{}", num(e), codes.join(",")));
        }
    }
    let (ok, text) = check_py(case.name, &output, &args);
    assert!(ok, "{}: (d)\n{text}", case.name);
    // (e)
    if let Some(xml) = verapdf(case.name, &output) {
        for e in &report.embedded {
            let base = base_font(&output, num(e));
            let mut failed = vera_font_failures(&xml, &base);
            if !e.notdef.is_empty() {
                failed.retain(|r| {
                    !matches!(r.as_str(), "6.2.11.4.1-2" | "6.2.11.5-1" | "6.2.11.8-1")
                });
            }
            assert!(failed.is_empty(), "{}: (e) {failed:?}", case.name);
        }
    }
    (output, report)
}

fn desc(name: &str, flags: u32, extra: &str) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [-200 -300 1200 1000] \
         /ItalicAngle 0 /Ascent 900 /Descent -250 /CapHeight 700 /StemV 80{extra} >>"
    )
}

fn widths(first: u32, last: u32, w: &str) -> String {
    let list: Vec<&str> = (first..=last).map(|_| w).collect();
    format!(
        "/FirstChar {first} /LastChar {last} /Widths [{}]",
        list.join(" ")
    )
}

fn b14() -> Vec<u8> {
    pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &[],
        &lines(HAMBURG),
    )
}

#[test]
fn b14_standard_14() {
    let (output, report) = check(&Case::new("b14", b14()), &all(Unavailable::Fail));
    assert_eq!(report.embedded[0].class, Class::Named);
    assert!(!report.embedded[0].symbolic);
    // A repeated `run` on the output changes nothing.
    let (again, second) = embed(&output, &all(Unavailable::Fail));
    assert!(second.embedded.is_empty() && second.kept.is_empty());
    assert_eq!(again, output);
}

/// A code without a substitution glyph (no name, not in (3,1)) — an empty glyph, not GID 0; (v) is
/// not judged for a code without a name: poppler guesses the input's character itself.
#[test]
fn code_without_glyph_is_empty() {
    let case = Case {
        empty: &[1],
        pdftext: false,
        ..Case::new(
            "nocode",
            pdf(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
                &[],
                &lines("(Ham\\001burg) Tj"),
            ),
        )
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert_eq!(report.embedded[0].empty, vec![1]);
}

#[test]
fn b14w_hmtx_by_widths() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman {} /Encoding /WinAnsiEncoding \
         /FontDescriptor 6 0 R >>",
        widths(32, 255, "400")
    );
    let case = Case {
        tol: Tol::Hmtx,
        source: SERIF,
        ..Case::new(
            "b14w",
            pdf(&font, &[desc("Times-Roman", 34, "")], &lines(HAMBURG)),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn tt_arial_widths_400() {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial {} /Encoding /WinAnsiEncoding \
         /FontDescriptor 6 0 R >>",
        widths(32, 255, "400")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("tt", pdf(&font, &[desc("Arial", 32, "")], &lines(HAMBURG)))
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn diff_cyrillic_by_names() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans /FontDescriptor 6 0 R \
                /Encoding << /BaseEncoding /WinAnsiEncoding \
                /Differences [65 /afii10017 /afii10018 /afii10019] >> >>";
    let case = Case {
        gs: false,
        ..Case::new(
            "diff",
            pdf(font, &[desc("FooSans", 32, "")], &lines("(ABCabc) Tj")),
        )
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert_eq!(report.embedded[0].class, Class::Flags);
}

#[test]
fn flagsw_wide_widths_embed() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans {} /FontDescriptor 6 0 R >>",
        widths(32, 255, "1000")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new(
            "flagsw",
            pdf(&font, &[desc("FooSans", 32, "")], &lines(HAMBURG)),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn fit_is_unavailable() {
    let flags = pdf(
        &format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /FooSans {} /FontDescriptor 6 0 R >>",
            widths(32, 255, "400")
        ),
        &[desc("FooSans", 32, "")],
        &lines(HAMBURG),
    );
    let ttflags = pdf(
        &format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Georgia {} /FontDescriptor 6 0 R >>",
            widths(32, 255, "400")
        ),
        &[desc("Georgia", 34, "")],
        &lines(HAMBURG),
    );
    for (name, input, reason) in [
        ("flags", flags, Reason::Fit),
        ("ttflags", ttflags, Reason::Fit),
    ] {
        let (output, report) = embed(&input, &all(Unavailable::Keep));
        assert!(report.embedded.is_empty(), "{name}");
        assert_eq!(report.kept.len(), 1, "{name}");
        assert_eq!(report.kept[0].reason, reason, "{name}");
        assert_eq!(
            output,
            save(&open(&input)),
            "{name}: the document unchanged"
        );
        let mut doc = open(&input);
        let error = run(&mut doc, &all(Unavailable::Fail), &Limits::default()).unwrap_err();
        assert_eq!(error.code, UNAVAILABLE, "{name}");
        assert_eq!(
            save(&doc),
            save(&open(&input)),
            "{name}: error — the document unchanged"
        );
    }
}

#[test]
fn chain_shift_tc_tw() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &[],
        &lines_with(
            "0.37 Tc 1.13 Tw",
            "[(The quick brown) -37.5 (fox jumps over) 120] TJ",
        ),
    );
    let case = Case {
        tol: Tol::Chain,
        ..Case::new("b14tc", input)
    };
    check(&case, &all(Unavailable::Fail));
}

/// Show codes `(abg l)` and 0xE1, 0xA8, read as Latin-1 (class 'symbolic without `/Encoding`',
/// (v)).
const SYMBOL_SHOW: &str = "(abg l\\341\\250) Tj";

fn latin1_text() -> String {
    let line = "abg l\u{e1}\u{a8}\n\n";
    format!("{}\x0c", line.repeat(4))
}

#[test]
fn symbolmt_latin_without_tounicode() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /SymbolMT /FontDescriptor 6 0 R >>",
        &[desc("SymbolMT", 4, "")],
        &lines(SYMBOL_SHOW),
    );
    // (b) is not judged: gs draws the `SymbolMT` input with its own Symbol (Greek), the output — in
    // Latin.
    let case = Case {
        text: Some(latin1_text()),
        gs: false,
        tounicode: false,
        ..Case::new("symbolmt", input)
    };
    let (output, report) = check(&case, &all(Unavailable::Fail));
    assert!(report.embedded[0].symbolic);
    assert!(!String::from_utf8_lossy(&output).contains("/ToUnicode"));
}

/// Codes that (1,0) of LiberationSans-Regular leads to GID 0.
const WINGDINGS_NOTDEF: [u8; 29] = [
    1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28,
    30, 31, 127, 240,
];

#[test]
fn wingdings_symbolic_truetype() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings /FontDescriptor 6 0 R >>",
        &[desc("Wingdings", 4, "")],
        &lines(SYMBOL_SHOW),
    );
    let case = Case {
        notdef: &WINGDINGS_NOTDEF,
        tounicode: false,
        ..Case::new("wingdings", input)
    };
    let (_, report) = check(&case, &all(Unavailable::Fail));
    assert!(report.embedded[0].symbolic);
    assert!(report.embedded[0].notdef.is_empty());
}

#[test]
fn visible_notdef_reported() {
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Wingdings {} /FontDescriptor 6 0 R >>",
        widths(0, 255, "1000")
    );
    let input = pdf(&font, &[desc("Wingdings", 4, "")], &lines("(ab\\177c) Tj"));
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    // (a) — before the report: code 127 is drawn as a visible `.notdef`, as in the input.
    judge("notdef", "(a) hmtx original", Tol::Exact, &{
        let (kept, _) = embed_with(
            &input,
            &all(Unavailable::Fail),
            &Limits {
                keep_hmtx: true,
                ..Limits::default()
            },
        );
        engine_diff(&input, &kept)
    });
    judge("notdef", "(а)", Tol::Hmtx, &engine_diff(&input, &output));
    assert_eq!(report.embedded[0].notdef, vec![127]);
    if external_ready("notdef") {
        let mut args = check_args(&report, SANS);
        let codes: Vec<String> = WINGDINGS_NOTDEF.iter().map(u8::to_string).collect();
        args.push(format!("--notdef=5:{}", codes.join(",")));
        let (ok, text) = check_py("notdef", &output, &args);
        assert!(ok, "(d)\n{text}");
        // (e): violations from the input (`.notdef`) are exceptions.
        if let Some(xml) = verapdf("notdef", &output) {
            let mut failed = vera_font_failures(&xml, &base_font(&output, 5));
            failed.retain(|r| !matches!(r.as_str(), "6.2.11.4.1-2" | "6.2.11.5-1" | "6.2.11.8-1"));
            assert!(failed.is_empty(), "notdef: (e) {failed:?}");
        }
    }
}

#[test]
fn width_conflict_copies_glyph() {
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 65 /LastChar 200 \
         /Widths [667 {} 400] /Encoding << /Differences [200 /A] >> >>",
        vec!["0"; 134].join(" ")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("conflict", pdf(&font, &[], &lines("(A\\310A) Tj")))
    };
    // Code 200 — a copy of the glyph of code 65 (T4): the same `glyf` bytes, a different `hmtx`.
    // Before (a): the tolerance '`hmtx` changed' could hide a copy of a similar glyph.
    let (output, _) = embed(&case.input, &all(Unavailable::Fail));
    let font = program(&output, 5);
    let (a, copy) = (gid_of(&font, 0xF000 + 65), gid_of(&font, 0xF000 + 200));
    assert!(a != 0 && copy != 0 && a != copy, "GID {a}, {copy}");
    assert_eq!(glyf_of(&font, a), glyf_of(&font, copy), "glyf of the copy");
    assert!(!glyf_of(&font, a).is_empty());
    assert_ne!(
        advance_of(&font, a),
        advance_of(&font, copy),
        "hmtx of the copy"
    );
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn composite_use_my_metrics() {
    let mut list = vec!["556"; 224];
    list[0xE9 - 32] = "600";
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 255 \
         /Widths [{}] /Encoding /WinAnsiEncoding >>",
        list.join(" ")
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new(
            "eacute",
            pdf(&font, &[], &lines("(e\\351e\\351 \\351\\351ee) Tj")),
        )
    };
    check(&case, &all(Unavailable::Fail));
}

#[test]
fn missing_width_and_widths_not_array() {
    let missing = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 72 /LastChar 72 \
         /Widths [722] /FontDescriptor 6 0 R >>",
        &[desc("Helvetica", 32, " /MissingWidth 500")],
        &lines(HAMBURG),
    );
    let case = Case {
        tol: Tol::Hmtx,
        ..Case::new("missing", missing)
    };
    check(&case, &all(Unavailable::Fail));
    let broken = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 255 \
         /Widths 400 >>",
        &[],
        &lines(HAMBURG),
    );
    let (output, _) = check(&Case::new("notarray", broken), &all(Unavailable::Fail));
    assert!(String::from_utf8_lossy(&output).contains("/FirstChar 0"));
}

#[test]
fn descriptor_keys_added() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>",
        &[
            "<< /Type /FontDescriptor /FontName /Arial /Flags 32 /FontBBox [0 0 1000 1000] \
           /ItalicAngle 0 /Ascent 900 /Descent -200 >>"
                .to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, _) = check(&Case::new("desckeys", input), &all(Unavailable::Fail));
    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("/StemV") && text.contains("/CapHeight"));
}

/// The descriptor's `/FontFile` and `/FontFile3` that are not streams (the font is non-embedded)
/// are removed, leaving one program, `FontFile2` (ISO 32000-2 §9.8.1); the objects of the removed
/// references are unreachable (T14).
#[test]
fn font_file_keys_removed() {
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>",
        &[
            desc("Arial", 32, " /FontFile 7 0 R /FontFile3 8 0 R"),
            "<< /Length1 0 >>".to_string(),
            "<< /Subtype /Type1C >>".to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, report) = check(
        &Case::new("fontfile", input.clone()),
        &all(Unavailable::Fail),
    );
    let doc = open(&output);
    let fd = doc
        .value(ObjId::new(6, 0))
        .expect("descriptor")
        .expect("the descriptor exists");
    let fd = fd.dict().expect("dictionary");
    assert!(fd.contains_key(b"FontFile2"));
    assert!(!fd.contains_key(b"FontFile") && !fd.contains_key(b"FontFile3"));
    assert_eq!(report.unreachable, 2);
    untouched(&input, &output, &[5, 6]);
}

/// The descriptor's `/Flags` as a reference and as a fractional number — the value behind the
/// reference, the integer part; Symbolic is set, Nonsymbolic is not, other bits as they were (T1):
/// 262176 (ForceBold, Nonsymbolic) → 262148.
#[test]
fn flags_by_reference_and_real() {
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 6 0 R >>";
    let by_ref = pdf(
        font,
        &[
            desc("Arial", 0, "").replace("/Flags 0", "/Flags 7 0 R"),
            "262176".to_string(),
        ],
        &lines(HAMBURG),
    );
    let real = pdf(
        font,
        &[desc("Arial", 0, "").replace("/Flags 0", "/Flags 262176.9")],
        &lines(HAMBURG),
    );
    for (name, input, unreachable) in [("flagsref", by_ref, 1), ("flagsreal", real, 0)] {
        let (output, report) = check(&Case::new(name, input), &all(Unavailable::Fail));
        let doc = open(&output);
        let fd = doc
            .value(ObjId::new(6, 0))
            .expect("descriptor")
            .expect("the descriptor exists");
        let flags = fd.dict().and_then(|d| d.get(b"Flags")).cloned();
        assert_eq!(flags, Some(ifpdf_model::Object::Int(262148)), "{name}");
        assert_eq!(report.unreachable, unreachable, "{name}");
    }
}

#[test]
fn shared_descriptors() {
    // Two targets with different encodings and a shared descriptor — copies.
    let input = pdf_with(
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding \
              /FontDescriptor 7 0 R >>"
                .to_string(),
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /MacRomanEncoding \
              /FontDescriptor 7 0 R >>"
                .to_string(),
        ],
        &[desc("Arial", 32, "")],
        "BT /F1 24 Tf 10 200 Td (Hamburg\\200) Tj ET BT /F2 24 Tf 10 100 Td (Hamburg\\200) Tj ET",
        "",
        "",
    );
    let (output, report) = check(
        &Case::new("shared2", input.clone()),
        &all(Unavailable::Fail),
    );
    assert_eq!(report.embedded.len(), 2);
    assert_eq!(report.programs, 2);
    untouched(&input, &output, &[5, 6]);
    // The target Arial and Helvetica in `never` with a shared descriptor: Helvetica and the
    // descriptor are as before.
    let input = pdf_with(
        &[
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /FontDescriptor 7 0 R >>"
                .to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FontDescriptor 7 0 R >>"
                .to_string(),
        ],
        &[desc("Arial", 32, "")],
        "BT /F1 24 Tf 10 200 Td (Hamburg) Tj ET BT /F2 24 Tf 10 100 Td (Hamburg) Tj ET",
        "",
        "",
    );
    let (output, report) = check(&Case::new("sharednever", input.clone()), &gs_mode());
    assert_eq!(report.embedded.len(), 1);
    assert_eq!(report.kept[0].reason, Reason::Never);
    untouched(&input, &output, &[5]);
}

#[test]
fn two_dicts_one_program() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string();
    // Another encoding: the same glyphs under other codes, so other widths and another CMap.
    let other = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding \
                 << /Type /Encoding /Differences [1 /H /a /m] >> >>"
        .to_string();
    let input = pdf_with(
        &[font.clone(), font, other],
        &[],
        "BT /F1 24 Tf 10 200 Td (Ham) Tj ET BT /F2 24 Tf 10 100 Td (burg) Tj ET \
         BT /F3 24 Tf 10 50 Td (\\001\\002\\003) Tj ET",
        "",
        "",
    );
    let (output, report) = check(&Case::new("oneprog", input), &all(Unavailable::Fail));
    assert_eq!((report.embedded.len(), report.programs), (3, 2));
    assert_eq!(report.embedded[0].program, report.embedded[1].program);
    assert_eq!(base_font(&output, 5), base_font(&output, 6));
    // What is equal is one object, what differs is its own.
    let doc = open(&output);
    let entry = |num: u32, key: &[u8]| {
        let value = doc.value(ObjId::new(num, 0)).unwrap().unwrap();
        value.dict().unwrap().get(key).unwrap().clone()
    };
    for key in [b"Widths".as_slice(), b"ToUnicode"] {
        let shared = entry(5, key);
        assert!(matches!(shared, Object::Ref(_)), "{shared:?}");
        assert_eq!(shared, entry(6, key));
        assert_ne!(shared, entry(7, key));
    }
    assert!(
        matches!(entry(7, b"Widths"), Object::Array(_)),
        "one user: direct"
    );
}

/// The `bytes` limit counts programs after the merge (T16): 30 identical dictionaries at a limit of
/// two programs — one program, not a refusal.
#[test]
fn identical_dicts_count_once() {
    let font = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial >>".to_string();
    let (_, one) = embed(
        &pdf_with(
            std::slice::from_ref(&font),
            &[],
            "BT /F1 24 Tf 10 100 Td (Ham) Tj ET",
            "",
            "",
        ),
        &all(Unavailable::Fail),
    );
    let size = one.embedded[0].bytes as u64;
    let fonts = vec![font; 30];
    let content: String = (0..30)
        .map(|i| format!("BT /F{} 9 Tf 10 {} Td (Ham) Tj ET ", i + 1, 5 + 9 * i))
        .collect();
    let input = pdf_with(&fonts, &[], &content, "", "");
    let limits = Limits {
        bytes: 2 * size,
        ..Limits::default()
    };
    let (_, report) = embed_with(&input, &all(Unavailable::Fail), &limits);
    assert_eq!((report.embedded.len(), report.programs), (30, 1));
    assert!(report.embedded.iter().all(|e| e.bytes as u64 == size));
}

#[test]
fn tag_collision_repeats_hash() {
    let (output, _) = embed(&b14(), &all(Unavailable::Fail));
    let ours = base_font(&output, 5);
    let tag = &ours[..6];
    // The same input and a font with our tag in the resources (not drawn).
    let input = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &[format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /{tag}+LiberationSans >>"
        )],
        &lines(HAMBURG),
        "",
        "/ExtGState << /G 6 0 R >>",
    );
    let (output, _) = embed(&input, &all(Unavailable::Fail));
    assert_ne!(&base_font(&output, 5)[..6], tag);
}

/// The text of object `num` of the output.
fn body(output: &[u8], num: u32) -> String {
    let all = objects(output);
    all.into_iter().find(|(n, _)| *n == num).expect("object").1
}

//
//
//
#[test]
fn symbolic_type1() {
    let font = |name: &str| format!("<< /Type /Font /Subtype /Type1 /BaseFont /{name} >>");
    let sym = pdf_with(
        &[font("Symbol"), font("ZapfDingbats")],
        &[],
        "BT /F1 24 Tf 10 185 Td (abcS\\345) Tj /F2 24 Tf 0 -60 Td (!4ln\\300) Tj ET",
        "",
        "",
    );
    let symenc = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Symbol /FirstChar 65 /LastChar 67 \
         /Widths [549 900 500] /FontDescriptor 6 0 R \
         /Encoding << /Type /Encoding /Differences [65 /beta /alpha /nosuch] >> >>",
        &[desc("Symbol", 4, " /CharSet (/alpha)")],
        &lines("(ABa) Tj"),
    );
    // The input, the fonts with the program's name, an entry of `/ToUnicode` for each.
    let cases = [
        (
            "sym",
            sym,
            vec![
                (5, "PDFESymbol-Regular", "<61> <03B1>"),
                (6, "PDFEDingbats-Regular", "<21> <2701>"),
            ],
        ),
        (
            "symenc",
            symenc,
            vec![(5, "PDFESymbol-Regular", "<42> <03B1>")],
        ),
    ];
    for (name, input, fonts) in cases {
        for whole in [false, true] {
            let order = all(Unavailable::Fail).with_whole(whole);
            let (output, report) = embed(&input, &order);
            judge(name, "(a)", Tol::Exact, &engine_diff(&input, &output));
            let doc = open(&output);
            for (at, &(num, program, entry)) in fonts.iter().enumerate() {
                assert_eq!(report.embedded[at].class, Class::Symbolic, "{name}");
                let value = doc.value(ObjId::new(num, 0)).unwrap().unwrap();
                let get = |key: &[u8]| value.dict().unwrap().get(key).cloned();
                let base = base_font(&output, num);
                let untagged = if whole { &base[..] } else { &base[7..] };
                assert_eq!(untagged, program, "{name}, whole {whole}");
                assert_eq!(get(b"Subtype").unwrap().as_name(), Some(&b"Type1"[..]));
                assert!(get(b"Encoding").is_none(), "{name}: the program's own one");
                let cmap = String::from_utf8(stream_of(&output, num, false, b"ToUnicode")).unwrap();
                assert!(cmap.contains(entry), "{name}: {cmap}");
                let id = get(b"FontDescriptor").unwrap().as_ref_id().unwrap();
                let descriptor = doc.value(id).unwrap().unwrap();
                let dict = descriptor.dict().unwrap();
                assert!(matches!(dict.get(b"FontFile"), Some(Object::Ref(_))));
                // The names of a subset; the `/CharSet` of the input beside another program is gone.
                let charset = match dict.get(b"CharSet") {
                    None if whole => continue,
                    Some(Object::Str(charset)) if !whole => charset,
                    other => panic!("{name}, whole {whole}: {other:?}"),
                };
                // `symenc`: `beta`, `alpha` and what the codes outside `/Differences` draw.
                let count = charset.iter().filter(|b| **b == b'/').count();
                assert_eq!(count + 1, report.embedded[at].glyphs, "{name}");
            }
        }
    }
}

/// `Embed::whole`. Dictionaries of one font that differ only in codes no page shows (a shorter
/// range, the width 0) share one whole program, another width of such a code makes a second one
/// with a copy at the end. Over the limit all are subsets.
#[test]
fn whole_programs_are_shared() {
    // The widths of codes 32–126 of the substitute.
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/liberation-2.1.5/");
    let file = std::fs::read(format!("{file}{SANS}")).unwrap();
    let source = table(&file, b"hmtx");
    let font = |first: u32, last: u32, width: &dyn Fn(u32) -> u32| {
        let list: Vec<String> = (first..=last).map(|c| width(c).to_string()).collect();
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial /Encoding /WinAnsiEncoding \
             /FirstChar {first} /LastChar {last} /Widths [{}] >>",
            list.join(" ")
        )
    };
    let own = |c: u32| ARIAL[c as usize - 32];
    let shown = |c: u32| {
        if b"Ham".contains(&(c as u8)) {
            own(c)
        } else {
            0
        }
    };
    let other = |c: u32| if c == 90 { 700 } else { own(c) };
    let input = pdf_with(
        &[
            font(32, 126, &own),
            font(40, 120, &own),
            font(32, 126, &shown),
            font(32, 126, &other),
        ],
        &[],
        "BT /F1 24 Tf 10 200 Td (Ham) Tj /F2 24 Tf (Ham) Tj /F3 24 Tf (Ham) Tj /F4 24 Tf (Ham) Tj ET",
        "",
        "",
    );
    let order = all(Unavailable::Fail).with_whole(true);
    let (output, report) = embed(&input, &order);
    judge("whole", "(a)", Tol::Exact, &engine_diff(&input, &output));
    assert!(report.whole);
    assert_eq!(order.whole_refused(&report, &Limits::default()), None);
    let programs: Vec<_> = report.embedded.iter().map(|e| e.program).collect();
    assert_eq!((report.programs, programs[0]), (2, programs[1]));
    assert_eq!(programs[0], programs[2]);
    // Every glyph of the file under its number and width; at the end an empty glyph for the codes
    // that draw nothing and `Z` of the width 700.
    let count = source.len() / 4;
    for (num, more) in [(5, 1), (8, 2)] {
        assert_eq!(base_font(&output, num), "LiberationSans");
        let built = program(&output, num);
        let hmtx = table(&built, b"hmtx");
        assert_eq!(hmtx.len() / 4, count + more, "{num}");
        assert!(hmtx.starts_with(source), "{num}: glyphs renumbered");
        assert_eq!(report.embedded[num as usize - 5].glyphs, count + more);
    }
    let limits = Limits {
        bytes: report.embedded[0].bytes as u64 * 3 / 2,
        ..Limits::default()
    };
    let (output, report) = embed_with(&input, &order, &limits);
    assert!(!report.whole);
    assert!(order.whole_refused(&report, &limits).is_some());
    assert_eq!(report.embedded.len(), 4);
    assert!(base_font(&output, 5).ends_with("+LiberationSans"));
}

/// The widths of codes 32–126 of Helvetica, those of Liberation Sans to 1/1000 em.
const ARIAL: [u32; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// A file of [`pdf_with`] whose objects were edited as text, with its table made anew.
fn rebuilt(text: &str) -> Vec<u8> {
    let objects: Vec<String> = text
        .split("endobj\n")
        .filter_map(|o| Some(o.split_once(" 0 obj\n")?.1.trim_end().to_string()))
        .collect();
    file(&objects)
}

/// A font dictionary written directly in the resources of a page, of a form (a stream) or of a
/// `/Pages` node is embedded as a new object, and its place becomes the reference; equal ones are
/// one object. The rest of each holder stays, and so do the objects that are no holder.
#[test]
fn direct_fonts_are_embedded() {
    const ARIAL: &str = "<< /Type /Font /Subtype /TrueType /BaseFont /Arial >>";
    const HELV: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let two = |a: &str, b: &str| format!("/Font << /F8 {a} /F9 {b} >>");
    let show = "BT /F9 24 Tf 10 100 Td (Ham) Tj /F8 24 Tf (burg) Tj ET";
    let form = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 700 200] /Resources << {} >> /Length {} >>\n\
         stream\n{show}\nendstream",
        two(ARIAL, HELV),
        show.len() + 1
    );
    let inherited = {
        let plain = pdf_with(&[], &[], show, "", "");
        let text = String::from_utf8(plain).unwrap();
        let text = text.replace("/Resources << >> >>", ">>").replace(
            "/Kids [3 0 R] /Count 1 >>",
            &format!(
                "/Kids [3 0 R] /Count 1 /Resources << {} >> >>",
                two(HELV, HELV)
            ),
        );
        rebuilt(&text)
    };
    let cases = [
        (
            "page",
            pdf_with(&[], &[], show, "", &two(ARIAL, HELV)),
            3,
            2,
        ),
        (
            "form",
            pdf_with(&[], &[form], "/X Do", "", "/XObject << /X 5 0 R >>"),
            5,
            2,
        ),
        ("pages", inherited, 2, 1),
    ];
    for (name, input, holder, count) in cases {
        let (output, report) = embed(&input, &all(Unavailable::Fail));
        let raster = engine_diff(&input, &output);
        assert!(
            raster.iter().all(|(_, _, far, _)| *far == 0),
            "{name}: {raster:?}"
        );
        assert_eq!(report.embedded.len(), 2, "{name}");
        let mut fonts: Vec<u32> = report.embedded.iter().map(num).collect();
        fonts.sort_unstable();
        fonts.dedup();
        assert_eq!(
            fonts.len(),
            count,
            "{name}: equal dictionaries are one object"
        );
        untouched(&input, &output, &[holder]);
        let after = body(&output, holder);
        for e in &report.embedded {
            assert!(
                base_font(&output, num(e)).ends_with("+LiberationSans"),
                "{name}"
            );
            let reference = format!("{:?}", Object::Ref(e.font.unwrap()));
            assert!(after.contains(&reference), "{name}: {after}");
        }
        assert!(
            !after.contains("Arial") && !after.contains("Helvetica"),
            "{name}: {after}"
        );
        let again = prepare(&open(&output), &all(Unavailable::Fail), &Limits::default()).unwrap();
        assert!(
            again.report().embedded.is_empty(),
            "{name}: all fonts are embedded"
        );
    }
}

/// A descriptor that a direct font and an indirect one share is copied for both: the page, one of
/// its owners, is no target.
#[test]
fn a_descriptor_shared_with_a_direct_font_is_copied() {
    let font = |name: &str| {
        format!("<< /Type /Font /Subtype /TrueType /BaseFont /{name} /FontDescriptor 6 0 R >>")
    };
    let input = pdf_with(
        &[font("Arial")],
        &[desc("Arial", 32, "")],
        "BT /F1 24 Tf 10 100 Td (Ham) Tj /F9 24 Tf (burg) Tj ET",
        "",
        "",
    );
    let text = String::from_utf8(input).unwrap();
    let text = text.replace(
        "/F1 5 0 R",
        &format!("/F1 5 0 R /F9 {}", font("Arial-Bold")),
    );
    let input = rebuilt(&text);
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 2);
    untouched(&input, &output, &[3, 5]);
}

#[test]
fn never_acroform_hidden() {
    let (_, report) = embed(&b14(), &gs_mode());
    assert!(report.embedded.is_empty() && report.kept[0].reason == Reason::Never);
    let acro = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &[],
        &lines(HAMBURG),
        "/AcroForm << /Fields [] /DR << /Font << /Helv 5 0 R >> >> >> ",
        "",
    );
    let (_, report) = embed(&acro, &all(Unavailable::Fail));
    assert!(report.embedded[0].acroform);
    // A direct dictionary that `/DR` and the page hold through one resource dictionary.
    let acro = pdf_with(
        &[],
        &["<< /H << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".to_string()],
        "BT /H 24 Tf 10 100 Td (Ham) Tj ET",
        "/AcroForm << /Fields [] /DR << /Font 5 0 R >> >> ",
        "/Font 5 0 R",
    );
    let (_, report) = embed(&acro, &all(Unavailable::Fail));
    assert!(report.embedded[0].acroform);
    let hidden = pdf_with(
        &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string()],
        &["<< /Type /OCG /Name (L) >>".to_string()],
        "/OC /L BDC BT /F1 24 Tf 10 100 Td (Ham) Tj ET EMC",
        "/OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> ",
        "/Properties << /L 6 0 R >>",
    );
    let (_, report) = embed(&hidden, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1);
}

#[test]
fn unreachable_encoding_counted() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding 6 0 R >>",
        &[
            "<< /Type /Encoding /Differences 7 0 R >>".to_string(),
            "[65 /B]".to_string(),
        ],
        &lines(HAMBURG),
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.unreachable, 2);
    untouched(&input, &output, &[5]);
}

/// Eight fonts (four have their own `/Differences`).
fn eight() -> Vec<u8> {
    let fonts: Vec<String> = (0..8)
        .map(|i| match i % 4 {
            0 => "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            1 => format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman \
                 /Encoding << /Differences [65 /{}] >> >>",
                ["B", "C"][i / 4]
            ),
            2 => "<< /Type /Font /Subtype /TrueType /BaseFont /Arial,Bold >>".to_string(),
            _ => format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Courier \
                 /Encoding << /Differences [66 /{}] >> >>",
                ["X", "Y"][i / 4]
            ),
        })
        .collect();
    let content: String = (0..8)
        .map(|i| format!("BT /F{} 12 Tf 10 {} Td (ABC) Tj ET ", i + 1, 20 + 30 * i))
        .collect();
    pdf_with(&fonts, &[], &content, "", "")
}

#[test]
fn determinism_two_processes() {
    if let Some(path) = std::env::var_os("S158_DETERMINISM_OUT") {
        let (output, _) = embed(&eight(), &all(Unavailable::Fail));
        std::fs::write(path, output).expect("write");
        return;
    }
    let dir = temp_dir("determinism");
    let mut outs = Vec::new();
    for k in 0..2 {
        let path = dir.join(format!("out{k}.pdf"));
        let status = std::process::Command::new(std::env::current_exe().expect("test"))
            .args(["--exact", "determinism_two_processes", "--nocapture"])
            .env("S158_DETERMINISM_OUT", &path)
            .status()
            .expect("process");
        assert!(status.success());
        outs.push(std::fs::read(&path).expect("output"));
    }
    assert_eq!(outs[0], outs[1]);
    let (_, report) = embed(&eight(), &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 8);
}

/// An empty `PDFE_VERAPDF` — no veraPDF: (e) is skipped with a line, no panic. The variable is
/// set for the test's child process.
#[test]
fn empty_verapdf_skips() {
    if std::env::var_os("S158_VERA_CHILD").is_some() {
        assert!(verapdf("empty_verapdf_skips", b"%PDF-1.7\n").is_none());
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().expect("test"))
        .args(["--exact", "empty_verapdf_skips", "--nocapture"])
        .env("PDFE_VERAPDF", "")
        .env("S158_VERA_CHILD", "1")
        .output()
        .expect("process");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("empty_verapdf_skips: пропуск — нет PDFE_VERAPDF"),
        "{err}"
    );
}

/// The font dictionary is a stream (the render reads a stream's dictionary): editing the dictionary
/// is impossible — a `transform.embed_pdf` refusal, the document as before, not a program without a
/// dictionary.
#[test]
fn stream_font_is_error() {
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Length 0 >>\nstream\n\nendstream",
        &[],
        &lines(HAMBURG),
    );
    let mut doc = open(&input);
    let error = run(&mut doc, &all(Unavailable::Keep), &Limits::default()).unwrap_err();
    assert_eq!(error.code, ifpdf_font::embed::PDF);
    assert_eq!(error.fonts, vec![ObjId::new(5, 0)]);
    assert_eq!(save(&doc), save(&open(&input)), "the document unchanged");
}

#[test]
fn bombs() {
    // A dictionary without /BaseFont — a substitution by flags or a refusal, no panic.
    let input = pdf("<< /Type /Font /Subtype /Type1 >>", &[], &lines(HAMBURG));
    let mut doc = open(&input);
    let _ = run(&mut doc, &all(Unavailable::Keep), &Limits::default());
    // FirstChar 0, LastChar 2^31.
    let input = pdf(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 0 /LastChar 2147483648 \
         /Widths [500] >>",
        &[],
        &lines(HAMBURG),
    );
    let mut doc = open(&input);
    let _ = run(&mut doc, &all(Unavailable::Keep), &Limits::default());
    // 10 000 dictionaries with different /Differences — the byte limit of new programs.
    let names = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"];
    let fonts: Vec<String> = (0..10_000)
        .map(|i| {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
                 /Encoding << /Differences [65 /{} /{} /{} /{}] >> >>",
                names[i % 10],
                names[i / 10 % 10],
                names[i / 100 % 10],
                names[i / 1000]
            )
        })
        .collect();
    let content: String = (0..10_000)
        .map(|i| format!("BT /F{} 6 Tf 10 {} Td (ABCD) Tj ET ", i + 1, i % 250))
        .collect();
    let input = pdf_with(&fonts, &[], &content, "", "");
    let mut doc = open(&input);
    let limits = Limits {
        bytes: 1 << 20,
        ..Limits::default()
    };
    let error = run(&mut doc, &all(Unavailable::Keep), &limits).unwrap_err();
    assert_eq!(error.code, ifpdf_font::embed::LIMIT);
    let unique: BTreeSet<&str> = fonts.iter().map(String::as_str).collect();
    assert_eq!(unique.len(), 10_000);
    // One font on 10 000 pages: one program, the time is linear (no more than 30 × the time of 1
    // 000 pages: a quadratic growth would give 100 ×). The times are the least of five
    // wall-clock samples each, the sizes taking turns; this crate has no thread CPU clock
    // (`ifpdf-cos` `tests/cpu_time` needs `libc` or `windows-sys`).
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let inputs = [1_000, 10_000].map(|n| pages(n, font, "BT /F1 24 Tf 10 100 Td (Ham) Tj ET"));
    let mut took = [f64::INFINITY; 2];
    for _ in 0..5 {
        for (best, input) in took.iter_mut().zip(&inputs) {
            let mut doc = open(input);
            let start = std::time::Instant::now();
            let report = run(&mut doc, &all(Unavailable::Fail), &Limits::default()).expect("run");
            *best = best.min(start.elapsed().as_secs_f64());
            assert_eq!((report.embedded.len(), report.programs), (1, 1));
        }
    }
    println!(
        "one font: 1 000 pages {:.4} s, 10 000 pages {:.4} s",
        took[0], took[1]
    );
    assert!(took[1] <= 30.0 * took[0] + 0.5, "time {took:?}");
}

/// The written descriptor has exactly one font program, the embedded one, and it decodes to a
/// font with the glyph of a shown code. Catches a descriptor left with the undecodable stream
/// beside or instead of the new one.
///
///
#[test]
fn undecodable_program_is_replaced_by_the_embedded_one() {
    let data = "not a font program ".repeat(20);
    let input = pdf(
        "<< /Type /Font /Subtype /TrueType /BaseFont /BCDEEE+Unknown-Regular \
         /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R >>",
        &[
            desc("BCDEEE+Unknown-Regular", 32, " /FontFile2 7 0 R"),
            format!(
                "<< /Filter /XXXDecode /Length {0} /Length1 {0} >>stream\n{data}\nendstream",
                data.len()
            ),
        ],
        &lines(HAMBURG),
    );
    let (output, report) = embed(&input, &all(Unavailable::Fail));
    assert_eq!(report.embedded.len(), 1);
    let doc = open(&output);
    let fd = doc
        .value(ObjId::new(6, 0))
        .expect("descriptor")
        .expect("the descriptor exists");
    let fd = fd.dict().expect("dictionary");
    let programs: Vec<_> = [&b"FontFile"[..], b"FontFile2", b"FontFile3"]
        .into_iter()
        .filter_map(|key| fd.get(key))
        .collect();
    assert_eq!(programs.len(), 1, "{programs:?}");
    assert_ne!(
        programs.first().and_then(|o| o.as_ref_id()),
        Some(ObjId::new(7, 0))
    );
    // The embedded font is symbolic: the code `H` of the page is at U+F048 of its (3,0) table.
    assert!(gid_of(&program(&output, 5), 0xF000 + u16::from(b'H')) > 0);
}
