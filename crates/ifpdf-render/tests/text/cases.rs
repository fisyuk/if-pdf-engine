//! The cases of the text synthetics (brief S1-18, A5): a generator by the columns of the table §19
//! of `research/25` and own families P, R, Sh, K, O, T, N. The seeds and the number of cases of
//! each family are here; a change of the generator after the first comparison is a row of
//! `result.md`.
#![allow(dead_code)]

use std::sync::Arc;

use crate::build::{FontDef, Page, Program, fixture, fmt, ls, pdf_string, stream};
use crate::common::Lcg;

/// Before S1-24 for cases 118 and 119; since S1-24 the stroke is ready (brief S1-24, R12).
pub const STROKE_T3: &str = "R4 обводка (S1-24)";

/// The expectation of a case.
#[derive(Clone, Debug)]
pub enum Expect {
    /// 'Matched' with gs, `missing() == []`.
    Match,
    /// The show left out with its `font` record where gs draws (S1-263 P5-6, as the r11 harness
    /// after the coordinator's ruling on the P5 step 4 stop): the file holds the own hash with
    /// `left:`; `with_gs` reports the difference from gs, and the line is stale when the own
    /// equals gs.
    LeftOut,
}

/// The gs result from the table §19 (one more check, brief A5): the number of painted pixels of the
/// plate and the box of K (columns and rows inclusive) at `ppi`.
#[derive(Clone, Debug, Default)]
pub struct Check {
    pub ppi: u32,
    pub k: Option<u64>,
    pub c: Option<u64>,
    pub m: Option<u64>,
    pub cols: Option<(i32, i32)>,
    pub rows: Option<(i32, i32)>,
}

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub ppis: Vec<u32>,
    pub expect: Expect,
    pub check: Option<Check>,
    /// There is a non-embedded font: the reference depends on the map in the recipe.
    pub unembedded: bool,
    /// The name of a case with the same pixels (method e12: non-embedded = the embedded
    /// Liberation).
    pub same: Option<String>,
    /// MediaBox, pt: the gs frame at ppi is [`Case::frame`].
    pub size: (f64, f64),
    /// A known difference of gs from the standard (Ilya's decision of 2026-11-29 'the standard wins
    /// over gs'): the reference is gs on an equivalent input where the behaviour by the standard is
    /// written explicitly, and the clause of the standard.
    pub standard: Option<(Equivalent, &'static str)>,
    /// The symbolic fonts of the engine in the reference recipe (brief S1-74, R6): the map rows
    /// `/Symbol`, `/ZapfDingbats` to the Type 1 programs of the substitution. Only for these cases:
    /// for the others the cache key is as before.
    pub symbolic: bool,
    /// The gs reading without a gs mode of glyph choice (brief S1-74, A3): the page that the own
    /// render draws by the standard as gs does is the original file (for a Type 1 substitution gs
    /// does not apply the encoding name: the same page without `/Encoding`).
    pub gs_reading: Option<Vec<u8>>,
}

/// The gs equivalent input of a known difference from the standard.
#[derive(Clone, Debug)]
pub enum Equivalent {
    /// The own file.
    Page(Vec<u8>),
    /// The contour of the pieces of its own stroke as a fill at 72 ppi (`stroke/contour.rs`,
    /// S1-24): a page in device pixels has in gs the same grid at any resolution of the case. The
    /// case is only a text stroke in one colourant K without a clip; the equivalence is checked by
    /// `hashes` (the own render of the contour = the own render of the case).
    Contour,
}

/// Four resolutions for pages of at most 100 × 100 pt (brief A5).
pub const PPIS: [u32; 4] = [72, 150, 300, 600];

pub fn ppis(own: &[u32], page: &Page) -> Vec<u32> {
    let mut list = own.to_vec();
    if page.width <= 100.0 && page.height <= 100.0 {
        list.extend(PPIS);
    }
    list.sort_unstable();
    list.dedup();
    list
}

pub fn case(name: impl Into<String>, page: &Page, own: &[u32], expect: Expect) -> Case {
    Case {
        name: name.into(),
        pdf: page.bytes(),
        ppis: ppis(own, page),
        expect,
        check: None,
        unembedded: false,
        same: None,
        size: (page.width, page.height),
        standard: None,
        symbolic: false,
        gs_reading: None,
    }
}

/// Bytes per pixel of the page frame: 4 channels × 2 bytes (`psdcmyk16`; `tiffsep` has fewer).
pub const FRAME_BYTES: u64 = 8;
/// The largest gs frame, bytes (the coordinator's load rule of 2026-11-29: at most 4 GB).
pub const FRAME_LIMIT: u64 = 4_000_000_000;
/// The components of the gs frame of the plate recipe: 4 + `-dMaxSpots=60`.
pub const GS_COMPONENTS: u64 = 64;

/// `-dMaxBitmap` of the plate recipe, bytes ([`gsref::recipe::MAX_BITMAP`]).
pub fn gs_max_bitmap() -> u64 {
    gsref::recipe::MAX_BITMAP
        .strip_prefix("-dMaxBitmap=")
        .and_then(|v| v.parse().ok())
        .expect("MAX_BITMAP is '-dMaxBitmap=<bytes>'")
}

/// The pixels of the frame `w × h` pt at `ppi`.
fn pixels(w: f64, h: f64, ppi: u32) -> u64 {
    let px = |pt: f64| (pt * f64::from(ppi) / 72.0).ceil() as u64;
    px(w) * px(h)
}

impl Case {
    pub fn check(mut self, check: Check) -> Case {
        self.check = Some(check);
        self
    }

    pub fn k(self, ppi: u32, k: u64) -> Case {
        self.check(Check {
            ppi,
            k: Some(k),
            ..Check::default()
        })
    }

    pub fn unembedded(mut self) -> Case {
        self.unembedded = true;
        self
    }

    /// A non-embedded Symbol or ZapfDingbats: the reference has the symbolic fonts in the recipe
    /// ([`Case::symbolic`]).
    pub fn symbolic(mut self) -> Case {
        self.unembedded = true;
        self.symbolic = true;
        self
    }

    /// The page frame at `ppi`, bytes: ⌈w·ppi/72⌉ × ⌈h·ppi/72⌉ × [`FRAME_BYTES`].
    pub fn frame(&self, ppi: u32) -> u64 {
        pixels(self.size.0, self.size.1, ppi) * FRAME_BYTES
    }

    /// The page frame in gs, bytes: [`GS_COMPONENTS`] components × `bytes` (1 is `tiffsep`, 2 is
    /// `psdcmyk16`).
    pub fn gs_page(&self, ppi: u32, bytes: u64) -> u64 {
        pixels(self.size.0, self.size.1, ppi) * GS_COMPONENTS * bytes
    }

    /// The memory of the gs frames by the plate recipe, bytes (the measurement of
    /// `measurements.md`, 'gs memory' and 'The gsref recipe: variant 3, the full comparison'): gs
    /// opens the device on Letter (612 × 792 pt), then on the page; a frame of at most
    /// [`gs_max_bitmap`] it keeps whole, a larger one it cuts into bands (their memory is tens of
    /// MB, here 0). The sum is an upper bound: the measured peak is closer to the larger of the
    /// two.
    pub fn gs_frame(&self, ppi: u32, bytes: u64) -> u64 {
        let whole = |frame: u64| if frame <= gs_max_bitmap() { frame } else { 0 };
        whole(pixels(612.0, 792.0, ppi) * GS_COMPONENTS * bytes) + whole(self.gs_page(ppi, bytes))
    }

    /// The gs reference is on the equivalent file `page` (the behaviour by the standard, the clause
    /// `clause`).
    pub fn standard(mut self, page: &Page, clause: &'static str) -> Case {
        self.standard = Some((Equivalent::Page(page.bytes()), clause));
        self
    }

    /// The gs reference is on the contour of the pieces of its own stroke
    /// ([`Equivalent::Contour`]).
    pub fn contour(mut self, clause: &'static str) -> Case {
        self.standard = Some((Equivalent::Contour, clause));
        self
    }

    /// The gs input if it does not depend on the own render: the equivalent file of a known
    /// difference from the standard, otherwise the own one; for the contour `None`.
    pub fn gs_pdf(&self) -> Option<&[u8]> {
        match &self.standard {
            None => Some(&self.pdf),
            Some((Equivalent::Page(pdf), _)) => Some(pdf),
            Some((Equivalent::Contour, _)) => None,
        }
    }

    /// The sha256 of the input for a row of `text.tsv`: the own file, for a known difference from
    /// the standard the own and the equivalent one in a row (a change of either makes the row
    /// stale); for the contour the own and the label `contour`.
    pub fn input_sha(&self) -> String {
        match &self.standard {
            None => gsref::hex(&gsref::sha256(&self.pdf)),
            Some((Equivalent::Page(pdf), _)) => {
                gsref::hex(&gsref::sha256(&[self.pdf.as_slice(), pdf].concat()))
            }
            Some((Equivalent::Contour, _)) => {
                gsref::hex(&gsref::sha256(&[self.pdf.as_slice(), b"contour"].concat()))
            }
        }
    }

    /// The gs reading of the original is the own render of the page `page` ([`Case::gs_reading`]).
    pub fn gs_reading(mut self, page: &Page) -> Case {
        self.gs_reading = Some(page.bytes());
        self
    }

    pub fn same(mut self, other: &str) -> Case {
        self.same = Some(other.into());
        self
    }
}

/// All cases: §19, then the families.
pub fn all() -> Vec<Case> {
    let mut cases = research25();
    cases.extend(families());
    cases.extend(cmaps());
    cases
}

// ---------- fonts ----------

/// LS: Liberation Sans, embedded in `FontFile2`, WinAnsi, flag 32, `/Widths` from `hmtx`.
pub fn ls_font() -> FontDef {
    FontDef::tt(ls())
}

/// The standard's clauses for the known differences of gs (Ilya's decision of 2026-11-29 'the
/// standard wins over gs', `result.draft.md`, the table of the comparison of rules).
pub const CLIP_NO_GLYPHS: &str = "ISO 32000-1 §9.3.6";
/// A CID without a glyph in the CIDFont is the notdef record of the code, otherwise CID 0 (brief
/// S1-41, R2).
pub const CID_NOTDEF: &str = "ISO 32000-1 §9.7.6.3";
pub const TT_ENCODING: &str = "ISO 32000-1 §9.6.6.4";
pub const MAC_OS_ROMAN: &str = "ISO 32000-1 §9.6.6.4, Table 115";
pub const T1_BASE: &str = "ISO 32000-1 Table 114";
pub const T1_NAMED: &str = "ISO 32000-1 Table 111";
pub const T1_NOTDEF: &str = "ISO 32000-1 §9.6.6.2";
pub const T1_BUILTIN: &str = "ISO 32000-1 Table 111, Annex D";
pub const T3_NO_PROC: &str = "ISO 32000-1 §9.6.5";
/// A hidden show shifts the position, its glyphs enter the clip (diff review of step 4, N2).
pub const OC_HIDDEN: &str = "ISO 32000-1 §8.11.3.1";
/// A code outside FirstChar…LastChar in a Type 3 has width 0 (diff review of step 4, N12).
pub const T3_WIDTH: &str = "ISO 32000-1 Table 112";
/// A code outside FirstChar…LastChar under the width fitting of a substitution by flags takes
/// `/MissingWidth` as it is; gs scales it (brief S1-168, D5).
pub const MISSING_WIDTH: &str = "ISO 32000-2 Table 109";
/// A listed width under the width fitting of a substitution by flags with a negative factor: the
/// glyph advances by it; gs reverses the advance (brief S1-168, D7).
pub const NEGATIVE_FIT: &str = "ISO 32000-2 §9.4.4";
/// The text stroke: the line parameters in user space, fill and stroke along the glyph (brief
/// S1-18, step 5). The clause is the same as for the clip without glyphs: the words 'glyphs
/// stroked' tell the case apart (the gs mode is only for the stroke; brief S1-151, D2).
pub const TEXT_STROKE: &str = "9.3.6, glyphs stroked one at a time";

/// The clause of the standard: a show in mode 3 shifts the position by the glyph widths, `Tc` and
/// `Tw` (Ilya's decision of 2026-11-29; gs 10.08.0 does not shift, `measurements.md`, 'Mode 3').
pub const TR3_ADVANCE: &str = "ISO 32000-1 §9.4.4";

/// The shift of the show `text` in the font `font` of size `size` without `Tc`, `Tw` and `Tz`: the
/// number for `Td` of the equivalent file (the widths from `/Widths`, ISO 32000-1 §9.4.4).
pub fn advance(font: &FontDef, text: &[u8], size: f64) -> String {
    let sum: f64 = text
        .iter()
        .map(|&c| font.width(c).expect("code width in /Widths"))
        .sum();
    format!("{}", sum * size / 1000.0)
}

/// The `Tj` show string of ASCII.
pub fn tj(text: &str) -> String {
    format!("{} Tj", pdf_string(text.as_bytes()))
}

/// The width of a string in thousandths for LS (an estimate of the room on the page).
pub fn ls_extent(text: &str) -> f64 {
    text.chars()
        .map(|c| if c == ' ' { 278.0 } else { 610.0 })
        .sum()
}

// ---------- §19 ----------

fn research25() -> Vec<Case> {
    let mut v = Vec::new();
    v.extend(e1());
    v.extend(e2());
    v.extend(e3());
    v.extend(e4_e5());
    v.extend(e6());
    v.extend(e7());
    v.extend(e8());
    v.extend(e9());
    v.extend(e10());
    v.extend(e11_e12());
    v.extend(s141_substitute());
    v.extend(e13());
    v.extend(e14());
    v.extend(e15());
    v.extend(e17());
    v.extend(e18());
    v
}

const HAMBURG: &str = "Hamburgefonstiv 0123";

/// The string `text` in the font `font` of size `size` with `Td x y`; the page by the room.
pub fn line(font: FontDef, text: &str, size: f64, x: f64, y: f64) -> Page {
    let width = (x + ls_extent(text) * size / 1000.0 + 10.0)
        .ceil()
        .max(20.0);
    let height = (y + size + 10.0).ceil().max(20.0);
    Page::new(
        width,
        height,
        vec![font],
        format!(
            "BT /F0 {} Tf {} {} Td {} ET",
            fmt(size),
            fmt(x),
            fmt(y),
            tj(text)
        ),
    )
}

/// e1: TrueType sizes and resolutions (1–17).
fn e1() -> Vec<Case> {
    let rows: [(u32, f64, u32, Option<u64>); 17] = [
        (1, 4.0, 72, Some(70)),
        (2, 7.0, 72, Some(164)),
        (3, 12.0, 72, Some(329)),
        (4, 33.0, 72, Some(2354)),
        // 5, 9, 80: K on our page is the string in it whole; the §19 table is at 600 and 500 pt
        // (`research/25` §23 item 7: the rule is the same, gs on our pages gives these numbers).
        (5, 72.0, 72, Some(11_181)),
        (6, 4.0, 150, Some(180)),
        (7, 9.0, 150, Some(828)),
        (8, 24.0, 150, Some(5497)),
        (9, 72.0, 150, Some(48_470)),
        (10, 6.0, 300, Some(1378)),
        (11, 11.0, 300, Some(4595)),
        (12, 20.0, 300, Some(14_901)),
        (13, 48.0, 300, Some(86_396)),
        (14, 8.0, 600, Some(9676)),
        (15, 17.0, 600, Some(43_065)),
        (16, 48.0, 600, Some(342_875)),
        (17, 72.0, 600, None),
    ];
    rows.iter()
        .map(|&(n, size, ppi, k)| {
            let page = line(ls_font(), HAMBURG, size, 10.3, 50.0);
            let c = case(format!("§19-{n}"), &page, &[ppi], Expect::Match);
            match k {
                Some(k) => c.k(ppi, k),
                None => c,
            }
        })
        .collect()
}

/// e2: the start, matrices, `Tz`/`Ts`/`Tc`/`Tw`, contour sizes (18–61).
fn e2() -> Vec<Case> {
    let mut v = Vec::new();
    // 18–34: the start of §3 on a 200 × 120 pt page at 72 ppi.
    let origin: [(u32, &str, &str, &str); 17] = [
        (18, "Hil", "10", "50"),
        (19, "Hil", "10.4375", "50"),
        (20, "Hil", "10.5", "50"),
        (21, "Hil", "11.4375", "50"),
        (22, "Hil", "11.5", "50"),
        (23, "Hil", "10", "50.5"),
        (24, "Hil", "10", "50.625"),
        (25, "Hil", "10", "51.5"),
        (26, "Hil", "10", "51.625"),
        (27, "H", "10.5", "50"),
        (28, "H", "10.49609375", "50"),
        (29, "H", "10.50390625", "50"),
        (30, "H", "10.498046875", "50"),
        (31, "H", "10.501953125", "50"),
        (32, "H", "10", "50.5"),
        (33, "H", "10", "50.49609375"),
        (34, "H", "10", "50.50390625"),
    ];
    for (n, text, x, y) in origin {
        let page = Page::new(
            200.0,
            120.0,
            vec![ls_font()],
            format!("BT /F0 12 Tf {x} {y} Td {} ET", tj(text)),
        );
        let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
        v.push(if n == 18 { c.k(72, 40) } else { c });
    }
    // 35, 36: the left edge is cut.
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!("BT /F0 24 Tf -3.3 50 Td {} ET", tj("HH")),
    );
    v.push(case("§19-35", &page, &[72], Expect::Match).k(72, 155));
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!("BT /F0 24 Tf 0.3 50 Td {} ET", tj("HH")),
    );
    v.push(case("§19-36", &page, &[150], Expect::Match).k(150, 824));
    // 37–48: rotations, mirrors, slant, anisotropy at 150 ppi.
    let rotations: [(u32, f64, u64); 8] = [
        (37, 5.0, 784),
        (38, 30.0, 789),
        (39, 45.0, 811),
        (40, 90.0, 813),
        (41, 135.0, 808),
        (42, 180.0, 820),
        (43, 270.0, 820),
        (44, 333.0, 791),
    ];
    for (n, deg, k) in rotations {
        let (s, c) = deg.to_radians().sin_cos();
        let tm = format!(
            "{} {} {} {} 150 60 Tm",
            fmt(round6(c)),
            fmt(round6(s)),
            fmt(round6(-s)),
            fmt(round6(c))
        );
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {tm} {} ET", tj("Hamburg")),
        );
        v.push(case(format!("§19-{n}"), &page, &[150], Expect::Match).k(150, k));
    }
    let matrices: [(u32, &str, u64); 4] = [
        (45, "-1 0 0 1 250 60", 819),
        (46, "1 0 0 -1 50 60", 815),
        (47, "1 0 0.3 1 50 60", 786),
        (48, "2 0 0 0.5 20 60", 825),
    ];
    for (n, tm, k) in matrices {
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {tm} Tm {} ET", tj("Hamburg")),
        );
        v.push(case(format!("§19-{n}"), &page, &[150], Expect::Match).k(150, k));
    }
    // 49–57: Tz, Ts, Tc, Tw.
    let params: [(u32, &str, &str, Option<u64>); 9] = [
        (49, "50 Tz", "Hamburg", Some(400)),
        (50, "75 Tz", "Hamburg", Some(612)),
        (51, "150 Tz", "Hamburg", Some(1199)),
        (52, "200 Tz", "Hamburg", Some(1550)),
        (53, "3.3 Ts", "Hamburg", None),
        (54, "-2.7 Ts", "Hamburg", None),
        (55, "1.37 Tc", "Hamburg", None),
        (56, "-0.5 Tc", "Hamburg", None),
        (57, "5.3 Tw", "Ham burg", None),
    ];
    for (n, op, text, k) in params {
        let page = Page::new(
            300.0,
            150.0,
            vec![ls_font()],
            format!("BT /F0 14 Tf {op} 20 60 Td {} ET", tj(text)),
        );
        let c = case(format!("§19-{n}"), &page, &[150], Expect::Match);
        v.push(match k {
            Some(k) => c.k(150, k),
            None => c,
        });
    }
    // 58–61: 'W' as a contour at 300 ppi.
    for (n, size) in [(58, 130.0), (59, 136.0), (60, 160.0), (61, 300.0)] {
        let page = line(ls_font(), "W", size, 5.0, 20.0);
        v.push(case(format!("§19-{n}"), &page, &[300], Expect::Match));
    }
    v
}

pub fn round6(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// e3, e3b: the 'bitmap/contour' threshold (62–78).
fn e3() -> Vec<Case> {
    let rows: [(u32, &str, f64, u32); 17] = [
        (62, "o", 162.25, 300),
        (63, "o", 162.5, 300),
        (64, "O", 112.25, 300),
        (65, "O", 112.5, 300),
        (66, "g", 68.0, 600),
        (67, "g", 68.25, 600),
        (68, "o", 679.75, 72),
        (69, "o", 680.0, 72),
        (70, "o", 40.625, 1200),
        (71, "o", 40.9375, 1200),
        (72, "o", 41.0, 1200),
        (73, "o", 20.3125, 2400),
        (74, "o", 42.5, 2400),
        (75, "o", 42.5625, 2400),
        (76, "o", 10.1875, 4800),
        (77, "o", 22.8125, 4800),
        (78, "o", 22.875, 4800),
    ];
    rows.iter()
        .map(|&(n, ch, size, ppi)| {
            let page = line(ls_font(), ch, size, 5.0, 20.0);
            case(format!("§19-{n}"), &page, &[ppi], Expect::Match)
        })
        .collect()
}

/// A simple Type 1 (`t1.pfb`), CFF and OpenType-CFF from the contours of LS with WinAnsi.
pub fn t1_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::type1(fixture("t1.pfb"))),
    )
    .with_widths(32, 255)
}

pub fn cff_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::file3("Type1C", fixture("cff-nomatrix.cff"))),
    )
    .with_widths(32, 255)
}

pub fn otf_font() -> FontDef {
    FontDef::simple(
        "Type1",
        "PdfeTest",
        "/Encoding /WinAnsiEncoding",
        32,
        Some(Program::file3("OpenType", fixture("otf-cff.otf"))),
    )
    .with_widths(32, 255)
}

/// e4, e5: Type 1, CFF, OpenType-CFF (79–90).
fn e4_e5() -> Vec<Case> {
    let text = "Hamburgefonstiv";
    type Row = (u32, fn() -> FontDef, f64, u32, Option<u64>);
    let rows: [Row; 12] = [
        (79, t1_font, 6.0, 72, Some(107)),
        (80, t1_font, 100.0, 72, Some(16_696)),
        (81, t1_font, 12.0, 150, Some(982)),
        (82, t1_font, 48.0, 300, Some(66_422)),
        (83, t1_font, 24.0, 600, Some(66_422)),
        (84, t1_font, 100.0, 600, None),
        (85, cff_font, 6.0, 72, Some(107)),
        (86, cff_font, 48.0, 72, Some(3840)),
        (87, cff_font, 17.0, 300, Some(8200)),
        (88, otf_font, 9.0, 72, Some(158)),
        (89, otf_font, 24.0, 300, Some(16_708)),
        (90, otf_font, 48.0, 300, Some(66_422)),
    ];
    rows.iter()
        .map(|&(n, font, size, ppi, k)| {
            let page = line(font(), text, size, 10.3, 50.0);
            let c = case(format!("§19-{n}"), &page, &[ppi], Expect::Match);
            match k {
                Some(k) => c.k(ppi, k),
                None => c,
            }
        })
        .collect()
}

/// e6, e6b: the `Tr` modes (91–111). A page of 300 × 100 pt.
fn e6() -> Vec<Case> {
    let mut v = Vec::new();
    let hob = |x: &str, y: &str, pre: &str, tr: u8, after: &str| {
        Page::new(
            300.0,
            100.0,
            vec![ls_font()],
            format!(
                "{pre} BT /F0 40 Tf {x} {y} Td {tr} Tr {} ET {after}",
                tj("Hob")
            ),
        )
    };
    let k_rect = "0 0 300 100 re f";
    let c_rect = "1 0 0 0 k 0 0 300 100 re f";
    let rows: Vec<(u32, Page, u32, Expect, Check)> = vec![
        (
            91,
            hob("20", "30", "", 0, ""),
            72,
            Expect::Match,
            kc(72, 668),
        ),
        (
            92,
            hob("20.25", "30", "", 0, ""),
            72,
            Expect::Match,
            kc(72, 668),
        ),
        (93, hob("20", "30", "0 w", 2, ""), 72, Expect::Match, none()),
        (
            94,
            hob("20.25", "30", "0 w", 2, ""),
            72,
            Expect::Match,
            none(),
        ),
        (95, hob("20", "30", "1 w", 1, ""), 72, Expect::Match, none()),
        (96, hob("20", "30", "0 w", 1, ""), 72, Expect::Match, none()),
        (
            97,
            hob("20", "30", "", 7, k_rect),
            72,
            Expect::Match,
            kc(72, 657),
        ),
        (
            98,
            hob("20.25", "30", "", 7, k_rect),
            72,
            Expect::Match,
            kc(72, 656),
        ),
        (
            99,
            hob("20.25", "30", "", 4, c_rect),
            72,
            Expect::Match,
            Check {
                ppi: 72,
                c: Some(656),
                ..Check::default()
            },
        ),
        (
            103,
            hob("20", "30", "1 w", 5, c_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            104,
            hob("20", "30", "0 w", 6, c_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            105,
            hob("20", "30", "", 0, ""),
            300,
            Expect::Match,
            kc(300, 11_469),
        ),
        (
            106,
            hob("20", "30", "0 w", 2, ""),
            300,
            Expect::Match,
            none(),
        ),
        (
            107,
            hob("20.25", "30", "0 w", 2, ""),
            300,
            Expect::Match,
            none(),
        ),
        (
            108,
            hob("20", "30", "", 7, k_rect),
            300,
            Expect::Match,
            kc(300, 11_549),
        ),
        (
            110,
            hob("20.25", "30.4", "", 7, k_rect),
            72,
            Expect::Match,
            none(),
        ),
        (
            111,
            hob("20.6", "30.1", "", 7, k_rect),
            300,
            Expect::Match,
            none(),
        ),
    ];
    for (n, page, ppi, expect, check) in rows {
        let c = case(format!("§19-{n}"), &page, &[ppi], expect);
        v.push(if check.ppi == 0 { c } else { c.check(check) });
    }
    // 100: an invisible 'Hob', then 'H'.
    let shown = |explicit: &str| {
        Page::new(
            300.0,
            100.0,
            vec![ls_font()],
            format!(
                "BT /F0 40 Tf 20 30 Td 3 Tr {} 0 Tr {explicit}{} ET",
                tj("Hob"),
                tj("H")
            ),
        )
    };
    // The equivalent file: 'H' by an explicit `Td` to where the standard puts it.
    let equivalent = shown(&format!("{} 0 Td ", advance(&ls_font(), b"Hob", 40.0)));
    v.push(
        case("§19-100", &shown(""), &[72], Expect::Match)
            .k(72, 269)
            .standard(&equivalent, TR3_ADVANCE),
    );
    // 101: a change 7 → 0 after a glyph is a gs complaint (class G): 'Ilya'; in the 'draft' gs.
    let page = Page::new(
        300.0,
        100.0,
        vec![ls_font()],
        format!(
            "BT /F0 40 Tf 20 30 Td 7 Tr {} 0 Tr {} ET {c_rect}",
            tj("H"),
            tj("o")
        ),
    );
    v.push(case("§19-101", &page, &[72], Expect::Match).check(Check {
        ppi: 72,
        c: Some(269),
        ..Check::default()
    }));
    // 102: an empty text clip.
    let page = Page::new(
        300.0,
        100.0,
        vec![ls_font()],
        format!("BT 7 Tr ET {k_rect}"),
    );
    // There is no clip (ISO 32000-1 §9.3.6; gs clips everything): K is the whole rectangle, 300 ×
    // 100 pt at 72 ppi. The equivalent file has no text object.
    let equivalent = Page::new(300.0, 100.0, vec![ls_font()], k_rect.to_string());
    v.push(
        case("§19-102", &page, &[72], Expect::Match)
            .k(72, 30_000)
            .standard(&equivalent, CLIP_NO_GLYPHS),
    );
    // 109: 'o' at (0, 0) after implicit ET/BT.
    let page = Page::new(
        100.0,
        100.0,
        vec![ls_font()],
        format!(
            "BT /F0 300 Tf -20 -50 Td 7 Tr {} 0 Tr /F0 20 Tf {} ET",
            tj("H"),
            tj("o")
        ),
    );
    v.push(case("§19-109", &page, &[72], Expect::Match).check(Check {
        ppi: 72,
        cols: Some((5, 9)),
        rows: Some((89, 99)),
        ..Check::default()
    }));
    v
}

pub fn kc(ppi: u32, k: u64) -> Check {
    Check {
        ppi,
        k: Some(k),
        ..Check::default()
    }
}

pub fn none() -> Check {
    Check::default()
}

/// Type 3: FontMatrix 0.001, `/Widths` 1000; the glyphs are procedures by the codes `A`, `B`, ….
pub fn type3(procs: &[(u8, &str)]) -> FontDef {
    let mut extra = Vec::new();
    let mut entries = Vec::new();
    let mut diffs = Vec::new();
    for (k, (code, proc)) in procs.iter().enumerate() {
        extra.push(stream("", proc.as_bytes()));
        let name = format!("g{code}");
        entries.push(format!("/{name} {{{k}}} 0 R"));
        diffs.push(format!("{code} /{name}"));
    }
    let first = procs.iter().map(|p| p.0).min().unwrap_or(65);
    let last = procs.iter().map(|p| p.0).max().unwrap_or(65);
    let widths = vec!["1000"; usize::from(last - first) + 1].join(" ");
    FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {} >> \
             /Encoding << /Type /Encoding /Differences [{}] >> /FirstChar {first} \
             /LastChar {last} /Widths [{widths}] /Resources << >> >>",
            entries.join(" "),
            diffs.join(" ")
        ),
        extra,
    }
}

/// e7: Type 3 (112–127). A page of 100 × 100 pt.
fn e7() -> Vec<Case> {
    let square = "1000 0 0 0 1000 1000 d1 100 100 600 600 re f";
    let font = || {
        type3(&[
            (b'A', square),
            (
                b'B',
                "1000 0 0 0 1000 1000 d1 1 0 0 rg 100 100 600 600 re f",
            ),
            (b'C', "1000 0 d0 1 0 0 rg 100 100 600 600 re f"),
            (b'D', "1000 0 0 0 1000 1000 d1 100 500 m 900 500 l S"),
            (b'E', "1000 0 d0 100 500 m 900 500 l S"),
            (b'F', "1000 0 0 0 300 300 d1 0 0 900 900 re f"),
            (b'G', "1000 0 d0 0 0 900 900 re f"),
            (b'H', "1000 0 0 0 1000 1000 d1 103 107 413 417 re f"),
            (b'I', "1000 0 d0 103 107 413 417 re f"),
        ])
    };
    let show = |n: u32, size: &str, x: &str, y: &str, pre: &str, body: &str, post: &str| {
        let page = Page::new(
            100.0,
            100.0,
            vec![font()],
            format!("{pre} BT /F0 {size} Tf {x} {y} Td {body} ET {post}"),
        );
        (n, page)
    };
    let mut v = Vec::new();
    let rows: Vec<(u32, Page, Expect, Check)> = vec![
        {
            let (n, p) = show(112, "40", "10", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(576),
                    cols: Some((14, 37)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(113, "40", "10.3", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(576),
                    cols: Some((14, 37)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(114, "40", "10.6", "20", "", "(A) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(576),
                    cols: Some((15, 38)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(116, "40", "10", "20", "", "(B) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(576),
                    m: Some(0),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(117, "40", "10", "20", "", "(C) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(0),
                    m: Some(576),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(118, "40", "10", "20", "1 w", "(D) Tj", "");
            // The stroke has been ready since S1-24 (brief S1-24, R12): 'matched' with gs; `1 w` in
            // a glyph is thinner than a pixel, in a glyph by a thin path, as in gs (ISO 32000-1
            // §10.6.4, the last paragraph).
            (n, p, Expect::Match, none())
        },
        {
            let (n, p) = show(119, "40", "10", "20", "1 w", "(E) Tj", "");
            // The stroke has been ready since S1-24 (brief S1-24, R12): 'matched' with gs; `1 w` in
            // a glyph is thinner than a pixel, in a glyph by a thin path, as in gs (ISO 32000-1
            // §10.6.4, the last paragraph).
            (n, p, Expect::Match, none())
        },
        {
            let (n, p) = show(120, "40", "10", "20", "", "(F) Tj", "");
            (n, p, Expect::Match, kc(72, 182))
        },
        {
            let (n, p) = show(121, "40", "10", "20", "", "(G) Tj", "");
            (n, p, Expect::Match, kc(72, 1296))
        },
        {
            let (n, p) = show(122, "10", "10.3", "20.2", "", "(H) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(25),
                    cols: Some((11, 15)),
                    rows: Some((74, 78)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(123, "10", "10.3", "20.2", "", "(I) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(25),
                    cols: Some((11, 15)),
                    rows: Some((74, 78)),
                    ..Check::default()
                },
            )
        },
        {
            let (n, p) = show(124, "40", "10", "20", "1 0 0 0 K", "1 Tr (A) Tj", "");
            (n, p, Expect::Match, kc(72, 576))
        },
        // 125 below: in a Type 3 only mode 3 applies, there is no clip (ISO 32000-1 §9.3.6). 126
        // below: the reference is on the equivalent file (mode 3 by the standard).
        {
            let (n, p) = show(127, "140", "10", "-20", "", "(F) Tj", "");
            (
                n,
                p,
                Expect::Match,
                Check {
                    ppi: 72,
                    k: Some(1012),
                    cols: Some((10, 53)),
                    ..Check::default()
                },
            )
        },
    ];
    for (n, page, expect, check) in rows {
        let c = case(format!("§19-{n}"), &page, &[72], expect);
        v.push(if check.ppi == 0 { c } else { c.check(check) });
    }
    // 125: `7 Tr` in a Type 3: the glyph is drawn, there is no clip (ISO 32000-1 §9.3.6; gs has an
    // empty clip, C 0): the C rectangle after `ET` is the whole 100 × 100 pt page and knocks out
    // the K of the glyph. The equivalent file is `0 Tr`.
    let c_rect = "1 0 0 0 k 0 0 100 100 re f";
    let (n, original) = show(125, "40", "10", "20", "", "7 Tr (A) Tj", c_rect);
    let (_, equivalent) = show(n, "40", "10", "20", "", "0 Tr (A) Tj", c_rect);
    v.push(
        case(format!("§19-{n}"), &original, &[72], Expect::Match)
            .check(Check {
                ppi: 72,
                k: Some(0),
                c: Some(10_000),
                ..Check::default()
            })
            .standard(&equivalent, CLIP_NO_GLYPHS),
    );
    // 126: mode 3 shifts the position (ISO 32000-1 §9.4.4); the equivalent file is a second 'A' by
    // an explicit `Td` by the width of the first.
    let (n, original) = show(126, "40", "10", "20", "", "3 Tr (A) Tj 0 Tr (A) Tj", "");
    let step = advance(&font(), b"A", 40.0);
    let explicit = format!("3 Tr (A) Tj 0 Tr {step} 0 Td (A) Tj");
    let (_, equivalent) = show(n, "40", "10", "20", "", &explicit, "");
    v.push(
        case(format!("§19-{n}"), &original, &[72], Expect::Match)
            .check(kc(72, 576))
            .standard(&equivalent, TR3_ADVANCE),
    );
    // 115: the path for comparison.
    let page = Page::new(100.0, 100.0, vec![], "14.3 24 24 24 re f");
    v.push(case("§19-115", &page, &[72], Expect::Match).k(72, 600));
    v
}

/// A simple TrueType from `data` with flags, `/BaseFont` and keys (`/Encoding` …); `/Widths` from
/// the program.
pub fn tt_with(data: Arc<[u8]>, base: &str, flags: u32, keys: &str) -> FontDef {
    FontDef::simple("TrueType", base, keys, flags, Some(Program::truetype(data)))
        .with_widths(32, 255)
}

/// One code `code` of size 40 pt in `Td 10 15` on a 60 × 60 pt page.
pub fn one_code(font: FontDef, code: u8, size: &str, x: &str, y: &str) -> Page {
    Page::new(
        60.0,
        60.0,
        vec![font],
        format!("BT /F0 {size} Tf {x} {y} Td {} Tj ET", pdf_string(&[code])),
    )
}

/// e8: TrueType encodings (128–152).
fn e8() -> Vec<Case> {
    let win = "/Encoding /WinAnsiEncoding";
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let lib = |name: &str| fixture(&format!("{name}.ttf"));
    let rows: Vec<(u32, FontDef, u8)> = vec![
        (128, tt_with(ls(), "PdfeTest", 32, win), 0x41),
        (
            129,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /uni0416")),
            0x41,
        ),
        (
            130,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /afii10023")),
            0x41,
        ),
        (
            131,
            tt_with(ls(), "PdfeTest", 32, &diff("68 /foobar")),
            0x44,
        ),
        (
            132,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /foobar")),
            0x41,
        ),
        (
            133,
            tt_with(lib("libpost"), "PdfeTest", 32, &diff("66 /myglyph")),
            0x42,
        ),
        (134, tt_with(ls(), "PdfeTest", 32, win), 0x80),
        (135, tt_with(ls(), "PdfeTest", 32, ""), 0x80),
        (
            136,
            tt_with(ls(), "PdfeTest", 32, "/Encoding /MacRomanEncoding"),
            0xDB,
        ),
        (137, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x41),
        (138, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x42),
        (139, tt_with(lib("lib30"), "PdfeTest", 4, win), 0x41),
        (140, tt_with(lib("lib30"), "PdfeTest", 32, win), 0x41),
        (141, tt_with(lib("lib30"), "PdfeTest", 32, win), 0x42),
        (
            142,
            tt_with(lib("lib31"), "PdfeTest", 4, &diff("65 /B")),
            0x41,
        ),
        (143, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0x41),
        (144, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0x80),
        (145, tt_with(lib("lib31"), "PdfeTest", 4, ""), 0xC0),
        (146, tt_with(lib("lib10"), "PdfeTest", 4, ""), 0xDB),
        (147, tt_with(lib("lib10"), "PdfeTest", 32, win), 0x80),
        (148, tt_with(ls(), "PdfeTest", 36, &diff("65 /B")), 0x41),
        (
            149,
            tt_with(lib("lib31"), "Symbol", 4, &diff("65 /B")),
            0x41,
        ),
        (150, tt_with(ls(), "Symbol", 32, &diff("65 /B")), 0x41),
        (
            151,
            tt_with(ls(), "PdfeTest", 32, &diff("65 /.notdef")),
            0x41,
        ),
        (152, tt_with(lib("lib30"), "PdfeTest", 4, ""), 0x7F),
    ];
    rows.into_iter()
        .map(|(n, font, code)| {
            let page = one_code(font, code, "40", "10", "15");
            let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
            match n {
                // The flag Nonsymbolic: the name table, the name `/BaseFont` does not count (gs:
                // A): the equivalent file is the same with `/BaseFont /PdfeTest`.
                150 => {
                    let font = tt_with(ls(), "PdfeTest", 32, &diff("65 /B"));
                    c.standard(&one_code(font, code, "40", "10", "15"), TT_ENCODING)
                }
                // The `.notdef` from `post` is drawn (gs: empty): the equivalent file is glyph 0 of
                // the same LS through CIDFontType2 with `/CIDToGIDMap /Identity`.
                151 => {
                    let page = Page::new(
                        60.0,
                        60.0,
                        vec![cid2("Identity-H", "")],
                        format!("BT /F0 40 Tf 10 15 Td {} Tj ET", codes(&[0])),
                    );
                    c.standard(&page, TT_ENCODING)
                }
                _ => c,
            }
        })
        .collect()
}

/// e9: widths of simple fonts (153–161): LS 'AHII' 20 pt in `Td 10.3 15`.
fn e9() -> Vec<Case> {
    let base = |keys: &str| {
        FontDef::simple(
            "TrueType",
            "PdfeTest",
            &format!("/Encoding /WinAnsiEncoding {keys}"),
            32,
            Some(Program::truetype(ls())),
        )
    };
    let many = vec!["700"; 256].join(" ");
    let rows: Vec<(u32, FontDef)> = vec![
        (
            153,
            base("/FirstChar 65 /LastChar 73 /Widths [1000 0 0 0 0 0 0 500 250]"),
        ),
        (154, base("/FirstChar 65 /LastChar 66 /Widths [667 667]")),
        (
            155,
            base("/FirstChar 65 /LastChar 73 /Widths [600 600 600]"),
        ),
        (
            156,
            base("/FirstChar 65 /LastChar 73 /Widths [667 0 0 0 0 0 0 /x 278]"),
        ),
        (157, base("")),
        (
            158,
            base(&format!("/FirstChar 80 /LastChar 70 /Widths [{many}]")),
        ),
        (
            159,
            base("/FirstChar 65 /LastChar 73 /Widths [667 0 0 0 0 0 0 722 278 500 500 500]"),
        ),
        (
            160,
            base("/FirstChar 65 /LastChar 73 /Widths [-300 0 0 0 0 0 0 722 278]"),
        ),
        (
            161,
            base("/FirstChar 65 /LastChar 73 /Widths [1000.7 0 0 0 0 0 0 500.3 278]"),
        ),
    ];
    rows.into_iter()
        .map(|(n, font)| {
            let page = Page::new(
                100.0,
                40.0,
                vec![font],
                format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj("AHII")),
            );
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// A CIDFontType2 from LS (GIDs as in §19): Identity-H or -V, the keys of the descendant.
pub fn cid2(encoding: &str, keys: &str) -> FontDef {
    FontDef::Type0 {
        encoding: format!("/{encoding}"),
        descendant: format!("/Subtype /CIDFontType2 /CIDToGIDMap /Identity {keys}"),
        program: Some(Program::truetype(ls())),
    }
}

/// Two-byte codes as a PDF string.
pub fn codes(cids: &[u16]) -> String {
    let bytes: Vec<u8> = cids.iter().flat_map(|c| c.to_be_bytes()).collect();
    pdf_string(&bytes)
}

/// e10: CIDFontType2 (162–171).
fn e10() -> Vec<Case> {
    const A: u16 = 36;
    const B: u16 = 37;
    let show = |font: FontDef, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {body} ET"),
        )
    };
    let mut v = Vec::new();
    let rows: Vec<(u32, FontDef, String)> = vec![
        (
            162,
            cid2("Identity-H", ""),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            163,
            cid2("Identity-H", "/W [36 [500] 37 37 300]"),
            format!("{} Tj", codes(&[A, B, A])),
        ),
        (
            164,
            cid2("Identity-H", "/W [31 41 700 36 [400]]"),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            165,
            cid2("Identity-H", "/DW 600"),
            format!("{} Tj", codes(&[A, B])),
        ),
        (
            168,
            cid2("Identity-H", ""),
            format!("9 Tw {} Tj", codes(&[A, 0x20, B])),
        ),
        (
            170,
            cid2("Identity-H", ""),
            format!("{} Tj", pdf_string(&[0x00, 0x24, 0x00])),
        ),
        (
            171,
            cid2("Identity-H", ""),
            format!("{} Tj", codes(&[0, A])),
        ),
    ];
    for (n, font, body) in rows {
        v.push(case(
            format!("§19-{n}"),
            &show(font, body),
            &[72],
            Expect::Match,
        ));
    }
    // 166: CIDToGIDMap swaps A and B; 167: a map of 20 bytes.
    let mut swap = Vec::new();
    for cid in 0u16..=B {
        let gid = match cid {
            A => B,
            B => A,
            other => other,
        };
        swap.extend_from_slice(&gid.to_be_bytes());
    }
    for (n, map, body) in [
        (166, swap, codes(&[A, B])),
        (167, vec![0u8; 20], codes(&[A, 5])),
    ] {
        let font = FontDef::Raw {
            body: "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding /Identity-H \
                   /DescendantFonts [{3} 0 R] >>"
                .into(),
            extra: vec![
                stream("", &ls()),
                stream("", &map),
                b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
                  /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
                  /CapHeight 700 /StemV 80 /FontFile2 {0} 0 R >>"
                    .to_vec(),
                b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDSystemInfo << \
                  /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {2} 0 R \
                  /CIDToGIDMap {1} 0 R >>"
                    .to_vec(),
            ],
        };
        v.push(case(
            format!("§19-{n}"),
            &show(font, format!("{body} Tj")),
            &[72],
            Expect::Match,
        ));
    }
    // 169: an own CMap stream (brief S1-41, landing 2).
    let cmap = b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def \
/CMapName /PdfeTest def /CMapType 1 def 2 begincodespacerange <00> <7F> <8000> <FFFF> \
endcodespacerange 2 begincidrange <00> <7F> 0 <8000> <FFFF> 128 endcidrange endcmap \
CMapName currentdict /CMap defineresource pop end end";
    let font = FontDef::Type0 {
        encoding: "STREAM".into(),
        descendant: "/Subtype /CIDFontType2 /CIDToGIDMap /Identity".into(),
        program: Some(Program::truetype(ls())),
    };
    let font = with_cmap_stream(font, cmap);
    v.push(case(
        "§19-169",
        &show(
            font,
            format!("9 Tw {} Tj", pdf_string(&[0x41, 0x20, 0x42, 0x80, 0x41])),
        ),
        &[72],
        Expect::Match,
    ));
    v
}

/// A Type0 with the CMap stream `cmap` instead of the name `/Encoding`.
fn with_cmap_stream(font: FontDef, cmap: &[u8]) -> FontDef {
    let FontDef::Type0 {
        descendant,
        program,
        ..
    } = font
    else {
        return font;
    };
    let program = program.unwrap();
    FontDef::Raw {
        body: "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {0} 0 R \
               /DescendantFonts [{3} 0 R] >>"
            .into(),
        extra: vec![
            stream(
                "/Type /CMap /CMapName /PdfeTest /CIDSystemInfo << /Registry (Adobe) \
                    /Ordering (Identity) /Supplement 0 >>",
                cmap,
            ),
            stream(&program.dict, &program.data),
            b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 {1} 0 R >>"
                .to_vec(),
            format!(
                "<< /Type /Font {descendant} /BaseFont /PdfeTest /CIDSystemInfo << \
                 /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
                 /FontDescriptor {{2}} 0 R >>"
            )
            .into_bytes(),
        ],
    }
}

/// e11, e12: non-embedded and broken (172–189); the recipe with the map (R13).
fn e11_e12() -> Vec<Case> {
    let mut v = Vec::new();
    let text = "Hamburgefonstiv";
    let widths = || {
        // The widths of Liberation Sans are the same as the map will give.
        let FontDef::Simple { keys, .. } = ls_font() else {
            unreachable!()
        };
        keys
    };
    let unembedded = |subtype: &'static str, base: &str, flags: Option<u32>| FontDef::Simple {
        subtype,
        base: base.into(),
        keys: widths(),
        flags,
        program: None,
    };
    let show = |font: FontDef| {
        Page::new(
            200.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj(text)),
        )
    };
    let rows: Vec<(u32, FontDef, u32, Expect)> = vec![
        (
            172,
            unembedded("Type1", "Helvetica", Some(32)),
            72,
            Expect::Match,
        ),
        (
            173,
            unembedded("TrueType", "Arial", Some(32)),
            72,
            Expect::Match,
        ),
        (
            174,
            unembedded("TrueType", "Georgia", Some(34)),
            72,
            Expect::Match,
        ),
        (
            175,
            unembedded("Type1", "FooBarSerif", Some(2)),
            72,
            Expect::Match,
        ),
        (
            176,
            unembedded("Type1", "FooBarFixed", Some(1)),
            72,
            Expect::Match,
        ),
        (
            177,
            unembedded("Type1", "FooBarSB", Some(2 + 0x40000)),
            72,
            Expect::Match,
        ),
        (
            178,
            unembedded("Type1", "FooBarI", Some(0x40)),
            72,
            Expect::Match,
        ),
        (
            179,
            unembedded("Type1", "FooBar-Bold", Some(32)),
            72,
            Expect::Match,
        ),
        (
            180,
            unembedded("Type1", "FooBarNoFD", None),
            72,
            Expect::Match,
        ),
        (
            185,
            unembedded("TrueType", "Helvetica", Some(32)),
            150,
            Expect::Match,
        ),
        (
            186,
            unembedded("Type1", "Helvetica", Some(32)),
            150,
            Expect::Match,
        ),
        (
            187,
            unembedded("Type1", "FooBar", Some(32)),
            150,
            Expect::Match,
        ),
        (
            188,
            unembedded("TrueType", "Arial", Some(32)),
            150,
            Expect::Match,
        ),
        (
            189,
            FontDef::Simple {
                subtype: "Type1",
                base: "Helvetica".into(),
                keys: "/Encoding /WinAnsiEncoding".into(),
                flags: Some(32),
                program: None,
            },
            150,
            Expect::Match,
        ),
    ];
    for (n, font, ppi, expect) in rows {
        v.push(case(format!("§19-{n}"), &show(font), &[ppi], expect).unembedded());
    }
    // 181: not a font program, 'font not drawn: a broken program', the show left out with its
    // `font` record (S1-263 P5-6); 182 (truncated) and 183 (empty) are read
    // as not embedded and draw the substitute as gs (S1-168 D1); 184 is a TrueType in FontFile.
    let data = ls();
    let broken: Vec<(u32, Program, Expect)> = vec![
        (
            181,
            Program::truetype(Arc::from(&b"this is not a font program at all"[..])),
            Expect::LeftOut,
        ),
        (
            182,
            Program::truetype(Arc::from(&data[..data.len() / 3])),
            Expect::Match,
        ),
        (183, Program::truetype(Arc::from(&b""[..])), Expect::Match),
        (
            184,
            Program {
                key: "FontFile",
                dict: String::new(),
                data: data.clone(),
            },
            Expect::Match,
        ),
    ];
    for (n, program, expect) in broken {
        let font = FontDef::Simple {
            subtype: "TrueType",
            base: "PdfeTest".into(),
            keys: widths(),
            flags: Some(32),
            program: Some(program),
        };
        v.push(case(format!("§19-{n}"), &show(font), &[72], expect));
    }
    v
}

/// e13: an uncached glyph at the edge (190–194); a page of 200 × 150 pt.
fn e13() -> Vec<Case> {
    let rows: [(u32, u32, &str, &str); 5] = [
        (190, 180, "-20", "20"),
        (191, 180, "20", "20"),
        (192, 100, "-12", "20"),
        (193, 180, "30", "100"),
        (194, 100, "30", "110"),
    ];
    rows.iter()
        .map(|&(n, size, x, y)| {
            let page = Page::new(
                200.0,
                150.0,
                vec![ls_font()],
                format!("BT /F0 1 Tf {size} 0 0 {size} {x} {y} Tm {} ET", tj("i")),
            );
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// e14: Type 1 encodings (195–206): `t1.pfb`, built-in 65 → B.
fn e14() -> Vec<Case> {
    let font = |base: &str, flags: u32, keys: &str| {
        FontDef::simple(
            "Type1",
            base,
            keys,
            flags,
            Some(Program::type1(fixture("t1.pfb"))),
        )
        .with_widths(32, 255)
    };
    let diff = |d: &str| format!("/Encoding << /Type /Encoding /Differences [{d}] >>");
    let rows: Vec<(u32, FontDef, u8)> = vec![
        (195, font("PdfeTest", 32, ""), 0x41),
        (
            196,
            font("PdfeTest", 32, "/Encoding /WinAnsiEncoding"),
            0x41,
        ),
        (197, font("PdfeTest", 32, &diff("65 /H")), 0x42),
        (198, font("PdfeTest", 4, &diff("65 /H")), 0x42),
        (199, font("PdfeTest", 4, &diff("65 /H")), 0x41),
        (200, font("Symbol", 32, "/Encoding /WinAnsiEncoding"), 0x41),
        (201, font("PdfeTest", 32, &diff("65 /Q")), 0x41),
        (202, font("PdfeTest", 32, &diff("65 /afii10024")), 0x41),
        (203, font("PdfeTest", 32, &diff("65 /uni00C0")), 0x41),
        (204, font("PdfeTest", 32, &diff("65 /Agrave")), 0x41),
        (205, font("PdfeTest", 32, &diff("65 (x) /H")), 0x41),
        (206, font("PdfeTest", 32, &diff("-1 /H /H")), 0x41),
    ];
    // Equivalent files (the standard wins over gs): 197 is `/Differences` with the name of the
    // built-in encoding; 200 without the name Symbol; 203, 204 with `/.notdef` explicit; 206
    // without `/Encoding` (code 0x41 is the built-in one).
    let equivalent = |n: u32| -> Option<(FontDef, &'static str)> {
        Some(match n {
            197 => (font("PdfeTest", 32, &diff("65 /H 66 /C")), T1_BASE),
            200 => (font("PdfeTest", 32, "/Encoding /WinAnsiEncoding"), T1_NAMED),
            203 | 204 => (font("PdfeTest", 32, &diff("65 /.notdef")), T1_NOTDEF),
            206 => (font("PdfeTest", 32, ""), T1_BASE),
            _ => return None,
        })
    };
    rows.into_iter()
        .map(|(n, font, code)| {
            let page = one_code(font, code, "30", "10", "15");
            let c = case(format!("§19-{n}"), &page, &[72], Expect::Match);
            match equivalent(n) {
                Some((font, clause)) => c.standard(&one_code(font, code, "30", "10", "15"), clause),
                None => c,
            }
        })
        .collect()
}

/// e15: bytecode errors (207–212).
fn e15() -> Vec<Case> {
    let rows: [(u32, &str, f64); 6] = [
        (207, "e15-glyph-0x28", 9.0),
        (208, "e15-glyph-0x28", 13.0),
        (209, "e15-glyph-0x28", 20.0),
        (210, "e15-glyph-pop", 13.0),
        (211, "e15-prep-0x28", 9.0),
        (212, "e15-prep-0x28", 20.0),
    ];
    rows.iter()
        .map(|&(n, file, size)| {
            let font = FontDef::tt(fixture(&format!("{file}.ttf")));
            let page = line(font, "nooo", size, 10.3, 20.0);
            case(format!("§19-{n}"), &page, &[72], Expect::Match)
        })
        .collect()
}

/// e17: vertical writing (221–229). A page of 100 × 170 pt.
fn e17() -> Vec<Case> {
    let mut v = Vec::new();
    let abh = codes(&[36, 37, 43]);
    let rows: [(u32, &str, &str, &str); 7] = [
        (221, "", "20", "1 0 0 1 40.3 150.6"),
        (222, "/W [36 [600 700]]", "20", "1 0 0 1 40.3 150.6"),
        (223, "/DW2 [800 -1200]", "20", "1 0 0 1 40.3 150.6"),
        (224, "/W2 [37 37 -900 300 700]", "20", "1 0 0 1 40.3 150.6"),
        (
            225,
            "/W2 [36 [-800 250 650 -700 100 500]]",
            "20",
            "1 0 0 1 40.3 150.6",
        ),
        (226, "", "20", "0.866025 0.5 -0.5 0.866025 40.3 150.6"),
        (227, "", "13.3", "1 0 0 1 40.37 150.21"),
    ];
    for (n, keys, size, tm) in rows {
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", keys)],
            format!("BT /F0 {size} Tf {tm} Tm {abh} Tj ET"),
        );
        v.push(case(format!("§19-{n}"), &page, &[72, 300], Expect::Match));
    }
    // 228, 229: random sizes, positions and rotations.
    let ahbo = codes(&[36, 43, 37, 82]);
    let mut rng = Lcg(228);
    for k in 0..24 {
        let size = rng.grid(6.0, 30.0);
        let (x, y) = (rng.grid(10.0, 80.0), rng.grid(100.0, 160.0));
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", "/DW2 [873 -1013]")],
            format!("BT /F0 {size} Tf 1 0 0 1 {x} {y} Tm {ahbo} Tj ET"),
        );
        v.push(case(
            format!("§19-228-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    let mut rng = Lcg(229);
    for k in 0..16 {
        let size = rng.grid(6.0, 30.0);
        let (s, c) = (rng.unit() * std::f64::consts::TAU).sin_cos();
        let (x, y) = (rng.grid(30.0, 70.0), rng.grid(90.0, 140.0));
        let tm = format!(
            "{} {} {} {} {x} {y}",
            fmt(round6(c)),
            fmt(round6(s)),
            fmt(round6(-s)),
            fmt(round6(c))
        );
        let page = Page::new(
            100.0,
            170.0,
            vec![cid2("Identity-V", "/DW2 [873 -1013]")],
            format!("BT /F0 {size} Tf {tm} Tm {ahbo} Tj ET"),
        );
        v.push(case(
            format!("§19-229-{k}"),
            &page,
            &[72, 300],
            Expect::Match,
        ));
    }
    v
}

/// e18: `TJ` and chains of `Tj` (230–231): 10 random strings each.
fn e18() -> Vec<Case> {
    let mut v = Vec::new();
    let mut rng = Lcg(230);
    for k in 0..10 {
        let size = rng.grid(5.0, 13.0);
        let tz = if rng.below(2) == 0 { "87.5" } else { "100" };
        let tc = rng.decimal(-0.21, 0.37);
        let mut items = Vec::new();
        for part in ["Ha", "mb", "ur", "ge", "fo", "ns"] {
            items.push(pdf_string(part.as_bytes()));
            items.push(format!("{}", rng.below(801) as i64 - 400));
        }
        let page = Page::new(
            150.0,
            40.0,
            vec![ls_font()],
            format!(
                "BT /F0 {size} Tf {tz} Tz {tc} Tc 10.3 15 Td [{}] TJ ET",
                items.join(" ")
            ),
        );
        v.push(case(
            format!("§19-230-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    let mut rng = Lcg(231);
    for k in 0..10 {
        let size = rng.grid(5.0, 13.0);
        let tz = if rng.below(2) == 0 { "87.5" } else { "100" };
        let tc = rng.decimal(-0.21, 0.37);
        let shows: Vec<String> = ["Ha", "mb", "ur", "ge", "fo", "ns"]
            .iter()
            .map(|p| tj(p))
            .collect();
        let page = Page::new(
            150.0,
            40.0,
            vec![ls_font()],
            format!(
                "BT /F0 {size} Tf {tz} Tz {tc} Tc 10.3 15 Td {} ET",
                shows.join(" ")
            ),
        );
        v.push(case(
            format!("§19-231-{k}"),
            &page,
            &[72, 300, 600],
            Expect::Match,
        ));
    }
    v
}

// ---------- families ----------

fn families() -> Vec<Case> {
    crate::families::all()
}

/// Substitution of non-embedded simple fonts outside the map (brief S1-41, R6, A4): the map file by
/// flags, the alias `Helv`, the subset prefix by flags, width fitting with narrow `/Widths` (the
/// Liberation Sans widths × f), without `/Widths`; a fitting width sum of 0 means no fitting (diff
/// review of landing 1, M1); `Symbol` is the S1-74 Type 1 substitution (the reference with the
/// symbolic fonts in the recipe; gs does not apply the encoding name: an equivalent file with a
/// `/BaseEncoding` dictionary), `ABCDEF+ZapfDingbats` by flags (brief S1-74, R5).
fn s141_substitute() -> Vec<Case> {
    let FontDef::Simple { keys, .. } = ls_font() else {
        unreachable!()
    };
    // The Liberation Sans widths × f, rounded to an integer (`/Encoding` as in `ls_font`).
    let scaled = |f: f64| -> String {
        let (head, tail) = keys.split_once("/Widths [").unwrap();
        let (list, rest) = tail.split_once(']').unwrap();
        let list: Vec<String> = list
            .split_whitespace()
            .map(|w| format!("{}", (w.parse::<f64>().unwrap() * f).round()))
            .collect();
        format!("{head}/Widths [{}]{rest}", list.join(" "))
    };
    // Fitting widths with the sum 0 (diff review of landing 1, M1): codes 97…122 have 500, code 96
    // (it is not in the show) has −13 000, the others are Liberation Sans. The widths are multiples
    // of 1/8 of the size: the sum 0 is exact in fractions of the size too (`measurements.md`, 'Diff
    // review of landing 1').
    let zero_sum = || -> String {
        let (head, tail) = keys.split_once("/Widths [").unwrap();
        let (list, rest) = tail.split_once(']').unwrap();
        let first: usize = head
            .split_once("/FirstChar ")
            .and_then(|(_, r)| r.split_whitespace().next())
            .unwrap()
            .parse()
            .unwrap();
        let list: Vec<&str> = list
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| match i + first {
                96 => "-13000",
                97..=122 => "500",
                _ => w,
            })
            .collect();
        format!("{head}/Widths [{}]{rest}", list.join(" "))
    };
    let font =
        |subtype: &'static str, base: &str, keys: String, flags: Option<u32>| FontDef::Simple {
            subtype,
            base: base.into(),
            keys,
            flags,
            program: None,
        };
    let show = |font: FontDef| {
        Page::new(
            220.0,
            40.0,
            vec![font],
            format!("BT /F0 20 Tf 10.3 15 Td {} ET", tj("Hamburgefonstiv quiz")),
        )
    };
    let rows: Vec<(&str, FontDef, Expect)> = vec![
        (
            "fit-sans",
            font("Type1", "FooBar", scaled(0.873), Some(32)),
            Expect::Match,
        ),
        (
            "fit-serif-bold",
            font("Type1", "Myriad-Bold", scaled(0.8), Some(0x40022)),
            Expect::Match,
        ),
        (
            "fit-nofd",
            font("TrueType", "FooBar", scaled(0.9), None),
            Expect::Match,
        ),
        (
            "fit-zero-sum",
            font("Type1", "FooBar", zero_sum(), Some(32)),
            Expect::Match,
        ),
        (
            "wide-bold-italic",
            font("Type1", "FooBar", scaled(1.1), Some(0x40060)),
            Expect::Match,
        ),
        (
            "no-widths-mono",
            font(
                "TrueType",
                "FooBar",
                "/Encoding /WinAnsiEncoding".into(),
                Some(33),
            ),
            Expect::Match,
        ),
        (
            "prefix-flags",
            font("Type1", "ABCDEF+Helvetica-Bold", scaled(1.0), Some(32)),
            Expect::Match,
        ),
        (
            "helv-alias",
            font("Type1", "Helv", scaled(0.8), Some(0x40022)),
            Expect::Match,
        ),
        (
            "symbolic-flag",
            font("TrueType", "Wingdings-Regular", scaled(1.0), Some(4)),
            Expect::Match,
        ),
        (
            "symbol",
            font("Type1", "Symbol", scaled(1.0), None),
            Expect::Match,
        ),
        (
            "zapf-prefix",
            font("Type1", "ABCDEF+ZapfDingbats", scaled(1.0), Some(4)),
            Expect::Match,
        ),
    ];
    // Symbol (brief S1-74, step 6): gs does not apply `/Encoding /WinAnsiEncoding` for a Type 1
    // substitution (`measurements.md` S1-74, §1.1), and a dictionary with `/BaseEncoding` it does
    // apply.
    let base = scaled(1.0).replace(
        "/Encoding /WinAnsiEncoding",
        "/Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding >>",
    );
    let symbol = show(font("Type1", "Symbol", base, None));
    // The gs reading (S1-74, A3 (b)): the same page without `/Encoding`.
    let no_encoding = scaled(1.0).replace("/Encoding /WinAnsiEncoding", "");
    let reading = show(font("Type1", "Symbol", no_encoding, None));
    rows.into_iter()
        .map(|(name, font, expect)| {
            let c = case(
                format!("S1-41-{name}"),
                &show(font),
                &[72, 300, 600],
                expect,
            )
            .unembedded();
            match name {
                "symbol" => c
                    .symbolic()
                    .standard(&symbol, T1_BUILTIN)
                    .gs_reading(&reading),
                _ => c,
            }
        })
        .collect()
}

// ---------- S1-41, landing 2: CMap (A2, A3) ----------

/// The CMap of a case: the name `/X` or a stream (the dictionary keys beyond the mandatory ones,
/// the body; `{5}` in the keys is the second stream `base`, the base of `/UseCMap`).
enum CMapSrc {
    Name(&'static str),
    Stream {
        dict: &'static str,
        body: String,
        base: Option<String>,
    },
}

/// The body of a CMap stream around the entries.
fn cmap_body(records: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> def \
         /CMapName /PdfeTest def /CMapType 1 def\n{records}\nendcmap CMapName currentdict \
         /CMap defineresource pop end end"
    )
}

/// A Type0 with the CMap `src`; the descendant is a Liberation Sans CIDFontType2 with the ROS
/// `ros`, `CIDToGIDMap`: CID c → GID 3 + c mod 2600 (any CID up to 65 535 has a glyph); the
/// descendant keys `keys` (`/W`, `/DW`, `/W2`, `/DW2`).
fn cmap_font(src: CMapSrc, ros: Ros, keys: &str) -> FontDef {
    let mut map = Vec::with_capacity(2 * 65_536);
    for cid in 0..65_536u32 {
        map.extend_from_slice(&((3 + cid % 2600) as u16).to_be_bytes());
    }
    let (encoding, cmap, base) = match src {
        CMapSrc::Name(name) => (format!("/{name}"), b"null".to_vec(), b"null".to_vec()),
        CMapSrc::Stream { dict, body, base } => (
            "{0} 0 R".to_string(),
            stream(
                &format!(
                    "/Type /CMap /CMapName /PdfeTest /CIDSystemInfo << /Registry (Adobe) \
                     /Ordering (Identity) /Supplement 0 >> {dict}"
                ),
                body.as_bytes(),
            ),
            base.map_or(b"null".to_vec(), |b| {
                stream(
                    "/Type /CMap /CMapName /PdfeBase /CIDSystemInfo << /Registry (Adobe) \
                     /Ordering (Identity) /Supplement 0 >>",
                    b.as_bytes(),
                )
            }),
        ),
    };
    let (reg, ord, sup) = ros;
    FontDef::Raw {
        body: format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /PdfeTest /Encoding {encoding} \
             /DescendantFonts [{{3}} 0 R] >>"
        ),
        extra: vec![
            cmap,
            stream("", &ls()),
            b"<< /Type /FontDescriptor /FontName /PdfeTest /Flags 4 \
              /FontBBox [-200 -300 1200 1000] /ItalicAngle 0 /Ascent 900 /Descent -200 \
              /CapHeight 700 /StemV 80 /FontFile2 {1} 0 R >>"
                .to_vec(),
            format!(
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /PdfeTest /CIDSystemInfo << \
                 /Registry ({reg}) /Ordering ({ord}) /Supplement {sup} >> \
                 /FontDescriptor {{2}} 0 R /CIDToGIDMap {{4}} 0 R {keys} >>"
            )
            .into_bytes(),
            stream("", &map),
            base,
        ],
    }
}

/// The registry, ordering and supplement of the `/CIDSystemInfo` of the descendant.
type Ros = (&'static str, &'static str, u32);
/// A case: the name, the CMap, the ROS of the descendant, the keys of the descendant, the codes of
/// the string (hex separated by spaces).
type CMapRow = (&'static str, CMapSrc, Ros, &'static str, &'static str);

const IDENTITY: (&str, &str, u32) = ("Adobe", "Identity", 0);
const JAPAN1: (&str, &str, u32) = ("Adobe", "Japan1", 6);
const GB1: (&str, &str, u32) = ("Adobe", "GB1", 5);
/// The text of `pdf.by_standard` for a wrong CMap code is the clause of the standard.
pub const CMAP_CODE: &str = "ISO 32000-1 §9.7.6.2–9.7.6.3";

fn hexs(codes: &str) -> String {
    format!("<{}>", codes.replace(' ', ""))
}

/// A2, A3 of the S1-41 brief: splitting of the string, streams, `usecmap`, `Tw`, WMode, widths by
/// CID are byte for byte as gs (the measurements 2.1); wrong codes are by the standard, the gs
/// reference is the same CID text in `Identity-H`.
fn cmaps() -> Vec<Case> {
    let mixed = "2 begincodespacerange <00> <7F> <8040> <9FFC> endcodespacerange \
                 3 begincidrange <00> <7F> 1 <8040> <80FC> 200 <8140> <81FC> 400 endcidrange";
    let byte = "1 begincodespacerange <00> <FF> endcodespacerange ";
    let stream_of = |records: &str| CMapSrc::Stream {
        dict: "",
        body: cmap_body(records),
        base: None,
    };
    let horizontal = |font: FontDef, body: String| {
        Page::new(
            100.0,
            40.0,
            vec![font],
            format!("BT /F0 12 Tf 2.3 15 Td {body} ET"),
        )
    };
    let vertical = |font: FontDef, body: String| {
        Page::new(
            40.0,
            100.0,
            vec![font],
            format!("BT /F0 12 Tf 14.3 90 Td {body} ET"),
        )
    };
    let mut v = Vec::new();
    let push = |v: &mut Vec<Case>, name: &str, page: Page, expect: Expect| {
        v.push(case(format!("S1-41-cmap-{name}"), &page, &[72], expect));
    };
    let rows: Vec<CMapRow> = vec![
        ("mixed", stream_of(mixed), IDENTITY, "", "41 8041 42 8150"),
        (
            "partial-a",
            stream_of(
                "2 begincodespacerange <8140> <81FE> <A1A1A1> <A1FEFE> endcodespacerange \
                 2 begincidrange <8140> <81FE> 100 <A1A1A1> <A1A1FE> 1000 endcidrange",
            ),
            IDENTITY,
            "",
            "FFFF 8141",
        ),
        (
            "partial-b",
            stream_of(
                "2 begincodespacerange <8140> <817E> <8180A1> <81FEFE> endcodespacerange \
                 2 begincidrange <8140> <817E> 100 <8180A1> <8180FE> 2000 endcidrange",
            ),
            IDENTITY,
            "",
            "818041 8141 8142",
        ),
        ("tail", stream_of(mixed), IDENTITY, "", "41 42 80"),
        (
            "notdef",
            stream_of(&format!(
                "{byte}1 beginnotdefrange <00> <1F> 5 endnotdefrange \
                 1 beginnotdefchar <7F> 9 endnotdefchar 1 begincidrange <20> <7E> 10 endcidrange"
            )),
            IDENTITY,
            "",
            // The measurement 2.1 `05 41 80` (80 is a right code without an entry, gs = the
            // standard, without `pdf.by_standard`) and `notdefchar` 7F.
            "05 41 7F 80",
        ),
        (
            "overlap",
            stream_of(&format!(
                "{byte}2 begincidrange <20> <7E> 10 <41> <45> 500 endcidrange \
                 1 begincidchar <46> 900 endcidchar"
            )),
            IDENTITY,
            "",
            "41 42 46 47",
        ),
        (
            "rect",
            stream_of(
                "1 begincodespacerange <8140> <82FE> endcodespacerange \
                 1 begincidrange <8140> <8250> 1000 endcidrange",
            ),
            IDENTITY,
            "",
            "8145 8245 8150 8250",
        ),
        (
            "lohi",
            stream_of(&format!(
                "{byte}3 begincidrange <50> <40> 100 <20> <7E> 10 <20> <007E> 300 endcidrange"
            )),
            IDENTITY,
            "",
            "45 50",
        ),
        (
            "five",
            stream_of(
                "2 begincodespacerange <00> <7F> <8000000000> <80FFFFFFFF> endcodespacerange \
                 2 begincidrange <00> <7F> 1 <8000000041> <8000000045> 300 endcidrange",
            ),
            IDENTITY,
            "",
            "41 8000000041 42",
        ),
        (
            "usecmap",
            stream_of("/90ms-RKSJ-H usecmap 1 begincidrange <8140> <8140> 300 endcidrange"),
            JAPAN1,
            "",
            "41 824F 8140",
        ),
        // The base `Identity-H` (ISO 32000-1, tables 118, 120; diff review of landing 2, Zh1): gs
        // takes it and overrides it with a stream entry.
        (
            "use-identity",
            stream_of("/Identity-H usecmap 1 begincidchar <0025> 40 endcidchar"),
            IDENTITY,
            "",
            "0024 0025 0026",
        ),
        (
            "usekey",
            CMapSrc::Stream {
                dict: "/UseCMap /90ms-RKSJ-H",
                body: cmap_body("1 begincidrange <8140> <8140> 300 endcidrange"),
                base: None,
            },
            JAPAN1,
            "",
            "41 824F 8140",
        ),
        (
            "usekey-stream",
            CMapSrc::Stream {
                dict: "/UseCMap {5} 0 R",
                body: cmap_body("1 begincidchar <42> 777 endcidchar"),
                base: Some(cmap_body(mixed)),
            },
            IDENTITY,
            "",
            "41 42 8041",
        ),
        (
            "rksj",
            CMapSrc::Name("90ms-RKSJ-H"),
            JAPAN1,
            "",
            "41 824F A1 8140 5C",
        ),
        (
            "gbk2k",
            CMapSrc::Name("GBK2K-H"),
            GB1,
            "",
            "41 8140 81308436 82369435",
        ),
        (
            "w-unijis",
            CMapSrc::Name("UniJIS-UCS2-H"),
            JAPAN1,
            "/W [34 [600] 35 35 300 34 34 900] /DW 700",
            "0041 0042 0043",
        ),
        (
            "w-rksj",
            CMapSrc::Name("90ms-RKSJ-H"),
            JAPAN1,
            "/W [264 [400 500]] /DW 800",
            "41 42 8140",
        ),
        (
            "wmode-dict",
            CMapSrc::Stream {
                dict: "/WMode 1",
                body: cmap_body(&format!("{byte}1 begincidrange <00> <FF> 1 endcidrange")),
                base: None,
            },
            IDENTITY,
            "",
            "41 42 43",
        ),
        (
            "usecmap-v",
            stream_of("/90ms-RKSJ-V usecmap"),
            JAPAN1,
            "",
            "8141 8142 41",
        ),
    ];
    for (name, src, ros, keys, codes) in rows {
        let font = cmap_font(src, ros, keys);
        push(
            &mut v,
            name,
            horizontal(font, format!("{} Tj", hexs(codes))),
            Expect::Match,
        );
    }
    // `Tw` applies to the single-byte code 32 (90ms-RKSJ-H: 1 and 2 bytes).
    let font = cmap_font(CMapSrc::Name("90ms-RKSJ-H"), JAPAN1, "");
    push(
        &mut v,
        "tw",
        horizontal(font, format!("9 Tw {} Tj", hexs("41 20 42 8140"))),
        Expect::Match,
    );
    // Vertical: `/WMode 1` of the body, `-V` with `/W2`, `/DW2` and without.
    let verticals: Vec<CMapRow> = vec![
        (
            "wmode-body",
            stream_of(&format!(
                "{byte}/WMode 1 def 1 begincidrange <00> <FF> 1 endcidrange"
            )),
            IDENTITY,
            "",
            "41 42 43",
        ),
        (
            "v",
            CMapSrc::Name("UniJIS-UCS2-V"),
            JAPAN1,
            "",
            "0041 3001 3002 0042",
        ),
        (
            "v-w2",
            CMapSrc::Name("UniJIS-UCS2-V"),
            JAPAN1,
            "/W [34 [600]] /W2 [34 [-700 300 800] 7887 7888 -1100 400 900] /DW2 [850 -950]",
            "0041 3001 3002 0042",
        ),
        (
            "rksj-v",
            CMapSrc::Name("90ms-RKSJ-V"),
            JAPAN1,
            "/DW 900",
            "8141 41 8142",
        ),
        // The control: the same CIDs as `v`, through `Identity-V`.
        (
            "v-identity",
            CMapSrc::Name("Identity-V"),
            JAPAN1,
            "",
            "0022 1ECF 1ED0 0023",
        ),
    ];
    for (name, src, ros, keys, codes) in verticals {
        let font = cmap_font(src, ros, keys);
        push(
            &mut v,
            name,
            vertical(font, format!("{} Tj", hexs(codes))),
            Expect::Match,
        );
        // At 150 ppi the vertical with the default `/DW2` differs from gs on edge pixels ('with a
        // tolerance'), and so does `Identity-V` of the same CIDs: before S1-41 this path was not
        // compared at 150 ppi (the queue row of 2026-12-02); here it is 72, 300, 600.
        if let Some(last) = v.last_mut() {
            last.ppis.retain(|&ppi| ppi != 150);
        }
    }
    // An unknown CMap and a broken stream give a font refusal (R5): gs substitutes the font. The
    // census sees the refusal before the pass (diff review of landing 2, M3); since S1-263 P5-6 the
    // show is left out with its `font` record: `unknown` where gs draws, `broken` as gs.
    let unknown = cmap_font(CMapSrc::Name("UniAKR-UTF16-H"), IDENTITY, "");
    push(
        &mut v,
        "unknown",
        horizontal(unknown, "<0041> Tj".into()),
        Expect::LeftOut,
    );
    let broken = cmap_font(
        CMapSrc::Stream {
            dict: "",
            body: format!("begincmap {byte}1 begincidrange <00> <7F> 1"),
            base: None,
        },
        IDENTITY,
        "",
    );
    push(
        &mut v,
        "broken",
        horizontal(broken, "<4142> Tj".into()),
        Expect::Match,
    );
    // Wrong and unmapped codes are by the standard; the gs reference is the CID by the standard in
    // `Identity-H` (the same descendant, `/DW` gives the same positions).
    let standard: Vec<(&str, String, &str, &[u16])> = vec![
        (
            "std-tie",
            "2 begincodespacerange <8140> <817E> <81A0A1> <81FEFE> endcodespacerange \
             2 begincidrange <8140> <817E> 100 <81A0A1> <81A0FE> 2000 endcidrange"
                .into(),
            "8130 8141",
            &[0, 101],
        ),
        (
            "std-unmapped",
            "3 begincodespacerange <00> <7F> <81308130> <8139FE39> <8140> <81FE> \
             endcodespacerange 1 begincidrange <00> <7F> 1 endcidrange"
                .into(),
            "81308130 41",
            &[0, 66],
        ),
        (
            "std-space",
            "2 begincodespacerange <00> <7F> <8040> <81A0> endcodespacerange \
             1 begincidrange <00> <7F> 1 endcidrange 1 begincidchar <80B0> 500 endcidchar"
                .into(),
            "80B0 41",
            &[0, 66],
        ),
    ];
    for (name, records, string, cids) in standard {
        let font = cmap_font(stream_of(&records), IDENTITY, "");
        let page = horizontal(font, format!("{} Tj", hexs(string)));
        let same = horizontal(
            cmap_font(CMapSrc::Name("Identity-H"), IDENTITY, ""),
            format!("{} Tj", codes(cids)),
        );
        v.push(
            case(format!("S1-41-cmap-{name}"), &page, &[72], Expect::Match)
                .standard(&same, CMAP_CODE),
        );
    }
    v
}
