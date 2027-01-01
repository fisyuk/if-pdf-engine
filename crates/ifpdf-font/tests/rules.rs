//! Rules without gs through the `ifpdf-font` API: the §12 glyph choice (lines 128–152), the
//! program and the map (R5), widths from the program (§13), the §6.2 threshold on a real glyph
//! (e3 lines).

mod common;

use std::sync::Arc;

use common::fd_matrix::{with_fd_matrices, with_matrices};
use common::{
    Embed, FontSpec, cid_descendant, double_run_length, first_font, fixture, liberation, open,
    page_fonts, pdf, pdf_fonts, pdf_with, post3, shared_program, type0_with,
};
use ifpdf_content::{Feature, Flow, Interpreter, Options, Paint, Sink, Substitute};
use ifpdf_font::{
    Fonts, Format, GLYPHS_RAISED, GlyphImage, Library, Limits, PRIVATE_MATRIX, Pick, Refusal, Seg,
    Spent,
};

/// What the code should give.
#[derive(Clone, Copy, Debug)]
enum Want {
    /// The glyph of a Unicode character in `pdfetest-sans.ttf` (the TrueType derivatives have the
    /// same GIDs).
    Char(char),
    /// The glyph with this name.
    Name(&'static str),
    /// Glyph 0, drawn (`.notdef`).
    Notdef,
    /// Nothing is drawn.
    Empty,
}

fn tt(file: &str, flags: u32, base: &str, encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /{base} {encoding}"),
        flags,
        Some(Embed::new("FontFile2", "", fixture(file))),
    )
}

fn t1(flags: u32, base: &str, encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /{base} {encoding}"),
        flags,
        Some(Embed::new("FontFile", "", fixture("t1.pfb"))),
    )
}

/// Type 1 `t1-dagger.pfb`: the glyphs `A` and `dagger`, the built-in encoding 0x41 → A, 0xB2 →
/// dagger.
fn t1_dagger(encoding: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /PdfeTestT1Dagger {encoding}"),
        32,
        Some(Embed::new("FontFile", "", fixture("t1-dagger.pfb"))),
    )
}

fn diff(d: &str) -> String {
    format!("/Encoding <</Type /Encoding /Differences [{d}]>>")
}

const WIN: &str = "/Encoding /WinAnsiEncoding";

fn expert(differences: &str) -> String {
    format!("/Encoding <</Type /Encoding /BaseEncoding /MacExpertEncoding{differences}>>")
}

const MAC: &str = "/Encoding <</Type /Encoding /BaseEncoding /MacRomanEncoding>>";

fn check(case: u32, spec: FontSpec, code: u8, want: Want) {
    let bytes = pdf(
        &spec,
        &format!("BT /F1 40 Tf 10 15 Td <{code:02x}> Tj ET"),
        200,
        100,
    );
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let pick = fonts
        .pick_glyph(&font, u32::from(code))
        .unwrap_or_else(|e| panic!("{case}: {e}"));
    match want {
        Want::Char(c) => {
            let base = pdfe_freetype_gid(c);
            assert_eq!((pick.gid, pick.draw), (base, true), "{case}: expected {c}");
        }
        Want::Name(n) => {
            assert!(pick.draw, "{case}");
            assert_eq!(
                fonts.glyph_name(&font, pick.gid).as_deref(),
                Some(n),
                "{case}"
            );
        }
        Want::Notdef => assert_eq!((pick.gid, pick.draw), (0, true), "{case}"),
        Want::Empty => assert!(!pick.draw, "{case}: expected empty, {pick:?}"),
    }
}

/// The GID of a character in `pdfetest-sans.ttf` through the §12 choice by (3,1) with flag 32
/// without `/Encoding`: another path to the same glyph — `uniXXXX` through AGL.
fn pdfe_freetype_gid(c: char) -> u32 {
    let spec = tt(
        "pdfetest-sans.ttf",
        32,
        "PdfeTestSans",
        &diff(&format!("1 /uni{:04X}", c as u32)),
    );
    let bytes = pdf(&spec, "BT /F1 40 Tf 10 15 Td <01> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let pick = fonts.pick_glyph(&font, 1).unwrap();
    assert!(pick.gid != 0, "{c} in the subset");
    pick.gid
}

#[test]
fn truetype_selection() {
    let ls = "pdfetest-sans.ttf";
    let cases: Vec<(u32, FontSpec, u8, Want)> = vec![
        (128, tt(ls, 32, "PdfeTestSans", WIN), 0x41, Want::Char('A')),
        (
            129,
            tt(ls, 32, "PdfeTestSans", &diff("65 /uni0416")),
            0x41,
            Want::Char('Ж'),
        ),
        (
            130,
            tt(ls, 32, "PdfeTestSans", &diff("65 /afii10023")),
            0x41,
            Want::Char('Ё'),
        ),
        (
            131,
            tt(ls, 32, "PdfeTestSans", &diff("68 /foobar")),
            0x44,
            Want::Char('D'),
        ),
        (
            132,
            tt(ls, 32, "PdfeTestSans", &diff("65 /foobar")),
            0x41,
            Want::Char('A'),
        ),
        (
            133,
            tt("libpost.ttf", 32, "PdfeTestSans", &diff("66 /myglyph")),
            0x42,
            Want::Char('A'),
        ),
        (134, tt(ls, 32, "PdfeTestSans", WIN), 0x80, Want::Char('€')),
        (135, tt(ls, 32, "PdfeTestSans", ""), 0x80, Want::Char('€')),
        (
            136,
            tt(ls, 32, "PdfeTestSans", "/Encoding /MacRomanEncoding"),
            0xDB,
            Want::Char('¤'),
        ),
        (
            137,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x41,
            Want::Char('A'),
        ),
        (
            138,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x42,
            Want::Char('Z'),
        ),
        (
            139,
            tt("lib30.ttf", 4, "PdfeTestSans", WIN),
            0x41,
            Want::Char('A'),
        ),
        (
            140,
            tt("lib30.ttf", 32, "PdfeTestSans", WIN),
            0x41,
            Want::Empty,
        ),
        (
            141,
            tt("lib30.ttf", 32, "PdfeTestSans", WIN),
            0x42,
            Want::Char('Z'),
        ),
        (
            142,
            tt("lib31.ttf", 4, "PdfeTestSans", &diff("65 /B")),
            0x41,
            Want::Char('A'),
        ),
        (
            143,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0x41,
            Want::Char('A'),
        ),
        (
            144,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0x80,
            Want::Notdef,
        ),
        (
            145,
            tt("lib31.ttf", 4, "PdfeTestSans", ""),
            0xC0,
            Want::Char('À'),
        ),
        (
            146,
            tt("lib10.ttf", 4, "PdfeTestSans", ""),
            0xDB,
            Want::Char('€'),
        ),
        (
            147,
            tt("lib10.ttf", 32, "PdfeTestSans", WIN),
            0x80,
            Want::Char('€'),
        ),
        (
            148,
            tt(ls, 36, "PdfeTestSans", &diff("65 /B")),
            0x41,
            Want::Char('B'),
        ),
        (
            149,
            tt("lib31.ttf", 4, "Symbol", &diff("65 /B")),
            0x41,
            Want::Char('A'),
        ),
        // 150, 151 — by ISO 32000-1 §9.6.6.4: the Nonsymbolic flag — the name table, the
        // `/BaseFont` name does not count (gs — A); `.notdef` from `post` is drawn (gs — empty).
        //
        (
            150,
            tt(ls, 32, "Symbol", &diff("65 /B")),
            0x41,
            Want::Char('B'),
        ),
        (
            151,
            tt(ls, 32, "PdfeTestSans", &diff("65 /.notdef")),
            0x41,
            Want::Notdef,
        ),
        // 151 without glyph names (`post` 3.0): `.notdef` is not found in `post` — the gs rule, the
        // code itself through the cmap (measurement `K-notdef-post3`: gs — 'A').
        //
        (
            151,
            FontSpec::simple(
                &format!(
                    "/Subtype /TrueType /BaseFont /PdfeTestSans {}",
                    diff("65 /.notdef")
                ),
                32,
                Some(Embed::new("FontFile2", "", post3(&fixture(ls)))),
            ),
            0x41,
            Want::Char('A'),
        ),
        (
            152,
            tt("lib30.ttf", 4, "PdfeTestSans", ""),
            0x7F,
            Want::Notdef,
        ),
        // §9.6.6.4: an empty place of MacExpert (0xA8) — from StandardEncoding, `currency` (gs —
        // empty, measurement `K-fill-expert-a8`). A broken `/Differences` is input outside the
        // standard, without filling: a base without `/Differences`, the empty place — the code
        // itself through cmap (3,1), '¨'. gs rejects the font here and substitutes its own —
        // queue.
        //
        (
            153,
            tt(ls, 32, "PdfeTestSans", &expert("")),
            0xA8,
            Want::Char('¤'),
        ),
        (
            154,
            tt(ls, 32, "PdfeTestSans", &expert(" /Differences [1 (x)]")),
            0xA8,
            Want::Char('¨'),
        ),
    ];
    for (case, spec, code, want) in cases {
        check(case, spec, code, want);
    }
}

#[test]
fn type1_selection() {
    let cases: Vec<(u32, FontSpec, u8, Want)> = vec![
        (195, t1(32, "PdfeTestT1", ""), 0x41, Want::Name("B")),
        (196, t1(32, "PdfeTestT1", WIN), 0x41, Want::Name("A")),
        // 197, 200, 203, 204, 206 — by ISO 32000-1: a dictionary without `/BaseEncoding` for an
        // embedded font — differences from the built-in one (Table 114; gs — StandardEncoding:
        // 197 — B, 206 — A); an encoding name also acts for Symbol (Table 111; gs — the built-in
        // one, B); a name not in the program — `.notdef` (§9.6.6.2; gs — `uni00c0`).
        //
        (
            197,
            t1(32, "PdfeTestT1", &diff("65 /H")),
            0x42,
            Want::Name("C"),
        ),
        (
            198,
            t1(4, "PdfeTestT1", &diff("65 /H")),
            0x42,
            Want::Name("C"),
        ),
        (
            199,
            t1(4, "PdfeTestT1", &diff("65 /H")),
            0x41,
            Want::Name("H"),
        ),
        (200, t1(32, "Symbol", WIN), 0x41, Want::Name("A")),
        (
            201,
            t1(32, "PdfeTestT1", &diff("65 /Q")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            202,
            t1(32, "PdfeTestT1", &diff("65 /afii10024")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            203,
            t1(32, "PdfeTestT1", &diff("65 /uni00C0")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            204,
            t1(32, "PdfeTestT1", &diff("65 /Agrave")),
            0x41,
            Want::Name(".notdef"),
        ),
        (
            205,
            t1(32, "PdfeTestT1", &diff("65 (x) /H")),
            0x41,
            Want::Name("B"),
        ),
        (
            206,
            t1(32, "PdfeTestT1", &diff("-1 /H /H")),
            0x41,
            Want::Name("B"),
        ),
        // The StandardEncoding fill — only for TrueType (§9.6.6.4): for Type 1 the empty place
        // MacRoman 0xB2 is `.notdef`, although `dagger` is both in the built-in encoding at
        // 0xB2 and in StandardEncoding.
        (207, t1_dagger(""), 0xB2, Want::Name("dagger")),
        (207, t1_dagger(MAC), 0xB2, Want::Name(".notdef")),
    ];
    for (case, spec, code, want) in cases {
        check(case, spec, code, want);
    }
}

fn program_of(spec: FontSpec) -> Result<ifpdf_font::Program, Refusal> {
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font)
}

/// The census signs of the page of `spec`.
fn features_of(spec: &FontSpec) -> std::collections::BTreeSet<Feature> {
    struct Quiet;
    impl Sink for Quiet {
        fn omitted(&mut self, _: ifpdf_content::Omitted) {}
        fn paint(&mut self, _: &Paint<'_>) -> Flow {
            Flow::Continue
        }
    }
    let bytes = pdf(spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    let doc = open(&bytes);
    let interpreter = Interpreter::new(&doc, Options::default()).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    interpreter.census(&page, &mut Quiet).unwrap().features
}

fn unembedded(base: &str) -> FontSpec {
    FontSpec::simple(
        &format!("/Subtype /Type1 /BaseFont /{base} {WIN}"),
        32,
        None,
    )
}

/// The map of non-embedded fonts and programs (R5; lines 172–187).
#[test]
fn programs_and_map() {
    let p = program_of(unembedded("Helvetica")).unwrap();
    assert_eq!(
        (p.format, p.substitute),
        (Format::TrueType, Some("LiberationSans-Regular.ttf"))
    );
    let p = program_of(unembedded("Arial,Bold")).unwrap();
    assert_eq!(p.substitute, Some("LiberationSans-Bold.ttf"));
    // Outside the map — a substitution by flags, as gs (grid 1.1), including with a subset prefix
    // and without a descriptor; the exact `Symbol`, `ZapfDingbats` — an own Type 1 font,
    // `ABCDEF+ZapfDingbats` — by flags, like other prefixes.
    let mut nodesc = unembedded("FooBarNoFD");
    nodesc.flags = None;
    for spec in [
        unembedded("ABCDEF+Helvetica"),
        unembedded("ABCDEF+Times-Roman"),
        unembedded("ABCDEF+ZapfDingbats"),
        unembedded("Georgia"),
        unembedded("FooBar"),
        nodesc,
    ] {
        let p = program_of(spec).unwrap();
        assert_eq!(
            (p.substitute, p.how),
            (
                Some("LiberationSans-Regular.ttf"),
                Some(Substitute::Flags("LiberationSans-Regular.ttf"))
            )
        );
    }
    for (name, file) in [
        ("Symbol", "PDFESymbol-Regular.pfa"),
        ("ZapfDingbats", "PDFEDingbats-Regular.pfa"),
    ] {
        let p = program_of(unembedded(name)).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how),
            (Format::Type1, Some(file), Some(Substitute::Symbolic(file))),
            "{name}"
        );
    }
    let cid = FontSpec::type0(
        "Helvetica",
        "/Subtype /CIDFontType2 /BaseFont /Helvetica",
        None,
    );
    // A non-embedded CID — PDFE CJK Sans.
    let program = program_of(cid).expect("non-embedded CID");
    assert_eq!(
        (program.substitute, program.how),
        (Some(ifpdf_font::cjk::FILE), Some(Substitute::Cjk))
    );

    let ls = fixture("pdfetest-sans.ttf");
    let embed = |key: &'static str, data: Vec<u8>| {
        FontSpec::simple(
            &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
            32,
            Some(Embed::new(key, "", data)),
        )
    };
    // A program cut at a third and an empty one are read as the same font without a program, with
    // the fault; so is one whose table directory runs past its end.
    //
    let twin = program_of(FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        None,
    ))
    .unwrap();
    assert!(twin.substitute.is_some());
    for (case, data, fault) in [
        (
            181,
            vec![b'x'; 4096],
            "sfnt: table directory past the end of the program",
        ),
        (
            182,
            ls[..ls.len() / 3].to_vec(),
            "sfnt: table past the end of the program",
        ),
        (183, Vec::new(), "empty font program"),
    ] {
        let p = program_of(embed("FontFile2", data)).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, Some(fault)),
            "{case}"
        );
    }
    let p = program_of(embed("FontFile", ls.clone())).unwrap();
    assert_eq!((p.format, p.mismatch), (Format::TrueType, true), "184");
    // A program the rasteriser does not open for a table ISO 32000-2 Table 124 requires is broken
    // input (the D13 class), by the FreeType error: `hhea` (the fixture without `hmtx`, 0x8F), `loca`
    // (0x90) and `hmtx` (`pdfetest-sans.ttf` without it, 0x93); under the version tag `typ1` a
    // program without `head` gives 0x8E, no table named (`src/base/ftobjs.c` 2.15.0,
    // `ft_lookup_PS_in_sfnt_stream`).
    //
    for (file, data, why) in [
        ("nohmtx.ttf", fixture("nohmtx.ttf"), "hhea table missing"),
        ("noloca.ttf", fixture("noloca.ttf"), "loca table missing"),
        (
            "no hmtx",
            sfnt_without(&ls, &[b"hmtx"]),
            "hmtx table missing",
        ),
        (
            "typ1, no head",
            [&b"typ1"[..], &sfnt_without(&ls, &[b"head"])[4..]].concat(),
            "a required table is missing",
        ),
    ] {
        match program_of(embed("FontFile2", data)) {
            Err(Refusal::Broken(text)) => {
                assert_eq!(text, format!("font rasteriser: {why}"), "{file}")
            }
            other => panic!("{file}: {other:?}"),
        }
    }
    // A TrueType of bitmaps only: gs draws nothing of it.
    let program = sfnt_of(&ls, &[b"glyf", b"loca"], &bitmap_tables());
    match program_of(embed("FontFile2", program)) {
        Err(Refusal::Broken(text)) => assert!(text.contains("bitmaps only"), "{text}"),
        other => panic!("bitmaps only: {other:?}"),
    }
    // The same strikes beside outlines of which only `.notdef` is not empty (Row 10a, `nds_box`):
    // strikes are stripped on open so the glyph matches the no-strikes twin (`notdef_alone(&ls)`).
    let no_strikes = notdef_alone(&ls);
    let program = sfnt_of(&no_strikes, &[], &bitmap_tables());
    let glyph_of = |prog: Vec<u8>| {
        let bytes = pdf(
            &embed("FontFile2", prog),
            "BT /F1 12 Tf 10 15 Td (A) Tj ET",
            200,
            100,
        );
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        fonts.glyph_at(&font, u32::from(b'A'), [12 << 16, 0, 0, 12 << 16], 72)
    };
    assert_eq!(glyph_of(program), glyph_of(no_strikes));
    // A non-embedded `/MMType1` is substituted as the same dictionary under `/Type1`, and its
    // census sign is `text_type1`.
    let mm = FontSpec::simple(&format!("/Subtype /MMType1 /BaseFont /X {WIN}"), 32, None);
    let t1 = FontSpec::simple(&format!("/Subtype /Type1 /BaseFont /X {WIN}"), 32, None);
    let features = features_of(&mm);
    let (mm, t1) = (program_of(mm).unwrap(), program_of(t1).unwrap());
    assert!(t1.substitute.is_some());
    assert_eq!(
        (mm.format, mm.substitute, mm.how),
        (t1.format, t1.substitute, t1.how)
    );
    assert!(features.contains(&Feature::TextType1), "{features:?}");
    assert!(!features.contains(&Feature::TextMMType1), "{features:?}");
    let p = program_of(FontSpec::simple(
        "/Subtype /Type1 /BaseFont /PdfeTestCFF",
        32,
        Some(Embed::new(
            "FontFile3",
            "/Subtype /Type1C",
            fixture("type1c-2048.cff"),
        )),
    ))
    .unwrap();
    assert_eq!((p.format, p.matrix[0]), (Format::Cff, 1.0 / 2048.0));
}

/// A substitute has no program name: a non-embedded `/Symbol` is drawn with the engine's own
/// Type 1 file, yet `program_name` gives `None`, so `txtwrite` keeps BaseFont.
#[test]
fn substitute_has_no_program_name() {
    let bytes = pdf(
        &unembedded("Symbol"),
        "BT /F1 12 Tf 10 15 Td <41> Tj ET",
        200,
        100,
    );
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    assert_eq!(fonts.program_name(&font), None);
}

/// GID ≥ `num_glyphs` for a CIDFontType2 — the glyph of CID 0 and the 'by the standard' entry
/// (before part 3 — `GsOnly` before FreeType), also when `loca` holds the GID. Catches the
/// count raised for a CID font.
#[test]
fn gid_past_num_glyphs() {
    let whole = fixture("pdfetest-sans.ttf");
    let held = pdfe_freetype_gid('A');
    let cut = with_num_glyphs(&whole, u16::try_from(held).unwrap());
    for (program, cid) in [(whole, 0x7000), (cut, held)] {
        let spec = FontSpec::type0(
            "PdfeTestSans",
            "/Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDToGIDMap /Identity",
            Some(Embed::new("FontFile2", "", program)),
        );
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <7000> Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        // A CID without a glyph: no notdef entry — CID 0, GID 0; gs draws glyph 0 not as its own
        // CID 0 (measurement of step 3.5) — the 'by the standard' entry.
        assert_eq!(
            fonts.pick_glyph(&font, cid).unwrap(),
            Pick { gid: 0, draw: true }
        );
        assert_eq!(fonts.by_standard().len(), 1);
        assert!(fonts.pick_glyph(&font, held - 1).is_ok());
    }
}

/// A CID that a CIDFontType0 does not have is the glyph of CID 0 without a note, as gs draws it;
/// with a notdef range in the CMap it is that CID, by the standard, if the program has it. A
/// CID-keyed program is asked by its charset, a CID above its glyph count is an ordinary one; a
/// program without a ROS by its glyph count.
#[test]
fn cid_absent_from_a_cff() {
    let keyed = fixture("cid-fdarray.cff");
    let bare = fixture("type1c-2048.cff");
    let glyphs = {
        let limits = Limits::default();
        let lib = Library::new(&limits.freetype).unwrap();
        ifpdf_freetype::Face::new(&lib, bare.clone().into())
            .unwrap()
            .num_glyphs()
    };
    assert!((2..0x7000).contains(&glyphs));
    // The CIDs of the first: 3…97, 102, 130, 967, 999 and 2088, 101 glyphs in all.
    let rows = [
        (&keyed, 2, None, 0, false),
        (&keyed, 2, Some(967), 967, true),
        (&keyed, 2, Some(98), 0, false),
        (&keyed, 967, Some(36), 967, false),
        (&bare, 0x7000, None, 0, false),
        (&bare, 0x7000, Some(glyphs - 1), glyphs - 1, true),
        (&bare, 0x7000, Some(glyphs), 0, false),
        (&bare, glyphs - 1, Some(0), glyphs - 1, false),
    ];
    for (program, cid, notdef, gid, clause) in rows {
        let ranges = notdef.map_or(String::new(), |notdef| {
            format!("1 beginnotdefrange <0000> <FFFF> {notdef} endnotdefrange ")
        });
        let cmap = format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap 1 begincodespacerange \
             <0000> <FFFF> endcodespacerange 1 begincidrange <{cid:04X}> <{cid:04X}> {cid} \
             endcidrange {ranges}endcmap"
        );
        let mut spec = FontSpec::type0(
            "PdfeTestCid",
            "/Subtype /CIDFontType0",
            Some(Embed::new(
                "FontFile3",
                "/Subtype /CIDFontType0C",
                program.clone(),
            )),
        );
        spec.dict = "/Subtype /Type0 /BaseFont /PdfeTestCid /Encoding 9 0 R".into();
        let content = format!("BT /F1 12 Tf 10 15 Td <{cid:04X}> Tj ET");
        let extra = [(9, common::stream("", cmap.as_bytes()))];
        let doc = open(&pdf_with(&spec, &content, 200, 100, &extra));
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        fonts.cid_code(&font, cid, cid.into(), 2).unwrap();
        assert_eq!(
            fonts.pick_glyph(&font, cid).unwrap(),
            Pick { gid, draw: true },
            "CID {cid}, notdef {notdef:?}"
        );
        assert_eq!(
            !fonts.by_standard().is_empty(),
            clause,
            "CID {cid}, notdef {notdef:?}"
        );
    }
}

/// `program` with `maxp.numGlyphs` = `n`, nothing else changed.
fn with_num_glyphs(program: &[u8], n: u16) -> Vec<u8> {
    let be = |at: usize, n: usize| {
        program[at..at + n]
            .iter()
            .fold(0usize, |v, &b| (v << 8) | usize::from(b))
    };
    let maxp = (0..be(4, 2))
        .map(|i| 12 + 16 * i)
        .find(|&r| &program[r..r + 4] == b"maxp")
        .map(|r| be(r + 8, 4))
        .unwrap();
    let mut out = program.to_vec();
    out[maxp + 4..maxp + 6].copy_from_slice(&n.to_be_bytes());
    out
}

/// `program` with a `cmap` of one-code subtables (format 4): platform, encoding, code, GID.
fn with_cmaps(program: &[u8], maps: &[(u16, u16, u16, u16)]) -> Vec<u8> {
    let be = |list: &[u16]| -> Vec<u8> { list.iter().flat_map(|v| v.to_be_bytes()).collect() };
    let mut table = be(&[0, maps.len() as u16]);
    let mut body = Vec::new();
    for &(platform, encoding, code, gid) in maps {
        let at = 4 + 8 * maps.len() + body.len();
        table.extend(be(&[platform, encoding, 0, at as u16]));
        body.extend(be(&[4, 32, 0, 4, 4, 1, 0, code, 0xFFFF, 0, code, 0xFFFF]));
        body.extend(be(&[gid.wrapping_sub(code), 1, 0, 0]));
    }
    table.extend(body);
    sfnt_of(program, &[b"cmap"], &[(b"cmap", table)])
}

/// A GID at `maxp.numGlyphs` that `loca` holds: a font read as nonsymbolic (`/Flags 4` with
/// `/WinAnsiEncoding` and no (3,0) too) draws the glyph of the same program with its full count,
/// also after its face was evicted, and the repair is told; a symbolic one draws glyph 0, for a
/// composite within the count with a component past it too, and gs's reading of a font by its name
/// keeps that bound at 0xF000 + code. Catches the count left as the program says it, raised by
/// `/Flags` or for a symbolic font, lost on a reopen, and the symbolic bound lost with the repair.
///
#[test]
fn glyph_past_the_declared_count() {
    let full = fixture("pdfetest-sans.ttf");
    let gid = pdfe_freetype_gid('A');
    let count = u16::try_from(gid).unwrap();
    let cut = with_num_glyphs(&full, count);
    let named = |base: &str, data: &[u8], flags: u32, encoding: &str| {
        FontSpec::simple(
            &format!("/Subtype /TrueType /BaseFont /{base} {encoding}"),
            flags,
            Some(Embed::new("FontFile2", "", data.to_vec())),
        )
    };
    let spec = |data: &[u8], flags, encoding| named("PdfeTestSans", data, flags, encoding);
    let of = |spec: FontSpec, code: u8| {
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (A) Tj ET", 200, 100);
        let doc = open(&bytes);
        let (font, other) = (first_font(&doc), first_font(&doc));
        let lib = Library::new(&Limits::default().freetype).unwrap();
        // A cache for one face: `other` evicts the face of `font`.
        let limits = Limits {
            cache: 1,
            ..Limits::default()
        };
        let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
        let pick = fonts.pick_glyph(&font, u32::from(code)).unwrap();
        let [path, _, again] = [&font, &other, &font].map(|font| {
            let show = [12.0, 0.0, 0.0, -12.0, 36.0, 36.0];
            fonts
                .charpath(font, u32::from(code), show, 72, [0, 0])
                .unwrap()
        });
        assert_eq!(path, again);
        (pick, path, fonts.repairs(), fonts.by_standard().len())
    };
    let (_, whole, none, _) = of(spec(&full, 32, WIN), b'A');
    assert!(!whole.is_empty() && none.is_empty());
    for flags in [32, 4] {
        let (pick, path, repairs, _) = of(spec(&cut, flags, WIN), b'A');
        assert_eq!(pick, Pick { gid, draw: true }, "{flags}");
        assert_eq!(repairs, [("PdfeTestSans".to_string(), GLYPHS_RAISED)]);
        assert_eq!(path, whole, "{flags}");
    }
    let (symbolic, _, none, _) = of(spec(&cut, 4, ""), b'A');
    assert_eq!(symbolic, Pick { gid: 0, draw: true });
    assert!(none.is_empty());
    // Liberation Sans: GID 121 is a composite of GID 2130; code B has no `cmap` entry: glyph 0.
    let sans = with_cmaps(
        &liberation("LiberationSans-Regular"),
        &[(3, 1, u16::from(b'A'), 121)],
    );
    let path = |data: &[u8], code: u8| of(spec(data, 4, ""), code).1;
    assert_ne!(path(&sans, b'A'), path(&sans, b'B'));
    let short = with_num_glyphs(&sans, 122);
    assert_eq!(path(&short, b'A'), path(&short, b'B'));
    // `/BaseFont /Wingdings` with `/Flags 32`: by the standard nonsymbolic, through (3,1); in gs
    // symbolic, through (3,0).
    let both = with_cmaps(&full, &[(3, 0, 0xF041, count), (3, 1, 0x41, count)]);
    for (data, differs) in [(&both, 0), (&with_num_glyphs(&both, count), 1)] {
        let (pick, _, _, clauses) = of(named("Wingdings", data, 32, WIN), b'A');
        assert_eq!((pick, clauses), (Pick { gid, draw: true }, differs));
    }
}

/// The count lies 4 bytes before the `hhea` record, so raising it breaks that record's tag and the
/// second opening fails: the refusal is the font's, and the next show opens nothing again.
#[test]
fn failed_reopening_is_remembered() {
    let full = fixture("pdfetest-sans.ttf");
    let count = usize::from(u16::from_be_bytes([full[4], full[5]]));
    let record = |tag: &[u8]| {
        (0..count)
            .map(|i| 12 + 16 * i)
            .find(|&r| &full[r..r + 4] == tag)
            .unwrap()
    };
    let mut data = full.clone();
    let mut place = |tag: &[u8], at: usize, len: usize| {
        let r = record(tag);
        data[r + 8..r + 12].copy_from_slice(&u32::try_from(at).unwrap().to_be_bytes());
        data[r + 12..r + 16].copy_from_slice(&u32::try_from(len).unwrap().to_be_bytes());
    };
    place(b"maxp", record(b"hhea") - 4, 32);
    place(b"loca", full.len(), 240_000);
    data.resize(full.len() + 240_000, 0);
    let limits = Limits {
        programs: 3 * data.len() as u64,
        ..Limits::default()
    };
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(Embed::new("FontFile2", "", data)),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (A) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&limits.freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    let first = fonts.pick_glyph(&font, 0x41).unwrap_err();
    assert!(!matches!(first, Refusal::Limit { .. }), "{first:?}");
    for _ in 0..8 {
        assert_eq!(fonts.pick_glyph(&font, 0x41).unwrap_err(), first);
    }
}

/// Widths from the program (§13): a TrueType with upem 2048 and a Type1C with FontMatrix 1/2048
/// from the same outlines give the same width in 1/1000 em.
#[test]
fn widths_from_program() {
    let advance = |spec: FontSpec, code: u32| {
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        fonts.metrics(&font, code).unwrap()
    };
    let tt = advance(tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN), 0x41);
    let cff = advance(
        FontSpec::simple(
            &format!("/Subtype /Type1 /BaseFont /PdfeTestCFF {WIN}"),
            32,
            Some(Embed::new(
                "FontFile3",
                "/Subtype /Type1C",
                fixture("type1c-2048.cff"),
            )),
        ),
        0x41,
    );
    assert_eq!(tt.units, cff.units);
    assert_eq!(tt.advance, cff.advance);
    assert!(tt.advance > 600.0 && tt.advance < 700.0, "{tt:?}");
}

/// The advance of a CID-keyed CFF is units × 1000 × (FD × top FontMatrix), the FD by the FDSelect
/// of the glyph: the twin without a matrix (0.001 by default) gives the widths, 0.0005 in one FD
/// half of them. An FDSelect that names no FD of the array refuses.
///
#[test]
fn widths_by_the_matrix_of_the_fd() {
    let source = fixture("cid-fdarray.cff");
    // `space`, `A` (CID = GID of Liberation Sans) and the glyphs of the FDSelect ranges 0, 1, 34,
    // 60, 66 and 92 (format 3 at 347; GID g has CID g + 2): FD 0 but for 1…33 and 60…65, 92…100.
    let gids = [0u32, 1, 33, 34, 59, 60, 65, 66, 91];
    let second = |gid: u32| matches!(gid, 1..=33 | 60..=65);
    let advances = |program: Vec<u8>| {
        let spec = FontSpec::type0(
            "PdfeTestCid",
            "/Subtype /CIDFontType0 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) \
             /Supplement 0 >>",
            Some(Embed::new("FontFile3", "/Subtype /CIDFontType0C", program)),
        );
        let doc = open(&pdf(&spec, "BT /F1 12 Tf <0003> Tj ET", 200, 100));
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        gids.map(|gid| {
            let cid = if gid == 0 { 0 } else { gid + 2 };
            fonts.metrics(&font, cid).map(|m| m.advance)
        })
    };
    let twin = advances(source.clone()).map(Result::unwrap);
    assert!(twin.iter().all(|w| (100.0..1100.0).contains(w)), "{twin:?}");
    let scaled = |program: Vec<u8>, scale: fn(bool) -> f64| {
        for ((got, want), gid) in advances(program).into_iter().zip(twin).zip(gids) {
            let (got, want) = (got.unwrap(), want * scale(second(gid)));
            assert!((got - want).abs() < 1e-9, "GID {gid}: {got}, {want}");
        }
    };
    scaled(with_matrices(&source, None, [0.001; 2]), |_| 1.0);
    scaled(with_matrices(&source, Some(1.0), [0.001; 2]), |_| 1.0);
    let half = |second: bool| if second { 0.5 } else { 1.0 };
    scaled(with_matrices(&source, None, [0.001, 0.0005]), half);
    // The FD of the first range beyond the FDArray.
    let mut broken = source.clone();
    broken[347 + 5] = 7;
    for width in advances(with_matrices(&broken, None, [0.001, 0.0005])) {
        assert!(matches!(width, Err(Refusal::Broken(_))), "{width:?}");
    }
}

/// A glyph of a CID-keyed CFF is drawn by the product of the matrices of its FD and of the top
/// dictionary, in the bitmap, in the path of a stroke and in the outline for writing: as in the
/// font with that product at the top alone. Under a flat matrix in one FD its glyph is refused and
/// has no outline, the other stays.
#[test]
fn shapes_by_the_matrix_of_the_fd() {
    let source = fixture("cid-fdarray.cff");
    let scale = |k: f64| [k, 0.0, 0.0, k, 0.0, 0.0];
    let shapes = |program: Vec<u8>, cid: u32| {
        let spec = FontSpec::type0(
            "PdfeTestCid",
            "/Subtype /CIDFontType0 /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) \
             /Supplement 0 >>",
            Some(Embed::new("FontFile3", "/Subtype /CIDFontType0C", program)),
        );
        let doc = open(&pdf(&spec, "BT /F1 12 Tf <0003> Tj ET", 200, 100));
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let show = [40.0, 0.0, 0.0, -40.0, 0.0, 0.0];
        let glyph = fonts.glyph(&font, cid, show, 72);
        let path = fonts.charpath(&font, cid, show, 72, [0, 0]);
        (glyph, path, fonts.outline(&font, cid))
    };
    // CID 36 (`A`) is GID 34 of FD 0, CID 35 GID 33 of FD 1.
    let flat = [0.001, 0.0, 0.0, 0.0, 0.0, 0.0];
    let two = with_fd_matrices(
        &source,
        Some(scale(0.5)),
        [Some(scale(0.002)), Some(scale(0.0012))],
    );
    let one = with_fd_matrices(&source, None, [Some(scale(0.001)), Some(flat)]);
    for (program, cid, k) in [(&two, 36, 0.001), (&two, 35, 0.0006), (&one, 36, 0.001)] {
        let twin = with_fd_matrices(&source, Some(scale(k)), [None; 2]);
        let (got, want) = (shapes(program.clone(), cid), shapes(twin, cid));
        assert!(matches!(want.0, Ok(GlyphImage::Bitmap(_))), "{:?}", want.0);
        assert_eq!(got.0, want.0, "the bitmap of CID {cid}");
        assert_eq!(got.1, want.1, "the path of CID {cid}");
        let (got, want) = (got.2.unwrap().unwrap(), want.2.unwrap().unwrap());
        assert_eq!(got.segments, want.segments, "the outline of CID {cid}");
        for (g, w) in got.matrix.into_iter().zip(want.matrix) {
            assert!((g - w).abs() < 1e-9, "{:?}, {:?}", got.matrix, want.matrix);
        }
    }
    let (glyph, path, outline) = shapes(one, 35);
    let refused = Refusal::Broken("CFF: FontMatrix without an inverse");
    assert_eq!(glyph, Err(refused.clone()));
    assert_eq!(path, Err(refused));
    assert_eq!(outline, Ok(None));
}

/// Substitution of Symbol and ZapfDingbats: without `/Widths` the width is from the Type 1
/// program in 1/1000 em — the WX of the code in the built-in encoding by the AFM `fonts/symbol/`
/// (the program's FontMatrix, as for an embedded Type 1, not an identity one). ZapfDingbats 0x80
/// and 0x8D — AFM codes outside D.6: WX 390 (a89) and 334 (a96).
#[test]
fn symbolic_substitute_widths_from_afm() {
    let wx = |afm: &str, code: u32| -> f64 {
        let path = format!("{}/fonts/symbol/{afm}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(path).unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with(&format!("C {code} ;")))
            .unwrap();
        line.split(';')
            .find_map(|f| f.trim().strip_prefix("WX "))
            .unwrap()
            .parse()
            .unwrap()
    };
    for (base, afm, code) in [
        ("Symbol", "Symbol.afm", 0x41),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x6E),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x80),
        ("ZapfDingbats", "ZapfDingbats.afm", 0x8D),
    ] {
        let spec = FontSpec::simple(&format!("/Subtype /Type1 /BaseFont /{base}"), 4, None);
        let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let m = fonts.metrics(&font, code).unwrap();
        assert_eq!(m.advance, wx(afm, code), "{base} {code:#x}: {m:?}");
    }
}

/// The §6.2 threshold on a Liberation Sans glyph: the last point size by bitmap and the first
/// by outline.
#[test]
fn threshold_on_real_glyphs() {
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /LiberationSans {WIN}"),
        32,
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <6f4f67> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font: Arc<_> = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    for (ch, ppi, bitmap, outline) in [
        (b'o', 300, 162.25, 162.5),
        (b'O', 300, 112.25, 112.5),
        (b'g', 600, 68.0, 68.25),
        (b'o', 72, 679.75, 680.0),
    ] {
        let at = |pt: f64| (pt * 65536.0) as i32;
        let glyph = |fonts: &mut Fonts<'_, '_>, pt| {
            fonts
                .glyph_at(&font, u32::from(ch), [at(pt), 0, 0, at(pt)], ppi)
                .unwrap()
        };
        match glyph(&mut fonts, bitmap) {
            GlyphImage::Bitmap(b) => {
                if ch == b'o' && ppi == 300 {
                    // The §6.2 box is 319×371 (e3); the FreeType raster is inside it.
                    assert_eq!(b.width, 319, "e3");
                    assert!((370..=371).contains(&b.rows), "{}", b.rows);
                }
            }
            other => panic!("{} {bitmap} pt: {other:?}", ch as char),
        }
        assert!(
            matches!(glyph(&mut fonts, outline), GlyphImage::Outline(_)),
            "{} {outline} pt",
            ch as char
        );
    }
    let spent = fonts.spent();
    assert_eq!((spent.loads, spent.sizes), (8, 8));
}

/// R12 limits: `loads` and `sizes` — `Limit`; pixels do not depend on cache capacity (a 0-byte
/// cache and the default give the same glyphs).
#[test]
fn limits_and_cache_capacity() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (Hamgo) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let m = |pt: i32| [pt << 16, 0, 0, pt << 16];
    let render = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        let mut out = Vec::new();
        for pt in [9, 12, 24, 9] {
            for c in b"Hamgo" {
                out.push(fonts.glyph_at(&font, u32::from(*c), m(pt), 300));
            }
        }
        (out, fonts.spent())
    };
    let (full, spent) = render(&Limits::default());
    assert_eq!(
        (spent.loads, spent.sizes),
        (20, 4),
        "sizes — changes of the matrix of the font"
    );
    let (tiny, tiny_spent) = render(&Limits {
        cache: 0,
        ..Limits::default()
    });
    assert_eq!(full, tiny, "pixels do not depend on the cache capacity");
    // A face in use is not evicted; there are no glyphs in the cache.
    assert!(tiny_spent.cache < spent.cache, "{tiny_spent:?} {spent:?}");
    let (limited, _) = render(&Limits {
        loads: 7,
        ..Limits::default()
    });
    assert!(limited[..7].iter().all(Result::is_ok));
    assert_eq!(
        limited[7],
        Err(Refusal::Limit {
            what: "loads",
            limit: 7
        })
    );
    let (sized, _) = render(&Limits {
        sizes: 2,
        ..Limits::default()
    });
    assert!(sized[..10].iter().all(Result::is_ok));
    assert_eq!(
        sized[10],
        Err(Refusal::Limit {
            what: "sizes",
            limit: 2
        })
    );
}

//
//
//
#[test]
fn char_tm_assembly() {
    for ppi in [72u32, 300, 600] {
        let r = ppi as f32 / 72.0;
        let device = [r, 0.0, 0.0, -r, 0.0, 792.0 * r];
        for fs in [6.0f32, 9.0, 12.0, 24.0, 72.0, 162.25] {
            for fm in [
                [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
                [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0],
            ] {
                let trm = ifpdf_content::Matrix::new([
                    f64::from(fs),
                    0.0,
                    0.0,
                    f64::from(fs),
                    36.0,
                    72.0,
                ]);
                let show = trm
                    .then(&ifpdf_content::Matrix::start(device.map(f64::from)))
                    .gs;
                let got = ifpdf_font::char_tm(fm, show, ppi).unwrap();
                let v = (fm[0] * f64::from(fs) * 65536.0 + 0.5).trunc() as i32;
                if fs == 162.25 {
                    // The f32 chain (×ppi/72, ×72/ppi) loses the low digit: 10 633 215 at 300 ppi
                    // against 10 633 216 from the direct formula — the §4.1 rule.
                    assert!(
                        (got[0] - v).abs() <= 1 && got[0] == got[3],
                        "{fs} pt {ppi} ppi"
                    );
                } else {
                    assert_eq!(got, [v, 0, 0, v], "{fs} pt {ppi} ppi {fm:?}");
                }
            }
        }
        let rot = ifpdf_content::Matrix::new([0.0, 12.0, -12.0, 0.0, 36.0, 72.0]);
        let show = rot
            .then(&ifpdf_content::Matrix::start(device.map(f64::from)))
            .gs;
        let got = ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], show, ppi).unwrap();
        // Rotation by 90° counter-clockwise: in FreeType (y axis up) xx = cos = 0, xy = −sin, yx =
        // sin, yy = 0.
        assert_eq!(got, [0, -(12 << 16), 12 << 16, 0], "{ppi}: a 90° rotation");
    }
    let huge = [1e6f32, 0.0, 0.0, -1e6, 0.0, 0.0];
    assert_eq!(
        ifpdf_font::char_tm([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], huge, 72),
        None,
        "16.16 overflow"
    );
}

/// The `sizes` limit of `charpath`: 10⁵ glyph paths alternating two point sizes at `sizes` = 100
/// — `Limit` at the 101st change; `charpath` and `glyph_at` count with one counter.
///
#[test]
fn charpath_counts_sizes() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let limits = Limits {
        sizes: 100,
        ..Limits::default()
    };
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    let show = |pt: f32| [pt, 0.0, 0.0, -pt, 36.0, 36.0];
    let mut refused = None;
    for i in 0..100_000u32 {
        let pt = if i % 2 == 0 { 9.0 } else { 12.0 };
        if let Err(e) = fonts.charpath(&font, u32::from(b'H'), show(pt), 72, [0, 0]) {
            refused = Some((i, e));
            break;
        }
    }
    assert_eq!(
        refused,
        Some((
            100,
            Refusal::Limit {
                what: "sizes",
                limit: 100
            }
        ))
    );
    // The same counter for glyph_at: the next change is also a refusal.
    assert!(matches!(
        fonts.glyph_at(&font, u32::from(b'H'), [9 << 16, 0, 0, 9 << 16], 72),
        Err(Refusal::Limit { what: "sizes", .. })
    ));
}

/// `sizes` counts the changes of the matrix of each font, not those of the font: 1,000 glyphs of
/// two fonts in turn, each at one size, cost 2.
#[test]
fn fonts_in_turn_cost_no_sizes() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let doc = open(&pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100));
    // Each call makes a font of its own: for `Fonts` they are different.
    let list = [first_font(&doc), first_font(&doc)];
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let limits = Limits {
        sizes: 100,
        ..Limits::default()
    };
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    for i in 0..1000 {
        let pt = if i % 2 == 0 { 9 << 16 } else { 12 << 16 };
        let glyph = fonts.glyph_at(&list[i % 2], u32::from(b'H'), [pt, 0, 0, pt], 72);
        assert!(glyph.is_ok(), "glyph {i}: {glyph:?}");
    }
    assert_eq!(fonts.spent().sizes, 2);
}

/// Reopening a face after eviction counts into `programs`: two fonts in turn with a cache for one
/// face — `Limit`; with a cache for both faces each program is decompressed once per page, as with
/// a single opening. A program behind one Flate filter costs its decoded length, as a stored one:
/// its compressed data must not bring the refusal nearer.
#[test]
fn reopened_faces_count_programs() {
    let data = fixture("pdfetest-sans.ttf");
    let size = data.len() as u64;
    let mut flate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    std::io::Write::write_all(&mut flate, &data).unwrap();
    let flate = flate.finish().unwrap();
    count_reopened(size, Embed::new("FontFile2", "", data));
    count_reopened(size, Embed::new("FontFile2", "/Filter /FlateDecode", flate));
}

fn count_reopened(size: u64, embed: Embed) {
    let name = embed.extra.clone();
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(embed),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    // Two runs — two different `Arc<Font>`: for `Fonts` these are two fonts.
    let fonts2 = [first_font(&doc), first_font(&doc)];
    assert!(!Arc::ptr_eq(&fonts2[0], &fonts2[1]));
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..10_000usize {
            let font = &fonts2[i % 2];
            if let Err(e) = fonts.glyph_at(font, u32::from(b'H'), [12 << 16, 0, 0, 12 << 16], 72) {
                return (Some((i, e)), fonts.spent());
            }
        }
        (None, fonts.spent())
    };
    let (refused, _) = cycle(&Limits {
        cache: 1,
        programs: 20 * size,
        ..Limits::default()
    });
    assert_eq!(
        refused,
        Some((
            20,
            Refusal::Limit {
                what: "programs",
                limit: 20 * size
            }
        )),
        "a cache for one face: every call opens the face anew; {name}"
    );
    let (refused, spent) = cycle(&Limits::default());
    assert_eq!(refused, None);
    assert_eq!(spent.programs, 2 * size, "one unpacking per font; {name}");
}

/// Two fonts whose embedded programs are read as not embedded, drawn in turn with a cache for
/// one face, reopen their substitute after each eviction, with the fault kept; a cache for both
/// opens each once. Catches a reopen that refuses mid-page.
#[test]
fn unread_programs_reopen_their_substitute() {
    let data = fixture("pdfetest-sans.ttf");
    let spec = FontSpec::simple(
        &format!("/Subtype /TrueType /BaseFont /PdfeTestSans {WIN}"),
        32,
        Some(Embed::new("FontFile2", "", data[..data.len() / 3].to_vec())),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let fonts2 = [first_font(&doc), first_font(&doc)];
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..8usize {
            let font = &fonts2[i % 2];
            let glyph = fonts.glyph_at(font, u32::from(b'H'), [12 << 16, 0, 0, 12 << 16], 72);
            assert!(glyph.is_ok(), "call {i}: {:?}", glyph.err());
            assert_eq!(
                fonts
                    .program(font)
                    .map(|p| (p.unread, p.substitute.is_some())),
                Ok((Some("sfnt: table past the end of the program"), true)),
                "call {i}"
            );
        }
        fonts.spent().programs
    };
    let once = cycle(&Limits::default());
    let reopened = cycle(&Limits {
        cache: 1,
        ..Limits::default()
    });
    assert!(reopened > once, "{reopened} > {once}");
}

/// A RunLengthDecode stream: `len` zero bytes, except `at` → `value` (ISO 32000-1, §7.4.5).
fn run_length_map(len: usize, at: usize, value: [u8; 2]) -> Vec<u8> {
    let mut out = Vec::new();
    let zeros = |mut n: usize, out: &mut Vec<u8>| {
        while n > 0 {
            let k = n.min(128);
            if k == 1 {
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&[(257 - k) as u8, 0]);
            }
            n -= k;
        }
    };
    zeros(at, &mut out);
    out.extend_from_slice(&[1, value[0], value[1]]);
    zeros(len - at - 2, &mut out);
    out.push(128);
    out
}

/// A `CIDToGIDMap` is stored no longer than 2·65 536 bytes: a map of 10⁸ bytes gives the same
/// glyph of CID 65 535 and the same memory as a map of exactly 131 072 bytes (gs measurement: a
/// map longer than 131 072 bytes and CID 65 535 — as with gs).
#[test]
fn cid_to_gid_map_prefix() {
    let gid = 43u16;
    let probe = |len: usize| {
        let map = run_length_map(len, 2 * 65_535, gid.to_be_bytes());
        let spec = FontSpec::type0(
            "PdfeTestSans",
            "/Subtype /CIDFontType2 /BaseFont /PdfeTestSans /CIDToGIDMap 9 0 R",
            Some(Embed::new("FontFile2", "", fixture("pdfetest-sans.ttf"))),
        );
        let bytes = pdf_with(
            &spec,
            "BT /F1 12 Tf 10 15 Td <FFFF> Tj ET",
            200,
            100,
            &[(9, common::stream("/Filter /RunLengthDecode", &map))],
        );
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let pick = fonts.pick_glyph(&font, 0xFFFF).unwrap();
        (pick.gid, fonts.spent().memory)
    };
    let exact = probe(2 * 65_536);
    assert_eq!(exact.0, u32::from(gid));
    assert_eq!(probe(100_000_000), exact);
}

/// A FreeType memory budget refusal during the glyph lookup by name — `Limit`, not 'no glyph': the
/// name `/foo` is not from AGL, a TrueType (3, 1) looks for it in `post`, and FreeType loads the
/// names at the first lookup. The budget is between the peak of opening the face and the memory
/// after the lookup.
#[test]
fn name_lookup_reports_memory_limit() {
    let spec = FontSpec::simple(
        &format!(
            "/Subtype /TrueType /BaseFont /LiberationSans {}",
            diff("65 /foo")
        ),
        32,
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 40 Tf 10 15 Td (A) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font).unwrap();
    let opened = lib.peak();
    // The name `/foo` is not in the program: the glyph is by code 65 in cmap (3, 1).
    fonts.pick_glyph(&font, 65).unwrap();
    let named = lib.memory();
    assert!(
        named > opened,
        "post names load on lookup: {opened} → {named}"
    );
    drop(fonts);
    let limits = Limits {
        freetype: ifpdf_freetype::Limits {
            memory: (opened + named) / 2,
            ..ifpdf_freetype::Limits::default()
        },
        ..Limits::default()
    };
    let lib = Library::new(&limits.freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
    fonts.program(&font).unwrap();
    assert_eq!(
        fonts.pick_glyph(&font, 65),
        Err(Refusal::Limit {
            what: "freetype",
            limit: 0
        })
    );
}

/// The data bytes of `Fonts` (`Limits::held`): the count's memory without caches and FreeType.
fn held(fonts: &Fonts<'_, '_>, lib: &Library) -> usize {
    let spent = fonts.spent();
    spent.memory - spent.cache - lib.memory()
}

/// A page of fonts `dicts` and objects `extra`: fonts by first show, the glyph choice of code
/// `code` in each; the choice results and the count.
fn pick_all(
    dicts: &[String],
    show: &str,
    extra: &[(u32, Vec<u8>)],
    code: u32,
    limits: &Limits,
) -> (Vec<Result<(), Refusal>>, Spent, usize) {
    let bytes = pdf_fonts(dicts, show, extra);
    let doc = open(&bytes);
    let page = page_fonts(&doc);
    assert_eq!(page.len(), dicts.len());
    let lib = Library::new(&limits.freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
    let results = page
        .iter()
        .map(|font| fonts.pick_glyph(font, code).map(|_| ()))
        .collect();
    (results, fonts.spent(), held(&fonts, &lib))
}

/// `/Differences`: only codes 0…255 are stored — an array of 10⁴ names holds as much as its first
/// 256; a shared `/Encoding` of N fonts is parsed and counts into `held` once — compared with N
/// copies of the object; the choice rules (a table of 256 codes) count for each font.
///
#[test]
fn differences_held_once_and_bounded() {
    let names = |n: usize| (0..n).map(|i| format!("/g{i}")).collect::<String>();
    let held_of = |k: usize, count: usize, shared: bool| {
        let encoding = format!("<</Type /Encoding /Differences [0 {}]>>", names(count));
        let mut extra = shared_program();
        let mut dicts = Vec::new();
        for i in 0..k as u32 {
            let object = if shared { 9 } else { 10 + i };
            if !shared || i == 0 {
                extra.push((object, encoding.clone().into_bytes()));
            }
            dicts.push(format!(
                "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
                 /LastChar 65 /Widths [600] /Encoding {object} 0 R /FontDescriptor 6 0 R>>"
            ));
        }
        let (results, _, held) = pick_all(&dicts, "(A)", &extra, 65, &Limits::default());
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        held
    };
    assert_eq!(
        held_of(1, 10_000, true),
        held_of(1, 256, true),
        "codes past 255 are not stored"
    );
    let one = held_of(2, 256, false) - held_of(2, 256, true);
    assert!(one > 0, "a shared /Encoding is one parse per page");
    assert_eq!(held_of(8, 256, false) - held_of(8, 256, true), 7 * one);
    let (_, _, plain) = pick_all(
        &[
            "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
           /LastChar 65 /Widths [600] /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R>>"
                .to_string(),
        ],
        "(A)",
        &shared_program(),
        65,
        &Limits::default(),
    );
    assert!(
        plain >= 256 * std::mem::size_of::<Option<Vec<u8>>>(),
        "selection rules in the count: {plain}"
    );
}

//
//
//
#[test]
fn encoding_names_held_per_font() {
    let font = "<</Type /Font /Subtype /TrueType /BaseFont /PdfeTestSans /FirstChar 65 \
                /LastChar 65 /Widths [600] /Encoding 9 0 R /FontDescriptor 6 0 R>>";
    let run = |k: usize, encoding: String, limits: &Limits| {
        let mut extra = shared_program();
        extra.push((9, encoding.into_bytes()));
        pick_all(&vec![font.to_string(); k], "(A)", &extra, 65, limits)
    };
    let forms: [fn(&str) -> String; 2] = [
        |name| format!("/{name}"),
        |name| format!("<</Type /Encoding /BaseEncoding /{name}>>"),
    ];
    let long = "b".repeat(1000);
    for form in forms {
        let held_of = |name: &str| {
            let (results, _, held) = run(4, form(name), &Limits::default());
            assert!(results.iter().all(Result::is_ok), "{results:?}");
            held
        };
        assert_eq!(
            held_of(&long) - held_of("b"),
            4 * (long.len() - 1),
            "the name {} in the count for every font",
            form("…")
        );
        let limits = Limits::default();
        let (results, _, held) = run(256, form(&"b".repeat(4 << 20)), &limits);
        assert!(
            results.contains(&Err(Refusal::Limit {
                what: "held",
                limit: limits.held as u64
            })),
            "bomb {}: {:?}",
            form("…"),
            results.last()
        );
        assert!(held <= limits.held, "{held}");
    }
}

/// A `CIDToGIDMap` by object: a shared map of N fonts is decompressed once per page; the work of
/// both decompression attempts (the output of all filters in the chain) counts in `programs`, the
/// stored beginning in `held`.
#[test]
fn cid_to_gid_map_once_per_object() {
    let size = fixture("pdfetest-sans.ttf").len() as u64;
    let inner = 1 << 20;
    let run = |k: u32, inner: usize, limits: &Limits| {
        let mut extra = shared_program();
        extra.push((
            9,
            common::stream(
                "/Filter [/RunLengthDecode /RunLengthDecode]",
                &double_run_length(inner),
            ),
        ));
        let mut dicts = Vec::new();
        for i in 0..k {
            extra.push((100 + i, cid_descendant(Some(9))));
            dicts.push(type0_with(100 + i));
        }
        pick_all(&dicts, "<0041>", &extra, 0x41, limits)
    };
    let (results, one, held_one) = run(1, inner, &Limits::default());
    assert_eq!(results, vec![Ok(())]);
    assert!(
        one.programs > size + inner as u64,
        "the map unpacking work in the count: {}",
        one.programs
    );
    // A filter of 128 KiB: the first attempt (budget 2·MAP_BYTES) succeeds, and its work is in the
    // count.
    let small = 1 << 17;
    let (results, first, _) = run(1, small, &Limits::default());
    assert_eq!(results, vec![Ok(())]);
    assert!(
        first.programs > size + small as u64,
        "the first attempt's work in the count: {}",
        first.programs
    );
    let (results, four, held_four) = run(4, inner, &Limits::default());
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(
        four.programs - one.programs,
        3 * size,
        "a map is one unpacking"
    );
    assert!(
        held_one >= 2 * 65_536,
        "the start of a map in the held count: {held_one}"
    );
    assert!(
        held_four - held_one < 2 * 65_536,
        "a map in the held count once: {held_one} → {held_four}"
    );
    let (results, _, _) = run(
        1,
        inner,
        &Limits {
            held: 100_000,
            ..Limits::default()
        },
    );
    assert_eq!(
        results,
        vec![Err(Refusal::Limit {
            what: "held",
            limit: 100_000
        })]
    );
    let (results, _, _) = run(
        1,
        inner,
        &Limits {
            programs: size + 100_000,
            ..Limits::default()
        },
    );
    assert_eq!(
        results,
        vec![Err(Refusal::Limit {
            what: "programs",
            limit: size + 100_000
        })]
    );
}

/// The glyph choice memory counts in `held`: 1 000 different codes of a CID font hold at least 1
/// 000 entries, and a `held` limit below that — `Limit`.
#[test]
fn picks_count_in_held() {
    let spec = FontSpec::type0(
        "LiberationSans",
        "/Subtype /CIDFontType2 /BaseFont /LiberationSans",
        Some(Embed::new(
            "FontFile2",
            "",
            liberation("LiberationSans-Regular"),
        )),
    );
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td <0024> Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let picks = |limits: &Limits| {
        let lib = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        fonts.program(&font).unwrap();
        let before = held(&fonts, &lib);
        for code in 1..=1000 {
            if let Err(e) = fonts.pick_glyph(&font, code) {
                return (before, Err((code, e)));
            }
        }
        (before, Ok(held(&fonts, &lib)))
    };
    let (before, after) = picks(&Limits::default());
    let after = after.unwrap();
    let entry = std::mem::size_of::<(u32, Pick)>();
    assert!(after - before >= 1000 * entry, "{before} → {after}");
    let limit = before + 500 * entry;
    let (_, refused) = picks(&Limits {
        held: limit,
        ..Limits::default()
    });
    assert!(
        matches!(
            refused,
            Err((code, Refusal::Limit { what: "held", .. })) if code <= 1000
        ),
        "{refused:?}"
    );
}

/// An outline at a saturated origin (principle 7): the outline shift to the origin `i64::MAX`,
/// `i64::MIN` (`Tm` 10³⁵ in the interpreter) saturates rather than overflows; at the origin (0, 0)
/// — the same outline without a shift.
#[test]
fn charpath_at_saturated_origin() {
    let spec = tt("pdfetest-sans.ttf", 32, "PdfeTestSans", WIN);
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let show = [12.0, 0.0, 0.0, -12.0, 36.0, 36.0];
    let plain = fonts
        .charpath(&font, u32::from(b'H'), show, 72, [0, 0])
        .unwrap();
    assert!(!plain.is_empty());
    let far = fonts
        .charpath(&font, u32::from(b'H'), show, 72, [i64::MAX, i64::MIN])
        .unwrap();
    let points = |segs: &[Seg]| -> Vec<[i64; 2]> {
        segs.iter()
            .flat_map(|s| match *s {
                Seg::Move(p) | Seg::Line(p) => vec![p],
                Seg::Cubic(a, b, c) => vec![a, b, c],
            })
            .collect()
    };
    let expected: Vec<[i64; 2]> = points(&plain)
        .into_iter()
        .map(|p| [p[0].saturating_add(i64::MAX), p[1].saturating_add(i64::MIN)])
        .collect();
    assert_eq!(points(&far), expected);
}

/// A filter after a known one and another unknown name keep `pdf.unsupported`; a descendant of
/// `/Type0` with the same stream opens what its twin without the program opens. Catches
/// `ifpdf-font` still decoding the stream, the predicate applied beyond the measured shapes and
/// the gate left for simple fonts.
///
///
///
#[test]
fn undecodable_program_opens_the_substitute_of_the_twin() {
    let dict = format!("/Subtype /TrueType /BaseFont /BCDEEE+Unknown-Regular {WIN}");
    let program = |filter: &str| {
        Some(Embed::new(
            "FontFile2",
            &format!(" /Filter {filter}"),
            b"not a font program ".repeat(20),
        ))
    };
    let twin = program_of(FontSpec::simple(&dict, 32, None)).unwrap();
    let case = program_of(FontSpec::simple(&dict, 32, program("/XXXDecode"))).unwrap();
    assert!(twin.substitute.is_some());
    assert_eq!(
        (case.format, case.substitute, case.how),
        (twin.format, twin.substitute, twin.how)
    );
    let unsupported = |spec: FontSpec| match program_of(spec) {
        Err(Refusal::Pdf(error)) => error.kind == ifpdf_model::ErrorKind::Unsupported,
        _ => false,
    };
    assert!(unsupported(FontSpec::simple(
        &dict,
        32,
        program("[/FlateDecode /XXXDecode]")
    )));
    assert!(unsupported(FontSpec::simple(
        &dict,
        32,
        program("/YYYDecode")
    )));
    // A `/CIDFontType2` descendant with the same stream opens what its twin without the
    // program opens.
    let cid = "/Subtype /CIDFontType2 /BaseFont /Unknown \
               /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let twin = program_of(FontSpec::type0("Unknown", cid, None)).unwrap();
    let case = program_of(FontSpec::type0("Unknown", cid, program("/XXXDecode"))).unwrap();
    assert_eq!(
        (case.format, case.substitute, case.how),
        (twin.format, twin.substitute, twin.how)
    );
}

/// A page of the first font of `spec` showing `<41>`, opened with the stop variant of the gs
/// reading (`-dPDFSTOPONERROR`).
fn doc_stop(spec: &FontSpec) -> ifpdf_model::Document {
    let bytes = pdf(spec, "BT /F1 12 Tf 10 15 Td <41> Tj ET", 200, 100);
    ifpdf_model::Document::open_gs_reading_stop(
        ifpdf_model::Bytes::from(bytes),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .unwrap()
}

/// The program of the first font of `spec`, the document opened with the stop variant of the gs
/// reading (`-dPDFSTOPONERROR`).
fn program_of_stop(spec: FontSpec) -> Result<ifpdf_font::Program, Refusal> {
    let doc = doc_stop(&spec);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.program(&font)
}

/// The other measured shapes read as the same font without a program, with the fault: class A — a
/// `/FontFile` without `eexec`, a `/Type1C` cut at a third, a `/CIDFontType2` and a
/// `/CIDFontType0` cut at a third (the CJK substitute), a `/FontFile3 /OpenType` cut at a third;
/// class B — an empty `/FontFile3 /Type1C` and `/FontFile`, a broken zlib header under
/// `/FontFile2`, `/FontFile` and `/FontFile3 /Type1C`, and a `/FontFile3` of two fonts under
/// `/Type1`, `/TrueType` and `/MMType1`, as `/Type1C` and as `/OpenType`. Two fonts under
/// `/CIDFontType0`, as `/CIDFontType0C` (`cff_cid0`, `mf_j`) and as `/OpenType` (`cff_otf_cid0`),
/// are class A. With the stop variant of the gs reading class A keeps `Broken` and class B opens
/// the substitute. Another filter's decode error, and Flate data that fail after a valid zlib
/// header, keep the refusal. Catches a shape left refused, given another substitute or a wider
/// list, a wrong holder or key in a row, and D1 under the stop variant.
///
///
///
#[test]
fn broken_program_shapes_open_the_substitute_of_the_twin() {
    let ls = fixture("pdfetest-sans.ttf");
    let cff = fixture("type1c-2048.cff");
    let type1 = format!("/Subtype /Type1 /BaseFont /FooSans {WIN}");
    let truetype = format!("/Subtype /TrueType /BaseFont /FooSans {WIN}");
    let cid = "/Subtype /CIDFontType2 /BaseFont /FooSans \
               /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let mut no_eexec = b"%!PS-AdobeFont-1.0: FooSans 001.000\n".to_vec();
    no_eexec.extend((0..600u32).map(|i| (i * 37 + 11) as u8));
    let mut zlib = vec![0u8, 0];
    zlib.extend(b"not a zlib stream ".repeat(20));
    let hex: Vec<u8> = zlib
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .chain(*b">")
        .collect();
    let otf = fixture("otf-cff.otf");
    let cid_cff = fixture("cid-fdarray.cff");
    let cid0 = "/Subtype /CIDFontType0 /BaseFont /FooSans \
                /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>";
    let simple = |dict: &str, embed| FontSpec::simple(dict, 32, embed);
    let master = format!("/Subtype /MMType1 /BaseFont /FooSans {WIN}");
    let two = cff_of(&[b"Foo", b"Bar"]);
    let two_otf = sfnt_of(&otf, &[b"CFF "], &[(b"CFF ", two.clone())]);
    let several = |dict: &str, sub: &str, data: &[u8]| {
        let embed = Some(Embed::new(
            "FontFile3",
            &format!("/Subtype /{sub}"),
            data.to_vec(),
        ));
        let of = |embed| match dict == cid0 {
            true => FontSpec::type0("FooSans", dict, embed),
            false => simple(dict, embed),
        };
        (of(embed), of(None), "several fonts in CFF", dict == cid0)
    };
    let cases: [(FontSpec, FontSpec, &str, bool); 18] = [
        several(&type1, "OpenType", &two_otf),
        several(&truetype, "OpenType", &two_otf),
        several(&master, "OpenType", &two_otf),
        several(&master, "Type1C", &two),
        several(cid0, "CIDFontType0C", &two),
        several(cid0, "OpenType", &two_otf),
        (
            simple(
                &truetype,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C",
                    cff_of(&[b"Foo", b"Bar"]),
                )),
            ),
            simple(&truetype, None),
            "several fonts in CFF",
            false,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C",
                    cff_of(&[b"Foo", b"Bar"]),
                )),
            ),
            simple(&type1, None),
            "several fonts in CFF",
            false,
        ),
        (
            simple(
                &truetype,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /OpenType",
                    otf[..otf.len() / 3].to_vec(),
                )),
            ),
            simple(&truetype, None),
            "OpenType: CFF table past the end",
            true,
        ),
        (
            simple(&type1, Some(Embed::new("FontFile", "", no_eexec))),
            simple(&type1, None),
            "Type 1: no eexec",
            true,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C",
                    cff[..cff.len() / 3].to_vec(),
                )),
            ),
            simple(&type1, None),
            "CFF: INDEX past the end of the program",
            true,
        ),
        (
            FontSpec::type0(
                "FooSans",
                cid,
                Some(Embed::new("FontFile2", "", ls[..ls.len() / 3].to_vec())),
            ),
            FontSpec::type0("FooSans", cid, None),
            "sfnt: table past the end of the program",
            true,
        ),
        (
            FontSpec::type0(
                "FooSans",
                cid0,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /CIDFontType0C",
                    cid_cff[..cid_cff.len() / 3].to_vec(),
                )),
            ),
            FontSpec::type0("FooSans", cid0, None),
            "CFF: INDEX past the end of the program",
            true,
        ),
        (
            simple(
                &type1,
                Some(Embed::new("FontFile3", "/Subtype /Type1C", Vec::new())),
            ),
            simple(&type1, None),
            "empty font program",
            false,
        ),
        (
            simple(&type1, Some(Embed::new("FontFile", "", Vec::new()))),
            simple(&type1, None),
            "empty font program",
            false,
        ),
        (
            simple(
                &truetype,
                Some(Embed::new(
                    "FontFile2",
                    " /Filter /FlateDecode",
                    zlib.clone(),
                )),
            ),
            simple(&truetype, None),
            "the stream does not decode",
            false,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile",
                    " /Filter /FlateDecode",
                    zlib.clone(),
                )),
            ),
            simple(&type1, None),
            "the stream does not decode",
            false,
        ),
        (
            simple(
                &type1,
                Some(Embed::new(
                    "FontFile3",
                    "/Subtype /Type1C /Filter /FlateDecode",
                    zlib,
                )),
            ),
            simple(&type1, None),
            "the stream does not decode",
            false,
        ),
    ];
    for (case, twin, fault, class_a) in cases {
        let twin = program_of(twin).unwrap();
        assert!(twin.substitute.is_some(), "{fault}");
        let p = program_of(case.clone()).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, Some(fault)),
        );
        match program_of_stop(case) {
            Err(Refusal::Broken(why)) => assert!(class_a && why == fault, "{fault}: {why}"),
            Ok(p) => assert!(!class_a && p.unread == Some(fault), "{fault}"),
            other => panic!("{fault}: {other:?}"),
        }
    }
    // Class B is `/FlateDecode` alone with a broken zlib header (`bk_flate_bad`): data of another
    // filter that do not decode, Flate data under a chain, and a valid header followed by a
    // stored block (RFC 1951 §3.2.4) and a block of the reserved type 3 (§3.2.3), not measured,
    // keep the refusal.
    let part = &ls[..4096];
    let mut late = vec![0x78, 0x01, 0x00];
    late.extend((part.len() as u16).to_le_bytes());
    late.extend((!(part.len() as u16)).to_le_bytes());
    late.extend(part);
    late.push(0x07);
    for (filter, data) in [
        ("/ASCII85Decode", b"{{{{ not ASCII85 ~>".to_vec()),
        ("[/ASCIIHexDecode /FlateDecode]", hex),
        ("/FlateDecode", late),
    ] {
        let embed = Embed::new("FontFile2", &format!(" /Filter {filter}"), data);
        match program_of(simple(&truetype, Some(embed))) {
            Err(Refusal::Pdf(e)) => assert_eq!(e.kind, ifpdf_model::ErrorKind::Malformed),
            other => panic!("{filter}: {other:?}"),
        }
    }
}

/// `EBLC` and `EBDT` with glyph 1 as an 8 × 8 black square at 8 ppem.
///
fn bitmap_tables() -> [(&'static [u8; 4], Vec<u8>); 2] {
    let glyph = [vec![8, 8, 0, 8, 8], vec![0xFF; 8]].concat();
    let ebdt = [vec![0, 2, 0, 0], glyph.clone()].concat();
    let be32 = |v: u32| v.to_be_bytes().to_vec();
    let ist = [vec![0, 1, 0, 1], be32(4), be32(0), be32(glyph.len() as u32)].concat();
    let array = [vec![0, 1, 0, 1], be32(8), ist].concat();
    let line = [8, 0, 8, 0, 0, 0, 0, 0, 8, 0, 0, 0];
    let eblc = [
        vec![0, 2, 0, 0],
        be32(1),
        be32(56),
        be32(array.len() as u32),
        be32(1),
        be32(0),
        line.to_vec(),
        line.to_vec(),
        vec![0, 1, 0, 1, 8, 8, 1, 1],
        array,
    ]
    .concat();
    [(b"EBLC", eblc), (b"EBDT", ebdt)]
}

/// `program` whose glyphs but glyph 0 have no outline: every `loca` entry past the second is as the
/// second.
fn notdef_alone(program: &[u8]) -> Vec<u8> {
    let be = |at: usize, n: usize| {
        program[at..at + n]
            .iter()
            .fold(0usize, |v, &b| (v << 8) | usize::from(b))
    };
    let table = |tag: &[u8; 4]| {
        (0..be(4, 2))
            .map(|i| 12 + 16 * i)
            .find(|&r| &program[r..r + 4] == tag)
            .map(|r| (be(r + 8, 4), be(r + 12, 4)))
            .unwrap()
    };
    let entry = if be(table(b"head").0 + 50, 2) == 0 {
        2
    } else {
        4
    };
    let (loca, len) = table(b"loca");
    let mut out = program.to_vec();
    for at in (loca + 2 * entry..loca + len).step_by(entry) {
        out.copy_within(loca + entry..loca + 2 * entry, at);
    }
    out
}

/// `program` without the sfnt tables `drop`, the table directory rebuilt.
fn sfnt_without(program: &[u8], drop: &[&[u8; 4]]) -> Vec<u8> {
    sfnt_of(program, drop, &[])
}

/// `program` without the sfnt tables `drop` and with the tables `add`, the table directory rebuilt.
fn sfnt_of(program: &[u8], drop: &[&[u8; 4]], add: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let be = |at: usize, n: usize| {
        program[at..at + n]
            .iter()
            .fold(0usize, |v, &b| (v << 8) | usize::from(b))
    };
    let tables: Vec<(&[u8], &[u8])> = (0..be(4, 2))
        .map(|i| 12 + 16 * i)
        .map(|r| {
            (
                &program[r..r + 4],
                &program[be(r + 8, 4)..be(r + 8, 4) + be(r + 12, 4)],
            )
        })
        .filter(|(tag, _)| !drop.iter().any(|d| d.as_slice() == *tag))
        .chain(
            add.iter()
                .map(|(tag, data)| (tag.as_slice(), data.as_slice())),
        )
        .collect();
    let n = tables.len();
    let shift = usize::BITS - 1 - n.leading_zeros();
    let range = (1usize << shift) * 16;
    let mut out = program[..4].to_vec();
    for v in [n, range, shift as usize, n * 16 - range] {
        out.extend((v as u16).to_be_bytes());
    }
    let mut body = Vec::new();
    let start = 12 + 16 * n;
    for (tag, data) in &tables {
        out.extend(*tag);
        out.extend([0; 4]);
        out.extend(((start + body.len()) as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend(*data);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    out.extend(body);
    out
}

/// A CFF of the fonts `names`: each `.notdef` and a square `A` (SID 34) of width 600.
///
fn cff_of(names: &[&[u8]]) -> Vec<u8> {
    fn index(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        out.push(4);
        let mut off = 1u32;
        out.extend(off.to_be_bytes());
        for item in items {
            off += item.len() as u32;
            out.extend(off.to_be_bytes());
        }
        out.extend(items.concat());
        out
    }
    let int5 = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    // nominalWidthX 0; charset format 0 with SID 34; Type 2 `600 endchar` and
    // `600 150 250 rmoveto 0 300 300 0 0 -300 rlineto endchar`.
    let private = vec![139, 21];
    let charset = vec![0, 0, 34];
    let glyphs = vec![
        vec![248, 236, 14],
        vec![
            248, 236, 247, 42, 247, 142, 21, 139, 247, 192, 247, 192, 139, 139, 251, 192, 5, 14,
        ],
    ];
    let top = |c: usize, s: usize, p: usize| {
        [
            int5(c),
            vec![15],
            int5(s),
            vec![17],
            int5(private.len()),
            int5(p),
            vec![18],
        ]
        .concat()
    };
    let name_index = index(&names.iter().map(|n| n.to_vec()).collect::<Vec<_>>());
    let top_len = index(&vec![top(0, 0, 0); names.len()]).len();
    let start = 4 + name_index.len() + top_len + 4;
    let (mut tops, mut tail) = (Vec::new(), Vec::new());
    for _ in names {
        let c = start + tail.len();
        tail.extend(&charset);
        let s = start + tail.len();
        tail.extend(index(&glyphs));
        let p = start + tail.len();
        tail.extend(&private);
        tops.push(top(c, s, p));
    }
    [
        vec![1, 0, 4, 4],
        name_index,
        index(&tops),
        vec![0, 0, 0, 0],
        tail,
    ]
    .concat()
}

/// `t1.pfb` with `block` inserted before `currentdict end` of its clear-text segment, the PFB
/// segment length fixed.
fn t1_with(block: &[u8]) -> Vec<u8> {
    let data = fixture("t1.pfb");
    let n = u32::from_le_bytes(data[2..6].try_into().unwrap()) as usize;
    let clear = &data[6..6 + n];
    let at = clear
        .windows(15)
        .position(|w| w == b"currentdict end")
        .unwrap();
    let mut out = data[..2].to_vec();
    out.extend(((n + block.len()) as u32).to_le_bytes());
    out.extend(&clear[..at]);
    out.extend(block);
    out.extend(&clear[at..]);
    out.extend(&data[6 + n..]);
    out
}

/// A Type 1 program: `.notdef` empty and `A` the square 150 250 300 300, both of width 600;
/// `matrix` in the clear text, `inside` in `Private`, `after` after the glyphs, where the font
/// dictionary is on the operand stack.
fn t1_program(matrix: &str, inside: &str, after: &str) -> Vec<u8> {
    fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
        [0; 4]
            .iter()
            .chain(plain)
            .map(|&p| {
                let c = p ^ (r >> 8) as u8;
                r = u16::from(c)
                    .wrapping_add(r)
                    .wrapping_mul(52845)
                    .wrapping_add(22719);
                c
            })
            .collect()
    }
    let number = |v: i32| -> Vec<u8> {
        match v {
            -107..=107 => vec![(v + 139) as u8],
            108.. => vec![((v - 108) >> 8) as u8 + 247, ((v - 108) & 255) as u8],
            _ => vec![((-v - 108) >> 8) as u8 + 251, ((-v - 108) & 255) as u8],
        }
    };
    let op = |args: &[i32], code: u8| -> Vec<u8> {
        let mut out: Vec<u8> = args.iter().flat_map(|&v| number(v)).collect();
        out.push(code);
        out
    };
    let square = [
        op(&[0, 600], 13),
        op(&[150, 250], 21),
        op(&[0, 300], 5),
        op(&[300, 0], 5),
        op(&[0, -300], 5),
        vec![9, 14],
    ]
    .concat();
    let notdef = [op(&[0, 600], 13), vec![14]].concat();
    let mut private = format!(
        "dup /Private 8 dict dup begin\n\
         /RD{{string currentfile exch readstring pop}}executeonly def\n\
         /ND{{noaccess def}}executeonly def\n/NP{{noaccess put}}executeonly def\n\
         /BlueValues [] def\n{inside}/password 5839 def\n/lenIV 4 def\n/Subrs 0 array ND\n\
         2 index /CharStrings 2 dict dup begin\n"
    )
    .into_bytes();
    for (name, body) in [(".notdef", &notdef), ("A", &square)] {
        let code = encrypt(body, 4330);
        private.extend(format!("/{name} {} RD ", code.len()).bytes());
        private.extend(code);
        private.extend(b" ND\n");
    }
    private.extend(
        format!(
            "end\nend\nreadonly put\nnoaccess put\n{after}\
             dup /FontName get exch definefont pop\nmark currentfile closefile\n"
        )
        .bytes(),
    );
    let mut out = format!(
        "%!PS-AdobeFont-1.0: PdfeSquare 001.000\n16 dict begin\n/FontName /PdfeSquare def\n\
         /Encoding StandardEncoding def\n/PaintType 0 def\n/FontType 1 def\n{matrix}\
         /FontBBox {{0 0 1000 1000}} readonly def\ncurrentdict end\ncurrentfile eexec\n"
    )
    .into_bytes();
    out.extend(encrypt(&private, 55665));
    out.extend([vec![b'0'; 512], b"\ncleartomark\n".to_vec()].concat());
    out
}

/// A `/FontMatrix` in the encrypted part of a Type 1 program: one defined in `Private` leaves the
/// clear-text matrix (`fm_in`); one put into the font dictionary after the glyphs is its last
/// definition, by the standard where gs takes the clear-text one (`fm_put`) or draws nothing
/// without it (`fm_putonly`, measure `p3f_f1`); one in `Private` alone is taken, as gs (`fm_only`).
/// Each against the program with that matrix in the clear text. Catches the encrypted matrix
/// refused or read as the last one wherever it stands, and the note or the repair text lost.
///
#[test]
fn encrypted_font_matrix_is_the_last_definition_of_the_font() {
    let m = |scale: &str, end: &str| format!("/FontMatrix [{scale} 0 0 {scale} 0 0] {end}\n");
    let clear = |scale: &str| m(scale, "readonly def");
    let of = |program: Vec<u8>| {
        let spec = FontSpec::simple(
            "/Subtype /Type1 /BaseFont /PdfeSquare",
            32,
            Some(Embed::new("FontFile", "", program)),
        );
        let bytes = pdf(&spec, "BT /F1 24 Tf 10 15 Td (A) Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let show = [24.0, 0.0, 0.0, -24.0, 36.0, 36.0];
        let path = fonts
            .charpath(&font, u32::from(b'A'), show, 72, [0, 0])
            .unwrap();
        let repaired = fonts.program(&font).unwrap().repaired;
        (path, fonts.by_standard().len(), repaired)
    };
    let (one, two) = (
        of(t1_program(&clear("0.001"), "", "")),
        of(t1_program(&clear("0.002"), "", "")),
    );
    assert_eq!((one.1, one.2, two.1, two.2), (0, None, 0, None));
    assert_ne!(one.0, two.0);
    let private = m("0.002", "def");
    assert_eq!(of(t1_program(&clear("0.001"), &private, "")), one);
    let put = "dup ".to_string() + &m("0.002", "readonly put");
    // The put alone too: gs draws nothing of it (`fm_putonly`).
    for matrix in [&clear("0.001"), ""] {
        assert_eq!(
            of(t1_program(matrix, "", &put)),
            (two.0.clone(), 1, None),
            "{matrix}"
        );
    }
    assert_eq!(
        of(t1_program("", &private, "")),
        (two.0, 0, Some(PRIVATE_MATRIX))
    );
}

/// `/WeightVector`, under `/Type1` and `/MMType1`, reads as the same font without a program; under
/// the stop variant of the gs reading, every measured `/Flags` value takes the substitute of an
/// unknown name with flags 32 (0, 4, 6, 33, 96 besides 32 and 34). `/Blend` alone under `/MMType1`
/// opens the program. Catches `/Blend` taken as the trigger, the `/Type1` program still drawn, the
/// stop variant drawing the font's own twin or refusing a flags value, and an MMType1 `/Blend`
/// program still refused.
///
///
#[test]
fn weight_vector_programs_open_the_substitute_of_the_twin() {
    let wv = t1_with(b"/WeightVector [0.5 0.5] def\n");
    let bo = t1_with(b"/Blend 3 dict dup begin /Private 1 dict def end readonly def\n");
    let spec = |sub: &str, base: &str, flags: u32, data: Option<&Vec<u8>>| {
        FontSpec::simple(
            &format!("/Subtype /{sub} /BaseFont /{base}"),
            flags,
            data.map(|d| Embed::new("FontFile", "", d.clone())),
        )
    };
    let unknown = program_of(spec("Type1", "FooMM", 32, None)).unwrap();
    let why = Some(ifpdf_font::WEIGHT_VECTOR);
    for sub in ["Type1", "MMType1"] {
        let twin = program_of(spec(sub, "Times-Bold", 34, None)).unwrap();
        assert_ne!(twin.substitute, unknown.substitute);
        let p = program_of(spec(sub, "Times-Bold", 34, Some(&wv))).unwrap();
        assert_eq!(
            (p.format, p.substitute, p.how, p.unread),
            (twin.format, twin.substitute, twin.how, why),
            "{sub}"
        );
        for flags in [34, 0, 4, 6, 33, 96] {
            let stop = program_of_stop(spec(sub, "Times-Bold", flags, Some(&wv))).unwrap();
            assert_eq!(
                (stop.format, stop.substitute, stop.how, stop.unread),
                (unknown.format, unknown.substitute, unknown.how, why),
                "{sub} {flags}"
            );
        }
    }
    let p = program_of(spec("MMType1", "FooMM", 32, Some(&bo))).unwrap();
    assert_eq!((p.format, p.masters, p.unread), (Format::Type1, true, None));
}

/// Two `/WeightVector` programs (`/Times-Bold`, flags 34) drawn in turn with a cache for one face
/// reopen, after each eviction, the substitute of an unknown name with flags 32, as on their first
/// read. Catches a reopen that takes the font's own twin.
///
#[test]
fn weight_vector_programs_reopen_the_unknown_substitute() {
    let wv = t1_with(b"/WeightVector [0.5 0.5] def\n");
    let spec = |base: &str, flags: u32, data: Option<&Vec<u8>>| {
        FontSpec::simple(
            &format!("/Subtype /Type1 /BaseFont /{base}"),
            flags,
            data.map(|d| Embed::new("FontFile", "", d.clone())),
        )
    };
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let m = [24 << 16, 0, 0, 24 << 16];
    let glyph = |doc: &ifpdf_model::Document| {
        let mut fonts = Fonts::new(doc, &lib, &Limits::default()).unwrap();
        fonts.glyph_at(&first_font(doc), 0x41, m, 300)
    };
    let unknown = glyph(&doc_stop(&spec("FooMM", 32, None)));
    assert!(unknown.is_ok(), "{:?}", unknown.err());
    let twin = glyph(&doc_stop(&spec("Times-Bold", 34, None)));
    assert!(twin != unknown, "the twin draws another glyph");
    let doc = doc_stop(&spec("Times-Bold", 34, Some(&wv)));
    let fonts2 = [first_font(&doc), first_font(&doc)];
    let cycle = |limits: &Limits| {
        let mut fonts = Fonts::new(&doc, &lib, limits).unwrap();
        for i in 0..6usize {
            let g = fonts.glyph_at(&fonts2[i % 2], 0x41, m, 300);
            assert!(g == unknown, "call {i}: not the glyph of the unknown name");
        }
        fonts.spent().programs
    };
    let once = cycle(&Limits::default());
    let reopened = cycle(&Limits {
        cache: 1,
        ..Limits::default()
    });
    assert!(reopened > once, "{reopened} > {once}");
}

/// The path of `H` of a non-embedded Helvetica at 40 000 and 100 000 pt, whose char_tm is past
/// 16.16, is the path at 20 000 and 25 000 pt, within 16.16, scaled by 2 and 4. Catches the
/// overflow left refused or drawn at another scale.
///
#[test]
fn glyph_past_16_16_is_the_outline_scaled() {
    let spec = FontSpec {
        dict: "/Subtype /Type1 /BaseFont /Helvetica".to_string(),
        flags: None,
        embed: None,
        cid: None,
    };
    let bytes = pdf(&spec, "BT /F1 12 Tf 10 15 Td (H) Tj ET", 200, 100);
    let doc = open(&bytes);
    let font = first_font(&doc);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let matrix = fonts.program(&font).unwrap().matrix;
    let show = |size: f32| [size, 0.0, 0.0, size, 0.0, 0.0];
    for (big, small, k) in [(4e4, 2e4, 2), (1e5, 2.5e4, 4)] {
        assert!(ifpdf_font::char_tm(matrix, show(big), 72u32).is_none());
        assert!(ifpdf_font::char_tm(matrix, show(small), 72u32).is_some());
        let up = |p: [i64; 2]| [k * p[0], k * p[1]];
        let scaled: Vec<Seg> = fonts
            .charpath(&font, u32::from(b'H'), show(small), 72u32, [0, 0])
            .unwrap()
            .into_iter()
            .map(|s| match s {
                Seg::Move(p) => Seg::Move(up(p)),
                Seg::Line(p) => Seg::Line(up(p)),
                Seg::Cubic(a, b, c) => Seg::Cubic(up(a), up(b), up(c)),
            })
            .collect();
        let path = fonts
            .charpath(&font, u32::from(b'H'), show(big), 72u32, [0, 0])
            .unwrap();
        assert!(!path.is_empty());
        assert_eq!(path, scaled, "{big}");
        match fonts.glyph(&font, u32::from(b'H'), show(big), 72u32) {
            Ok(GlyphImage::Outline(outline)) => assert_eq!(outline, path, "{big}"),
            other => panic!("{big}: {other:?}"),
        }
    }
}

/// An OpenType `CFF2` program: glyph 1 (`'A'` in `cmap` 3,1) is the 150 250 300 300 square
/// matching `t1_program`.
fn cff2_otf() -> (Vec<u8>, Vec<u8>) {
    fn index2(items: &[Vec<u8>]) -> Vec<u8> {
        if items.is_empty() {
            return 0u32.to_be_bytes().to_vec();
        }
        let mut out = (items.len() as u32).to_be_bytes().to_vec();
        out.push(4);
        let mut off = 1u32;
        out.extend(off.to_be_bytes());
        for item in items {
            off += item.len() as u32;
            out.extend(off.to_be_bytes());
        }
        out.extend(items.concat());
        out
    }
    let int = |v: i32| -> Vec<u8> {
        match v {
            -107..=107 => vec![(v + 139) as u8],
            108..=1131 => vec![((v - 108) >> 8) as u8 + 247, ((v - 108) & 255) as u8],
            -1131..=-108 => vec![((-v - 108) >> 8) as u8 + 251, ((-v - 108) & 255) as u8],
            _ => [&[255u8][..], &v.to_be_bytes()].concat(),
        }
    };
    let int5 = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    let square = [
        int(150),
        int(250),
        vec![0x15],
        int(0),
        int(300),
        int(300),
        int(0),
        int(0),
        int(-300),
        vec![0x05],
    ]
    .concat();
    let gsubr = index2(&[]);
    let charstrings = index2(&[[int(0), int(0), vec![0x15]].concat(), square]);
    let private = [int(50), vec![0x0a]].concat();
    let top_len = 13usize;
    let cs_off = 5 + top_len + gsubr.len();
    let fd_off = cs_off + charstrings.len();
    let fd_len = index2(&[vec![0; 11]]).len();
    let priv_off = fd_off + fd_len;
    let top = [int5(cs_off), vec![0x11], int5(fd_off), vec![0x0c, 0x24]].concat();
    assert_eq!(top.len(), top_len);
    let fdarray = index2(&[[int5(private.len()), int5(priv_off), vec![0x12]].concat()]);
    let cff2 = [
        vec![2, 0, 5],
        (top_len as u16).to_be_bytes().to_vec(),
        top,
        gsubr,
        charstrings,
        fdarray,
        private,
    ]
    .concat();

    let mut head = [0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[16..18].copy_from_slice(&0x000Bu16.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..42].copy_from_slice(&1000u16.to_be_bytes());
    head[42..44].copy_from_slice(&1000u16.to_be_bytes());
    head[46..48].copy_from_slice(&8u16.to_be_bytes());
    head[48..50].copy_from_slice(&2u16.to_be_bytes());

    let mut hhea = [0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&900i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[10..12].copy_from_slice(&600u16.to_be_bytes());
    hhea[18..20].copy_from_slice(&1000i16.to_be_bytes());
    hhea[20..22].copy_from_slice(&1i16.to_be_bytes());
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes());

    let maxp = [0x0000_5000u32.to_be_bytes().as_slice(), &2u16.to_be_bytes()].concat();
    let hmtx = [
        600u16.to_be_bytes(),
        0u16.to_be_bytes(),
        600u16.to_be_bytes(),
        0u16.to_be_bytes(),
    ]
    .concat();

    // cmap format 4 mapping 0x41 ('A') -> GID 1.
    let delta = ((1i32 - 0x41) as u16).to_be_bytes();
    let sub: Vec<u8> = [
        4u16.to_be_bytes().as_slice(),
        &32u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &4u16.to_be_bytes(),
        &4u16.to_be_bytes(),
        &1u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0x41u16.to_be_bytes(),
        &0xFFFFu16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0x41u16.to_be_bytes(),
        &0xFFFFu16.to_be_bytes(),
        &delta,
        &1u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0u16.to_be_bytes(),
    ]
    .concat();
    let cmap = [
        0u16.to_be_bytes().as_slice(),
        &1u16.to_be_bytes(),
        &3u16.to_be_bytes(),
        &1u16.to_be_bytes(),
        &12u32.to_be_bytes(),
        &sub,
    ]
    .concat();

    let mut post = [0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    post[8..10].copy_from_slice(&(-100i16).to_be_bytes());
    post[10..12].copy_from_slice(&50i16.to_be_bytes());
    let name = [0u16.to_be_bytes(), 0u16.to_be_bytes(), 6u16.to_be_bytes()].concat();

    let tables: [(&[u8; 4], &[u8]); 8] = [
        (b"CFF2", &cff2),
        (b"cmap", &cmap),
        (b"head", &head),
        (b"hhea", &hhea),
        (b"hmtx", &hmtx),
        (b"maxp", &maxp),
        (b"name", &name),
        (b"post", &post),
    ];
    let n = tables.len() as u16;
    let es = (u16::BITS - 1 - n.leading_zeros()) as u16;
    let sr = (1u16 << es) * 16;
    let mut out = b"OTTO".to_vec();
    out.extend(n.to_be_bytes());
    out.extend(sr.to_be_bytes());
    out.extend(es.to_be_bytes());
    out.extend((n * 16 - sr).to_be_bytes());
    let mut off = 12 + 16 * usize::from(n);
    let mut body = Vec::new();
    for (tag, data) in tables {
        let mut padded = data.to_vec();
        while padded.len() % 4 != 0 {
            padded.push(0);
        }
        let csum = padded
            .as_chunks::<4>()
            .0
            .iter()
            .fold(0u32, |acc, &c| acc.wrapping_add(u32::from_be_bytes(c)));
        out.extend(tag);
        out.extend(csum.to_be_bytes());
        out.extend((off as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        off += padded.len();
        body.extend(padded);
    }
    out.extend(body);
    (out, cff2)
}

/// OpenType `CFF2` under `/TrueType`, `/Type1`, and `/CIDFontType0` draws the same outline as
/// `sq_t1`, records only Table 125 in `by_standard()`, and bare/truncated `CFF2` stays
/// `Refusal::Broken`.
#[test]
fn open_type_cff2() {
    let (otf, bare_cff2) = cff2_otf();
    let sq_t1 = t1_program("/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n", "", "");
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let show = [24.0f32, 0.0, 0.0, 24.0, 0.0, 0.0];

    let outline_of = |spec: FontSpec, code: u32| {
        let bytes = pdf(&spec, "BT /F1 24 Tf 10 40 Td (A) Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let path = fonts.charpath(&font, code, show, 72u32, [0, 0]).unwrap();
        let glyph24 = fonts.glyph(&font, code, show, 72u32).unwrap();
        let by_std = fonts.by_standard();
        let program = fonts.program(&font).unwrap().clone();
        (path, glyph24, by_std, program)
    };

    let (sq_path, sq_glyph24, sq_std, _) = outline_of(
        FontSpec::simple(
            "/Subtype /Type1 /BaseFont /FooSq",
            32,
            Some(Embed::new("FontFile", "", sq_t1)),
        ),
        u32::from(b'A'),
    );
    assert!(!sq_path.is_empty());
    assert!(sq_std.is_empty(), "{sq_std:?}");

    let same_sq = |got: &[Seg], label: &str| {
        assert_eq!(got.len(), sq_path.len(), "{label}");
        // `sq_t1` encodes `0.001 * 24` in 16.16 `char_tm` (1573) whereas `cff2_otf` keeps
        // identity `char_tm` and divides by `upem = 1000` in FreeType: at most 1/64 px (4 units in
        // 24.8) rounding difference.
        let pts = |segs: &[Seg]| -> Vec<[i64; 2]> {
            segs.iter()
                .flat_map(|s| match *s {
                    Seg::Move(p) | Seg::Line(p) => vec![p],
                    Seg::Cubic(a, b, c) => vec![a, b, c],
                })
                .collect()
        };
        for (a, b) in pts(got).into_iter().zip(pts(&sq_path)) {
            assert!(
                (a[0] - b[0]).abs() <= 4 && (a[1] - b[1]).abs() <= 4,
                "{label}: {a:?} vs {b:?}"
            );
        }
    };

    let (c2_tt, c2_tt_g24, tt_std, tt_prog) = outline_of(
        FontSpec::simple(
            &format!("/Subtype /TrueType /BaseFont /ZzSq {WIN}"),
            32,
            Some(Embed::new("FontFile3", "/Subtype /OpenType", otf.clone())),
        ),
        u32::from(b'A'),
    );
    same_sq(&c2_tt, "c2_tt");
    assert_eq!(c2_tt_g24, sq_glyph24);
    assert_eq!(tt_prog.format, Format::TrueType);
    assert!(!tt_prog.mismatch);
    assert_eq!(
        tt_std,
        vec!["OpenType CFF2 font program (ISO 32000-2 Table 125)"]
    );

    let (c2_t1, c2_t1_g24, t1_std, t1_prog) = outline_of(
        FontSpec::simple(
            "/Subtype /Type1 /BaseFont /ZzSq",
            32,
            Some(Embed::new("FontFile3", "/Subtype /OpenType", otf.clone())),
        ),
        u32::from(b'A'),
    );
    same_sq(&c2_t1, "c2_t1");
    assert_eq!(c2_t1_g24, sq_glyph24);
    assert!(!t1_prog.mismatch);
    assert_eq!(
        t1_std,
        vec!["OpenType CFF2 font program (ISO 32000-2 Table 125)"]
    );

    let (c2_cid0, c2_cid0_g24, cid0_std, cid0_prog) = outline_of(
        FontSpec::type0(
            "ZzSq",
            "/Subtype /CIDFontType0 /BaseFont /ZzSq",
            Some(Embed::new("FontFile3", "/Subtype /OpenType", otf.clone())),
        ),
        1,
    );
    same_sq(&c2_cid0, "c2_cid0");
    assert_eq!(c2_cid0_g24, sq_glyph24);
    assert!(!cid0_prog.mismatch);
    assert_eq!(
        cid0_std,
        vec!["OpenType CFF2 font program (ISO 32000-2 Table 125)"]
    );

    let broken = |spec: FontSpec, label: &str| {
        let bytes = pdf(&spec, "BT /F1 24 Tf 10 40 Td (A) Tj ET", 200, 100);
        let doc = open(&bytes);
        let font = first_font(&doc);
        let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        assert!(
            matches!(fonts.program(&font), Err(Refusal::Broken(_))),
            "{label}: {:?}",
            fonts.program(&font)
        );
    };
    broken(
        FontSpec::simple(
            "/Subtype /Type1 /BaseFont /BareCff2",
            32,
            Some(Embed::new("FontFile3", "/Subtype /Type1C", bare_cff2)),
        ),
        "bare CFF2",
    );
    let trunc_otf = otf[..otf.len() - 4].to_vec();
    broken(
        FontSpec::simple(
            &format!("/Subtype /TrueType /BaseFont /TruncCff2 {WIN}"),
            32,
            Some(Embed::new("FontFile3", "/Subtype /OpenType", trunc_otf)),
        ),
        "truncated CFF2",
    );
}

/// A valid TrueType holding bitmap strikes (`EBLC`/`EBDT`) and a `.notdef`-only `glyf` outline
/// (`nds_box` of `p3f_rev_gen.py`) produces the exact outline of the no-strikes twin (`ndo_box`)
/// on initial open and after face-cache eviction; `bm_tt` (no `glyf`) still returns
/// `Refusal::Broken("TrueType: no glyf table, bitmaps only")`.
#[test]
fn notdef_only_truetype_with_bitmap_strikes_matches_no_strikes_twin() {
    fn build_sfnt(tables: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut sorted = tables.to_vec();
        sorted.sort_by_key(|(t, _)| *t);
        let n = sorted.len() as u16;
        let es = (u16::BITS - 1 - n.leading_zeros()) as u16;
        let sr = (1u16 << es) * 16;
        let mut out = vec![0, 1, 0, 0];
        out.extend(n.to_be_bytes());
        out.extend(sr.to_be_bytes());
        out.extend(es.to_be_bytes());
        out.extend((n * 16 - sr).to_be_bytes());
        let mut off = 12 + 16 * usize::from(n);
        let mut body = Vec::new();
        for (tag, data) in sorted {
            let mut padded = data.to_vec();
            while padded.len() % 4 != 0 {
                padded.push(0);
            }
            let csum = padded
                .as_chunks::<4>()
                .0
                .iter()
                .fold(0u32, |acc, &c| acc.wrapping_add(u32::from_be_bytes(c)));
            out.extend(tag);
            out.extend(csum.to_be_bytes());
            out.extend((off as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            off += padded.len();
            body.extend(padded);
        }
        out.extend(body);
        out
    }

    let mut head = [0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[16..18].copy_from_slice(&0x000Bu16.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..44].copy_from_slice(&[3, 232, 3, 232]);
    head[46..50].copy_from_slice(&[0, 8, 0, 2]);

    let mut hhea = [0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..8].copy_from_slice(&[3, 132, 255, 56]);
    hhea[10..12].copy_from_slice(&600u16.to_be_bytes());
    hhea[18..22].copy_from_slice(&[3, 232, 0, 1]);
    hhea[34..36].copy_from_slice(&2u16.to_be_bytes());

    let hmtx = [
        600u16.to_be_bytes(),
        0u16.to_be_bytes(),
        600u16.to_be_bytes(),
        0u16.to_be_bytes(),
    ]
    .concat();
    let delta = ((1i32 - 0x41) as u16).to_be_bytes();
    let sub: Vec<u8> = [
        4u16.to_be_bytes().as_slice(),
        &32u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &4u16.to_be_bytes(),
        &4u16.to_be_bytes(),
        &1u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0x41u16.to_be_bytes(),
        &0xFFFFu16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0x41u16.to_be_bytes(),
        &0xFFFFu16.to_be_bytes(),
        &delta,
        &1u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &0u16.to_be_bytes(),
    ]
    .concat();
    let cmap = [
        0u16.to_be_bytes().as_slice(),
        &1u16.to_be_bytes(),
        &3u16.to_be_bytes(),
        &1u16.to_be_bytes(),
        &12u32.to_be_bytes(),
        &sub,
    ]
    .concat();
    let mut post = [0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    post[8..12].copy_from_slice(&[255, 156, 0, 50]);
    let name = [0u16.to_be_bytes(), 0u16.to_be_bytes(), 6u16.to_be_bytes()].concat();

    let glyph_bm = [
        8u8, 8, 0, 8, 8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    ];
    let ebdt = [0u8, 2, 0, 0]
        .into_iter()
        .chain(glyph_bm)
        .collect::<Vec<u8>>();
    let ist = [
        1u16.to_be_bytes().as_slice(),
        &1u16.to_be_bytes(),
        &4u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &(glyph_bm.len() as u32).to_be_bytes(),
    ]
    .concat();
    let array = [
        1u16.to_be_bytes().as_slice(),
        &1u16.to_be_bytes(),
        &8u32.to_be_bytes(),
        &ist,
    ]
    .concat();
    let line: [u8; 12] = [8, 0, 8, 0, 0, 0, 0, 0, 8, 0, 0, 0];
    let size = [
        56u32.to_be_bytes().as_slice(),
        &(array.len() as u32).to_be_bytes(),
        &1u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &line,
        &line,
        &[0, 1, 0, 1, 8, 8, 1, 1],
    ]
    .concat();
    let eblc = [
        2u16.to_be_bytes().as_slice(),
        &0u16.to_be_bytes(),
        &1u32.to_be_bytes(),
        &size,
        &array,
    ]
    .concat();

    let mut maxp = [0u8; 32];
    maxp[0..6].copy_from_slice(&[0, 1, 0, 0, 0, 2]);
    maxp[6..8].copy_from_slice(&4u16.to_be_bytes());
    maxp[8..10].copy_from_slice(&1u16.to_be_bytes());
    maxp[14..16].copy_from_slice(&1u16.to_be_bytes());

    // `.notdef` box (100, 100) .. (500, 700), padded to 4 bytes; glyph 1 empty.
    let mut glyf = [
        1i16.to_be_bytes().as_slice(),
        &100i16.to_be_bytes(),
        &100i16.to_be_bytes(),
        &500i16.to_be_bytes(),
        &700i16.to_be_bytes(),
        &3u16.to_be_bytes(),
        &0u16.to_be_bytes(),
        &[1, 1, 1, 1],
        &100i16.to_be_bytes(),
        &0i16.to_be_bytes(),
        &400i16.to_be_bytes(),
        &0i16.to_be_bytes(),
        &100i16.to_be_bytes(),
        &600i16.to_be_bytes(),
        &0i16.to_be_bytes(),
        &(-600i16).to_be_bytes(),
    ]
    .concat();
    while glyf.len() % 4 != 0 {
        glyf.push(0);
    }
    let half = (glyf.len() / 2) as u16;
    let loca = [0u16.to_be_bytes(), half.to_be_bytes(), half.to_be_bytes()].concat();

    let ndo_box = build_sfnt(&[
        (b"head", &head),
        (b"hhea", &hhea),
        (b"maxp", &maxp),
        (b"hmtx", &hmtx),
        (b"cmap", &cmap),
        (b"post", &post),
        (b"name", &name),
        (b"glyf", &glyf),
        (b"loca", &loca),
    ]);
    let nds_box = build_sfnt(&[
        (b"head", &head),
        (b"hhea", &hhea),
        (b"maxp", &maxp),
        (b"hmtx", &hmtx),
        (b"cmap", &cmap),
        (b"post", &post),
        (b"name", &name),
        (b"glyf", &glyf),
        (b"loca", &loca),
        (b"EBLC", &eblc),
        (b"EBDT", &ebdt),
    ]);
    let bm_tt = build_sfnt(&[
        (b"head", &head),
        (b"hhea", &hhea),
        (b"maxp", &maxp),
        (b"hmtx", &hmtx),
        (b"cmap", &cmap),
        (b"post", &post),
        (b"name", &name),
        (b"EBLC", &eblc),
        (b"EBDT", &ebdt),
    ]);

    let lib = Library::new(&Limits::default().freetype).unwrap();
    let show = [24.0f32, 0.0, 0.0, 24.0, 0.0, 0.0];

    let spec = |prog: Vec<u8>| {
        FontSpec::simple(
            "/Subtype /TrueType /BaseFont /ZzSans",
            4,
            Some(Embed::new("FontFile2", "", prog)),
        )
    };

    let twin_doc = open(&pdf(
        &spec(ndo_box),
        "BT /F1 24 Tf 10 40 Td (B) Tj ET",
        200,
        100,
    ));
    let twin_font = first_font(&twin_doc);
    let mut twin_fonts = Fonts::new(&twin_doc, &lib, &Limits::default()).unwrap();
    let twin_path = twin_fonts
        .charpath(&twin_font, u32::from(b'B'), show, 72u32, [0, 0])
        .unwrap();
    assert!(!twin_path.is_empty());

    let nds_spec = spec(nds_box);
    let nds_doc = open(&pdf(&nds_spec, "BT /F1 24 Tf 10 40 Td (B) Tj ET", 200, 100));
    let nds_font = first_font(&nds_doc);
    let mut nds_fonts = Fonts::new(&nds_doc, &lib, &Limits::default()).unwrap();
    let nds_path = nds_fonts
        .charpath(&nds_font, u32::from(b'B'), show, 72u32, [0, 0])
        .unwrap();
    assert_eq!(nds_path, twin_path);

    // Eviction reopen: two fonts in a 1-byte face cache force `face()` to evict and reopen `nds_box`.
    let two_doc = open(&pdf_fonts(
        &[
            "<</Type /Font /Subtype /TrueType /BaseFont /ZzSans /FontDescriptor 6 0 R>>".into(),
            "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>".into(),
        ],
        "(B)",
        &[
            (
                6,
                b"<</Type /FontDescriptor /FontName /ZzSans /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 900 /Descent 0 /CapHeight 700 /StemV 80 /FontFile2 7 0 R>>".to_vec(),
            ),
            (
                7,
                {
                    let d = nds_spec.embed.unwrap().data;
                    let mut s = format!("<< /Length1 {} /Length {} >>stream\n", d.len(), d.len()).into_bytes();
                    s.extend_from_slice(&d);
                    s.extend_from_slice(b"\nendstream");
                    s
                },
            ),
        ],
    ));
    let two = page_fonts(&two_doc);
    assert_eq!(two.len(), 2);
    let mut evict = Fonts::new(
        &two_doc,
        &lib,
        &Limits {
            cache: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(
        evict
            .charpath(&two[0], u32::from(b'B'), show, 72u32, [0, 0])
            .unwrap(),
        twin_path
    );
    let once = evict.spent().programs;
    assert!(
        !evict
            .charpath(&two[1], u32::from(b'B'), show, 72u32, [0, 0])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        evict
            .charpath(&two[0], u32::from(b'B'), show, 72u32, [0, 0])
            .unwrap(),
        twin_path
    );
    assert!(
        evict.spent().programs > once,
        "eviction reopen must re-strip"
    );

    let bm_doc = open(&pdf(
        &spec(bm_tt),
        "BT /F1 24 Tf 10 40 Td (A) Tj ET",
        200,
        100,
    ));
    let bm_font = first_font(&bm_doc);
    let mut bm_fonts = Fonts::new(&bm_doc, &lib, &Limits::default()).unwrap();
    assert_eq!(
        bm_fonts.program(&bm_font),
        Err(Refusal::Broken("TrueType: no glyf table, bitmaps only"))
    );
}
