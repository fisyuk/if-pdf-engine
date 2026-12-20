//! The own families of the text synthetics (brief S1-18, A5): P, R, Sh, K, O, T, N. The seeds and
//! the number of cases are here, by a commit before the first comparison with gs; a change of the
//! generator is a row of `result.md`. The seed of P is given by the diff reviewer ([`SEED_P`]).
#![allow(dead_code)]

use std::sync::Arc;

use crate::build::{
    FontDef, Page, Program, cid_cff_fm, cmap30_high, fixture, fmt, is_outline, liberation, ls,
    pdf_string, post3, stream,
};
use crate::cases::{
    CID_NOTDEF, CLIP_NO_GLYPHS, Case, Expect, MAC_OS_ROMAN, MISSING_WIDTH, NEGATIVE_FIT, OC_HIDDEN,
    T1_BUILTIN, T1_NOTDEF, T3_NO_PROC, T3_WIDTH, TEXT_STROKE, TR3_ADVANCE, TT_ENCODING, advance,
    case, cid2, codes, line, ls_font, one_code, round6, tj, tt_with,
};
use crate::common::Lcg;

/// The seed of the family P: the diff reviewer replaces it with their own (brief A5).
pub const SEED_P: u64 = 0x5118_0050;
/// Cases of P: 35 random and 5 at the rounding threshold of the start of §3.
pub const COUNT_P: usize = 35;

/// Families without 600 ppi (S1-81-P6, audit A): their code paths read no scale beyond the matrix
/// above 300 ppi. 600 ppi stays for family T (the glyph-cache cut-off, `ifpdf-font/src/scale.rs`
/// `would_cache`), §19 (Type 3 among them) and R.
pub const NO_600: [&str; 7] = ["П", "К", "Н", "О", "Ш", "S1", "Сим"];

/// Family of a case: its name up to the first `-` (`§19-70` — §19, `S1-41-fit-sans` — S1).
pub fn family(name: &str) -> &str {
    name.split('-').next().unwrap_or(name)
}

/// Whether `text.tsv` has rows of case `name` at `ppi` (S1-81-P6, audit A): no 600 ppi in the
/// families of [`NO_600`]; 300 ppi stays everywhere (sub-pixel advance).
pub fn at_resolution(name: &str, ppi: u32) -> bool {
    !(ppi == 600 && NO_600.contains(&family(name)))
}

/// All families.
pub fn all() -> Vec<Case> {
    let mut v = Vec::new();
    v.extend(p());
    v.extend(r());
    v.extend(sh());
    v.extend(k());
    v.extend(o());
    v.extend(o_stroke());
    v.extend(t());
    v.extend(n());
    v.extend(sym());
    v.push(missing_width_fit());
    v.extend(fit_near_zero());
    v
}

/// T6 of brief S1-168, D5 (measure `s1168_syn`, `w_fit_mw`): a non-embedded `/Type1 /FooBar`, flag
/// 32, substituted by flags with width fitting (`/Widths` 400 for 97…122), `/MissingWidth 700`;
/// the shown `H` and space are outside FirstChar…LastChar and take 700 as it is (ISO 32000-2 Table
/// 109), with the D5 note. The equivalent file lists 700 for them from FirstChar 32 and 0 for the
/// other codes below 97, so the fitting factor (over the nonzero widths of 96…122) is the same and
/// gs draws it by the standard. Catches a change toward the gs scaling of `/MissingWidth`.
fn missing_width_fit() -> Case {
    // `/MissingWidth` is a descriptor key: a whole dictionary, the descriptor as `{0}`.
    let font = |widths: String| FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type1 /BaseFont /FooBar {widths} /FontDescriptor {{0}} 0 R >>"
        ),
        extra: vec![
            b"<< /Type /FontDescriptor /FontName /FooBar /Flags 32 \
               /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
               /CapHeight 700 /StemV 80 /MissingWidth 700 >>"
                .to_vec(),
        ],
    };
    let show = |font: FontDef| {
        Page::new(
            220.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj("Hamburgefonstiv quiz")),
        )
    };
    let fitted = vec!["400"; 26].join(" ");
    let low: Vec<&str> = (32..97)
        .map(|code| if code == 32 || code == 72 { "700" } else { "0" })
        .collect();
    let page = show(font(format!(
        "/FirstChar 97 /LastChar 122 /Widths [{fitted}]"
    )));
    let equivalent = show(font(format!(
        "/FirstChar 32 /LastChar 122 /Widths [{} {fitted}]",
        low.join(" ")
    )));
    case("Н-fit-missing-width", &page, &[72], Expect::Match)
        .unembedded()
        .standard(&equivalent, MISSING_WIDTH)
}

/// T2 of brief S1-168, D7 (`research/37` §1, measure `s1168_fit`): a non-embedded `/Type1
/// /FooBar`, flag 32, no `/Encoding`, 20 pt, substituted by flags with width fitting at a `/Widths`
/// sum Sw ≤ 0 or near 0; a listed width of 400 advances 8 pt.
/// - `S1-168-fit-turned`: FirstChar 97, W(97…121) = 400, W(122) = −15,400 (`z`, not shown;
///   r ≈ −0.42); the glyphs are turned, each advances by its width (ISO 32000-2 §9.4.4), with the
///   D7 note. The equivalent page shows each glyph by its own `Tj` after a `Td` to its position by
///   the standard (`H`, outside FirstChar…LastChar, has width 0), so gs draws the turned glyphs
///   where the standard puts them.
/// - `S1-168-fit-tiny`: as `wz_follow`: FirstChar 96, W(96) = −10,400, W(97…122) = 400 (a tiny
///   r > 0), `<6162>` then a Helvetica `X` in the same `BT`: nothing to fill, no refusal.
fn fit_near_zero() -> Vec<Case> {
    let font = |first: u32, widths: Vec<String>| {
        FontDef::simple(
            "Type1",
            "FooBar",
            &format!(
                "/FirstChar {first} /LastChar 122 /Widths [{}]",
                widths.join(" ")
            ),
            32,
            None,
        )
    };
    let helvetica = FontDef::Simple {
        subtype: "Type1",
        base: "Helvetica".into(),
        keys: String::new(),
        flags: None,
        program: None,
    };
    let text = "Hamburgefonstiv";
    let mut turned_widths = vec!["400".to_string(); 25];
    turned_widths.push("-15400".into());
    let turned =
        |content: String| Page::new(240.0, 80.0, vec![font(97, turned_widths.clone())], content);
    let page = turned(format!("BT /F0 20 Tf 40 40 Td {} ET", tj(text)));
    let mut by_glyph = String::from("BT /F0 20 Tf 40 40 Td");
    for (i, c) in text.chars().enumerate() {
        let step = if i < 2 { 0 } else { 8 };
        by_glyph.push_str(&format!(" {step} 0 Td {}", tj(&c.to_string())));
    }
    by_glyph.push_str(" ET");
    let equivalent = turned(by_glyph);
    let mut tiny_widths = vec!["-10400".to_string()];
    tiny_widths.extend(vec!["400".to_string(); 26]);
    let tiny = Page::new(
        240.0,
        80.0,
        vec![font(96, tiny_widths), helvetica],
        "BT /F0 20 Tf 40 40 Td <6162> Tj /F1 20 Tf (X) Tj ET",
    );
    vec![
        case("S1-168-fit-turned", &page, &[72], Expect::Match)
            .unembedded()
            .standard(&equivalent, NEGATIVE_FIT),
        case("S1-168-fit-tiny", &tiny, &[72], Expect::Match).unembedded(),
    ]
}

/// The LS keys beyond the program: `/Encoding`, `/FirstChar`, `/LastChar`, `/Widths`.
fn ls_keys() -> String {
    let FontDef::Simple { keys, .. } = ls_font() else {
        unreachable!()
    };
    keys
}

// ---------- P: position ----------

fn p() -> Vec<Case> {
    let mut v = Vec::new();
    let mut rng = Lcg(SEED_P);
    let texts = ["Ham burg", "fo ns tiv", "gyp Wq"];
    for k in 0..COUNT_P {
        let size = rng.grid(6.0, 24.0);
        let (x, y) = (rng.grid(5.0, 45.0), rng.grid(20.0, 80.0));
        let matrix = match rng.below(6) {
            0 => format!("1 0 0 1 {x} {y} Tm"),
            1 => {
                let (s, c) = (rng.unit() * std::f64::consts::TAU).sin_cos();
                format!(
                    "{} {} {} {} {x} {y} Tm",
                    fmt(round6(c)),
                    fmt(round6(s)),
                    fmt(round6(-s)),
                    fmt(round6(c))
                )
            }
            2 => format!("-1 0 0 1 {} {y} Tm", rng.grid(55.0, 95.0)),
            3 => format!("1 0 0 -1 {x} {} Tm", rng.grid(20.0, 60.0)),
            4 => format!("1 0 {} 1 {x} {y} Tm", rng.decimal(-0.6, 0.6)),
            _ => format!(
                "{} 0 0 {} {x} {y} Tm",
                rng.decimal(0.4, 1.8),
                rng.decimal(0.4, 1.8)
            ),
        };
        let mut params = Vec::new();
        if rng.below(2) == 0 {
            params.push(format!("{} Tc", rng.decimal(-0.5, 1.5)));
        }
        if rng.below(2) == 0 {
            params.push(format!("{} Tw", rng.decimal(-2.0, 6.0)));
        }
        if rng.below(2) == 0 {
            let tz = ["50", "75", "87.5", "130"][rng.below(4) as usize];
            params.push(format!("{tz} Tz"));
        }
        if rng.below(2) == 0 {
            params.push(format!("{} Ts", rng.decimal(-3.0, 3.0)));
        }
        params.push(format!("{} TL", rng.decimal(8.0, 20.0)));
        let text = texts[rng.below(3) as usize];
        let show = match rng.below(4) {
            0 => tj(text),
            1 => {
                let parts: Vec<String> = text
                    .split(' ')
                    .map(|w| {
                        format!(
                            "{} {}",
                            pdf_string(w.as_bytes()),
                            rng.below(601) as i64 - 300
                        )
                    })
                    .collect();
                format!("[{}] TJ", parts.join(" "))
            }
            2 => format!("{} {} '", tj("Ham"), pdf_string(text.as_bytes())),
            _ => format!(
                "{} {} {} \"",
                rng.decimal(-1.0, 4.0),
                rng.decimal(-0.3, 1.0),
                pdf_string(text.as_bytes())
            ),
        };
        let page = Page::new(
            100.0,
            100.0,
            vec![ls_font()],
            format!("BT /F0 {size} Tf {} {matrix} {show} ET", params.join(" ")),
        );
        v.push(case(format!("П-{k}"), &page, &[], Expect::Match));
    }
    // At the §3 rounding threshold at 72 ppi: half a pixel on a negative axis: (c + 128) >> 8 and
    // rounding to the nearest (away from zero) differ.
    let edge: [(&str, &str); 5] = [
        ("p-edge-x", "BT /F0 24 Tf -3.5 50 Td (H) Tj ET"),
        ("p-edge-y", "BT /F0 24 Tf 10 100.5 Td (gjpq) Tj ET"),
        ("p-edge-x0", "BT /F0 24 Tf -0.5 50 Td (Hm) Tj ET"),
        (
            "p-edge-rot",
            "BT /F0 24 Tf -1 0 0 -1 50 100.5 Tm (Wo) Tj ET",
        ),
        ("p-edge-90", "BT /F0 24 Tf 0 -1 1 0 -2.5 90 Tm (Hm) Tj ET"),
    ];
    for (name, content) in edge {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Step 6 (the edge shift on the corpus): for a space with `Tc` and `Tw` the sum w + Tw/fs is in
    // `f64`, without rounding to `f32` (§10.2 items 2–3, the measurement `method/advance.py`).
    // Rounding the sum to `f32` shifts the start of 'l' by a pixel: the first is from the 13th
    // glyph at 600 ppi and from the 15th at 300 (9 pt), from the 16th at 600 and from the 23rd at
    // 300 (4 pt).
    let tw: [(&str, &str); 2] = [
        (
            "tw-double",
            "BT /F0 9 Tf 0.001 Tc 0.002 Tw 1 0 0 1 5 50 Tm (l l l l l l l l l l l l ) Tj ET",
        ),
        (
            "tw-double-4",
            "BT /F0 4 Tf -0.05 Tc 0.003 Tw 1 0 0 1 5 50 Tm (l l l l l l l l l l l l ) Tj ET",
        ),
    ];
    for (name, content) in tw {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Step 6 (the corpus): for Type 1 and CFF the width `/Widths` is f32(W·k)·FontMatrix, k =
    // 0.001/|FontMatrix·(1, 0)| (§13, the measurement `method/advance.py`). W 594 at size 10 and
    // 300 ppi: 594 × 0.001 × 10 × 300/72 × 256 = 6336 exactly; f32(W·0.001) gives 6335, and the
    // second glyph with the start fraction 192/256 (x = 21.3 pt) goes a pixel to the left.
    let keys = "/Encoding /WinAnsiEncoding /FirstChar 65 /LastChar 65 /Widths [594]";
    let programs = [
        ("k-t1", Program::type1(fixture("t1.pfb"))),
        (
            "k-cff",
            Program::file3("Type1C", fixture("cff-nomatrix.cff")),
        ),
    ];
    for (name, program) in programs {
        let font = FontDef::simple("Type1", "PdfeTest", keys, 32, Some(program));
        let page = Page::new(
            100.0,
            100.0,
            vec![font],
            "BT /F0 1 Tf 10 0 0 10 21.3 50 Tm (AAAAAAAA) Tj 10 0 0 10 1.3 20 Tm (AAAAAAAA) Tj ET",
        );
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    // Step 6 (`research/25` §25): the width `/W` of CIDFontType0 goes back through M⁻¹ (`f32`) and
    // forward by the symbol matrix M × S, M = f32(FD × top dictionary). Experiment e19: W 275 at
    // `Tf` 1 and Tm 6; the simple-font rule (W/1000 through S) differs from gs from the 17th glyph
    // at 300 ppi; two rows of 50 glyphs. The FontMatrix variants are a rebuild (`cid_cff_fm`): top
    // / FD, as e19; in the last one two FDs with a different M (FDSelect).
    let codes = |cids: &[u16]| -> String {
        let one: String = cids.iter().map(|c| format!("{c:04X}")).collect();
        one.repeat(50 / cids.len())
    };
    let text = |cids: &[u16]| {
        let c = codes(cids);
        format!("BT /F0 1 Tf 6 0 0 6 2 25 Tm <{c}> Tj 6 0 0 6 2.3 8 Tm <{c}> Tj ET")
    };
    let diag = |k: f64| Some([k, 0.0, 0.0, k, 0.0, 0.0]);
    let fdarray = cid0(
        Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
        "Identity-H",
        "/W [79 [275]]",
    );
    let page = Page::new(100.0, 40.0, vec![fdarray], text(&[79]));
    v.push(case("П-cid-w-275", &page, &[], Expect::Match));
    // A fractional W (diff review of step 6, item 2): gs reads a real number as `f32`
    // (`research/21` §1.1), W is as read. With Tm 6.25 and W 275.4 the glyph shift at 300 ppi is
    // 1835/256 px, with W in `f64` it is 1836/256 (the same at 150 and 600 ppi).
    let fdarray = cid0(
        Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
        "Identity-H",
        "/W [79 [275.4]]",
    );
    let c = codes(&[79]);
    let page = Page::new(
        100.0,
        40.0,
        vec![fdarray],
        format!("BT /F0 1 Tf 6.25 0 0 6.25 2 25 Tm <{c}> Tj 6.25 0 0 6.25 2.3 8 Tm <{c}> Tj ET"),
    );
    v.push(case("П-cid-w-dec", &page, &[], Expect::Match));
    // A top dictionary without FontMatrix with a FontMatrix in the FD (§25.2: FD × 1000, M = FD) is
    // `cid-fm-none-*` (diff review of step 6, item 1). A top [0.0007 …] with an FD [1.3 …] is not
    // here: the glyph render with the FD FontMatrix is not as in gs (a queue row,
    // `measurements.md`, 'Step 6: the width `/W` of CIDFontType0').
    type Matrix = Option<[f64; 6]>;
    let built: [(&str, Matrix, Vec<Matrix>); 4] = [
        ("cid-fm-1-001", diag(1.0), vec![diag(0.001)]),
        ("cid-fm-0005-none", diag(0.0005), vec![None]),
        ("cid-fm-0003-third", diag(0.003), vec![diag(1.0 / 3.0)]),
        ("cid-fm-none-001", None, vec![diag(0.001)]),
    ];
    for (name, top, fds) in built {
        let program = cid_cff_fm(60, top, &fds, &[(0, 0)]);
        let font = cid0(
            Program::file3("CIDFontType0C", program),
            "Identity-H",
            "/W [5 [275]]",
        );
        let page = Page::new(100.0, 40.0, vec![font], text(&[5]));
        v.push(case(format!("П-{name}"), &page, &[], Expect::Match));
    }
    let program = cid_cff_fm(
        60,
        diag(1.0),
        &[diag(0.001), diag(0.0005)],
        &[(0, 0), (30, 1)],
    );
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case("П-cid-fm-two-fd", &page, &[], Expect::Match));
    // Two FDs with a FontMatrix without a FontMatrix of the top dictionary: M = FD for each.
    let program = cid_cff_fm(60, None, &[diag(0.001), diag(0.0005)], &[(0, 0), (30, 1)]);
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case("П-cid-fm-none-two-fd", &page, &[], Expect::Match));
    // A FontMatrix in one FD of two without a top one: gs treats the FD without it by the quirk of
    // §25.2 (not measured), FreeType as an identity: the font refused, the show left out with its
    // `font` record (S1-263 P5-6).
    let program = cid_cff_fm(60, None, &[diag(0.001), None], &[(0, 0), (30, 1)]);
    let font = cid0(
        Program::file3("CIDFontType0C", program),
        "Identity-H",
        "/W [5 [275] 50 [270]]",
    );
    let page = Page::new(100.0, 40.0, vec![font], text(&[5, 50]));
    v.push(case("П-cid-fm-none-mixed", &page, &[], Expect::LeftOut));
    v
}

// ---------- R: threshold ----------

/// The first size on a 1/16 pt grid in (lo, hi] where the glyph `ch` is a contour at `ppi`.
fn threshold(ch: &str, ppi: u32) -> Option<u32> {
    let page = |n: u32| line(ls_font(), ch, f64::from(n) / 16.0, 5.0, 20.0);
    let (mut lo, mut hi) = (16u32, 2000 * 16);
    if !is_outline(&page(hi), ppi) || is_outline(&page(lo), ppi) {
        return None;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if is_outline(&page(mid), ppi) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(hi)
}

fn r() -> Vec<Case> {
    let mut v = Vec::new();
    let pairs: [(&str, u32); 10] = [
        ("W", 72),
        ("M", 150),
        ("@", 300),
        ("g", 600),
        ("O", 1200),
        ("a", 2400),
        ("e", 4800),
        ("i", 300),
        ("m", 600),
        ("B", 150),
    ];
    for (ch, ppi) in pairs {
        let n = threshold(ch, ppi).unwrap_or_else(|| panic!("threshold '{ch}' at {ppi} ppi"));
        for (tag, m) in [("bitmap", n - 1), ("outline", n)] {
            let size = f64::from(m) / 16.0;
            let page = line(ls_font(), ch, size, 5.0, 20.0);
            v.push(case(
                format!("Р-{ch}-{ppi}-{tag}"),
                &page,
                &[ppi],
                Expect::Match,
            ));
        }
    }
    // The last 1/64 pt step before the jump of the box width through 64·j: gs already draws by
    // contour: the resolution multiplier f32(1/f32(ppi/72)) (`research/25` §21.3; the measurement
    // of `measurements.md`, 'The §6.2 threshold at a width multiple of 64').
    for (ch, ppi, size) in [
        ("M", 150, 229.6875),
        ("d", 300, 136.203125),
        ("W", 150, 196.5625),
    ] {
        let page = line(ls_font(), ch, size, 5.0, 20.0);
        v.push(case(
            format!("Р-шаг-{ch}-{ppi}"),
            &page,
            &[ppi],
            Expect::Match,
        ));
    }
    // The 16.16 overflow (§4.2): the engine leaves the show out with its `font` record (S1-263
    // P5-6; a refusal `Later` of ifpdf-font, part 1, before); gs gives a contour for `O` and
    // nothing for `H` (S1-263 P5, the `text` regeneration: `H` matched gs).
    let huge = [
        ("H", "BT /F0 40000 Tf -3150 -13150 Td (H) Tj ET"),
        ("O", "BT /F0 40000 Tf -1950 -14350 Td (O) Tj ET"),
    ];
    for (ch, content) in huge {
        let page = Page::new(100.0, 100.0, vec![ls_font()], content);
        let expect = if ch == "O" {
            Expect::LeftOut
        } else {
            Expect::Match
        };
        v.push(case(format!("Р-16.16-{ch}"), &page, &[], expect));
    }
    v
}

// ---------- Sh: programs ----------

/// A CIDFontType0 with the program `program`.
fn cid0(program: Program, encoding: &str, keys: &str) -> FontDef {
    FontDef::Type0 {
        encoding: format!("/{encoding}"),
        descendant: format!("/Subtype /CIDFontType0 {keys}"),
        program: Some(program),
    }
}

/// A simple TrueType from `data` with the LS widths (a program without `hmtx` does not give them).
fn tt_ls_widths(data: Arc<[u8]>) -> FontDef {
    FontDef::Simple {
        subtype: "TrueType",
        base: "PdfeTest".into(),
        keys: ls_keys(),
        flags: Some(32),
        program: Some(Program::truetype(data)),
    }
}

/// A simple font `program` with WinAnsi and the `/Widths` of the program.
fn simple(subtype: &'static str, program: Program) -> FontDef {
    FontDef::simple(
        subtype,
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(program),
    )
    .with_widths(32, 255)
}

/// LS with an `FFTM` table record (FreeType does not read it) after the end of the file.
fn ls_record_past_end() -> Arc<[u8]> {
    let mut data = ls().to_vec();
    let tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let len = data.len() as u32;
    for i in 0..tables {
        let at = 12 + 16 * i;
        if &data[at..at + 4] == b"FFTM" {
            data[at + 8..at + 12].copy_from_slice(&(len + 4096).to_be_bytes());
        }
    }
    Arc::from(data)
}

/// «Hamburg» GID Liberation Sans.
const HAMBURG_GIDS: [u16; 7] = [43, 68, 80, 69, 88, 85, 74];

fn sh() -> Vec<Case> {
    let mut v = Vec::new();
    let show = |font: FontDef, size: &str, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 {size} Tf 5.3 12.6 Td {body} ET"),
        )
    };
    let simple_rows: Vec<(&str, FontDef, &str)> = vec![
        ("sans-7", FontDef::tt(fixture("pdfetest-sans.ttf")), "7"),
        ("sans-11", FontDef::tt(fixture("pdfetest-sans.ttf")), "11"),
        ("sans-19", FontDef::tt(fixture("pdfetest-sans.ttf")), "19"),
        ("f1-9", FontDef::tt(fixture("f1-nobytecode.ttf")), "9"),
        ("f1-15", FontDef::tt(fixture("f1-nobytecode.ttf")), "15"),
        ("f2-9", FontDef::tt(fixture("f2-prep7.ttf")), "9"),
        ("f2-15", FontDef::tt(fixture("f2-prep7.ttf")), "15"),
        ("f3-9", FontDef::tt(fixture("f3-prep8.ttf")), "9"),
        ("f3-15", FontDef::tt(fixture("f3-prep8.ttf")), "15"),
        (
            "e15-glyph-30",
            FontDef::tt(fixture("e15-glyph-0x28.ttf")),
            "30",
        ),
        (
            "e15-pop-30",
            FontDef::tt(fixture("e15-glyph-pop.ttf")),
            "30",
        ),
        (
            "e15-prep-13",
            FontDef::tt(fixture("e15-prep-0x28.ttf")),
            "13",
        ),
        ("tricky-12", FontDef::tt(fixture("tricky.ttf")), "12"),
        ("tricky-30", FontDef::tt(fixture("tricky.ttf")), "30"),
        ("nohmtx", tt_ls_widths(fixture("nohmtx.ttf")), "12"),
        ("noloca", tt_ls_widths(fixture("noloca.ttf")), "12"),
        ("fewhmetrics", FontDef::tt(fixture("fewhmetrics.ttf")), "12"),
        ("past-end", FontDef::tt(ls_record_past_end()), "12"),
        (
            "t1-matrix-12",
            simple("Type1", Program::type1(fixture("t1-matrix.pfb"))),
            "12",
        ),
        (
            "t1-matrix-30",
            simple("Type1", Program::type1(fixture("t1-matrix.pfb"))),
            "30",
        ),
        (
            "t1-9",
            simple("Type1", Program::type1(fixture("t1.pfb"))),
            "9",
        ),
        (
            "cff-nomatrix-15",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("cff-nomatrix.cff")),
            ),
            "15",
        ),
        (
            "type1c-2048-9",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("type1c-2048.cff")),
            ),
            "9",
        ),
        (
            "type1c-2048-24",
            simple(
                "Type1",
                Program::file3("Type1C", fixture("type1c-2048.cff")),
            ),
            "24",
        ),
        (
            "otf-cff-15",
            simple("Type1", Program::file3("OpenType", fixture("otf-cff.otf"))),
            "15",
        ),
    ];
    for (name, font, size) in simple_rows {
        let page = show(font, size, tj("Hamburg"));
        // Without `hmtx` and without `loca` FreeType does not open the face, but gs draws: by the
        // brief (A5, Sh) 'matched' or `GsOnly`; for us the font refused (R5), the show left out
        // with its `font` record (S1-263 P5-6): `noloca` then matches gs, `nohmtx` does not.
        let expect = if name == "nohmtx" {
            Expect::LeftOut
        } else {
            Expect::Match
        };
        v.push(case(format!("Ш-{name}"), &page, &[], expect));
    }
    let hamburg = codes(&HAMBURG_GIDS);
    let cid_rows: Vec<(&str, FontDef, &str, String, Expect)> = vec![
        (
            "otf-cid-12",
            cid0(
                Program::file3("OpenType", fixture("otf-cid.otf")),
                "Identity-H",
                "",
            ),
            "12",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "otf-cid-24",
            cid0(
                Program::file3("OpenType", fixture("otf-cid.otf")),
                "Identity-H",
                "",
            ),
            "24",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid-fdarray-9",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-H",
                "",
            ),
            "9",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid-fdarray-20",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-H",
                "/W [43 [700 520] 80 [800]]",
            ),
            "20",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid2-w-dw",
            cid2("Identity-H", "/DW 400 /W [68 [600] 80 88 650]"),
            "14",
            format!("{hamburg} Tj"),
            Expect::Match,
        ),
        (
            "cid2-rot",
            cid2("Identity-H", ""),
            "14",
            format!("0.8 0.6 -0.6 0.8 20 5 Tm {hamburg} Tj"),
            Expect::Match,
        ),
    ];
    for (name, font, size, body, expect) in cid_rows {
        let page = show(font, size, body);
        v.push(case(format!("Ш-{name}"), &page, &[], expect));
    }
    // CID 5000 beyond `numGlyphs` (brief S1-41, R2, landing 3; before it the refusal `GsOnly`):
    // `Identity-H` has no notdef record, so CID 0, glyph 0 (§9.7.6.3). gs draws glyph 0 not as its
    // own CID 0 (an edge by a pixel at 72–300 ppi, the measurement of step 3.5): 'by the standard';
    // the equivalent file is code 0.
    let past = |cid: u16| {
        show(
            cid2("Identity-H", ""),
            "12",
            format!("{} Tj", codes(&[43, cid, 68])),
        )
    };
    v.push(case("Ш-gid-past-end", &past(5000), &[], Expect::Match).standard(&past(0), CID_NOTDEF));
    // Vertical ones: a page of 40 × 100 pt.
    let vertical: Vec<(&str, FontDef)> = vec![
        (
            "cid-fdarray-v",
            cid0(
                Program::file3("CIDFontType0C", fixture("cid-fdarray.cff")),
                "Identity-V",
                "/DW2 [880 -1000]",
            ),
        ),
        (
            "cid2-v-w2",
            cid2("Identity-V", "/W2 [68 [-700 250 800] 80 85 -900 300 750]"),
        ),
        ("cid2-v-dw2", cid2("Identity-V", "/DW2 [700 -1100]")),
    ];
    for (name, font) in vertical {
        let page = Page::new(
            40.0,
            100.0,
            vec![font],
            format!("BT /F0 11 Tf 1 0 0 1 20.3 92.6 Tm {hamburg} Tj ET"),
        );
        v.push(case(format!("Ш-{name}"), &page, &[], Expect::Match));
    }
    v
}

// ---------- K: encodings ----------

fn k() -> Vec<Case> {
    let mut v = Vec::new();
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let lib = |name: &str| fixture(&format!("{name}.ttf"));
    let t1 = |flags: u32, keys: &str| {
        FontDef::simple(
            "Type1",
            "PdfeTest",
            keys,
            flags,
            Some(Program::type1(fixture("t1.pfb"))),
        )
        .with_widths(32, 255)
    };
    let mut rows: Vec<(String, FontDef, u8)> = Vec::new();
    // Rare AGL names for nonsymbolic (3,1) (§12.2).
    for name in [
        "dotlessi",
        "florin",
        "uni20AC",
        "Euro",
        "afii10017",
        "afii10071",
        "u0041",
        "uni00410042",
        "Omega",
        "mu",
        // `uniXXXX` not from the cmap (`research/25` §23 item 3: gs goes straight to the cmap,
        // without `post` and without the code itself).
        "uniE000",
    ] {
        rows.push((
            format!("agl-{name}"),
            tt_with(ls(), "PdfeTest", 32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    // Type 1: name → CharStrings → AGL (§12.3).
    for name in ["uni0042", "Zhe", "space"] {
        rows.push((
            format!("t1-{name}"),
            t1(32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    rows.push((
        "t1-base-macroman".into(),
        t1(
            32,
            "/Encoding << /Type /Encoding /BaseEncoding /MacRomanEncoding /Differences [66 /H] >>",
        ),
        0x80,
    ));
    // The MacRoman table in the path 'name → MacRoman → cmap (1,0)' (R6; to measure, the brief).
    for name in ["currency", "Euro", "Adieresis", "dagger", "fi", "Ydieresis"] {
        rows.push((
            format!("mac-{name}"),
            tt_with(lib("lib10"), "PdfeTest", 32, &diff(&format!("65 /{name}"))),
            0x41,
        ));
    }
    // Symbolic without (3,0) with /Encoding → nonsymbolic, MacRoman with only (1,0) (§12.2 item 4).
    rows.push((
        "sym-10-winansi".into(),
        tt_with(lib("lib10"), "PdfeTest", 4, "/Encoding /WinAnsiEncoding"),
        0x80,
    ));
    // A TrueType without a cmap: symbolic and nonsymbolic.
    rows.push((
        "nocmap-sym".into(),
        tt_with(lib("nocmap"), "PdfeTest", 4, ""),
        0x41,
    ));
    rows.push((
        "nocmap-nonsym".into(),
        tt_with(lib("nocmap"), "PdfeTest", 32, ""),
        0x41,
    ));
    rows.push((
        "nocmap-winansi".into(),
        tt_with(lib("nocmap"), "PdfeTest", 32, "/Encoding /WinAnsiEncoding"),
        0x41,
    ));
    rows.push((
        "nocmap-sym-diff".into(),
        tt_with(lib("nocmap"), "PdfeTest", 4, &diff("65 /B")),
        0x41,
    ));
    // A subset prefix on Symbol: gs does not strip the prefix, so the name is not Symbol and the
    // font is nonsymbolic by flags; by ISO 32000-1 §9.6.6.4 the name `/BaseFont` does not count:
    // the same.
    rows.push((
        "prefix-symbol".into(),
        tt_with(ls(), "ABCDEF+Symbol", 32, &diff("65 /B")),
        0x41,
    ));
    // `.notdef` in `/Differences` for a program without glyph names (`post` 3.0): not found in
    // `post` is the gs rule, the code itself through the cmap (diff review of step 4, N7;
    // measurement: gs gives 'A').
    rows.push((
        "notdef-post3".into(),
        tt_with(post3(&ls()), "PdfeTest", 32, &diff("65 /.notdef")),
        0x41,
    ));
    // A CFF with /Differences.
    rows.push((
        "cff-diff".into(),
        FontDef::simple(
            "Type1",
            "PdfeTest",
            &diff("65 /H"),
            32,
            Some(Program::file3("Type1C", fixture("cff-nomatrix.cff"))),
        )
        .with_widths(32, 255),
        0x41,
    ));
    // The standard wins over gs (Ilya's decision of 2026-11-29): equivalent files. `K-t1-uni0042`:
    // the name is not in the program: `/.notdef` explicit (§9.6.6.2; gs gives 'B' by AGL).
    // `K-mac-currency`: by Mac OS Roman (table 115) `currency` has no code, the glyph is from
    // `post` (gs gives the Euro of code 0xDB): the same program with a cmap (3,1),
    // `pdfetest-sans.ttf`, from which `lib10` is derived (`method/fixtures.py`), the name through
    // AGL.
    let equivalent = |name: &str| -> Option<(FontDef, &'static str)> {
        Some(match name {
            "t1-uni0042" => (t1(32, &diff("65 /.notdef")), T1_NOTDEF),
            "mac-currency" => (
                tt_with(lib("pdfetest-sans"), "PdfeTest", 32, &diff("65 /currency")),
                MAC_OS_ROMAN,
            ),
            _ => return None,
        })
    };
    for (name, font, code) in rows {
        let page = one_code(font, code, "40", "10", "15");
        let c = case(format!("К-{name}"), &page, &[], Expect::Match);
        v.push(match equivalent(&name) {
            Some((font, clause)) => c.standard(&one_code(font, code, "40", "10", "15"), clause),
            None => c,
        });
    }
    // Symbolic without (3,0) with an `/Encoding` dictionary, the program has (1,0) and (3,1): by
    // ISO 32000-1 §9.6.6.4 `/Encoding` does not apply, the code goes through (1,0): 0x80 is Ä (Mac
    // OS Roman); gs uses WinAnsi, €. The equivalent file is nonsymbolic with `/Differences [128
    // /Adieresis]`.
    let page = one_code(
        tt_with(ls(), "PdfeTest", 4, &diff("65 /B")),
        0x80,
        "40",
        "10",
        "15",
    );
    let equivalent = one_code(
        tt_with(ls(), "PdfeTest", 32, &diff("128 /Adieresis")),
        0x80,
        "40",
        "10",
        "15",
    );
    v.push(case("К-sym-ls-diff-80", &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING));
    // An `/Encoding` dictionary for nonsymbolic: the empty places of the base are filled from
    // StandardEncoding (ISO 32000-1 §9.6.6.4; diff review of step 4, N4): MacRoman 0xB2 is
    // `dagger`, MacExpert 0xA8 is `currency`; gs does not fill. The equivalent file has these names
    // in `/Differences`.
    for (name, base, code, glyph) in [
        ("fill-mac-b2", "MacRomanEncoding", 0xB2u8, "dagger"),
        ("fill-expert-a8", "MacExpertEncoding", 0xA8, "currency"),
    ] {
        let encoding =
            |diff: &str| format!("/Encoding << /Type /Encoding /BaseEncoding /{base}{diff} >>");
        let page = one_code(
            tt_with(ls(), "PdfeTest", 32, &encoding("")),
            code,
            "40",
            "10",
            "15",
        );
        let equivalent = one_code(
            tt_with(
                ls(),
                "PdfeTest",
                32,
                &encoding(&format!(" /Differences [{code} /{glyph}]")),
            ),
            code,
            "40",
            "10",
            "15",
        );
        v.push(
            case(format!("К-{name}"), &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING),
        );
    }
    // (3,0) in the range 0xF100 (ISO 32000-1 §9.6.6.4; gs only 0x00 and 0xF0, glyph 0): `lib30`
    // with the segment F020…F07E moved to F120…F17E. The equivalent file is `lib30` as is (the same
    // glyphs in 0xF0).
    let f1 = FontDef::simple(
        "TrueType",
        "PdfeTest",
        "",
        4,
        Some(Program::truetype(cmap30_high(&lib("lib30"), 0xF1))),
    )
    .keys(&format!(
        "/FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["1000"; 224].join(" ")
    ));
    let f0 = FontDef::simple(
        "TrueType",
        "PdfeTest",
        "",
        4,
        Some(Program::truetype(lib("lib30"))),
    )
    .keys(&format!(
        "/FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["1000"; 224].join(" ")
    ));
    let page = one_code(f1, 0x41, "40", "10", "15");
    let equivalent = one_code(f0, 0x41, "40", "10", "15");
    v.push(case("К-30-f1", &page, &[], Expect::Match).standard(&equivalent, TT_ENCODING));
    // Standard against WinAnsi for a non-embedded font under Type 1 (the map is a TrueType, §12.2):
    // codes 0x27 and 0x60, flags 32 and 4.
    for flags in [32u32, 4] {
        for code in [0x27u8, 0x60] {
            let font = FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/FirstChar 32 /LastChar 255 /Widths [".to_string()
                    + &vec!["500"; 224].join(" ")
                    + "]",
                flags: Some(flags),
                program: None,
            };
            let page = one_code(font, code, "40", "10", "15");
            // The built-in encoding of Helvetica is StandardEncoding (ISO 32000-1 table 111, annex
            // D): 0x27 is quoteright, 0x60 is quoteleft; gs uses WinAnsi. The equivalent file has
            // these names explicit (flag 32: gs drops `/Differences` for symbolic without (3,0)).
            let equivalent = FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                       /Differences [39 /quoteright 96 /quoteleft] >> \
                       /FirstChar 32 /LastChar 255 /Widths ["
                    .to_string()
                    + &vec!["500"; 224].join(" ")
                    + "]",
                flags: Some(32),
                program: None,
            };
            let equivalent = one_code(equivalent, code, "40", "10", "15");
            v.push(
                case(
                    format!("К-std-{flags}-{code:02x}"),
                    &page,
                    &[],
                    Expect::Match,
                )
                .unembedded()
                .standard(&equivalent, T1_BUILTIN),
            );
        }
    }
    v
}

// ---------- O: modes and clip ----------

/// A Type 3 square (`A`, `d1`) for O.
fn square3() -> FontDef {
    crate::cases::type3(&[(b'A', "1000 0 0 0 1000 1000 d1 100 100 600 600 re f")])
}

fn o() -> Vec<Case> {
    let mut v = Vec::new();
    let c_all = "1 0 0 0 k 0 0 100 100 re f";
    let after_q = "0 0 0 1 k 50 50 40 40 re f";
    let many: String = (0..20)
        .map(|_| pdf_string(b"Hamburgefonstiv Hamburgefonstiv Hamburgefo") + " '")
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(many.matches('\'').count(), 20);
    let rows: Vec<(&str, Vec<FontDef>, String, Expect)> = vec![
        (
            "4-frac",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10.4 40.3 Td 4 Tr (Hob) Tj ET {c_all}"),
            Expect::Match,
        ),
        (
            "7-lines",
            vec![ls_font()],
            "BT /F0 30 Tf 10 60 Td 7 Tr (Ho) Tj 0 -30 Td (bo) Tj ET 0 0 100 100 re f".into(),
            Expect::Match,
        ),
        (
            "z2-before",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr 0 Tr (Ho) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        (
            "z2-after",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 4 Tr (H) Tj 0 Tr (o) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        // An implicit `ET` at a `Tr` change after a single space (broken input, ISO 32000-1
        // §9.3.6): glyphs without a contour clip everything, as gs does (diff review of step 4,
        // N10).
        (
            "z2-space",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr ( ) Tj 0 Tr (o) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        (
            "z2-after-type3",
            vec![ls_font(), square3()],
            format!(
                "q BT /F1 30 Tf 10 40 Td 7 Tr (A) Tj 0 Tr /F0 30 Tf (o) Tj ET {c_all} Q {after_q}"
            ),
            Expect::Match,
        ),
        (
            "z2-5-3",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 5 Tr 3 Tr (Ho) Tj ET {c_all} Q {after_q}"),
            Expect::Match,
        ),
        (
            "clip-1000",
            vec![ls_font()],
            format!("BT /F0 4 Tf 4.4 TL 2 98 Td 7 Tr {many} ET 0 0 100 100 re f"),
            Expect::Match,
        ),
        (
            "clip-empty-q",
            vec![ls_font()],
            format!("q BT 7 Tr ET 0 0 100 100 re f Q {after_q}"),
            Expect::Match,
        ),
        // Only a glyph without a contour (a space): there is no clip (ISO 32000-1 §9.3.6).
        (
            "clip-space",
            vec![ls_font()],
            format!("q BT /F0 30 Tf 10 40 Td 7 Tr ( ) Tj ET 0 0 100 100 re f Q {after_q}"),
            Expect::Match,
        ),
        (
            "clip-and-w",
            vec![ls_font()],
            "10 10 50 50 re W n BT /F0 40 Tf 5 30 Td 7 Tr (Hob) Tj ET 0 0 100 100 re f".into(),
            Expect::Match,
        ),
        // Mode 3, then `Td` and `'`: Tm from Tlm is the same place in gs and by the standard.
        (
            "3-td",
            vec![ls_font()],
            "BT /F0 30 Tf 10 60 Td 3 Tr (Ho) Tj 0 Tr 0 -30 Td (bo) Tj ET".into(),
            Expect::Match,
        ),
        (
            "3-quote",
            vec![ls_font()],
            "BT /F0 30 Tf 30 TL 10 60 Td 3 Tr (Ho) Tj 0 Tr (bo) ' ET".into(),
            Expect::Match,
        ),
        (
            "4-rot",
            vec![ls_font()],
            format!("BT /F0 30 Tf 0.866 0.5 -0.5 0.866 20 20 Tm 4 Tr (Hob) Tj ET {c_all}"),
            Expect::Match,
        ),
    ];
    for (name, fonts, content, expect) in rows {
        let page = Page::new(100.0, 100.0, fonts.clone(), content);
        let c = case(format!("О-{name}"), &page, &[], expect);
        // A clip without glyphs does not clip (ISO 32000-1 §9.3.6; gs clips everything): the
        // equivalent file has no text object.
        v.push(if name == "clip-empty-q" || name == "clip-space" {
            let equivalent = Page::new(
                100.0,
                100.0,
                fonts,
                format!("q 0 0 100 100 re f Q {after_q}"),
            );
            c.standard(&equivalent, CLIP_NO_GLYPHS)
        } else {
            c
        });
    }
    // 0 → 3 → 0: mode 3 shifts the position (ISO 32000-1 §9.4.4, Ilya's decision of 2026-11-29);
    // the equivalent file has the last 'b' by an explicit `Td` to where the standard puts it.
    let shown = |explicit: &str| {
        let content = format!("BT /F0 30 Tf 10 40 Td (Ho) Tj 3 Tr (b) Tj 0 Tr {explicit}(b) Tj ET");
        Page::new(100.0, 100.0, vec![ls_font()], content)
    };
    let equivalent = shown(&format!("{} 0 Td ", advance(&ls_font(), b"Hob", 30.0)));
    v.push(case("О-0-3-0", &shown(""), &[], Expect::Match).standard(&equivalent, TR3_ADVANCE));
    // A hidden show (ISO 32000-1 §8.11.3.1; diff review of step 4, N2): the position shifts, the
    // non-Type 3 glyphs in modes 4–7 enter the clip. The equivalent file has no `BDC`/`EMC`: the
    // shift by an explicit `Td`, the hidden part of the clip is mode 7 (it does not draw). Optional
    // content has been ready since part 1 of S1-21: 'matched' in the normal mode.
    let h = advance(&ls_font(), b"H", 30.0);
    let hidden: Vec<(&str, Vec<FontDef>, String, String)> = vec![
        (
            "oc-advance",
            vec![ls_font()],
            "BT /F0 30 Tf 10 40 Td /OC /oc1 BDC (H) Tj EMC (o) Tj ET".into(),
            format!("BT /F0 30 Tf 10 40 Td {h} 0 Td (o) Tj ET"),
        ),
        (
            "oc-clip-7",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 7 Tr /OC /oc1 BDC (H) Tj EMC (o) Tj ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (Ho) Tj ET {c_all}"),
        ),
        (
            "oc-clip-4",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 4 Tr /OC /oc1 BDC (H) Tj EMC (o) Tj ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (H) Tj 4 Tr (o) Tj ET {c_all}"),
        ),
        // Only the hidden part of the clip, no visible glyph after it: the shift is not visible.
        (
            "oc-clip-only",
            vec![ls_font()],
            format!("BT /F0 30 Tf 10 40 Td 7 Tr /OC /oc1 BDC (H) Tj EMC ET {c_all}"),
            format!("BT /F0 30 Tf 10 40 Td 7 Tr (H) Tj ET {c_all}"),
        ),
        // Type 3: the shift by `/Widths` (1000 at 40 pt is 40).
        (
            "oc-type3",
            vec![square3()],
            "BT /F0 40 Tf 10 20 Td /OC /oc1 BDC (A) Tj EMC (A) Tj ET".into(),
            "BT /F0 40 Tf 10 20 Td 40 0 Td (A) Tj ET".into(),
        ),
    ];
    for (name, fonts, content, equivalent) in hidden {
        let page = Page::new(100.0, 100.0, fonts.clone(), content).with_hidden();
        let equivalent = Page::new(100.0, 100.0, fonts, equivalent);
        v.push(
            case(format!("О-{name}"), &page, &[], Expect::Match).standard(&equivalent, OC_HIDDEN),
        );
    }
    // Type 3 in modes 1, 2, 4, 5, 6 is as 0, the clip is not accumulated (§11.3).
    for mode in [1, 2, 4, 5, 6] {
        let page = Page::new(
            100.0,
            100.0,
            vec![square3()],
            format!("1 w BT /F0 40 Tf 10 20 Td {mode} Tr (A) Tj ET {c_all}"),
        );
        let c = case(format!("О-type3-{mode}"), &page, &[], Expect::Match);
        // Modes 4–6: there is no clip without glyphs (ISO 32000-1 §9.3.6: for Type 3 only mode 3
        // applies); the equivalent file is mode 0.
        v.push(if mode >= 4 {
            let equivalent = Page::new(
                100.0,
                100.0,
                vec![square3()],
                format!("1 w BT /F0 40 Tf 10 20 Td 0 Tr (A) Tj ET {c_all}"),
            );
            c.standard(&equivalent, CLIP_NO_GLYPHS)
        } else {
            c
        });
    }
    v
}

/// The adjustment in the resources of the text stroke pages: `/S0 gs` is `/SA false`, `/S1 gs` is
/// `/SA true` (below 150 ppi gs turns the adjustment on itself, by ISO 32000-1 there is none: an
/// explicit value makes the case a direct comparison with gs).
const SA: &str = "/ExtGState << /S0 << /SA false >> /S1 << /SA true >> >>";

/// The text stroke: modes 1, 2, 5, 6 (brief S1-18, step 5; `research/25` §11.1; ISO 32000-1
/// §9.3.6). Direct cases are 'matched' with gs; known differences come with an equivalent file:
/// fill and stroke along the glyph (gs fills the whole string, then strokes it; the file has the
/// glyphs as separate `Tj`), a dash in user space (gs in text space; the file has the lengths / s
/// at a Trm similarity of scale s = 32).
fn o_stroke() -> Vec<Case> {
    let mut v = Vec::new();
    let page = |fonts: Vec<FontDef>, content: String| {
        let mut page = Page::new(100.0, 100.0, fonts, content);
        page.resources = SA.into();
        page
    };
    let k = "0 0 0 1 K";
    let rows: Vec<(&str, Vec<FontDef>, String)> = vec![
        (
            "tr1-w2",
            vec![ls_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-rot",
            vec![ls_font()],
            format!("/S0 gs 2.5 w {k} BT /F0 30 Tf 0.866 0.5 -0.5 0.866 25 15 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-mirror",
            vec![ls_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf -1 0 0 1 90 30 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-round",
            vec![ls_font()],
            format!("/S0 gs 1 j 1 J 3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-bevel",
            vec![ls_font()],
            format!("/S0 gs 2 j 2 J 3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (AVo) Tj ET"),
        ),
        (
            "tr1-miter",
            vec![ls_font()],
            format!("/S0 gs 0 j 1.2 M 4 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (AVo) Tj ET"),
        ),
        (
            "tr1-sa",
            vec![ls_font()],
            format!("/S1 gs 1.5 w {k} BT /F0 40 Tf 10.3 30.2 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-thin-sa",
            vec![ls_font()],
            format!("/S1 gs 0.3 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-0w",
            vec![ls_font()],
            format!("/S0 gs 0 w {k} BT /F0 40 Tf 10.25 30.5 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-t1",
            vec![crate::cases::t1_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-cff",
            vec![crate::cases::cff_font()],
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-cmyk",
            vec![ls_font()],
            "/S0 gs 2 w 0.2 0.6 0 0.1 K BT /F0 40 Tf 10 30 Td 1 Tr (Hob) Tj ET".into(),
        ),
        (
            "tr2-same",
            vec![ls_font()],
            format!("/S0 gs 3 w 0 0 0 1 k {k} BT /F0 60 Tf 10 20 Td -8 Tc 2 Tr (II) Tj ET"),
        ),
        (
            "tr2-ck",
            vec![ls_font()],
            format!("/S0 gs 2 w 1 0 0 0 k {k} BT /F0 40 Tf 10 30 Td 2 Tr (Hob) Tj ET"),
        ),
        (
            "tr5-clip",
            vec![ls_font()],
            format!(
                "/S0 gs 2 w {k} BT /F0 40 Tf 10 30 Td 5 Tr (Hob) Tj ET \
                 0 1 0 0 k 0 0 100 100 re f"
            ),
        ),
        (
            "tr6-clip",
            vec![ls_font()],
            format!(
                "/S0 gs 2 w 1 0 0 0 k {k} BT /F0 40 Tf 10 30 Td 6 Tr (Hob) Tj ET \
                 0 1 0 0 k 0 0 100 100 re f"
            ),
        ),
    ];
    for (name, fonts, content) in rows {
        v.push(case(
            format!("О-{name}"),
            &page(fonts, content),
            &[],
            Expect::Match,
        ));
    }
    // Fill and stroke along the glyph (§9.3.6): 'I' over 'I' with a shift of 3.18 pt, fill C,
    // stroke K. gs fills the string, then strokes it; the equivalent file has the glyphs as
    // separate `Tj` (gs goes string by string, the measurement of step 5).
    let order = |shows: &str| {
        page(
            vec![ls_font()],
            format!("/S0 gs 4 w 1 0 0 0 k {k} BT /F0 60 Tf 10 20 Td -13.5 Tc 2 Tr {shows} ET"),
        )
    };
    v.push(
        case("О-tr2-order", &order("(II) Tj"), &[], Expect::Match)
            .standard(&order("(I) Tj (I) Tj"), TEXT_STROKE),
    );
    // A Trm that is not a similarity (`Tz` ≠ 100, a slanted Tm): by the standard the pen is the CTM
    // with the state thickness, in gs an ellipse of text space; the gs input is the contour of the
    // pieces of its own stroke. A non-uniform CTM with a Trm similarity is the same pen as in gs:
    // 'matched' directly.
    let pens: Vec<(&str, String)> = vec![
        (
            "tr1-tz",
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 50 Tz 10 30 Td 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-skew",
            format!("/S0 gs 2 w {k} BT /F0 40 Tf 1 0 0.4 1 10 30 Tm 1 Tr (Hob) Tj ET"),
        ),
        (
            "tr1-tz-dash",
            format!("/S0 gs 1.5 w [4 2] 0 d {k} BT /F0 40 Tf 150 Tz 5 30 Td 1 Tr (Ho) Tj ET"),
        ),
    ];
    for (name, content) in pens {
        v.push(
            case(
                format!("О-{name}"),
                &page(vec![ls_font()], content),
                &[],
                Expect::Match,
            )
            .contour(TEXT_STROKE),
        );
    }
    v.push(case(
        "О-tr1-cm",
        &page(
            vec![ls_font()],
            format!("/S0 gs 2 0 0 1 0 0 cm 2 w {k} BT /F0 40 Tf 5 30 Td 1 Tr (Ho) Tj ET"),
        ),
        &[],
        Expect::Match,
    ));
    // A dash in user space (§9.3.6): a Trm similarity of scale 32; gs has the dash in text space;
    // the equivalent file has the lengths and the phase / 32.
    let dash = |d: &str| {
        page(
            vec![ls_font()],
            format!("/S0 gs 1.5 w {d} d {k} BT /F0 32 Tf 10 30 Td 1 Tr (Hob) Tj ET"),
        )
    };
    v.push(
        case("О-tr1-dash", &dash("[3 2] 1"), &[], Expect::Match)
            .standard(&dash("[0.09375 0.0625] 0.03125"), TEXT_STROKE),
    );
    v
}

// ---------- T: Type 3 ----------

/// Type 3: FontMatrix, FontBBox, the procedures by names, the whole `/Encoding`, the widths with
/// `first`, the resources (with `{k}` the numbers of `extra` after the procedures).
struct T3<'a> {
    matrix: &'a str,
    bbox: &'a str,
    procs: Vec<(&'a str, String)>,
    encoding: String,
    first: u8,
    widths: Vec<&'a str>,
    resources: String,
    extra: Vec<Vec<u8>>,
}

impl T3<'_> {
    fn font(self) -> FontDef {
        let n = self.procs.len();
        let mut extra: Vec<Vec<u8>> = self
            .procs
            .iter()
            .map(|(_, p)| stream("", p.as_bytes()))
            .collect();
        let entries: Vec<String> = self
            .procs
            .iter()
            .enumerate()
            .map(|(k, (name, _))| format!("/{name} {{{k}}} 0 R"))
            .collect();
        // The resources refer to `extra` shifted by the number of procedures.
        let mut resources = self.resources.clone();
        for k in (0..self.extra.len()).rev() {
            resources = resources.replace(&format!("{{r{k}}}"), &format!("{{{}}}", n + k));
        }
        let shift = |bytes: &[u8]| {
            let mut text = String::from_utf8(bytes.to_vec()).unwrap();
            for k in (0..self.extra.len()).rev() {
                text = text.replace(&format!("{{r{k}}}"), &format!("{{{}}}", n + k));
            }
            text.into_bytes()
        };
        extra.extend(self.extra.iter().map(|b| shift(b)));
        let last = usize::from(self.first) + self.widths.len() - 1;
        FontDef::Raw {
            body: format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [{}] /FontMatrix [{}] \
                 /CharProcs << {} >> /Encoding {} /FirstChar {} /LastChar {last} \
                 /Widths [{}] /Resources << {resources} >> >>",
                self.bbox,
                self.matrix,
                entries.join(" "),
                self.encoding,
                self.first,
                self.widths.join(" ")
            ),
            extra,
        }
    }
}

fn simple3<'a>(procs: Vec<(&'a str, String)>, diffs: &str) -> T3<'a> {
    T3 {
        matrix: "0.001 0 0 0.001 0 0",
        bbox: "0 0 1000 1000",
        procs,
        encoding: format!("<< /Type /Encoding /Differences [{diffs}] >>"),
        first: 65,
        widths: vec!["1000"; 4],
        resources: String::new(),
        extra: Vec::new(),
    }
}

fn t() -> Vec<Case> {
    let mut v = Vec::new();
    let big = || {
        simple3(
            vec![("F", "1000 0 0 0 300 300 d1 0 0 900 900 re f".to_string())],
            "65 /F",
        )
        .font()
    };
    let mut rows: Vec<(&str, Vec<FontDef>, String)> = Vec::new();
    // A cache refusal (§9, §14): 100 pt: at 600 ppi the box is not in the cache, the clip by the
    // `d1` box at an unrounded origin; at 72 it is the cache box.
    for (name, x) in [
        ("refuse-3", "10.3"),
        ("refuse-6", "10.6"),
        ("refuse-13", "10.13"),
    ] {
        rows.push((
            name,
            vec![big()],
            format!("BT /F0 100 Tf {x} 5.4 Td (A) Tj ET"),
        ));
    }
    rows.push((
        "d0-beyond",
        vec![{
            let mut f = simple3(
                vec![("G", "1000 0 d0 0 0 900 900 re f".to_string())],
                "65 /G",
            );
            f.bbox = "0 0 500 500";
            f.font()
        }],
        "BT /F0 60 Tf 10.3 5.4 Td (A) Tj ET".into(),
    ));
    // A stroke in a `d1` glyph beyond the box: cut by the cache box, as a fill (the measurement of
    // step 5: gs at 72 ppi gives 95 pixels against 272 for a box over the whole glyph); 100 pt: at
    // 600 ppi the box is not in the cache, the clip by the `d1` box.
    let beyond = || {
        simple3(
            vec![(
                "S",
                "1000 0 0 0 300 300 d1 40 w 0 0 m 900 900 l S".to_string(),
            )],
            "65 /S",
        )
        .font()
    };
    rows.push((
        "d1-stroke-beyond",
        vec![beyond()],
        "0 0 0 1 K BT /F0 60 Tf 10.3 20.2 Td (A) Tj ET".into(),
    ));
    rows.push((
        "d1-stroke-refuse",
        vec![beyond()],
        "0 0 0 1 K BT /F0 100 Tf 10.3 5.4 Td (A) Tj ET".into(),
    ));
    let neg = || {
        simple3(
            vec![(
                "N",
                "1000 0 -200 -300 800 700 d1 -150 -250 1050 900 re f".to_string(),
            )],
            "65 /N",
        )
        .font()
    };
    rows.push((
        "d1-negative",
        vec![neg()],
        "BT /F0 30 Tf 20.4 30.7 Td (A) Tj ET".into(),
    ));
    rows.push((
        "d1-negative-rot",
        vec![neg()],
        "BT /F0 30 Tf 0.866 0.5 -0.5 0.866 40.4 30.7 Tm (A) Tj ET".into(),
    ));
    // A nested Type 3: the inner `d1` and `d0` inside the box of the outer `d1`.
    for (name, inner) in [
        ("nested-d1", "1000 0 0 0 1000 1000 d1 0 0 1500 1500 re f"),
        ("nested-d0", "1000 0 d0 0 0 1500 1500 re f"),
    ] {
        let inner_font = simple3(vec![("B", inner.to_string())], "65 /B").font();
        let FontDef::Raw {
            body: inner_body,
            extra: inner_extra,
        } = inner_font
        else {
            unreachable!()
        };
        // The inner font and its procedure are the `extra` of the outer one: {r0} is the procedure,
        // {r1} is the font dictionary.
        let inner_body = inner_body.replace("{0}", "{r0}");
        let mut outer = simple3(
            vec![(
                "O",
                "1000 0 0 0 800 800 d1 BT /F9 0.6 Tf 200 200 Td (A) Tj ET".to_string(),
            )],
            "65 /O",
        );
        outer.resources = "/Font << /F9 {r1} 0 R >>".into();
        outer.extra = vec![inner_extra[0].clone(), inner_body.into_bytes()];
        rows.push((
            name,
            vec![outer.font()],
            "BT /F0 40 Tf 10.3 20.2 Td (A) Tj ET".into(),
        ));
    }
    // `/.notdef`: a code without a procedure is `.notdef`; without it nothing, the shift is there.
    rows.push((
        "notdef",
        vec![
            simple3(
                vec![
                    (
                        "A",
                        "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                    ),
                    (
                        ".notdef",
                        "1000 0 0 0 1000 1000 d1 0 0 300 900 re f".to_string(),
                    ),
                ],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 20 Tf 10 20 Td (ABA) Tj ET".into(),
    ));
    rows.push((
        "no-notdef",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "66 /X",
            )
            .font(),
        ],
        "BT /F0 20 Tf 10 20 Td (BAB) Tj ET".into(),
    ));
    // The base StandardEncoding without `/BaseEncoding`: code 65 is /A.
    rows.push((
        "standard-base",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "70 /X",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    // An own FontMatrix.
    rows.push((
        "matrix-100",
        vec![{
            let mut f = simple3(
                vec![("A", "100 0 0 0 100 100 d1 10 10 60 60 re f".to_string())],
                "65 /A",
            );
            f.matrix = "0.01 0 0 0.01 0 0";
            f.bbox = "0 0 100 100";
            f.widths = vec!["100"; 4];
            f.font()
        }],
        "BT /F0 30 Tf 10.3 20.6 Td (AA) Tj ET".into(),
    ));
    rows.push((
        "matrix-skew",
        vec![{
            let mut f = simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            );
            f.matrix = "0.001 0 0.0003 0.001 0 0";
            f.font()
        }],
        "BT /F0 30 Tf 10.3 20.6 Td (AA) Tj ET".into(),
    ));
    // A CMYK colour after `d1` does not apply, after `d0` it does.
    rows.push((
        "color-d1",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 0 1 0 0 k 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    rows.push((
        "color-d0",
        vec![
            simple3(
                vec![("A", "1000 0 d0 0 1 0 0 k 100 100 600 600 re f".to_string())],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 30 Tf 10 20 Td (A) Tj ET".into(),
    ));
    rows.push((
        "tz-tc",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 20 Tf 50 Tz 2.3 Tc 10.2 20.7 Td (AAAA) Tj ET".into(),
    ));
    rows.push((
        "tiny",
        vec![
            simple3(
                vec![(
                    "A",
                    "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string(),
                )],
                "65 /A",
            )
            .font(),
        ],
        "BT /F0 2 Tf 10.2 20.7 Td (AAAA) Tj ET".into(),
    ));
    for (name, fonts, content) in rows {
        let page = Page::new(100.0, 100.0, fonts, content);
        v.push(case(format!("Т-{name}"), &page, &[], Expect::Match));
    }
    // A name from `/Differences` that is not in `/CharProcs`: there is no glyph (ISO 32000-1
    // §9.6.5; gs draws `/.notdef`). The equivalent file is the same font without `/.notdef`.
    let square = "1000 0 0 0 1000 1000 d1 100 100 600 600 re f".to_string();
    let tall = "1000 0 0 0 1000 1000 d1 0 0 300 900 re f".to_string();
    let named = |procs: Vec<(&'static str, String)>| {
        Page::new(
            100.0,
            100.0,
            vec![simple3(procs, "65 /A /X").font()],
            "BT /F0 20 Tf 10 20 Td (ABA) Tj ET",
        )
    };
    let page = named(vec![("A", square.clone()), (".notdef", tall)]);
    let equivalent = named(vec![("A", square)]);
    v.push(case("Т-notdef-named", &page, &[], Expect::Match).standard(&equivalent, T3_NO_PROC));
    // A code outside FirstChar…LastChar in a Type 3: width 0 (ISO 32000-1 table 112; diff review of
    // step 4, N12), without a descriptor as in gs, with the descriptor's `/MissingWidth` gs takes
    // it; the equivalent file has 0 explicit in `/Widths`.
    let w3 = |widths: &str, descriptor: &str, extra: Vec<Vec<u8>>| FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A {{0}} 0 R /B {{1}} 0 R >> \
             /Encoding << /Type /Encoding /Differences [65 /A /B] >> {widths} \
             /Resources << >>{descriptor} >>"
        ),
        extra,
    };
    let one = "/FirstChar 65 /LastChar 65 /Widths [1000]";
    let two = "/FirstChar 65 /LastChar 66 /Widths [1000 0]";
    let procs = || {
        vec![
            stream("", b"1000 0 0 0 1000 1000 d1 100 100 600 600 re f"),
            stream("", b"1000 0 0 0 1000 1000 d1 0 0 300 900 re f"),
        ]
    };
    let mut with_mw = procs();
    with_mw.push(
        b"<< /Type /FontDescriptor /FontName /T3 /Flags 32 /FontBBox [0 0 1000 1000] \
          /ItalicAngle 0 /Ascent 1000 /Descent 0 /CapHeight 1000 /StemV 80 \
          /MissingWidth 500 >>"
            .to_vec(),
    );
    let bb = "BT /F0 20 Tf 10 20 Td (BABA) Tj ET";
    let page = Page::new(100.0, 100.0, vec![w3(one, "", procs())], bb);
    v.push(case("Т-w-outside", &page, &[], Expect::Match));
    let mw = " /FontDescriptor {2} 0 R";
    let page = Page::new(100.0, 100.0, vec![w3(one, mw, with_mw.clone())], bb);
    let equivalent = Page::new(100.0, 100.0, vec![w3(two, mw, with_mw)], bb);
    v.push(case("Т-w-outside-mw", &page, &[], Expect::Match).standard(&equivalent, T3_WIDTH));
    // A `/CharProcs` value is not a stream (broken input, ISO 32000-1 table 112: 'each value shall
    // be a content stream'): as in gs (diff review of step 4, N11) an operator error with a
    // complaint, what was drawn before the glyph remains. A name from `/Differences` and a name of
    // the base; a number and a dictionary.
    let tall = "1000 0 0 0 1000 1000 d1 0 0 300 900 re f";
    let diff = "<< /Type /Encoding /Differences [65 /A] >>";
    let bab = "BT /F0 20 Tf 10 20 Td (BAB) Tj ET";
    let base = "<< /Type /Encoding /BaseEncoding /WinAnsiEncoding >>";
    // The last one: the position after the error is as before the operator, the next show is from
    // the start of the line; for `'` the move to the line stays.
    let after = "BT /F0 20 Tf 24 TL 10 60 Td [(B) -500 (AB)] TJ (B) Tj (A) ' (B) Tj ET";
    for (name, value, encoding, content) in [
        ("proc-int-diff", "5", diff, bab),
        ("proc-dict-diff", "<< /A 1 >>", diff, bab),
        ("proc-int-base", "5", base, bab),
        ("proc-int-after", "5", diff, after),
    ] {
        let font = FontDef::Raw {
            body: format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
                 /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A {value} /.notdef {{0}} 0 R \
                 /B {{1}} 0 R >> /Encoding {encoding} /FirstChar 65 /LastChar 66 \
                 /Widths [1000 1000] /Resources << >> >>"
            ),
            extra: vec![
                stream("", tall.as_bytes()),
                stream("", b"1000 0 0 0 1000 1000 d1 100 100 600 600 re f"),
            ],
        };
        let page = Page::new(100.0, 100.0, vec![font], content);
        v.push(case(format!("Т-{name}"), &page, &[], Expect::Match));
    }
    v
}

// ---------- N: non-embedded ----------

fn n() -> Vec<Case> {
    let mut v = Vec::new();
    let names: [(&str, &str); 12] = [
        ("Helvetica", "LiberationSans-Regular"),
        ("Helvetica-Bold", "LiberationSans-Bold"),
        ("Helvetica-Oblique", "LiberationSans-Italic"),
        ("Helvetica-BoldOblique", "LiberationSans-BoldItalic"),
        ("Times-Roman", "LiberationSerif-Regular"),
        ("Times-Bold", "LiberationSerif-Bold"),
        ("Times-Italic", "LiberationSerif-Italic"),
        ("Times-BoldItalic", "LiberationSerif-BoldItalic"),
        ("Courier", "LiberationMono-Regular"),
        ("Courier-Bold", "LiberationMono-Bold"),
        ("Courier-Oblique", "LiberationMono-Italic"),
        ("Courier-BoldOblique", "LiberationMono-BoldItalic"),
    ];
    let content = format!("BT /F0 10 Tf 5.3 12.4 Td {} ET", tj("Hambur fonts"));
    for (name, file) in names {
        let embedded = FontDef::tt(liberation(file));
        let FontDef::Simple { keys, .. } = &embedded else {
            unreachable!()
        };
        let unembedded = FontDef::Simple {
            subtype: "Type1",
            base: name.into(),
            keys: keys.clone(),
            flags: Some(32),
            program: None,
        };
        let emb = format!("Н-{name}-встроен");
        let page = Page::new(100.0, 30.0, vec![embedded.clone()], content.clone());
        v.push(case(emb.clone(), &page, &[], Expect::Match));
        let page = Page::new(100.0, 30.0, vec![unembedded], content.clone());
        v.push(
            case(format!("Н-{name}"), &page, &[], Expect::Match)
                .unembedded()
                .same(&emb),
        );
    }
    // Outside the map (S1-41, R6): `Symbol` and `ZapfDingbats` are the Type 1 substitution (S1-74;
    // the reference with the symbolic fonts in the recipe, gs does not apply the encoding name: an
    // equivalent file with a `/BaseEncoding` dictionary, `measurements.md` S1-74, §1.1); the others
    // are substituted by flags, as gs does (a name with a subset prefix also by flags, not by the
    // map): 'matched'. Flags 32 without Serif give Helvetica, the same pixels as the embedded
    // LiberationSans-Regular (`same`); 34 (Serif) gives Times, the LS widths.
    let outside: [(&str, u32, Option<&str>); 6] = [
        ("FooBar", 32, Some("Н-Helvetica-встроен")),
        ("Symbol", 4, None),
        ("ZapfDingbats", 4, None),
        ("ABCDEF+Helvetica", 32, Some("Н-Helvetica-встроен")),
        ("ABCDEF+Times-Roman", 32, Some("Н-Helvetica-встроен")),
        ("ABCDEF+Times-Roman", 34, None),
    ];
    for (name, flags, same) in outside {
        let font = FontDef::Simple {
            subtype: "Type1",
            base: name.into(),
            keys: ls_keys(),
            flags: Some(flags),
            program: None,
        };
        let page = Page::new(100.0, 30.0, vec![font], content.clone());
        let mut c = case(format!("Н-{name}-{flags}"), &page, &[], Expect::Match).unembedded();
        if let Some(other) = same {
            c = c.same(other);
        }
        if matches!(name, "Symbol" | "ZapfDingbats") {
            let font = FontDef::Simple {
                subtype: "Type1",
                base: name.into(),
                keys: ls_keys().replace(
                    "/Encoding /WinAnsiEncoding",
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding >>",
                ),
                flags: Some(flags),
                program: None,
            };
            let equivalent = Page::new(100.0, 30.0, vec![font], content.clone());
            // The gs reading (S1-74, A3 (b)): the same page without `/Encoding`.
            let font = FontDef::Simple {
                subtype: "Type1",
                base: name.into(),
                keys: ls_keys().replace("/Encoding /WinAnsiEncoding", ""),
                flags: Some(flags),
                program: None,
            };
            let reading = Page::new(100.0, 30.0, vec![font], content.clone());
            c = c
                .symbolic()
                .standard(&equivalent, T1_BUILTIN)
                .gs_reading(&reading);
        }
        v.push(c);
    }
    v
}

// ---------- Sym: substitution of Symbol and ZapfDingbats (brief S1-74, step 7) ----------

/// Empty places of MacRomanEncoding of appendix D among 0x20–0xFF: 0x7F and the 15 codes that Mac
/// OS Roman adds (ISO 32000-1 §9.6.6.4, table 115; `FACTS.md`).
const MAC_ROMAN_EMPTY: [u8; 16] = [
    0x7F, 0xAD, 0xB0, 0xB2, 0xB3, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xBD, 0xC3, 0xC5, 0xC6, 0xD7, 0xF0,
];

/// The code page 0x20–0xFF (without the dropped `skip`) in the font `font`: 7 rows of 32 codes,
/// size 9.
fn sym_page(font: FontDef, skip: fn(u8) -> bool) -> Page {
    let mut content = String::from("BT /F0 9 Tf");
    for row in 0..7u8 {
        let codes: Vec<u8> = (0..32u8)
            .map(|i| 0x20 + row * 32 + i)
            .filter(|&c| !skip(c))
            .collect();
        let y = 80 - 12 * u32::from(row);
        content.push_str(&format!(" 1 0 0 1 4.3 {y} Tm {} Tj", pdf_string(&codes)));
    }
    content.push_str(" ET");
    Page::new(320.0, 92.0, vec![font], content)
}

/// `/Widths` 0x20–0xFF are the WX of the Core 14 AFM by the code of the built-in encoding, 0 for a
/// code without a `C` row (as `method/m2.py` of S1-74).
fn afm_widths(afm: &str) -> String {
    let mut w = [0u32; 256];
    for line in afm.lines().filter(|l| l.starts_with("C ")) {
        let mut f = line.split(';').map(str::trim);
        let code: i32 = f.next().unwrap()[2..].trim().parse().unwrap();
        let wx = f.next().unwrap().strip_prefix("WX ").unwrap();
        if let Ok(i) = usize::try_from(code) {
            w[i] = wx.trim().parse().unwrap();
        }
    }
    let w: Vec<String> = w[32..].iter().map(u32::to_string).collect();
    format!(" /FirstChar 32 /LastChar 255 /Widths [{}]", w.join(" "))
}

/// Matrix of the S1-74 brief, step 7 (A3, A4): font {Symbol, ZapfDingbats} × `/Subtype` {Type1,
/// TrueType} × `/Encoding` (6) × `/Widths` {none, 700 ≠ AFM}; where `/Encoding` is absent there is
/// also `/Widths` = WX AFM (diff review P1, D1); flags {4, 32, 36} with `/Encoding` {none,
/// `/WinAnsiEncoding`}; `ABCDEF+…` with flags 0 and 4. The reference is with the symbolic fonts in
/// the recipe. gs does not apply the encoding name to a Type 1 substitution (`measurements.md`
/// S1-74, §1.1): by the standard, an equivalent file with a `/BaseEncoding` dictionary (which gs
/// applies); there is no gs mode for choosing a glyph; the gs reading of the original (the encoding
/// name has no effect) = the own render of the same page without `/Encoding`
/// ([`Case::gs_reading`]).
///
/// Narrowed (`measurements.md` S1-74, §1.5; the 'For QUEUE' lines in `result.md`): for `mac`,
/// without the MacRoman empty places (the own render takes the built-in encoding there for a name
/// too, and that is not equivalent to a dictionary); for a prefix with flag 4, ASCII only
/// (Liberation symbolic on 0x80–0xFF is S1-41). The `/Type1` ZapfDingbats case without
/// `/Encoding` and `/Widths` also at 150 ppi (brief S1-168, D8, T3): the gs check of the glyph
/// origins the program-width arithmetic moves there.
fn sym() -> Vec<Case> {
    let mut v = Vec::new();
    let fonts: [(&str, &str, &str, &str, &str); 2] = [
        (
            "Symbol",
            "sym",
            include_str!("../../../ifpdf-font/fonts/symbol/Symbol.afm"),
            "65 /alpha /beta /chi /delta 97 /Alpha /Beta /Chi /Delta",
            "65 /alpha 97 /Alpha",
        ),
        (
            "ZapfDingbats",
            "zapf",
            include_str!("../../../ifpdf-font/fonts/symbol/ZapfDingbats.afm"),
            "65 /a60 /a61 /a62 /a63 97 /a10 /a29 /a30 /a31",
            "65 /a60 97 /a10",
        ),
    ];
    let widths = format!(
        " /FirstChar 32 /LastChar 255 /Widths [{}]",
        vec!["700"; 224].join(" ")
    );
    let named = |name: &str| format!("/Encoding /{name}");
    let base = |name: &str| format!("/Encoding << /Type /Encoding /BaseEncoding /{name} >>");
    for (base_font, short, afm, diff, over) in fonts {
        let afm = afm_widths(afm);
        let encodings: [(&str, String, Option<String>); 6] = [
            ("none", String::new(), None),
            (
                "win",
                named("WinAnsiEncoding"),
                Some(base("WinAnsiEncoding")),
            ),
            (
                "mac",
                named("MacRomanEncoding"),
                Some(base("MacRomanEncoding")),
            ),
            (
                "diff",
                format!("/Encoding << /Type /Encoding /Differences [{diff}] >>"),
                None,
            ),
            (
                "unknown",
                "/Encoding << /Type /Encoding /Differences [65 /pdfeNoSuchGlyph \
                 97 /pdfeNoSuchGlyph2] >>"
                    .into(),
                None,
            ),
            (
                "base-diff",
                format!(
                    "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding \
                     /Differences [{over}] >>"
                ),
                None,
            ),
        ];
        for subtype in ["Type1", "TrueType"] {
            let font = |keys: String, flags: Option<u32>| FontDef::Simple {
                subtype,
                base: base_font.into(),
                keys,
                flags,
                program: None,
            };
            let push = |v: &mut Vec<Case>,
                        name: String,
                        keys: String,
                        eq: Option<(String, String)>,
                        flags,
                        (skip, ppis): (fn(u8) -> bool, &[u32])| {
                let page = sym_page(font(keys, flags), skip);
                let mut c = case(name, &page, ppis, Expect::Match).symbolic();
                if let Some((eq, widths)) = eq {
                    c = c
                        .standard(&sym_page(font(eq, flags), skip), T1_BUILTIN)
                        .gs_reading(&sym_page(font(widths, flags), skip));
                }
                v.push(c);
            };
            let all: fn(u8) -> bool = |_| false;
            let mac: fn(u8) -> bool = |c| MAC_ROMAN_EMPTY.contains(&c);
            let ppis = |name: &str| -> &'static [u32] {
                if name == "Сим-zapf-Type1-none-aw" {
                    &[72, 150, 300, 600]
                } else {
                    &[72, 300, 600]
                }
            };
            for (enc, keys, eq) in &encodings {
                let skip = if *enc == "mac" { mac } else { all };
                let mut variants = vec![("aw", ""), ("w700", widths.as_str())];
                if *enc == "none" {
                    variants.push(("wafm", afm.as_str()));
                }
                for (w, extra) in variants {
                    let name = format!("Сим-{short}-{subtype}-{enc}-{w}");
                    let eq = eq
                        .as_ref()
                        .map(|eq| (format!("{eq}{extra}"), extra.to_string()));
                    let narrow = (skip, ppis(&name));
                    push(&mut v, name, format!("{keys}{extra}"), eq, None, narrow);
                }
            }
            for flags in [4u32, 32, 36] {
                for (enc, keys, eq) in encodings.iter().take(2) {
                    let name = format!("Сим-{short}-{subtype}-{enc}-f{flags}");
                    let narrow = (all, ppis(&name));
                    let eq = eq.clone().map(|eq| (eq, String::new()));
                    push(&mut v, name, keys.clone(), eq, Some(flags), narrow);
                }
            }
        }
        // Subset prefix (R5, A4): Liberation by the flags is the same reference with the symbolic
        // fonts in the recipe and without them. `/Encoding /WinAnsiEncoding`, as in the S1-41
        // cases: without `/Encoding`, Liberation by the flags in gs is not StandardEncoding
        // (outside S1-74, QUEUE). With flag 4, ASCII only (§1.5).
        for flags in [0u32, 4] {
            let ascii: fn(u8) -> bool = if flags == 4 { |c| c > 0x7E } else { |_| false };
            let page = sym_page(
                FontDef::Simple {
                    subtype: "Type1",
                    base: format!("ABCDEF+{base_font}"),
                    keys: "/Encoding /WinAnsiEncoding".into(),
                    flags: Some(flags),
                    program: None,
                },
                ascii,
            );
            let plain = format!("Сим-{short}-prefix-f{flags}");
            v.push(case(plain.clone(), &page, &[72, 300, 600], Expect::Match).unembedded());
            v.push(
                case(
                    format!("{plain}-sym"),
                    &page,
                    &[72, 300, 600],
                    Expect::Match,
                )
                .symbolic()
                .same(&plain),
            );
        }
    }
    v
}
