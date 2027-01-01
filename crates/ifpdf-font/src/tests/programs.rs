//! Font programs (R5; A3 'Programs'): bounds, an identity FontMatrix in CFF and Type 1, a bare CFF
//! from OpenType, the Reserved Font Name of the fixtures (R15).

use ifpdf_freetype::{LoadFlags, Segment};

use super::{face, fixture, library};
use crate::cff::{self, build_index, parse_dict, read_index};
use crate::program::{DEFAULT_MATRIX, Fault, Format, Key, prepare};
use crate::{sfnt, type1};

const CFF_FIXTURES: [&str; 3] = ["cff-nomatrix.cff", "type1c-2048.cff", "cid-fdarray.cff"];

/// A DICT parsed with the whole sum of a program.
fn dict(data: &[u8], start: usize, end: usize) -> Result<Vec<cff::Entry>, Fault> {
    parse_dict(data, start, end, &mut { cff::DICT_BYTES })
}

/// Top DICT entries: operator → operand values.
fn top(data: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let p = cff::parse(data).unwrap();
    p.entries
        .iter()
        .map(|e| (e.op, e.operands.iter().map(|o| o.value).collect()))
        .collect()
}

fn value(entries: &[(u16, Vec<f64>)], op: u16) -> Option<Vec<f64>> {
    entries
        .iter()
        .find(|(o, _)| *o == op)
        .map(|(_, v)| v.clone())
}

/// The bytes of a structure at an offset: a whole INDEX or `len` bytes.
fn at(data: &[u8], off: usize, len: Option<usize>) -> Vec<u8> {
    match len {
        Some(len) => data[off..off + len].to_vec(),
        None => data[off..read_index(data, off).unwrap().end].to_vec(),
    }
}

/// Every shifted offset of the new Top DICT and FDArray points to the same bytes as the old one;
/// other entries and the FontMatrix of the sub-fonts are the same; the Top DICT's FontMatrix is
/// identity; FreeType sees upem 1 and the same glyphs.
fn check_normalized(orig: &[u8]) {
    let n = cff::normalize(orig).unwrap();
    let (old, new) = (top(orig), top(&n.bytes));
    assert_eq!(value(&new, 1207), Some(vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
    for (op, values) in &old {
        if *op == 1207 {
            continue;
        }
        let now = value(&new, *op).unwrap_or_else(|| panic!("no operator {op}"));
        let off = |v: &[f64]| *v.last().unwrap() as usize;
        match op {
            15 if values[0] <= 2.0 => assert_eq!(&now, values, "charset 0–2 does not shift"),
            16 if values[0] <= 1.0 => assert_eq!(&now, values, "Encoding 0–1 does not shift"),
            15 | 16 | 1237 => assert_eq!(
                at(orig, off(values), Some(16)),
                at(&n.bytes, off(&now), Some(16))
            ),
            17 => assert_eq!(at(orig, off(values), None), at(&n.bytes, off(&now), None)),
            18 => {
                assert_eq!(values[0], now[0]);
                let size = values[0] as usize;
                assert_eq!(
                    at(orig, off(values), Some(size)),
                    at(&n.bytes, off(&now), Some(size))
                );
            }
            1236 => {
                let (o, w) = (
                    read_index(orig, off(values)).unwrap(),
                    read_index(&n.bytes, off(&now)).unwrap(),
                );
                assert_eq!(o.items.len(), w.items.len());
                for (&(s0, t0), &(s1, t1)) in o.items.iter().zip(&w.items) {
                    let d0 = dict(orig, s0, t0).unwrap();
                    let d1 = dict(&n.bytes, s1, t1).unwrap();
                    for (e0, e1) in d0.iter().zip(&d1) {
                        assert_eq!(e0.op, e1.op);
                        let v0: Vec<f64> = e0.operands.iter().map(|o| o.value).collect();
                        let v1: Vec<f64> = e1.operands.iter().map(|o| o.value).collect();
                        if e0.op == 18 {
                            let size = v0[0] as usize;
                            assert_eq!(
                                at(orig, v0[1] as usize, Some(size)),
                                at(&n.bytes, v1[1] as usize, Some(size)),
                                "the subfont's Private is shifted"
                            );
                        } else {
                            assert_eq!(
                                v0, v1,
                                "the subfont's FontMatrix and the rest do not change"
                            );
                        }
                    }
                }
            }
            _ => assert_eq!(&now, values, "operator {op}"),
        }
    }
    let lib = library();
    let (a, b) = (face(&lib, orig), face(&lib, &n.bytes));
    assert_eq!(b.units_per_em(), 1);
    assert_eq!(a.num_glyphs(), b.num_glyphs());
}

#[test]
fn cff_fontmatrix_rules() {
    for name in CFF_FIXTURES {
        check_normalized(&fixture(name));
    }
    let n = cff::normalize(&fixture("type1c-2048.cff")).unwrap();
    assert_eq!(n.matrix, [1.0 / 2048.0, 0.0, 0.0, 1.0 / 2048.0, 0.0, 0.0]);
    let n = cff::normalize(&fixture("cff-nomatrix.cff")).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert!(cff::normalize(&fixture("cid-fdarray.cff")).unwrap().cid);
}

/// A minimal CFF: built-in `charset` and `Encoding`, two glyphs.
fn tiny_cff(charset: u8, encoding: u8, names: usize, charstrings_at: Option<i32>) -> Vec<u8> {
    let name_index = build_index(&vec![b"T".to_vec(); names]);
    let top_len = 2 + 2 + 6 + 7;
    let top_index_len = 3 + 2 + top_len;
    let header = 4;
    let strings_at = header + name_index.len() + top_index_len;
    let cs_at = strings_at + 4;
    let charstrings = build_index(&[vec![14], vec![14]]);
    let private_at = cs_at + charstrings.len();
    let private = vec![139, 21];
    let int5 = |v: i32| {
        let b = v.to_be_bytes();
        [29, b[0], b[1], b[2], b[3]]
    };
    let mut dict = vec![139 + charset, 15, 139 + encoding, 16];
    dict.extend_from_slice(&int5(charstrings_at.unwrap_or(cs_at as i32)));
    dict.push(17);
    dict.push(139 + private.len() as u8);
    dict.extend_from_slice(&int5(private_at as i32));
    dict.push(18);
    assert_eq!(dict.len(), top_len);
    let mut out = vec![1, 0, 4, 1];
    out.extend_from_slice(&name_index);
    out.extend_from_slice(&build_index(&[dict]));
    assert_eq!(out.len(), strings_at);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&charstrings);
    out.extend_from_slice(&private);
    out
}

#[test]
fn cff_builtin_tables_and_refusals() {
    for (charset, encoding) in [(0, 0), (1, 1), (2, 0)] {
        let data = tiny_cff(charset, encoding, 1, None);
        check_normalized(&data);
        let new = top(&cff::normalize(&data).unwrap().bytes);
        assert_eq!(value(&new, 15), Some(vec![f64::from(charset)]));
        assert_eq!(value(&new, 16), Some(vec![f64::from(encoding)]));
    }
    let mut cff2 = tiny_cff(0, 0, 1, None);
    cff2[0] = 2;
    assert_eq!(
        cff::normalize(&cff2).err(),
        Some(Fault::Broken("CFF2 is only allowed in an OpenType program"))
    );
    assert!(
        matches!(
            cff::normalize(&tiny_cff(0, 0, 2, None)),
            Err(Fault::Broken("several fonts in CFF"))
        ),
        "several fonts"
    );
    assert!(
        matches!(
            cff::normalize(&tiny_cff(0, 0, 1, Some(1))),
            Err(Fault::Broken(_))
        ),
        "offset into the header"
    );
    let data = tiny_cff(0, 0, 1, None);
    assert!(
        matches!(
            cff::normalize(&data[..data.len() - 3]),
            Err(Fault::Broken(_))
        ),
        "truncated"
    );
    let mut bad = data.clone();
    bad[3] = 5;
    assert!(
        matches!(cff::normalize(&bad), Err(Fault::Broken(_))),
        "offSize of the header"
    );
}

/// A bare CFF from OpenType: FreeType sees upem 1 (R5, Z7); CID-keyed too.
#[test]
fn opentype_cff_is_extracted() {
    let lib = library();
    for name in ["otf-cff.otf", "otf-cid.otf"] {
        let p = prepare(&fixture(name), Key::FontFile3OpenType).unwrap();
        assert_eq!(p.format, Format::Cff);
        assert!(!p.mismatch);
        assert_eq!(face(&lib, &p.bytes).units_per_em(), 1, "{name}");
        assert!(
            face(&lib, &fixture(name)).units_per_em() > 1,
            "the wrapper would give the head upem"
        );
    }
    assert!(
        prepare(&fixture("otf-cid.otf"), Key::FontFile3OpenType)
            .unwrap()
            .cid
    );
}

fn encrypt(plain: &[u8]) -> Vec<u8> {
    let mut r: u16 = 55665;
    plain
        .iter()
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            c
        })
        .collect()
}

fn pfb(clear: &[u8], cipher: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80, 1];
    out.extend_from_slice(&(clear.len() as u32).to_le_bytes());
    out.extend_from_slice(clear);
    out.extend_from_slice(&[0x80, 2]);
    out.extend_from_slice(&(cipher.len() as u32).to_le_bytes());
    out.extend_from_slice(cipher);
    out.extend_from_slice(&[0x80, 3]);
    out
}

/// The clear-text and encrypted parts of the fixture PFB.
fn parts(data: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let len = |at: usize| u32::from_le_bytes(data[at + 2..at + 6].try_into().unwrap()) as usize;
    let l1 = len(0);
    let clear = data[6..6 + l1].to_vec();
    let l2 = len(6 + l1);
    (clear, data[12 + l1..12 + l1 + l2].to_vec())
}

#[test]
fn type1_fontmatrix_rules() {
    let lib = library();
    let t1 = fixture("t1.pfb");
    let n = type1::normalize(&t1).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert_eq!(face(&lib, &t1).units_per_em(), 1000);
    let f = face(&lib, &n.bytes);
    assert_eq!(f.units_per_em(), 1, "identity FontMatrix");
    assert_eq!(f.num_glyphs(), face(&lib, &t1).num_glyphs());
    let n = type1::normalize(&fixture("t1-matrix.pfb")).unwrap();
    assert_eq!(n.matrix, [0.0005, 0.0, 0.0001, 0.0005, 0.0, 0.0]);
    assert_eq!(face(&lib, &n.bytes).units_per_em(), 1);

    // Without the key — an insertion; the same result for FreeType. Broken ones — `Broken`.
    let (clear, cipher) = parts(&t1);
    let text = String::from_utf8(clear.clone()).unwrap();
    let start = text.find("/FontMatrix").unwrap();
    let end = start + text[start..].find("def").unwrap() + 3;
    let without = format!("{}{}", &text[..start], &text[end..]);
    let n = type1::normalize(&pfb(without.as_bytes(), &cipher)).unwrap();
    assert_eq!(n.matrix, DEFAULT_MATRIX);
    assert_eq!(face(&lib, &n.bytes).units_per_em(), 1);

    assert!(
        matches!(
            type1::normalize(&pfb(b"%!PS-AdobeFont-1.0: T\n/FontName /T def\n", &cipher)),
            Err(Fault::Broken(_))
        ),
        "no eexec"
    );
    assert!(
        matches!(
            type1::normalize(&pfb(&clear, &cipher[..3])),
            Err(Fault::Broken(_))
        ),
        "shorter than 4 bytes"
    );
    assert!(
        matches!(type1::normalize(&t1[..t1.len() / 2]), Err(Fault::Broken(_))),
        "a segment past the end"
    );
}

/// The units per em and the outlines of every glyph of `program`, sized as `Fonts::outline` sizes a
/// face.
fn outlines(program: &[u8]) -> (u16, Vec<Vec<Segment>>) {
    let lib = library();
    let mut face = face(&lib, program);
    let size = i64::from(face.units_per_em()) * 64;
    face.set_size(size, size, 72, 72).unwrap();
    let glyphs = (0..face.num_glyphs())
        .map(|gid| {
            face.load(gid, LoadFlags::NO_HINTING).unwrap();
            face.outline().unwrap()
        })
        .collect();
    (face.units_per_em(), glyphs)
}

/// The places of the encrypted part a `/FontMatrix` stands in: before `/Private`, in it, after the
/// glyphs.
#[derive(Clone, Copy)]
enum At {
    Before,
    Private,
    After,
}

/// The encrypted part of the fixture `t1.pfb` with `inserts`, decrypted, with 4 lead bytes that no
/// hexadecimal digits begin.
fn with_inserts(cipher: &[u8], inserts: &[(At, &str)]) -> Vec<u8> {
    let mut plain = [&[0; 4], type1::decrypt(cipher).as_slice()].concat();
    for (at, text) in inserts {
        let at = match at {
            At::Before => 4,
            At::Private => crate::bytes::find(&plain, b"/RD", 0).unwrap(),
            At::After => crate::bytes::rfind(&plain, b"dup/FontName").unwrap(),
        };
        plain.splice(at..at, text.bytes());
    }
    plain
}

/// A `/FontMatrix` in the encrypted part of a Type 1 program, 0.002, against the programs with one
/// matrix in the clear text: with 0.001 there the clear one stays; without it a `def` is taken with
/// the repair, a `dup … put` before the glyphs is broken as gs draws nothing of it, and definitions
/// in two places are refused. One program is hexadecimal (PFA) and one a PFB whose encrypted part
/// is in two segments: the two ways the key FreeType reads is hidden. Catches the matrix applied
/// twice, by FreeType and by the engine, a place or a form taken for another, and a program
/// re-encrypted wrongly.
#[test]
fn encrypted_font_matrix_by_place_and_form() {
    const BROKEN: Fault =
        Fault::Broken("Type 1: FontMatrix only put before the glyphs of the encrypted part");
    const SEVERAL: Fault =
        Fault::Later("FontMatrix in several places of the encrypted part of Type 1");
    let (clear, cipher) = parts(&fixture("t1.pfb"));
    let clear = String::from_utf8(clear).unwrap();
    let key = "/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n";
    assert!(clear.contains(key));
    let without = clear.replace(key, "");
    let binary = |clear: &str, plain: &[u8]| [clear.as_bytes(), &encrypt(plain)].concat();
    let hex = |clear: &str, plain: &[u8]| {
        let digits: Vec<u8> = encrypt(plain)
            .iter()
            .flat_map(|b| format!("{b:02x}").into_bytes())
            .collect();
        [
            clear.as_bytes(),
            &digits.chunks(64).collect::<Vec<_>>().join(&b'\n'),
        ]
        .concat()
    };
    let segments = |clear: &str, plain: &[u8]| {
        let cipher = encrypt(plain);
        let (one, two) = cipher.split_at(20);
        let head = pfb(clear.as_bytes(), one);
        let tail = pfb(b"", two);
        [&head[..head.len() - 2], &tail[6..]].concat()
    };
    let read = |program: &[u8]| {
        let p = type1::normalize(program)?;
        Ok((p.matrix, outlines(&p.bytes), p.repaired))
    };
    let twin = |scale: &str, repaired| {
        let plain = with_inserts(&cipher, &[]);
        let clear = clear.replace(key, &key.replace("0.001", scale));
        let (matrix, outlines, none) = read(&binary(&clear, &plain)).unwrap();
        assert_eq!(none, None);
        Ok((matrix, outlines, repaired))
    };
    let (def, put) = (
        "/FontMatrix [0.002 0 0 0.002 0 0] readonly def\n",
        "dup /FontMatrix [0.002 0 0 0.002 0 0] readonly put\n",
    );
    let one = twin("0.001", None);
    let two = twin("0.002", Some(type1::PRIVATE_MATRIX));
    let both = [(At::Before, def), (At::Private, def)];
    type Form<'a> = &'a dyn Fn(&str, &[u8]) -> Vec<u8>;
    let forms = [
        ("before", &both[..1], &segments as Form, two.clone()),
        ("adef", &[(At::After, def)][..], &binary, two),
        ("bput", &[(At::Before, put)][..], &binary, Err(BROKEN)),
        ("privput", &[(At::Private, put)][..], &binary, Err(BROKEN)),
        ("several", &both[..], &binary, Err(SEVERAL)),
    ];
    for (name, inserts, form, expected) in forms {
        let plain = with_inserts(&cipher, inserts);
        assert_eq!(read(&hex(&clear, &plain)), one, "{name} c1");
        assert_eq!(read(&form(&without, &plain)), expected, "{name} c0");
    }
}

/// A hexadecimal encrypted part shorter than the 4 lead bytes it must hold (PFA and PFB) defines
/// nothing, as a binary one of the lead bytes alone. Catches the lead bytes cut off by the length of
/// the digits, a panic.
#[test]
fn short_hexadecimal_part_defines_nothing() {
    let (clear, _) = parts(&fixture("t1.pfb"));
    let read = |program: &[u8]| {
        let p = type1::normalize(program).unwrap();
        (p.matrix, p.repaired, p.clauses)
    };
    let pfa = |cipher: &[u8]| [clear.as_slice(), cipher].concat();
    let twin = read(&pfa(&encrypt(&[0; 4])));
    assert_eq!(read(&pfa(b"abcd")), twin);
    assert_eq!(read(&pfb(&clear, b"abcd")), twin);
}

/// `PaintType` is ignored (ISO 32000-2 9.9.1): a program that gives 1, 2 or 3 has the outlines and
/// the matrix of its `PaintType 0` twin. A Type 1 names the clause, since gs strokes it (`pt_t1_1`,
/// `pt_col`, `pt_t1_3`), beside the one of a `/FontMatrix` put after the glyphs; a CFF does not
/// (`pt_cff_1`). Catches one note overwriting the other and a FreeType that acts on the key.
///
#[test]
fn paint_type_is_that_of_the_filled_twin() {
    let (clear, cipher) = parts(&fixture("t1.pfb"));
    let clear = String::from_utf8(clear).unwrap();
    let put = "dup /FontMatrix [0.002 0 0 0.002 0 0] readonly put\n";
    let departing = encrypt(&with_inserts(&cipher, &[(At::After, put)]));
    let type1 = |paint: u8, cipher: &[u8]| {
        let key = format!("/PaintType {paint} def");
        assert!(clear.contains("/PaintType 0 def"));
        let clear = clear.replace("/PaintType 0 def", &key);
        prepare(&pfb(clear.as_bytes(), cipher), Key::FontFile).unwrap()
    };
    for (paint, cipher, clauses) in [
        (1, &cipher, [None, Some(type1::PAINT_CLAUSE)]),
        (2, &cipher, [None, Some(type1::PAINT_CLAUSE)]),
        (3, &cipher, [None, Some(type1::PAINT_CLAUSE)]),
        (
            2,
            &departing,
            [Some(type1::MATRIX_CLAUSE), Some(type1::PAINT_CLAUSE)],
        ),
    ] {
        let (case, twin) = (type1(paint, cipher), type1(0, cipher));
        assert_eq!(case.clauses, clauses, "{paint}");
        assert_eq!((twin.clauses[0], twin.clauses[1]), (clauses[0], None));
        assert_eq!(case.matrix, twin.matrix, "{paint}");
        assert_eq!(outlines(&case.bytes), outlines(&twin.bytes), "{paint}");
    }
    // The three bytes of the FamilyName entry (a SID of two bytes and the operator 3) hold
    // `2 PaintType`, the operator (12, 5).
    let twin = fixture("type1c-2048.cff");
    let parsed = cff::parse(&twin).unwrap();
    let family = parsed.entries.iter().find(|e| e.op == 3).unwrap();
    let mut case = twin.clone();
    case[family.operands[0].raw.0..family.op_raw.1].copy_from_slice(&[139 + 2, 12, 5]);
    assert_eq!(value(&top(&case), 1205), Some(vec![2.0]));
    let [case, twin] = [case, twin].map(|p| prepare(&p, Key::FontFile3Type1C).unwrap());
    assert_eq!(case.clauses, [None; 2], "CFF");
    assert_eq!(case.matrix, twin.matrix, "CFF");
    assert_eq!(outlines(&case.bytes), outlines(&twin.bytes), "CFF");
}

/// Broken TrueTypes (181–183) — `Broken`; truncated `hmtx` — not; a TrueType under `FontFile` — a
/// TrueType with a mismatch (184).
#[test]
fn truetype_bounds() {
    let ls = fixture("pdfetest-sans.ttf");
    assert!(prepare(&ls, Key::FontFile2).is_ok());
    assert!(
        matches!(
            prepare(&ls[..ls.len() / 3], Key::FontFile2),
            Err(Fault::Broken(_))
        ),
        "truncated to a third"
    );
    assert!(
        matches!(
            prepare(&vec![b'x'; 4096], Key::FontFile2),
            Err(Fault::Broken(_))
        ),
        "garbage"
    );
    assert!(
        matches!(prepare(&[], Key::FontFile2), Err(Fault::Broken(_))),
        "empty"
    );
    // An hmtx record longer than the file — FreeType tolerates it, and so do we.
    let mut long = ls.clone();
    let (off, _) = sfnt::table(&ls, b"hmtx").unwrap().unwrap();
    let num = u16::from_be_bytes([ls[4], ls[5]]) as usize;
    let rec = (0..num)
        .map(|i| 12 + 16 * i)
        .find(|&r| &ls[r..r + 4] == b"hmtx")
        .unwrap();
    long[rec + 12..rec + 16].copy_from_slice(&((ls.len() - off + 4096) as u32).to_be_bytes());
    assert!(prepare(&long, Key::FontFile2).is_ok());
    let p = prepare(&ls, Key::FontFile).unwrap();
    assert_eq!((p.format, p.mismatch), (Format::TrueType, true));
}

/// Reserved Font Name: the derivatives have no 'Liberation', 'Arimo', 'Tinos', 'Cousine' (the
/// `name` table except ID 0, 7, 13, 14; Type 1 and CFF names).
#[test]
fn fixtures_have_no_reserved_names() {
    let sums = String::from_utf8(fixture("SHA256SUMS")).unwrap();
    let reserved = ["liberation", "arimo", "tinos", "cousine"];
    let check = |what: &str, bytes: &[u8]| {
        let text: String = bytes
            .iter()
            .filter(|&&b| b != 0)
            .map(|&b| char::from(b))
            .collect();
        let lower = text.to_lowercase();
        for r in reserved {
            assert!(!lower.contains(r), "{what}: {text}");
        }
    };
    let mut files = 0;
    for line in sums.lines() {
        let name = line.split_whitespace().last().unwrap();
        let data = fixture(name);
        files += 1;
        if name.ends_with(".ttf") || name.ends_with(".otf") {
            for (id, s) in sfnt::names(&data).unwrap() {
                check(&format!("{name} name {id}"), &s);
            }
        }
        if name.ends_with(".otf") {
            for s in cff::names(&sfnt::extract_cff(&data).unwrap()).unwrap() {
                check(name, &s);
            }
        }
        if name.ends_with(".cff") {
            for s in cff::names(&data).unwrap() {
                check(name, &s);
            }
        }
        if name.ends_with(".pfb") {
            let names = type1::names(&data);
            assert!(!names.is_empty());
            for s in names {
                check(name, &s);
            }
        }
    }
    assert_eq!(files, 25);
}

#[test]
fn strip_bitmap_strikes_rejects_overlapping_table_amplification() {
    let payload = [0u8; 32];
    let mut amp = Vec::new();
    amp.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    amp.extend_from_slice(&5u16.to_be_bytes());
    amp.extend_from_slice(&64u16.to_be_bytes());
    amp.extend_from_slice(&2u16.to_be_bytes());
    amp.extend_from_slice(&16u16.to_be_bytes());
    let off = 12u32 + 16 * 5;
    for tag in [b"EBLC", b"glyf", b"head", b"post", b"cmap"] {
        amp.extend_from_slice(tag);
        amp.extend_from_slice(&[0; 4]);
        amp.extend_from_slice(&off.to_be_bytes());
        amp.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    }
    amp.extend_from_slice(&payload);
    // `amp.len()` = 12 + 80 + 32 = 124; 4 kept tables * 32 = 128 > 124 -> must return None.
    assert!(sfnt::strip_bitmap_strikes(&amp).is_none());
}

/// A CID-keyed CFF with `.notdef` and a box as CID 1, drawn by a local subroutine: it needs the
/// Private of its Font DICT, number 0. `arrays`: the operators FDArray, all of one INDEX of `fds` Font
/// DICTs; `entry` goes to the Top DICT and `font_entry(n)` to Font DICT `n`.
fn keyed_cff(
    fds: usize,
    arrays: usize,
    entry: &[u8],
    font_entry: &dyn Fn(usize) -> Vec<u8>,
) -> Vec<u8> {
    let int = |v: usize| {
        let b = (v as i32).to_be_bytes();
        [29, b[0], b[1], b[2], b[3]]
    };
    let short = |v: i16| {
        let b = v.to_be_bytes();
        [28, b[0], b[1]]
    };
    let top = |[charset, select, chars, array]: [usize; 4]| {
        let mut out = [int(391), int(392), int(0)].concat();
        out.extend([12, 30]);
        for (at, op) in [(charset, &[15][..]), (select, &[12, 37]), (chars, &[17])] {
            out.extend(int(at));
            out.extend(op);
        }
        for _ in 0..arrays {
            out.extend(int(array));
            out.extend([12, 36]);
        }
        out.extend(entry);
        out
    };
    let mut out = vec![1, 0, 4, 4];
    out.extend(build_index(&[b"T".to_vec()]));
    let strings = [
        build_index(&[b"Adobe".to_vec(), b"Identity".to_vec()]),
        build_index(&[]),
    ]
    .concat();
    let at = out.len() + build_index(&[top([0; 4])]).len() + strings.len();
    let mut path = Vec::new();
    for (v, op) in [(600, &[6][..]), (600, &[7]), (-600, &[6, 14])] {
        path.extend(short(v));
        path.extend(op);
    }
    let box_ = [&short(100)[..], &short(100), &[21], &path].concat();
    let mut body = vec![0, 0, 1, 0, 0, 0];
    let chars = at + body.len();
    body.extend(build_index(&[vec![14], [&short(-107)[..], &[10]].concat()]));
    // Subrs, at the end of the Private.
    let private = at + body.len();
    body.extend(int(6));
    body.push(19);
    body.extend(build_index(&[box_]));
    let dicts: Vec<Vec<u8>> = (0..fds)
        .map(|n| [&int(6)[..], &int(private), &[18], &font_entry(n)].concat())
        .collect();
    let array = at + body.len();
    body.extend(build_index(&dicts));
    out.extend(build_index(&[top([at, at + 3, chars, array])]));
    out.extend(strings);
    out.extend(body);
    out
}

/// The Font DICTs of a program that `normalize` wrote, each by the operand of its operator (12, 3).
fn font_marks(data: &[u8]) -> Vec<f64> {
    let array = value(&top(data), 1236).unwrap()[0] as usize;
    let items = read_index(data, array).unwrap().items;
    let dicts = items.iter().map(|&(s, t)| dict(data, s, t).unwrap());
    dicts
        .map(|dict| dict.iter().find(|e| e.op == 1203).unwrap().operands[0].value)
        .collect()
}

/// Whether CID 1 of the program that `normalize` wrote has an outline in FreeType.
fn draws(data: &[u8]) -> bool {
    outlines(data)
        .1
        .get(1)
        .is_some_and(|glyph| !glyph.is_empty())
}

/// A mark of a Font DICT: `n` as UnderlinePosition.
fn mark(n: usize) -> Vec<u8> {
    let b = (n as i16).to_be_bytes();
    vec![28, b[0], b[1], 12, 3]
}

/// An FD index is one byte (Technical Note 5176, section 19), so the Font DICTs past the 256th are
/// not read: a fault in one refuses nothing, and FreeType, which takes no more, draws the glyph of
/// Font DICT 0.
#[test]
fn font_dicts_past_the_256th_are_left_out() {
    let broken = |n: usize| if n == 256 { vec![255] } else { mark(n) };
    let made = cff::normalize(&keyed_cff(257, 1, &[], &broken))
        .unwrap()
        .bytes;
    let expected: Vec<f64> = (0..256).map(f64::from).collect();
    assert_eq!(font_marks(&made), expected);
    assert!(draws(&made), "the glyph of Font DICT 0");
}

/// Three operators name one array, and the first 256 Font DICTs in their order are written.
#[test]
fn the_font_dicts_of_a_repeated_array_are_cut_too() {
    let made = cff::normalize(&keyed_cff(100, 3, &[], &mark))
        .unwrap()
        .bytes;
    let expected: Vec<f64> = (0..256).map(|n| f64::from(n % 100)).collect();
    assert_eq!(font_marks(&made), expected);
    assert!(draws(&made));
}

/// A harmless operator repeated 80,000 times refuses nothing: gs draws such a program (measure
/// `s467_fd`, `top80000`).
#[test]
fn a_repeated_operator_is_no_fault() {
    let made = cff::normalize(&keyed_cff(1, 1, &mark(1).repeat(80_000), &mark)).unwrap();
    assert!(draws(&made.bytes));
}

/// The sum of DICT bytes is that of the program, exact, and counts operators (48), operands (24 and
/// their bytes in the program), the ranges of the Font DICTs and the Font DICTs written.
#[test]
fn the_dicts_of_a_program_have_one_sum() {
    // The Top DICT: ROS, charset, FDSelect, CharStrings, FDArray and the entry given; a Font DICT:
    // Private and the entry given.
    let top = 6 * 48 + 8 * 24 + 7 * 5 + 3;
    let font = 2 * 48 + 3 * 24 + 2 * 5 + 3;
    // Read and kept, 16 bytes each; the bytes of a Font DICT are the same after the shift.
    let ranges = 2 * (2 * 16);
    let written = 2 * (2 * 5 + 1 + 3 + 2);
    let sum = top + 2 * font + ranges + written;
    let fault = Some(Fault::Broken("CFF: limit of DICT bytes: 85426800"));
    let program = |more: &[u8]| {
        let entry = |n: usize| [more.repeat(usize::from(n == 1)), mark(n)].concat();
        keyed_cff(2, 1, &mark(1), &entry)
    };
    let within = |data: &[u8]| cff::normalize_within(data, sum).err();
    assert_eq!(within(&program(&[])), None);
    // One operand more, and one operator more, in the last DICT.
    assert_eq!(within(&program(&[139])), fault);
    assert_eq!(within(&program(&[13])), fault);
}

/// A real number has no longest form, and each Font DICT copies it: its bytes are paid for where
/// they are read, and where they are written.
#[test]
fn a_long_real_number_is_paid_for_in_each_font_dict() {
    const REAL: usize = 10_000;
    const DICTS: usize = 256;
    let real = |_: usize| {
        let mut out = vec![30];
        out.resize(REAL - 1, 0x11);
        out.extend([0x1F, 12, 3]);
        out
    };
    let data = keyed_cff(1, DICTS, &[], &real);
    let within = |sum: usize| cff::normalize_within(&data, sum).err();
    let fault = Some(Fault::Broken("CFF: limit of DICT bytes: 85426800"));
    let bytes = DICTS * REAL;
    assert_eq!(within(bytes), fault, "read");
    assert_eq!(within(bytes + bytes / 2), fault, "written");
    assert_eq!(within(2 * bytes + bytes / 2), None);
}

/// The items of an array of Font DICTs are paid for where they are read; after the last Font DICT
/// an array is not read, only its place and its header are checked.
#[test]
fn an_array_past_the_last_font_dict_is_not_read() {
    // `count` operators FDArray, each with an INDEX of its own, `index`, at the end of the program.
    let program = |fds: usize, count: usize, index: &[u8]| {
        let entry = |at: usize| -> Vec<u8> {
            let place = |n: usize| ((at + n * index.len()) as i32).to_be_bytes();
            let one = |n: usize| [&[29][..], &place(n), &[12, 36]].concat();
            (0..count).flat_map(one).collect()
        };
        let at = keyed_cff(fds, 1, &entry(0), &mark).len();
        let data = keyed_cff(fds, 1, &entry(at), &mark);
        [data, index.repeat(count)].concat()
    };
    // Two items, the offsets 1, 9, 1: a fault for who reads them.
    let decreasing = [0, 2, 1, 1, 9, 1];
    let made = cff::normalize(&program(256, 3, &decreasing)).unwrap();
    let expected: Vec<f64> = (0..256).map(f64::from).collect();
    assert_eq!(font_marks(&made.bytes), expected);
    let refusal = |data: &[u8]| cff::normalize(data).err();
    assert_eq!(
        refusal(&program(255, 1, &decreasing)),
        Some(Fault::Broken("CFF: INDEX offsets decrease"))
    );
    assert_eq!(
        refusal(&program(256, 1, &[0, 2, 5, 1, 9, 1])),
        Some(Fault::Broken("CFF: INDEX offSize outside 1–4"))
    );
    // 65,535 empty items: each is read, 256 of them are kept.
    let empty = [&[255, 255, 1][..], &[1; 65_536]].concat();
    let data = program(1, 1, &empty);
    let items = 16 * 65_535;
    let fault = Some(Fault::Broken("CFF: limit of DICT bytes: 85426800"));
    assert_eq!(cff::normalize_within(&data, items).err(), fault);
    assert_eq!(cff::normalize_within(&data, items + 8_192).err(), None);
}
