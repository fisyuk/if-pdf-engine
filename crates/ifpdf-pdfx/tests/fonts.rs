//! Font rules of P5 (design "P5", "Checks"): 15930-7 §6.5.1–6.5.4 on the fonts of printing text.
//! Pairs — Principle (a): rules with an `error` in the mutation minus those of the base = E_r.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Level, Report};
use ifpdf_pdfx::X4;

mod common;
#[path = "../../ifpdf-font/tests/common/fd_matrix.rs"]
mod fd_matrix;
use common::{Base, PAINTED, VeraCase, hex_stream, paint, painted, stream, swap, verapdf_agrees};

const EMBEDDED: &str = "pdfx.font.embedded";
const NOTDEF: &str = "pdfx.font.notdef";
const WIDTHS: &str = "pdfx.font.widths";
const TRUETYPE_ENCODING: &str = "pdfx.font.truetype_encoding";
const FONTS: [&str; 4] = [EMBEDDED, NOTDEF, WIDTHS, TRUETYPE_ENCODING];

fn errors(report: &Report) -> BTreeSet<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.level == Level::Error)
        .map(|f| f.rule)
        .collect()
}

/// Pair: E_r = rules with an `error` in the mutation minus those of the base.
#[track_caller]
fn pair(base: &Base, expected: &[&str], mutate: impl Fn(&mut Base)) {
    let before = base.report(Some(&X4));
    let mut mutated = base.clone();
    mutate(&mut mutated);
    let after = mutated.report(Some(&X4));
    let diff: BTreeSet<&str> = errors(&after)
        .difference(&errors(&before))
        .copied()
        .collect();
    assert_eq!(
        diff,
        expected.iter().copied().collect(),
        "{:#?}\n{:#?}",
        after.findings,
        after.unchecked
    );
}

/// The font rules give nothing: no finding, no `unchecked`.
#[track_caller]
fn clean(base: &Base) {
    let report = base.report(Some(&X4));
    for rule in FONTS {
        assert!(
            report.findings.iter().all(|f| f.rule != rule)
                && report.unchecked.iter().all(|u| u.rule != rule),
            "{rule}: {:#?}\n{:#?}",
            report.findings,
            report.unchecked
        );
    }
}

/// A [`painted`] base with the font `font` (object 15, then `more` objects from 16) as
/// `/F0` and `text` shown after the painted content.
fn with_font(font: &str, more: &[String], text: &str) -> Base {
    let mut b = painted();
    swap(
        &mut b.page,
        "/ExtGState",
        "/Font << /F0 15 0 R >> /ExtGState",
    );
    b.extra.push(font.to_string());
    b.extra.extend(more.iter().cloned());
    paint(&mut b, &format!("{PAINTED} BT /F0 12 Tf {text} ET"));
    b
}

/// A non-embedded Type 1 font shown with `text`.
fn type1(text: &str) -> Base {
    with_font(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        &[],
        text,
    )
}

#[test]
fn embedding() {
    let base = painted();
    // Shown in rendering mode 0: not embedded. Only in mode 3: exempt in X-4 (6.5.1).
    pair(&base, &[EMBEDDED], |m| *m = type1("(A) Tj"));
    pair(&base, &[], |m| *m = type1("3 Tr (A) Tj"));
    pair(&base, &[EMBEDDED], |m| {
        *m = type1("3 Tr (A) Tj 0 Tr (A) Tj")
    });
    // Under a hidden optional content group: fonts of all optional content (§6.24).
    pair(&base, &[EMBEDDED], |m| {
        *m = type1("/OC /L0 BDC (A) Tj EMC");
        swap(
            &mut m.catalog,
            "/Type /Catalog",
            "/Type /Catalog /OCProperties << /OCGs [16 0 R] /D << /Name (D) /OFF [16 0 R] >> >>",
        );
        swap(
            &mut m.page,
            "/ExtGState",
            "/Properties << /L0 16 0 R >> /ExtGState",
        );
        m.extra.push("<< /Type /OCG /Name (Hidden) >>".to_string());
    });
    // Type 3 is embedded by definition.
    clean(&type3("500 0 d0 0 0 1 1 re f"));
}

/// A Type 3 font whose glyph `A` (code 65, `/Widths [500]`) is the procedure `glyph`.
fn type3(glyph: &str) -> Base {
    with_font(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
         /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 16 0 R >> \
         /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 \
         /Widths [500] /Resources << >> >>",
        &[stream("", glyph)],
        "(A) Tj",
    )
}

#[test]
fn type3_widths() {
    // `/Widths` against the `wx` of `d0` (T8): 1 apart agrees, 3 apart does not.
    let base = type3("500 0 d0 0 0 1 1 re f");
    clean(&base);
    pair(&base, &[], |m| *m = type3("501 0 d0 0 0 1 1 re f"));
    pair(&base, &[WIDTHS], |m| *m = type3("503 0 d0 0 0 1 1 re f"));
}

/// A Type 3 font as [`type3`], with `/FontMatrix [scale 0 0 scale 0 0]` and `/Widths [width]`.
fn type3_scaled(scale: f64, width: f64, glyph: &str) -> Base {
    with_font(
        &format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 100 100] \
             /FontMatrix [{scale} 0 0 {scale} 0 0] /CharProcs << /a 16 0 R >> \
             /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 \
             /Widths [{width}] /Resources << >> >>"
        ),
        &[stream("", glyph)],
        "(A) Tj",
    )
}

#[test]
fn type3_widths_in_em() {
    // With `/FontMatrix [0.01 …]` a glyph-space unit is 10/1000 em, so `/Widths [50]` against
    // `wx` 50.2 is 2/1000 em apart (an error), 50.05 is 0.5.
    let base = type3_scaled(0.01, 50.0, "50 0 d0 0 0 1 1 re f");
    clean(&base);
    pair(&base, &[], |m| {
        *m = type3_scaled(0.01, 50.0, "50.05 0 d0 0 0 1 1 re f")
    });
    pair(&base, &[WIDTHS], |m| {
        *m = type3_scaled(0.01, 50.0, "50.2 0 d0 0 0 1 1 re f")
    });
}

/// A font program of the `ifpdf-font` test fixtures (Liberation Sans derivatives, SIL OFL,
/// `ifpdf-font/tests/fixtures/README.md`).
fn font_fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/../ifpdf-font/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// The bare CFF `type1c-2048.cff` (name-keyed) embedded as `FontFile3 /Type1C` in a Type 1
/// font with `encoding`, showing `A`.
fn type1c(encoding: &str) -> Base {
    with_font(
        &format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /PdfeTest {encoding} \
             /FontDescriptor 16 0 R >>"
        ),
        &[
            "<< /Type /FontDescriptor /FontName /PdfeTest /Flags 32 \
             /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
             /CapHeight 700 /StemV 80 /FontFile3 17 0 R >>"
                .to_string(),
            hex_stream("/Subtype /Type1C", &font_fixture("type1c-2048.cff")),
        ],
        "(A) Tj",
    )
}

#[test]
fn name_keyed_notdef() {
    // Design "P5" pair "a code outside a Type 1 encoding → notdef": a name-keyed program
    // selects `.notdef` by the glyph name; `/Differences` names a glyph the program lacks.
    //
    let base = type1c("/Encoding /WinAnsiEncoding");
    pair(&base, &[NOTDEF], |m| {
        *m = type1c("/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /zzzz] >>")
    });
}

/// `A` of Liberation Sans as the CID-keyed CFF `cid-fdarray.cff` (no `FontMatrix` in the Top
/// DICT, FDArray of two dicts; CID = GID of Liberation Sans) in a Type0 font, `/W` `width`; with
/// `fd` that `FontMatrix` scale in both Font DICTs.
fn cid_cff(width: f64, fd: Option<f64>) -> Base {
    let mut program = font_fixture("cid-fdarray.cff");
    if let Some(k) = fd {
        program = fd_matrix::with_matrices(&program, None, [k; 2]);
    }
    let cid = glyph_of(&liberation(), 0x41);
    with_font(
        "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTestCid /Encoding /Identity-H \
         /DescendantFonts [16 0 R] >>",
        &[
            format!(
                "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /PdfeTestCid \
                 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                 /FontDescriptor 17 0 R /DW 1000 /W [{cid} [{width}]] >>"
            ),
            "<< /Type /FontDescriptor /FontName /PdfeTestCid /Flags 4 \
             /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
             /CapHeight 700 /StemV 80 /FontFile3 18 0 R >>"
                .to_string(),
            hex_stream("/Subtype /CIDFontType0C", &program),
        ],
        &format!("<{cid:04X}> Tj"),
    )
}

/// The widths of a CID-keyed CFF are judged as any other, with a `FontMatrix` in the Font DICTs
/// alone too: 2/1000 em apart is an error, the true `/W` leaves nothing.
#[test]
fn cid_cff_widths_are_judged() {
    for (more, fd, found) in [(2.0, None, true), (0.0, Some(0.001), false)] {
        let report = cid_cff(width_a() + more, fd).report(Some(&X4));
        assert!(
            errors(&report).contains(WIDTHS) == found
                && report.unchecked.iter().all(|u| u.rule != WIDTHS),
            "{more} {fd:?}: {:#?}\n{:#?}",
            report.findings,
            report.unchecked
        );
    }
}

/// Liberation Sans Regular (SIL OFL, `ifpdf-font/fonts`).
fn liberation() -> Vec<u8> {
    let path = format!(
        "{}/../ifpdf-font/fonts/liberation-2.1.5/LiberationSans-Regular.ttf",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

fn be16(data: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([data[at], data[at + 1]]))
}

/// Table `tag` of an sfnt (OpenType spec, table directory).
fn table<'d>(font: &'d [u8], tag: &[u8; 4]) -> &'d [u8] {
    let count = be16(font, 4);
    (0..count)
        .find_map(|i| {
            let entry = &font[12 + 16 * i..28 + 16 * i];
            let word = |at: usize| {
                u32::from_be_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]])
                    as usize
            };
            (&entry[..4] == tag).then(|| &font[word(8)..word(8) + word(12)])
        })
        .unwrap()
}

/// Glyph of `unicode` by the (3, 1) format 4 `cmap` subtable (OpenType spec, `cmap`).
fn glyph_of(font: &[u8], unicode: usize) -> usize {
    let cmap = table(font, b"cmap");
    let sub = (0..be16(cmap, 2))
        .find_map(|i| {
            let rec = &cmap[4 + 8 * i..];
            (be16(rec, 0) == 3 && be16(rec, 2) == 1)
                .then(|| u32::from_be_bytes([rec[4], rec[5], rec[6], rec[7]]) as usize)
        })
        .unwrap();
    let sub = &cmap[sub..];
    assert_eq!(be16(sub, 0), 4);
    let segs = be16(sub, 6) / 2;
    let (ends, starts) = (14, 16 + 2 * segs);
    let (deltas, ranges) = (starts + 2 * segs, starts + 4 * segs);
    let seg = (0..segs)
        .find(|&s| be16(sub, ends + 2 * s) >= unicode)
        .unwrap();
    assert!(be16(sub, starts + 2 * seg) <= unicode);
    assert_eq!(be16(sub, ranges + 2 * seg), 0, "idRangeOffset");
    (unicode + be16(sub, deltas + 2 * seg)) % 0x10000
}

/// Advance of `glyph` in 1/1000 em (`hhea`, `hmtx`, `head` `unitsPerEm`).
fn advance(font: &[u8], glyph: usize) -> f64 {
    let metrics = be16(table(font, b"hhea"), 34);
    let hmtx = table(font, b"hmtx");
    let units = be16(hmtx, 4 * glyph.min(metrics - 1));
    units as f64 * 1000.0 / be16(table(font, b"head"), 18) as f64
}

/// Liberation Sans embedded as a nonsymbolic TrueType (`/Flags` `flags`), `/Encoding`
/// `encoding` (empty: none), `A` with `/Widths [width]`, `text` shown.
fn truetype(flags: u32, encoding: &str, width: f64, text: &str) -> Base {
    with_font(
        &format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /LiberationSans {encoding} \
             /FirstChar 65 /LastChar 65 /Widths [{width}] /FontDescriptor 16 0 R >>"
        ),
        &[
            format!(
                "<< /Type /FontDescriptor /FontName /LiberationSans /Flags {flags} \
                 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                 /CapHeight 700 /StemV 80 /FontFile2 17 0 R >>"
            ),
            hex_stream("", &liberation()),
        ],
        text,
    )
}

#[test]
fn truetype_rules() {
    let font = liberation();
    let width = advance(&font, glyph_of(&font, 0x41));
    let win = "/Encoding /WinAnsiEncoding";
    let base = truetype(32, win, width, "(A) Tj");
    clean(&base);
    // Widths (T8): 1/1000 em apart agrees, 2 apart does not.
    pair(&base, &[], |m| {
        *m = truetype(32, win, width + 1.0, "(A) Tj")
    });
    pair(&base, &[WIDTHS], |m| {
        *m = truetype(32, win, width + 2.0, "(A) Tj")
    });
    // Shown only in mode 3 the font is not used for rendering (§6.5.3, §6.5.1; ISO 32000-1
    // §9.3.6): widths unchecked. Mode 7 clips, so it renders.
    pair(&base, &[], |m| {
        *m = truetype(32, win, width + 2.0, "3 Tr (A) Tj")
    });
    pair(&base, &[WIDTHS], |m| {
        *m = truetype(32, win, width + 2.0, "7 Tr (A) Tj")
    });
    // A code whose glyph name the program lacks gives `.notdef` (GID 0); the
    // `/Differences` are in both, so only `notdef` differs.
    let missing = "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [1 /zzz] >>";
    let named = truetype(32, missing, width, "(A) Tj");
    pair(&named, &[NOTDEF], |m| {
        *m = truetype(32, missing, width, "<4101> Tj")
    });
    // 6.5.4: `/Differences` in a nonsymbolic font; a symbolic font with an `/Encoding`;
    // a symbolic font whose program has more than one `cmap` subtable.
    let differences = "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [200 /B] >>";
    pair(&base, &[TRUETYPE_ENCODING], |m| {
        *m = truetype(32, differences, width, "(A) Tj")
    });
    pair(&base, &[TRUETYPE_ENCODING], |m| {
        *m = truetype(4, win, width, "(A) Tj")
    });
    assert!(be16(table(&font, b"cmap"), 2) > 1);
    pair(&base, &[TRUETYPE_ENCODING], |m| {
        *m = truetype(4, "", width, "(A) Tj")
    });
}

/// Entry offset of table `tag` in the sfnt table directory (OpenType spec).
fn entry(font: &[u8], tag: &[u8; 4]) -> usize {
    (0..be16(font, 4))
        .map(|i| 12 + 16 * i)
        .find(|&at| &font[at..at + 4] == tag)
        .unwrap()
}

#[test]
fn symbolic_cmap_count() {
    // 6.5.4: a symbolic TrueType font has exactly one `cmap` subtable. A program with the
    // `cmap` header cut to one subtable passes; a program whose `cmap` table is gone (its
    // directory tag renamed) has none.
    let font = liberation();
    let width = advance(&font, glyph_of(&font, 0x41));
    let with_program = |program: &[u8]| {
        let mut b = truetype(4, "", width, "(A) Tj");
        b.extra[7] = hex_stream("", program);
        errors(&b.report(Some(&X4)))
    };
    let mut one = font.clone();
    let cmap = entry(&font, b"cmap");
    let offset = u32::from_be_bytes(font[cmap + 8..cmap + 12].try_into().unwrap()) as usize;
    one[offset + 2..offset + 4].copy_from_slice(&1u16.to_be_bytes());
    assert!(!with_program(&one).contains(TRUETYPE_ENCODING));
    let mut none = font.clone();
    none[cmap..cmap + 4].copy_from_slice(b"xmap");
    assert!(with_program(&none).contains(TRUETYPE_ENCODING));
}

/// Width of `A` of Liberation Sans in 1/1000 em, from the program.
fn width_a() -> f64 {
    let font = liberation();
    advance(&font, glyph_of(&font, 0x41))
}

/// Principle (d): 6.5.2 ↔ PDF/A-2b 6.2.11.8-1 (section 8 "partial"): a nonsymbolic TrueType font
/// whose `/Differences` name code 1 `.notdef`, showing code 1. A name the program lacks, or a code
/// a symbolic font's `cmap` does not map, also selects GID 0 (`.notdef`) for us, while veraPDF
/// 1.30.4 passes 6.2.11.8-1 there (measured), so the pair keeps the case both agree on.
///
const VERA_NOTDEF: [VeraCase; 1] = [VeraCase {
    name: "notdef",
    rule: NOTDEF,
    tests: &[("6.2.11.8", "1")],
    mutate: |m| {
        *m = truetype(
            32,
            "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [1 /.notdef] >>",
            width_a(),
            "<4101> Tj",
        )
    },
}];

/// Principle (d): 6.5.3 ↔ PDF/A-2b 6.2.11.5-1 (section 8 "partial"): Δ = 2, not in `3 Tr`; the
/// `/Widths` value is the program width itself (fractional), so T8's rounding of an integer width
/// does not apply although `unitsPerEm` is 2048.
const VERA_WIDTHS: [VeraCase; 1] = [VeraCase {
    name: "widths",
    rule: WIDTHS,
    tests: &[("6.2.11.5", "1")],
    mutate: |m| *m = truetype(32, "/Encoding /WinAnsiEncoding", width_a() + 2.0, "(A) Tj"),
}];

#[test]
fn verapdf_agrees_on_p5_pairs() {
    let widths = truetype(32, "/Encoding /WinAnsiEncoding", width_a(), "(A) Tj");
    verapdf_agrees("p5-widths", &widths, &VERA_WIDTHS);
    let notdef = truetype(
        32,
        "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [1 /.notdef] >>",
        width_a(),
        "(A) Tj",
    );
    verapdf_agrees("p5-notdef", &notdef, &VERA_NOTDEF);
}
