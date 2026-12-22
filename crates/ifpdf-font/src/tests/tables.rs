//! The map of non-embedded fonts (R5), AGL and the Annex D encodings (R6), sums of the nested files
//! (A2), the §6.2 threshold and the §4.3 decomposition (A3).

use sha2::{Digest, Sha256};

use super::{bombfonts, face, fixture, library};
use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, SYMBOL, WIN_ANSI, ZAPF_DINGBATS};
use crate::{agl, fontmap, scale, sfnt};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `SHA256SUMS` lines ('sum name') against the bytes.
fn check_sums(sums: &str, read: impl Fn(&str) -> Vec<u8>) -> usize {
    let mut n = 0;
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (sum, name) = line.split_once(char::is_whitespace).unwrap();
        let name = name.trim().trim_start_matches('*');
        assert_eq!(hex(&Sha256::digest(read(name))), sum, "{name}");
        n += 1;
    }
    n
}

#[test]
fn embedded_files_match_sums() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let read = |sub: &'static str| {
        let dir = dir.join(sub);
        move |name: &str| std::fs::read(dir.join(name)).unwrap()
    };
    let lib_sums = std::fs::read_to_string(dir.join("fonts/liberation-2.1.5/SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&lib_sums, read("fonts/liberation-2.1.5")), 14);
    for (name, bytes) in fontmap::FILES {
        assert!(
            lib_sums.contains(&format!("{}  {name}", hex(&Sha256::digest(bytes)))),
            "{name}"
        );
    }
    let agl_sums = std::fs::read_to_string(dir.join("fonts/agl/SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&agl_sums, read("fonts/agl")), 3);
    // The sum of glyphlist.txt — from the brief (R6).
    assert!(agl_sums.contains(
        "a3b2f61ced9f3644cc0d4ecde5c59df34ca286c689d9484a43a710a81c466789  glyphlist.txt"
    ));
    // The sum of zapfdingbats.txt — of the file from the commit in `fonts/agl/UPSTREAM` (S1-74,
    // R4).
    assert!(agl_sums.contains(
        "f6394e3cb8a447e84a1dad75d4baaf2aa7f45dc104faf369f4720e1a774ef2dc  zapfdingbats.txt"
    ));
    let fix_sums = String::from_utf8(fixture("SHA256SUMS")).unwrap();
    assert_eq!(check_sums(&fix_sums, fixture), 25);
}

/// Family and style by name — independent of the map table.
fn expected_file(name: &str) -> String {
    let family = if name.starts_with("Helvetica") || name.starts_with("Arial") {
        "Sans"
    } else if name.starts_with("Times") {
        "Serif"
    } else if name.starts_with("Courier") {
        "Mono"
    } else {
        panic!("{name}")
    };
    let lower = name.to_lowercase();
    let bold = lower.contains("bold");
    let italic = lower.contains("italic") || lower.contains("oblique");
    let style = match (bold, italic) {
        (true, true) => "BoldItalic",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (false, false) => "Regular",
    };
    format!("Liberation{family}-{style}.ttf")
}

#[test]
fn fontmap_names_go_to_their_files() {
    let lib = library();
    let mut names = Vec::new();
    for (name, file) in fontmap::entries() {
        assert_eq!(file, expected_file(name), "{name}");
        let (found, bytes) = fontmap::lookup(name.as_bytes()).unwrap();
        assert_eq!(found, file);
        // The file's PostScript name (name ID 6) — its stem.
        let ps: Vec<u8> = sfnt::names(bytes)
            .unwrap()
            .into_iter()
            .find(|(id, _)| *id == 6)
            .unwrap()
            .1
            .into_iter()
            .filter(|&b| b != 0)
            .collect();
        let stem = file.trim_end_matches(".ttf").trim_end_matches("-Regular");
        assert_eq!(String::from_utf8(ps).unwrap(), stem);
        assert!(face(&lib, bytes).units_per_em() > 0);
        assert!(
            !fontmap::lookup(format!("ABCDEF+{name}").as_bytes()).is_some(),
            "prefix"
        );
        names.push(name);
    }
    for base in ["Helvetica", "Times", "Courier"] {
        let styles: &[&str] = match base {
            "Times" => &["-Roman", "-Bold", "-Italic", "-BoldItalic"],
            _ => &["", "-Bold", "-Oblique", "-BoldOblique"],
        };
        for s in styles {
            assert!(names.contains(&format!("{base}{s}").as_str()), "{base}{s}");
        }
    }
    for fam in [
        "Arial",
        "ArialMT",
        "TimesNewRoman",
        "TimesNewRomanPSMT",
        "CourierNew",
        "CourierNewPSMT",
    ] {
        assert!(names.contains(&fam), "{fam}");
    }
    assert!(names.contains(&"Arial,Bold") && names.contains(&"Arial-BoldMT"));
    for out in ["Symbol", "ZapfDingbats", "Georgia", "FooBar", "helvetica"] {
        assert!(fontmap::lookup(out.as_bytes()).is_none(), "{out}");
    }
}

#[test]
fn agl_single_codes_and_uni_names() {
    let mut multi = 0;
    for line in agl::GLYPHLIST.lines().filter(|l| !l.starts_with('#')) {
        let (name, codes) = line.split_once(';').unwrap();
        let codes: Vec<u32> = codes
            .split_whitespace()
            .map(|c| u32::from_str_radix(c, 16).unwrap())
            .collect();
        if codes.len() > 1 {
            multi += 1;
            assert_eq!(agl::unicode(name.as_bytes()), None, "{name}");
        } else {
            assert_eq!(agl::unicode(name.as_bytes()), Some(codes[0]), "{name}");
        }
    }
    assert_eq!(multi, 81, "R6: 81 rows with several codes");
    assert_eq!(agl::unicode(b"uni0416"), Some(0x416));
    assert_eq!(agl::unicode(b"uni00c0"), Some(0xC0));
    assert_eq!(agl::unicode(b"uni00C00"), None, "not 7 characters");
    assert_eq!(agl::unicode(b"Zhe"), None, "e14: AGL does not know Zhe");
    assert_eq!(agl::unicode(b"afii10023"), Some(0x401));
}

/// WinAnsi matches ASCII and Latin-1 through AGL, except the duplicates of notes 5 and 6 of Annex
/// D; Standard and WinAnsi differ in ASCII only at 0x27 and 0x60.
#[test]
fn encodings_against_ascii_and_latin1() {
    for c in (0x20..=0x7E).chain(0xA0..=0xFF) {
        let name = WIN_ANSI[c];
        let want = match c {
            0xA0 => 0x20,
            0xAD => 0x2D,
            _ => c as u32,
        };
        assert_eq!(
            agl::unicode(name.as_bytes()),
            Some(want),
            "WinAnsi {c:#x} {name}"
        );
    }
    for c in 0x20..=0x7E {
        assert_eq!(
            STANDARD[c] == WIN_ANSI[c],
            ![0x27, 0x60].contains(&c),
            "{c:#x}"
        );
    }
    assert_eq!(MAC_ROMAN[0xCA], "space", "note 6");
    for t in [
        &STANDARD,
        &MAC_ROMAN,
        &WIN_ANSI,
        &MAC_EXPERT,
        &SYMBOL,
        &ZAPF_DINGBATS,
    ] {
        assert!(t[..0x20].iter().all(|n| n.is_empty()));
        assert!(
            t.iter()
                .filter(|n| !n.is_empty())
                .all(|n| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
        );
    }
}

/// Note 3 to D.2 (brief S1-34, R2): the unused WinAnsi codes above 40 (octal) repeat `bullet` of
/// code 225; Euro, Zcaron and zcaron (128, 142, 158) keep their former names.
#[test]
fn winansi_note3_bullet() {
    let note3: Vec<usize> = (0o41..256)
        .filter(|&c| WIN_ANSI[c] == WIN_ANSI[0o225] && c != 0o225)
        .collect();
    assert_eq!(note3, [0o177, 0o201, 0o215, 0o217, 0o220, 0o235]);
    assert!(
        (0o41..256).all(|c| !WIN_ANSI[c].is_empty()),
        "note 3: no empty ones"
    );
    assert_eq!(
        [WIN_ANSI[128], WIN_ANSI[142], WIN_ANSI[158]],
        ["Euro", "Zcaron", "zcaron"]
    );
}

/// The Annex D MacRoman against Python's `mac_roman` in `lib10.ttf` (cmap (1,0)): the same glyph at
/// every code, except 0xDB (currency in PDF, Euro in Mac OS Roman — note 1 to D.2).
#[test]
fn mac_roman_against_lib10() {
    let lib = library();
    let mut base = face(&lib, &fixture("pdfetest-sans.ttf"));
    let mut mac = face(&lib, &fixture("lib10.ttf"));
    let maps = mac.charmaps();
    let i = maps
        .iter()
        .position(|c| (c.platform_id, c.encoding_id) == (1, 0))
        .unwrap();
    mac.select_charmap(i).unwrap();
    let mut compared = 0;
    for (c, name) in MAC_ROMAN.iter().enumerate().skip(0x20) {
        let Some(u) = agl::unicode(name.as_bytes()) else {
            continue;
        };
        let want = base.char_index(u).unwrap();
        let got = mac.char_index(c as u32).unwrap();
        if c == 0xDB || c == 0xCA {
            // Notes 1 and 6 to D.2: currency against Euro, space against NBSP.
            assert_ne!(got, want, "{c:#x}: in PDF it is not as in Mac OS Roman");
            continue;
        }
        if want != 0 {
            assert_eq!(got, want, "{c:#x} {name}");
            compared += 1;
        }
    }
    assert!(compared > 150, "{compared}");
}

/// The §6.2 threshold: the threshold table [`scale::bitmap_cap`] and the bounds e3/e3b (research/25
/// §6.2).
#[test]
fn bitmap_threshold() {
    for ppi in [72, 150, 300, 600] {
        assert_eq!(scale::bitmap_cap(ppi), 15_000);
    }
    assert_eq!(scale::bitmap_cap(1200), 18_000);
    assert_eq!(scale::bitmap_cap(2400), 68_400);
    assert_eq!(scale::bitmap_cap(4800), 80_000);
    // cbox of size w×h pixels.
    let cbox = |w: i64, h: i64| [0, 0, w * 64, h * 64];
    assert_eq!(scale::raster(319) * 371, 14_840);
    assert!(scale::is_bitmap(cbox(319, 371), 300));
    assert!(!scale::is_bitmap(cbox(321, 371), 300), "48·371 = 17 808");
    assert!(scale::is_bitmap(cbox(321, 371), 1200));
    assert!(
        !scale::is_bitmap(cbox(321, 375), 1200),
        "18,000 is already an outline"
    );
    assert!(scale::is_bitmap(cbox(512, 1067), 2400), "68 288");
    assert!(!scale::is_bitmap(cbox(128, 4279), 2400), "68 464");
    assert!(scale::is_bitmap(cbox(768, 833), 4800), "79 968");
    assert!(!scale::is_bitmap(cbox(768, 836), 4800), "80 256");
    // The box is rounded outward to whole pixels.
    assert_eq!(scale::cbox_pixels([-1, -1, 64, 64]), (2, 2));
    // The §9 cache: the same formula, upper without the factor 1.5.
    assert!(scale::would_cache([96.9, 96.9], 300));
    assert!(
        scale::would_cache([200.0, 200.0], 300),
        "203 rows ≤ 10,000/32"
    );
    assert!(
        !scale::would_cache([400.0, 400.0], 300),
        "403 rows > 10,000/56"
    );
    assert!(!scale::would_cache([f64::NAN, 1.0], 300));
}

/// Decomposition §4.3: step 7 (minimum 37.5/xr) and scale preservation — the height of 'H' in
/// pixels equals cap height × point size × ppi/72 (two paths to one answer).
#[test]
fn decomposition_keeps_scale() {
    // 0.25 pt at 72 ppi: step 6 (s < 1 → 1.016), size trunc(1.016·64) = 65.
    let s = scale::decompose([16384, 0, 0, 16384], 72, 2048);
    assert_eq!((s.size, s.xr, s.yr), (65, 72, 72));
    // 16/65536: step 3 (fx = 4, xr = 18), step 6, step 7 (s·xr < 35.4375 → s = 37.5/18).
    let s = scale::decompose([16, 0, 0, 16], 72, 2048);
    assert_eq!((s.size, s.xr, s.yr), (133, 18, 18));
    assert_eq!(scale::nondegenerate([0, 0, 5, 5]), [1, 0, 0, 1]);

    let lib = library();
    let mut f = face(&lib, &fixture("pdfetest-sans.ttf"));
    let gid = f.char_index(u32::from('H')).unwrap();
    let head_cap = {
        f.set_size(2048 * 64, 2048 * 64, 72, 72).unwrap();
        let l = f
            .load(
                gid,
                crate::glyph::flags(crate::Format::TrueType, false, false)
                    | ifpdf_freetype::LoadFlags::NO_HINTING,
            )
            .unwrap();
        (l.cbox[3] - l.cbox[1]) as f64 / 64.0 / 2048.0
    };
    for (pt, ppi) in [
        (4.0, 72),
        (12.0, 300),
        (100.0, 600),
        (700.0, 72),
        (9.0, 2400),
    ] {
        let m = (pt * 65536.0) as i64;
        let s = scale::decompose([m, 0, 0, m], ppi, 2048);
        f.set_size(s.size, s.size, s.xr, s.yr).unwrap();
        f.set_transform(s.matrix);
        let l = f
            .load(
                gid,
                crate::glyph::flags(crate::Format::TrueType, false, false)
                    | ifpdf_freetype::LoadFlags::NO_HINTING,
            )
            .unwrap();
        let h = (l.cbox[3] - l.cbox[1]) as f64 / 64.0;
        let want = head_cap * pt * f64::from(ppi) / 72.0;
        assert!(
            (h - want).abs() <= 0.02 * want + 1.0,
            "{pt} pt {ppi} ppi: {h} against {want}"
        );
    }
}

/// The base encodings of Type 3 in `ifpdf-content` (brief S1-18, R10) — the same Annex D tables
/// that `encodings.py` writes here: per code of each encoding.
#[test]
fn encodings_match_content() {
    use crate::encodings::{MAC_EXPERT, MAC_ROMAN, STANDARD, SYMBOL, WIN_ANSI};
    for (name, table) in [
        (&b"StandardEncoding"[..], STANDARD),
        (b"WinAnsiEncoding", WIN_ANSI),
        (b"MacRomanEncoding", MAC_ROMAN),
        (b"MacExpertEncoding", MAC_EXPERT),
        (b"SymbolEncoding", SYMBOL),
    ] {
        let content = ifpdf_content::encoding_names(name).expect("encoding in ifpdf-content");
        let ours: Vec<Option<&str>> = table
            .iter()
            .map(|n| (!n.is_empty()).then_some(*n))
            .collect();
        assert_eq!(content, ours, "{}", String::from_utf8_lossy(name));
    }
    assert!(ifpdf_content::encoding_names(b"ZapfDingbatsEncoding").is_none());
}

/// `pdfetest-sans.ttf` with `unitsPerEm` = `upem` in `head` (offset 18; the outline is the same,
/// the em is smaller — the glyph in em is larger).
fn with_upem(mut bytes: Vec<u8>, upem: u16) -> Vec<u8> {
    let (offset, _) = sfnt::table(&bytes, b"head").unwrap().unwrap();
    bytes[offset + 18..offset + 20].copy_from_slice(&upem.to_be_bytes());
    bytes
}

/// `pdfetest-sans.ttf` with a zero `head` box (xMin…yMax, offset 36): the FreeType face's
/// `FontBBox` is zeros (review S1-18, N2).
fn with_zero_head_bbox(mut bytes: Vec<u8>) -> Vec<u8> {
    let (offset, _) = sfnt::table(&bytes, b"head").unwrap().unwrap();
    bytes[offset + 36..offset + 44].fill(0);
    bytes
}

/// `t1.pfb` with `/FontBBox {0 0 0 0}` in the clear-text part; the length is the same (spaces), the
/// PFB segment does not change (review S1-18, N2).
fn with_zero_font_bbox(mut bytes: Vec<u8>) -> Vec<u8> {
    let old = b"{-200 -300 1300 1000}";
    let new = b"{0 0 0 0}            ";
    let at = bytes.windows(old.len()).position(|w| w == old).unwrap();
    bytes[at..at + old.len()].copy_from_slice(new);
    bytes
}

/// The 26.6 load numbers: box, offset and metrics; separately — the outline points
/// (`FT_Outline_Decompose`).
fn loaded_numbers(
    l: &ifpdf_freetype::Loaded,
    face: &mut ifpdf_freetype::Face<'_>,
) -> (Vec<i64>, Vec<i64>) {
    let m = l.metrics;
    let mut numbers = l.cbox.to_vec();
    numbers.extend(l.advance);
    numbers.extend([m.width, m.height, m.hori_bearing_x, m.hori_bearing_y]);
    let mut points = Vec::new();
    for seg in face.outline().unwrap_or_default() {
        match seg {
            ifpdf_freetype::Segment::Move(p) | ifpdf_freetype::Segment::Line(p) => points.extend(p),
            ifpdf_freetype::Segment::Conic(p, q) => {
                points.extend(p);
                points.extend(q);
            }
            ifpdf_freetype::Segment::Cubic(p, q, r) => {
                points.extend(p);
                points.extend(q);
                points.extend(r);
            }
        }
    }
    (numbers, points)
}

/// The SHA-256 of the numbers of the accepted cases of `llp64_bound_is_sound` in traversal order
/// (per case — the count of numbers and the numbers themselves, i64 LE): the output of FreeType
/// 2.15.0 with a 64-bit `FT_Long` (macOS arm64; on `linux/386` with a 32-bit one — the same, review
/// N5). On Windows the test thereby checks the 32-bit FreeType against the 64-bit one.
const LLP64_NUMBERS: &str = "b66ccdde18eb898af0b9bda69273dca087fb15d9f550e007aaaa6802c35b5f5b";

/// LLP64 (diff review S1-18, N2, N3): where the LLP64 checks are silent (the size
/// (`crate::llp64_size`) and the glyph before loading (`glyph::Llp64` in `glyph::load`)), FreeType
/// with a 64-bit `FT_Long` (macOS, Linux) does not exceed 32 bits either on input (the size
/// request, the 16.16 matrix) or on output (box, offset, outline): hence the same numbers with a
/// 32-bit `FT_Long`. The sweep — glyph matrices from 1 to 2³¹ − 1 on the diagonal and off it, at
/// 72, 600 and 2400 ppi; the fonts — `pdfetest-sans.ttf` with upem 2048, 64, 16, 1 (at small em the
/// outline goes beyond 2³¹ with 64 bits), OpenType-CFF, Type 1 and the same TrueType and Type 1
/// with a zero box (N2: the glyph box is from the `NO_SCALE` load, not from `FontBBox`). Where the
/// check rejects, the refusal `Limit { what: "llp64" }` occurs only with 32 bits. Matrix elements
/// beyond 2³¹ exist on any platform (N3: the product in the decomposition is in Rust; through
/// `FT_Matrix_Multiply` on LLP64 there would be none, and the 'matrix' branch would be silent).
/// Outline points go no further than 2³⁰: `FT_Outline_Decompose` adds two points for a midpoint
/// (review N6). The numbers of the accepted cases and the counters are pinned (`LLP64_NUMBERS`,
/// review N5): with 32 bits the comparison 'in `i32`' always runs, and the hash checks them against
/// 64 bits.
#[test]
fn llp64_bound_is_sound() {
    let lib = library();
    let values: [i64; 9] = [
        1,
        1 << 8,
        1 << 16,
        1 << 20,
        1 << 24,
        1 << 26,
        1 << 28,
        1 << 30,
        (1 << 31) - 1,
    ];
    let fit = |v: i64| v.unsigned_abs() <= i32::MAX as u64;
    let half = |v: i64| v.unsigned_abs() <= 1 << 30;
    let mut hash = Sha256::new();
    let sans = fixture("pdfetest-sans.ttf");
    let zero = with_zero_head_bbox(sans.clone());
    let type1 = |bytes: Vec<u8>| {
        crate::program::prepare(&bytes, crate::Key::FontFile)
            .unwrap()
            .bytes
            .to_vec()
    };
    let fonts = [
        (sans.clone(), crate::Format::TrueType),
        (with_upem(sans.clone(), 64), crate::Format::TrueType),
        (with_upem(sans.clone(), 16), crate::Format::TrueType),
        (with_upem(sans, 1), crate::Format::TrueType),
        (fixture("otf-cff.otf"), crate::Format::Cff),
        (type1(fixture("t1.pfb")), crate::Format::Type1),
        (zero.clone(), crate::Format::TrueType),
        (with_upem(zero.clone(), 64), crate::Format::TrueType),
        (with_upem(zero, 16), crate::Format::TrueType),
        (
            type1(with_zero_font_bbox(fixture("t1.pfb"))),
            crate::Format::Type1,
        ),
    ];
    let (mut checked, mut sized, mut glyphs, mut wide, mut opened) = (0, 0, 0, 0, 0);
    let (mut zeroed, mut notdef) = (0, 0);
    for (bytes, format) in fonts {
        let Ok(mut f) = ifpdf_freetype::Face::new(&lib, std::sync::Arc::from(bytes)) else {
            continue;
        };
        opened += 1;
        let (upem, bbox) = (f.units_per_em(), f.bbox());
        // 'H' and a glyph beyond `num_glyphs`: its load fails, `glyph::load` takes glyph 0 (§5.2)
        // and checks its box.
        let gids = [f.char_index(u32::from('H')).unwrap(), f.num_glyphs() + 1];
        let flags = crate::glyph::flags(format, false, false);
        for (&gid, &a) in gids.iter().flat_map(|g| values.iter().map(move |a| (g, a))) {
            for &b in &[0, 1 << 16, 1 << 24, (1 << 31) - 1] {
                for &d in &values {
                    for ppi in [72, 600, 2400] {
                        let s = scale::decompose([a, b, 0, d], ppi, upem);
                        if !s.matrix.iter().all(|&v| fit(v)) {
                            wide += 1;
                        }
                        if crate::llp64_size(32, &s, upem).is_err() {
                            sized += 1;
                            assert!(crate::llp64_size(64, &s, upem).is_ok());
                            assert_eq!(
                                crate::llp64_size(32, &s, upem),
                                Err(crate::glyph::llp64_refusal())
                            );
                            continue;
                        }
                        let case =
                            format!("upem {upem} {bbox:?} gid {gid} [{a} {b} 0 {d}] {ppi}: {s:?}");
                        assert!(s.matrix.iter().all(|&v| fit(v)), "{case}");
                        assert!(
                            !ifpdf_freetype::request_overflows_long(s.size, s.size, s.xr, s.yr),
                            "{case}"
                        );
                        if f.set_size(s.size, s.size, s.xr, s.yr).is_err() {
                            continue;
                        }
                        f.set_transform(s.matrix);
                        let guard = |bits| crate::glyph::Llp64 {
                            bits,
                            scaled: s,
                            upem,
                        };
                        let mut untricked = false;
                        let load =
                            |f: &mut ifpdf_freetype::Face<'_>, bits, untricked: &mut bool| {
                                crate::glyph::load(f, gid, flags, untricked, Some(&guard(bits)))
                            };
                        // 64 bits: the check neither calls FreeType nor refuses.
                        let plain = load(&mut f, 64, &mut untricked)
                            .unwrap_or_else(|r| panic!("{case}: {r}"))
                            .map(|l| loaded_numbers(&l, &mut f));
                        let l = match load(&mut f, 32, &mut untricked) {
                            Err(r) => {
                                assert_eq!(r, crate::glyph::llp64_refusal(), "{case}");
                                glyphs += 1;
                                if bbox == [0; 4] {
                                    zeroed += 1;
                                }
                                if gid > f.num_glyphs() {
                                    notdef += 1;
                                }
                                continue;
                            }
                            Ok(None) => continue,
                            Ok(Some(l)) => l,
                        };
                        let (numbers, points) = loaded_numbers(&l, &mut f);
                        // The `NO_SCALE` probe before loading does not change it.
                        assert_eq!(
                            plain.as_ref(),
                            Some(&(numbers.clone(), points.clone())),
                            "{case}"
                        );
                        assert!(numbers.iter().all(|&v| fit(v)), "{case}: {numbers:?}");
                        assert!(points.iter().all(|&v| half(v)), "{case}: {points:?}");
                        hash.update(((numbers.len() + points.len()) as u64).to_le_bytes());
                        for v in numbers.iter().chain(&points) {
                            hash.update(v.to_le_bytes());
                        }
                        checked += 1;
                    }
                }
            }
        }
    }
    eprintln!(
        "LLP64: fonts {opened}, checked {checked}, rejected by size {sized}, by glyph {glyphs} (with a zero frame {zeroed}, with glyph 0 {notdef}), matrices beyond 2³¹ {wide}"
    );
    let digest = hex(&hash.finalize());
    eprintln!("LLP64: SHA-256 of the numbers {digest}");
    assert_eq!(opened, 9);
    assert_eq!((checked, sized, glyphs, wide), (11_782, 1_684, 3_768, 486));
    assert!(zeroed > 0 && notdef > 0);
    assert_eq!(digest, LLP64_NUMBERS);
    // The scale `FT_DivFix((size·res + 36)/72, upem)` beyond 2³¹ at a valid ppem: at upem 16 and
    // ppem 65 535 FreeType with 64 bits accepts the request, while a 32-bit `FT_Long` cannot hold
    // the scale 4 194 240·65 536/16; at upem 2048 it does.
    let mut f = ifpdf_freetype::Face::new(
        &lib,
        std::sync::Arc::from(with_upem(fixture("pdfetest-sans.ttf"), 16)),
    )
    .unwrap();
    f.set_size(65_535 * 64, 65_535 * 64, 72, 72).unwrap();
    let s = scale::Scaled {
        size: 65_535 * 64,
        xr: 72,
        yr: 72,
        matrix: [1, 0, 0, 1],
    };
    assert!(scale::llp64_size_overflow(&s, 16));
    assert!(!scale::llp64_size_overflow(&s, 2048));
}

/// The box probe of a 32-bit `FT_Long` (Windows) is one more load of the glyph: one whose height
/// follows the charstring operator `random` stays the same after it (brief S1-239).
#[test]
fn random_after_box_probe() {
    let fonts = [
        (crate::Format::Cff, bombfonts::random_plain_cff()),
        (crate::Format::Cff, bombfonts::random_cff(true)),
        (crate::Format::Type1, bombfonts::random_type1().0),
    ];
    for (k, (format, program)) in fonts.into_iter().enumerate() {
        let numbers = |bits| {
            let lib = library();
            let mut f = face(&lib, &program);
            let upem = f.units_per_em();
            let scaled = scale::decompose([24 << 16, 0, 0, 24 << 16], 600, upem);
            f.set_size(scaled.size, scaled.size, scaled.xr, scaled.yr)
                .unwrap();
            f.set_transform(scaled.matrix);
            let guard = crate::glyph::Llp64 { bits, scaled, upem };
            let flags = crate::glyph::flags(format, false, false);
            let loaded = crate::glyph::load(&mut f, 2, flags, &mut false, Some(&guard))
                .unwrap()
                .unwrap();
            loaded_numbers(&loaded, &mut f)
        };
        assert_eq!(numbers(32), numbers(64), "font {k}, {format:?}");
    }
}

/// The product of the §4.3 decomposition matrices (`scale::multiply`, review S1-18, N3) — in Rust,
/// as FreeType's `FT_Matrix_Multiply` and `FT_MulFix` with a 64-bit `FT_Long`: with 64 bits they
/// equal the FreeType call on any inputs, wraparound included; with 32 bits — where FreeType does
/// not truncate (inputs, products and sums in `i32`).
#[test]
fn multiply_matches_freetype() {
    let values: [i64; 22] = [
        0,
        1,
        -1,
        3,
        -3,
        0x7fff,
        0x8000,
        -0x8000,
        0x8001,
        0x10000,
        -0x10000,
        0x1_8000,
        (1 << 31) - 1,
        -(1 << 31),
        1 << 31,
        0x1_0000_0001,
        1 << 40,
        -(1 << 47) - 1,
        0x7fff_ffff_ffff,
        1 << 62,
        i64::MAX,
        i64::MIN,
    ];
    let long64 = ifpdf_freetype::long_bits() == 64;
    let fit = |v: &i64| i32::try_from(*v).is_ok();
    let mut n = 0;
    for &a in &values {
        for &b in &values {
            let ours = scale::mul_fix(a, b);
            if long64 || [a, b, ours].iter().all(fit) {
                assert_eq!(ours, ifpdf_freetype::mul_fix(a, b), "{a} × {b}");
                n += 1;
            }
        }
    }
    // Matrices from the values of a linear congruential sequence (seed 1).
    let mut seed: u64 = 1;
    let mut pick = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        values[(seed >> 33) as usize % values.len()]
    };
    let mut m = 0;
    for _ in 0..20_000 {
        let a = [pick(), pick(), pick(), pick()];
        let b = [pick(), pick(), pick(), pick()];
        let ours = scale::multiply(a, b);
        let parts = [
            scale::mul_fix(a[0], b[0]),
            scale::mul_fix(a[1], b[2]),
            scale::mul_fix(a[0], b[1]),
            scale::mul_fix(a[1], b[3]),
            scale::mul_fix(a[2], b[0]),
            scale::mul_fix(a[3], b[2]),
            scale::mul_fix(a[2], b[1]),
            scale::mul_fix(a[3], b[3]),
        ];
        let narrow = a.iter().chain(&b).chain(&parts).chain(&ours).all(fit);
        if long64 || narrow {
            assert_eq!(ours, ifpdf_freetype::matrix_multiply(a, b), "{a:?} × {b:?}");
            m += 1;
        }
    }
    eprintln!("mul_fix: {n} pairs, matrix_multiply: {m} pairs");
    assert!(n >= 100 && m >= 100);
}

/// Widths from the program on LLP64 (CI 46187696178): for prepared Type 1 and CFF the FreeType face
/// has upem 1, and the width matrix `METRICS_TM` at 72 ppi must not hit the scale 2³¹ — otherwise
/// `metrics` refuses on Windows. The same check for TrueType. 1000 pt does hit it (the §4.3
/// decomposition gives 512 px, the scale 2³¹).
#[test]
fn metrics_matrix_fits_llp64() {
    let lib = library();
    for (name, key) in [
        ("type1c-2048.cff", crate::Key::FontFile3Type1C),
        ("cff-nomatrix.cff", crate::Key::FontFile3Type1C),
        ("t1.pfb", crate::Key::FontFile),
        ("t1-matrix.pfb", crate::Key::FontFile),
        ("otf-cff.otf", crate::Key::FontFile3OpenType),
        ("pdfetest-sans.ttf", crate::Key::FontFile2),
    ] {
        let p = crate::program::prepare(&fixture(name), key).unwrap();
        let f = face(&lib, &p.bytes);
        let upem = f.units_per_em();
        let s = scale::decompose(crate::METRICS_TM.map(i64::from), 72, upem);
        assert_eq!(
            crate::llp64_size(32, &s, upem),
            Ok(()),
            "{name}: upem {upem}"
        );
        if upem == 1 {
            let big = scale::decompose([1000 << 16, 0, 0, 1000 << 16], 72, upem);
            assert!(scale::llp64_size_overflow(&big, upem), "{name}: {big:?}");
        }
    }
}

/// Brief S1-78 P2a, step 2: FreeType gets the integer parts of the axes (§4.2: hx = trunc(rx·65
/// 536) >> 16): with `-r100.5` it is 100, as with an integer 100, not 101.
#[test]
fn freetype_gets_whole_resolution() {
    use crate::Resolution;
    assert_eq!(Resolution([100.5, 100.5]).whole(), [100, 100]);
    assert_eq!(Resolution([150.9, 300.2]).whole(), [150, 300]);
    // A 12 pt matrix at 100 ppi: FreeType's size and resolution tell 100 from 101.
    for m in [
        [12 << 16, 0, 0, 12 << 16],
        [9 << 16, 3 << 15, -(3 << 15), 9 << 16],
    ] {
        let whole = scale::decompose(m, 100, 2048);
        assert_eq!(scale::decompose(m, Resolution([100.5, 100.5]), 2048), whole);
        assert_ne!(scale::decompose(m, 101, 2048), whole, "{m:?}");
        let pair = scale::decompose(m, Resolution([150.0, 300.0]), 2048);
        assert_eq!(scale::decompose(m, Resolution([150.7, 300.2]), 2048), pair);
    }
}
