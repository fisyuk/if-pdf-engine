//! Substitution of a non-embedded CID font and a CID without a glyph: glyph choice by the gs rule
//! from a measurement — relations of two paths to one glyph.
//!

mod common;

use common::{cid_descendant, open, page_fonts, pdf_fonts, shared_program, stream};
use ifpdf_content::Substitute;
use ifpdf_font::{Fonts, Library, Limits, Pick, cidtable, cjk};
use ifpdf_freetype::Face;

/// The glyph of Unicode `u` in the substitution font (Unicode cmap, FreeType's choice); none — 0.
fn cjk_gid(u: u32) -> u32 {
    let lib = Library::new(&Limits::default().freetype).unwrap();
    let mut face = Face::new(&lib, cjk::bytes().unwrap()).unwrap();
    face.char_index(u).unwrap()
}

/// A non-embedded Type0 (`/Encoding` — `encoding` as is: a name or a reference), a CIDFontType`t`
/// descendant with ROS Adobe-`ordering`, a `/ToUnicode` (object 9) — if `tounicode`; `extra` —
/// other objects (10…).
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
    if let Some(body) = tounicode {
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
