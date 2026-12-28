//! Substitution of a non-embedded CID font and a CID without a glyph: glyph choice by the gs rule
//! from a measurement — relations of two paths to one glyph.
//!

mod common;

use common::{
    cid_descendant, fixture, open, page_fonts, pdf_fonts, shared_program, stream, type0_with,
};
use ifpdf_content::{Glyph, Substitute};
use ifpdf_font::{Fonts, Library, Limits, Pick, Refusal, cidtable, cjk};
use ifpdf_freetype::Face;
use ifpdf_model::Warning;

/// The glyph of Unicode `u` in the substitution font (Unicode cmap, FreeType's choice); none — 0.
fn cjk_gid(u: u32) -> u32 {
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut face = Face::new(&lib, cjk::bytes().unwrap()).unwrap();
    face.char_index(u).unwrap()
}

/// A non-embedded Type0 (`/Encoding` — `encoding` as is: a name or a reference), a CIDFontType`t`
/// descendant with ROS Adobe-`ordering`, a `/ToUnicode` (object 9) — if `tounicode`; `extra` —
/// other objects (10…, or 9 instead of `tounicode`).
fn doc_of(
    encoding: &str,
    ordering: &str,
    t: u8,
    tounicode: Option<&str>,
    show: &str,
    extra: &[(u32, Vec<u8>)],
) -> Vec<u8> {
    let tu = tounicode.map_or(String::new(), |_| " /ToUnicode 9 0 R".into());
    let font = format!(
        "<</Type /Font /Subtype /Type0 /BaseFont /KozMinPr6N-Regular /Encoding {encoding} \
         /DescendantFonts [8 0 R]{tu}>>"
    );
    let mut objects = vec![
        (
            8,
            format!(
                "<</Type /Font /Subtype /CIDFontType{t} /BaseFont /KozMinPr6N-Regular \
                 /CIDSystemInfo <</Registry (Adobe) /Ordering ({ordering}) /Supplement 0>> \
                 /FontDescriptor 6 0 R /DW 1000>>"
            )
            .into_bytes(),
        ),
        (
            6,
            b"<</Type /FontDescriptor /FontName /KozMinPr6N-Regular /Flags 4 \
              /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 880 /Descent -120 \
              /CapHeight 700 /StemV 80>>"
                .to_vec(),
        ),
    ];
    if let Some(body) = tounicode.filter(|_| extra.iter().all(|(n, _)| *n != 9)) {
        objects.push((9, stream("", body.as_bytes())));
    }
    objects.extend(extra.iter().cloned());
    pdf_fonts(&[font], show, &objects)
}

fn tounicode(pairs: &[(&str, &str)]) -> String {
    let body: String = pairs
        .iter()
        .map(|(c, u)| format!("<{c}> <{u}>\n"))
        .collect();
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n1 begincodespacerange\n\
         <0000> <FFFF>\nendcodespacerange\n{} beginbfchar\n{body}endbfchar\nendcmap\n",
        pairs.len()
    )
}

/// The font and the glyph choice for the code `raw` (two-byte) of a non-embedded font.
fn pick(bytes: &[u8], cid: u32, raw: u64) -> (Pick, bool) {
    let doc = open(bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let blank = fonts.cid_code(&font, cid, raw, 2).unwrap();
    (fonts.pick_glyph(&font, cid).unwrap(), blank)
}

/// The text of the two-byte codes `codes` of an `Identity-H` font, and the warnings of the chain.
fn text(bytes: &[u8], codes: &[u32]) -> (String, Vec<Warning>) {
    let doc = open(bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let mut out = Vec::new();
    for &code in codes {
        let glyph = Glyph {
            code,
            raw: code.into(),
            len: 2,
            matrix: None,
            width: None,
            gs: None,
        };
        fonts.unicode(&font, &glyph, &mut out).unwrap();
    }
    (out.into_iter().collect(), fonts.text_warnings())
}

/// A non-embedded CID — the PDFE CJK Sans program (R7): the file, the kind of substitution.
#[test]
fn unembedded_cid_is_cjk() {
    let bytes = doc_of("/UniJIS-UCS2-H", "Japan1", 0, None, "<0041>", &[]);
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    assert_eq!(font.substitute, Some(Substitute::Cjk));
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    let program = fonts.program(&font).unwrap();
    assert_eq!(program.substitute, Some(cjk::FILE));
    assert_eq!(program.how, Some(Substitute::Cjk));
    assert_eq!(Substitute::Cjk.file(), Some(cjk::FILE));
}

/// Without `/ToUnicode`: a Uni-CMap code → CID → the CID list → the glyph of the same Unicode as
/// the font's cmap (two paths to one glyph), for both descendant types and for `Identity-H` with
/// the same ROS.
#[test]
fn table_gives_glyph_of_unicode() {
    let cmap = ifpdf_content::cmap::load_predefined("UniJIS-UCS2-H")
        .unwrap()
        .unwrap();
    for u in [0x41u32, 0x3042, 0x65E5, 0x30A2] {
        let cid = cmap.mapped(&(u as u16).to_be_bytes()).unwrap();
        let want = cjk_gid(u);
        assert!(want > cjk::PAD, "U+{u:04X} in the set");
        for t in [0, 2] {
            let bytes = doc_of(
                "/UniJIS-UCS2-H",
                "Japan1",
                t,
                None,
                &format!("<{u:04X}>"),
                &[],
            );
            let (p, blank) = pick(&bytes, cid, u64::from(u));
            assert_eq!(
                (p, blank),
                (
                    Pick {
                        gid: want,
                        draw: true
                    },
                    false
                ),
                "U+{u:04X} t{t}"
            );
            let bytes = doc_of(
                "/Identity-H",
                "Japan1",
                t,
                None,
                &format!("<{cid:04X}>"),
                &[],
            );
            assert_eq!(
                pick(&bytes, cid, u64::from(cid)).0.gid,
                want,
                "Identity-H U+{u:04X}"
            );
        }
    }
    // Japan1 CID 7892 keeps the glyph of the first value of its list, not that of its text; the
    // substitution font has both.
    let (list, text) = (cjk_gid(0xFE31), cjk_gid(0x2015));
    assert!(list > cjk::PAD && text > cjk::PAD && list != text);
    let bytes = doc_of("/Identity-H", "Japan1", 0, None, "<1ED4>", &[]);
    assert_eq!(pick(&bytes, 7892, 7892).0.gid, list);
}

/// The text of a CID, a CID or more per rule of `fonts/cid2text/make.py`; the values are those of
/// `Adobe-<ordering>-UCS2` and of the `Uni*-UCS2` CMaps (ISO 32000-2 §9.10.2).
#[test]
fn text_of_cid() {
    let rows: &[(&str, &[(u32, &str)])] = &[
        (
            "GB1",
            &[
                (0, ""),
                (982, "\u{516B}"),
                (4918, "\u{8C00}"),
                (7716, " "),
                (22048, "\u{20087}"),
                (30284, ""),
            ],
        ),
        ("CNS1", &[(124, ""), (551, "\u{5E7A}"), (16466, "\u{51E2}")]),
        (
            "Japan1",
            &[
                (93, "|"),
                (323, "|"),
                (325, "\u{203E}"),
                (7892, "\u{2015}"),
                (8189, "sec"),
                (8422, "\u{585A}"),
                (8436, "\u{5BEC}"),
                (14690, "\u{6C3A}"),
                (23059, "\u{32FF}"),
            ],
        ),
        ("Korea1", &[(8059, "\u{2013}"), (8207, "((")]),
        ("KR", &[(3000, "\u{D7A3}")]),
        ("Identity", &[(34, "")]),
    ];
    for (ordering, texts) in rows {
        for (cid, want) in *texts {
            assert_eq!(
                cidtable::text(ordering.as_bytes(), *cid),
                (!want.is_empty()).then_some(*want),
                "{ordering} CID {cid}"
            );
        }
    }
}

/// All characters of the text of a CID reach the text of the glyph.
#[test]
fn text_of_cid_is_whole() {
    let bytes = doc_of("/Identity-H", "Japan1", 0, None, "<1FFD>", &[]);
    let (text, _) = text(&bytes, &[8189]);
    assert_eq!(text, "sec");
}

/// `/ToUnicode` goes first: code → destination Unicode → glyph, bypassing the table; a destination
/// longer than two bytes — empty; the code not in `/ToUnicode` — the table.
#[test]
fn tounicode_first() {
    let tu = tounicode(&[("0041", "0042"), ("0043", "D83CDD00"), ("0044", "4E000041")]);
    let bytes = doc_of(
        "/UniJIS-UCS2-H",
        "Japan1",
        2,
        Some(&tu),
        "<004100430044>",
        &[],
    );
    let cmap = ifpdf_content::cmap::load_predefined("UniJIS-UCS2-H")
        .unwrap()
        .unwrap();
    let cid = |u: u16| cmap.mapped(&u.to_be_bytes()).unwrap();
    assert_eq!(pick(&bytes, cid(0x41), 0x41).0.gid, cjk_gid(0x42));
    assert_eq!(
        pick(&bytes, cid(0x43), 0x43),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    assert_eq!(
        pick(&bytes, cid(0x44), 0x44),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    let bytes = doc_of("/UniJIS-UCS2-H", "Japan1", 2, Some(&tu), "<0045>", &[]);
    assert_eq!(pick(&bytes, cid(0x45), 0x45).0.gid, cjk_gid(0x45));
}

/// `/UseCMap` of a `/ToUnicode` (ISO 32000-2 Table 118): the entries of the map over those of its
/// base at every level, for the text and for the glyph.
///
///
#[test]
fn tounicode_over_its_base() {
    let map = |num: u32, dict: &str, pairs: &[(&str, &str)]| {
        (num, stream(dict, tounicode(pairs).as_bytes()))
    };
    let own = |num: u32, dict: &str| map(num, dict, &[("0025", "0059")]);
    let base = |num: u32, dict: &str| map(num, dict, &[("0024", "0058"), ("0025", "005A")]);
    let junk = stream("/Type /CMap", b"junk bytes \x00\x01 not a cmap (((");
    const READING: &str = "pdf.gs_reading";
    type Case<'a> = (
        &'a str,
        Vec<(u32, Vec<u8>)>,
        &'a str,
        Option<(&'a str, u32)>,
    );
    let cases: Vec<Case<'_>> = vec![
        (
            "use",
            vec![own(9, "/UseCMap 10 0 R"), base(10, "")],
            "XY&",
            None,
        ),
        (
            "three",
            vec![
                map(9, "/UseCMap 10 0 R", &[]),
                own(10, "/UseCMap 11 0 R"),
                base(11, ""),
            ],
            "XY&",
            None,
        ),
        (
            "self",
            vec![own(9, "/UseCMap 9 0 R")],
            "$Y&",
            Some((READING, 9)),
        ),
        (
            "cycle",
            vec![own(9, "/UseCMap 10 0 R"), base(10, "/UseCMap 9 0 R")],
            "XY&",
            Some(("pdf.content", 10)),
        ),
        ("num", vec![own(9, "/UseCMap 5")], "$Y&", Some((READING, 9))),
        (
            "junk",
            vec![own(9, "/UseCMap 10 0 R"), (10, junk)],
            "$Y&",
            Some((READING, 10)),
        ),
        (
            "own2",
            vec![own(9, "/UseCMap 10 0 R"), base(10, "/UseCMap 10 0 R")],
            "XY&",
            Some((READING, 10)),
        ),
        (
            "foo",
            vec![own(9, "/UseCMap /Foo-H")],
            "$Y&",
            Some((READING, 9)),
        ),
        ("name", vec![own(9, "/UseCMap /Identity-H")], "$Y&", None),
    ];
    for (name, maps, want, warning) in cases {
        let bytes = doc_of(
            "/Identity-H",
            "Identity",
            2,
            Some(""),
            "<002400250026>",
            &maps,
        );
        let (text, warnings) = text(&bytes, &[0x24, 0x25, 0x26]);
        assert_eq!(text, want, "{name}");
        let got: Vec<_> = warnings
            .iter()
            .map(|w| (w.code, w.object.map_or(0, |id| id.num)))
            .collect();
        assert_eq!(got, Vec::from_iter(warning), "{name}: {warnings:?}");
        if want == "XY&" {
            for (cid, c) in [(0x24, 'X'), (0x25, 'Y')] {
                let gid = pick(&bytes, cid, cid.into()).0.gid;
                assert_eq!(gid, cjk_gid(c.into()), "{name}: glyph of {c}");
            }
        }
    }
}

/// The work of decoding a `/ToUnicode` chain counts into `programs`. Two Flate filters with a large
/// middle and a small end, `<0024>` to X, as the base of many maps, whole or broken after the
/// middle, and as the map of each font, broken; and a base with a large input and no output: empty
/// stored blocks, white space that ends without EOD (a failure). The limit of eight middles is met
/// at the eighth decoding, however many fonts there are. The same maps over a base of the same
/// entries with a small middle are all read. The maps are asked by `code_of`, which opens no font
/// program: a substitute would count into the same limit. Fonts over one program with the same
/// middle, asked for a glyph, meet it by the eighth too.
#[test]
fn tounicode_work_is_counted() {
    const MIDDLE: usize = 1 << 18;
    let flate = |data: &[u8]| {
        let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        std::io::Write::write_all(&mut out, data).unwrap();
        out.finish().unwrap()
    };
    // Empty stored blocks (RFC 1951, 3.2.4) before the data: a middle of `blocks` bytes or more.
    let pack = |blocks: usize, broken: bool, data: &[u8]| {
        let mut middle = flate(data);
        middle.splice(2..2, [0, 0, 0, 0xFF, 0xFF].repeat(blocks.div_ceil(5)));
        if broken {
            // The reserved block type after the empty blocks.
            middle.truncate(2 + blocks.div_ceil(5) * 5);
            middle.push(7);
        }
        flate(&middle)
    };
    let map = |blocks: usize, broken: bool, pairs: &[(&str, &str)]| {
        pack(blocks, broken, tounicode(pairs).as_bytes())
    };
    // The code of X in the maps read before the first refusal, the refusal and the work of the page.
    let run = |count: u32, (dict, own): (&str, &[u8]), (filter, base): (&str, &[u8])| {
        let mut objects = vec![(9, stream(filter, base))];
        let mut fonts = Vec::new();
        for i in 0..count {
            objects.push((100 + i, stream(dict, own)));
            fonts.push(format!(
                "<</Type /Font /Subtype /Type0 /BaseFont /F /Encoding /Identity-H \
                 /DescendantFonts [<</Type /Font /Subtype /CIDFontType2 /BaseFont /F \
                 /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>>>>] \
                 /ToUnicode {} 0 R>>",
                100 + i
            ));
        }
        let bytes = pdf_fonts(&fonts, "<0024>", &objects);
        let doc = open(&bytes);
        let limits = Limits {
            programs: 8 * MIDDLE as u64,
            ..Limits::default()
        };
        let lib = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
        let mut codes = Vec::new();
        let mut refused = None;
        let shown = page_fonts(&doc);
        assert_eq!(shown.len(), count as usize);
        for font in &shown {
            match fonts.code_of(font, 'X') {
                Ok(code) => codes.push(code.map(|(raw, _)| raw)),
                Err(e) => refused = refused.or(Some(e)),
            }
        }
        (codes, refused, fonts.spent().programs)
    };
    let twice = "/Filter [/FlateDecode /FlateDecode]";
    let own = tounicode(&[("0025", "0059")]);
    let over = ("/UseCMap 9 0 R", own.as_bytes());
    let pairs = [("0024", "0058")];
    let whole = map(MIDDLE, false, &pairs);
    let broken = map(MIDDLE, true, &pairs);
    let mut empty = flate(b"");
    empty.splice(2..2, [0, 0, 0, 0xFF, 0xFF].repeat(MIDDLE / 5 + 1));
    let white = vec![b' '; MIDDLE];
    for (name, own, base, code) in [
        ("base", over, (twice, &whole[..]), Some(0x24)),
        ("broken base", over, (twice, &broken[..]), None),
        (
            "broken map",
            (twice, &broken[..]),
            (twice, &whole[..]),
            None,
        ),
        (
            "empty base",
            over,
            ("/Filter /FlateDecode", &empty[..]),
            None,
        ),
        (
            "white space",
            over,
            ("/Filter /ASCIIHexDecode", &white[..]),
            None,
        ),
    ] {
        let (codes, refused, work) = run(12, own, base);
        assert_eq!(codes, [code; 7], "{name}");
        let limit = 8 * MIDDLE as u64;
        let what = "programs";
        assert_eq!(refused, Some(Refusal::Limit { what, limit }), "{name}");
        assert_eq!(run(24, own, base).2, work, "{name}: work of the page");
    }
    let (codes, refused, _) = run(24, over, (twice, &map(0, false, &pairs)));
    assert_eq!((codes, refused), (vec![Some(0x24); 24], None));

    // The font program: the same two filters over a TrueType program.
    let glyphs = |blocks: usize| {
        let mut objects = shared_program();
        objects[1].1 = stream(twice, &pack(blocks, false, &fixture("pdfetest-sans.ttf")));
        objects.push((8, cid_descendant(None)));
        let bytes = pdf_fonts(&vec![type0_with(8); 12], "<0024>", &objects);
        let doc = open(&bytes);
        let limits = Limits {
            programs: 8 * MIDDLE as u64,
            ..Limits::default()
        };
        let lib = Library::new(&limits.freetype).unwrap();
        let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
        let shown = page_fonts(&doc);
        assert_eq!(shown.len(), 12);
        let pick = |font| fonts.pick_glyph(font, 0x24).map(|pick| pick.gid);
        shown.iter().map(pick).collect::<Vec<_>>()
    };
    let picks = glyphs(MIDDLE);
    let drawn = picks.iter().take_while(|pick| **pick == Ok(0x24)).count();
    assert!((1..8).contains(&drawn), "font program: {picks:?}");
    let limit = 8 * MIDDLE as u64;
    let what = "programs";
    let refused = vec![Err(Refusal::Limit { what, limit }); 12 - drawn];
    assert_eq!(picks[drawn..], refused, "font program");
    assert_eq!(glyphs(0), vec![Ok(0x24); 12], "font program, small middle");
}

/// A CID's glyph is held by the first code on a page: a second code of the same CID with a
/// different `/ToUnicode` gets the first one's glyph (measurement, 'Step 3.2'), in another render
/// of the page — its own.
#[test]
fn first_code_holds_cid() {
    let tu = tounicode(&[("0001", "0042"), ("0002", "0043")]);
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        1 begincidrange\n<0001> <0002> 34\nendcidrange\nendcmap\n";
    let bytes = doc_of(
        "10 0 R",
        "Japan1",
        2,
        Some(&tu),
        "<00010002>",
        &[(10, stream("", cmap.as_bytes()))],
    );
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.cid_code(&font, 34, 1, 2).unwrap();
    fonts.cid_code(&font, 34, 2, 2).unwrap();
    assert_eq!(fonts.pick_glyph(&font, 34).unwrap().gid, cjk_gid(0x42));
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    fonts.cid_code(&font, 34, 2, 2).unwrap();
    assert_eq!(fonts.pick_glyph(&font, 34).unwrap().gid, cjk_gid(0x43));
}

/// A CID list with no Unicode of the font — empty (gs does not draw `.notdef`); no list
/// (Adobe-Identity, the '-' exception) — GID = CID: in 1…PAD empty, past it — the font's glyph.
#[test]
fn no_glyph_is_blank() {
    let lib = ifpdf_freetype::Library::new(&Limits::default().freetype).unwrap();
    let mut face = Face::new(&lib, cjk::bytes().unwrap()).unwrap();
    let lists = cidtable::lists(b"Japan1").unwrap();
    let missing = (1..=cjk::PAD)
        .find(|&cid| {
            lists
                .get(cid)
                .is_some_and(|l| l.iter().all(|&u| face.char_index(u).unwrap() == 0))
        })
        .unwrap();
    let bytes = doc_of(
        "/Identity-H",
        "Japan1",
        0,
        None,
        &format!("<{missing:04X}>"),
        &[],
    );
    assert_eq!(
        pick(&bytes, missing, u64::from(missing)),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
    // The exception 'Japan1 8719 -': the base has a list, gs has none (GID = CID, empty).
    assert!(lists.get(8719).is_none());
    let bytes = doc_of("/Identity-H", "Japan1", 0, None, "<220F>", &[]);
    assert_eq!(
        pick(&bytes, 8719, 8719),
        (
            Pick {
                gid: 8719,
                draw: true
            },
            true
        )
    );
    let bytes = doc_of("/Identity-H", "Identity", 2, None, "<9C40>", &[]);
    let n = face.num_glyphs();
    assert_eq!(
        pick(&bytes, 40_000, 40_000),
        (
            Pick {
                gid: 40_000,
                draw: true
            },
            false
        )
    );
    let past = 65_000;
    assert!(past >= n);
    assert_eq!(
        pick(&bytes, past, past.into()),
        (
            Pick {
                gid: 0,
                draw: false
            },
            true
        )
    );
}

/// Rollback A6 'the CID → Unicode table removed' (GID = CID) on all CIDs 0…[`cjk::PAD`] of four ROS
/// (`Identity-H`, no `/ToUnicode` — the 'none' cases of check 3.2): with the rollback each CID is
/// drawn as an empty substitution glyph, without it a glyph is visible only for CIDs with a list —
/// the rollback fails exactly them.
#[test]
fn rollback_no_table() {
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let rollback = Limits {
        no_cid_table: true,
        ..Limits::default()
    };
    for ordering in ["Japan1", "GB1", "CNS1", "Korea1"] {
        let lists = cidtable::lists(ordering.as_bytes()).unwrap();
        let bytes = doc_of("/Identity-H", ordering, 0, None, "<0000>", &[]);
        let doc = open(&bytes);
        let font = page_fonts(&doc).remove(0);
        let mut table = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
        let mut gid_cid = Fonts::new(&doc, &lib, &rollback).unwrap();
        let mut failed = 0;
        for cid in 0..=cjk::PAD {
            assert!(
                gid_cid.cid_code(&font, cid, cid.into(), 2).unwrap(),
                "{ordering} CID {cid}: the rollback draws non-empty"
            );
            assert_eq!(gid_cid.pick_glyph(&font, cid).unwrap().gid, cid);
            if !table.cid_code(&font, cid, cid.into(), 2).unwrap() {
                assert!(
                    lists.get(cid).is_some(),
                    "{ordering} CID {cid}: a glyph without a list"
                );
                failed += 1;
            }
        }
        assert!(failed > 0, "{ordering}: the rollback failed nothing");
        eprintln!(
            "A6 'table removed', {ordering}: {failed} CID failed out of {}",
            cjk::PAD + 1
        );
    }
}

/// A CID without a glyph in an embedded CIDFontType2 with a notdef entry for the code (R2,
/// §9.7.6.3, para 1): the notdef-CID glyph and the 'by the standard' entry (gs — glyph 0; without a
/// notdef entry — `rules.rs`, `gid_past_num_glyphs`).
#[test]
fn cid_without_glyph_notdef() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
        1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
        1 begincidrange\n<7000> <7000> 28672\nendcidrange\n\
        1 beginnotdefrange\n<7000> <70FF> 36\nendnotdefrange\nendcmap\n";
    let font = "<</Type /Font /Subtype /Type0 /BaseFont /PdfeTestSans /Encoding 9 0 R \
        /DescendantFonts [8 0 R]>>"
        .to_string();
    let mut objects = vec![(9, stream("", cmap.as_bytes())), (8, cid_descendant(None))];
    objects.extend(shared_program());
    let bytes = pdf_fonts(&[font], "<7000>", &objects);
    let doc = open(&bytes);
    let font = page_fonts(&doc).remove(0);
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut fonts = Fonts::new(&doc, &lib, &Limits::default()).unwrap();
    assert!(!fonts.cid_code(&font, 28672, 0x7000, 2).unwrap());
    // Without `/CIDToGIDMap` — identity (Table 117): notdef-CID 36 — GID 36.
    assert_eq!(
        fonts.pick_glyph(&font, 28672).unwrap(),
        Pick {
            gid: 36,
            draw: true
        }
    );
    assert_eq!(fonts.by_standard().len(), 1);
}

/// A page prepares a substitute once: the first opening counts its length into `programs`,
/// each further one 128 KiB, or its length where that is smaller; the faces of one substitute
/// stay in the cache together.
#[test]
fn a_substitute_is_charged_once() {
    const REOPEN: u64 = 128 << 10;
    let size = cjk::bytes().unwrap().len() as u64;
    // Each call of `page_fonts` makes a font of its own: for `Fonts` they are different.
    let run = |font: &str, code: u32, n: usize, rounds: usize, programs: u64| {
        let doc = open(&pdf_fonts(
            &[font.to_string()],
            "<0022>",
            &[
                (8, cid_descendant(None)),
                (
                    6,
                    b"<</Type /FontDescriptor /FontName /X /Flags 4>>".to_vec(),
                ),
            ],
        ));
        let list: Vec<_> = (0..n).map(|_| page_fonts(&doc).remove(0)).collect();
        let lib = Library::new(&Limits::default().freetype).unwrap();
        let limits = Limits {
            programs,
            ..Limits::default()
        };
        let mut fonts = Fonts::new(&doc, &lib, &limits).unwrap();
        let mut spent = Vec::new();
        for _ in 0..rounds {
            for font in &list {
                if let Err(refusal) = fonts.metrics(font, code) {
                    return Err((spent.len(), refusal));
                }
                spent.push(fonts.spent().programs);
            }
        }
        Ok(spent)
    };
    let all = Limits::default().programs;
    let cid = type0_with(8);
    let limit = size + REOPEN;
    assert_eq!(
        run(&cid, 34, 3, 1, limit),
        Err((
            2,
            Refusal::Limit {
                what: "programs",
                limit
            }
        ))
    );
    let twenty = run(&cid, 34, 20, 2, all).unwrap();
    assert_eq!(twenty[19], size + 19 * REOPEN);
    assert_eq!(twenty[39], twenty[19], "every face is still in the cache");
    // The file of Symbol is smaller than 128 KiB.
    let symbol = std::fs::metadata(format!(
        "{}/fonts/symbol/PDFESymbol-Regular.pfa",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .len();
    let two = run(
        "<</Type /Font /Subtype /Type1 /BaseFont /Symbol>>",
        0x61,
        2,
        1,
        all,
    )
    .unwrap();
    assert_eq!(two, [symbol, 2 * symbol]);
}
