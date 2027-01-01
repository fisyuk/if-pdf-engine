//
//
//
//

use ifpdf_model::BoxKind;

use crate::common::{GREY, Lcg, Pdf, component_for, fmt, stream};

/// The expectation of a case.
#[derive(Clone, Debug)]
pub enum Expect {
    /// 'Matched' with gs, `missing() == []`.
    Match,
    /// The refusal `NotReady`, the list holds the label of the task.
    ///
    #[allow(dead_code)]
    NotReady(&'static str),
    /// A relation (R4): the same planes as the input cut beforehand by the test.
    Relation(Vec<u8>),
    /// A known difference from gs without an equivalent input: a render without refusal, the
    /// stroke is counted in `Spent::stroke_gs_differs`.
    ///
    Standard,
}

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub ppis: Vec<u32>,
    pub page_box: BoxKind,
    pub expect: Expect,
    /// The cases of one group give the same planes (for gs and for us): the BBox of a form, `re W
    /// n`, `m l l l h W n`; `/Matrix` and `cm`.
    pub group: Option<String>,
    /// The resolutions of [`GS_MODE`] with the page of its replacement.
    pub gs_mode: Vec<(u32, Option<Vec<u8>>)>,
}

/// A case that is 'matched' in the gs mode alone: by default the engine paints what ISO 32000-2
/// 10.7.4 and 10.7.5 ask and gs does not. Its name, resolution and, where there is one, the
/// replacement in the page or in the content that gives a page on which gs draws the picture of the
/// standard, a case of its own ([`by_gs_mode`] names it).
type GsMode = (&'static str, u32, Option<(&'static str, &'static str)>);

const GS_MODE: &[GsMode] = &[
    // The row that the page covers by half at its top: a page that covers more of it.
    ("A02", 72, Some(("100.5", "100.6"))),
    ("A04", 600, Some(("65.94", "65.99"))),
    ("A05", 150, Some(("60.24", "60.36"))),
    ("A06", 300, Some(("60.36", "60.48"))),
    ("Г-half-72", 72, Some(("100.5", "101"))),
    ("Г-half-150", 150, Some(("60.24", "60.48"))),
    ("Г-userunit-2.5", 300, Some(("0 0 40 30", "0 0 40 30.048"))),
    // A part without an area on a whole pixel: the same part inside its pixels.
    ("D03", 72, Some(("10 50.5 m", "10.5 50.5 m"))),
    ("D07", 72, Some(("10 50 m 20 50 l", "10 49.5 m 20 49.5 l"))),
    ("D09", 72, Some(("10 10 m 10 50 l", "10.5 10 m 10.5 50 l"))),
    ("D12", 72, Some(("10 10 0 20 re", "10.5 10 0 20 re"))),
    // After `h` the line is a subpath of its own (8.5.2.1).
    ("D14", 72, Some(("h 10 30 l", "h 10.5 10 m 10.5 30 l"))),
    (
        "E23",
        72,
        Some(("30 30 m 30 30 30 30 30 30 c", "30.5 29.5 m")),
    ),
    (
        "E23",
        300,
        Some(("30 30 m 30 30 30 30 30 30 c", "30.1 30 m")),
    ),
    ("G11", 72, Some(("10 10 m 10 60 l", "10.5 10 m 10.5 60 l"))),
    // A line or a dot of an adjusted stroke: as thick as its width asks.
    ("S-Б53", 300, None),
    ("S-Б54", 600, None),
    ("S-Б76", 72, None),
    ("S-Е12", 72, None),
    ("S-Е13", 72, None),
];

/// The rows of [`GS_MODE`] whose picture is that of gs all the same: the rule is taken and counted,
/// and moves no pixel.
const GS_MODE_SAME: &[(&str, u32)] = &[("S-Б76", 72)];

/// Whether the case is in [`GS_MODE_SAME`] at the resolution.
pub fn gs_mode_same(name: &str, ppi: u32) -> bool {
    GS_MODE_SAME.contains(&(name, ppi))
}

/// Whether the case is in [`GS_MODE`] at the resolution.
pub fn gs_mode(name: &str, ppi: u32) -> bool {
    GS_MODE.iter().any(|(n, d, _)| (*n, *d) == (name, ppi))
}

/// `case` of the page `pdf` with its rows of [`GS_MODE`], and the cases of their replacements.
fn by_gs_mode(mut case: Case, pdf: &Pdf) -> Vec<Case> {
    let mut cases = Vec::new();
    for (_, ppi, change) in GS_MODE.iter().filter(|(n, ..)| *n == case.name) {
        let other = change.map(|(from, to)| {
            let mut other = pdf.clone();
            let content = String::from_utf8(pdf.content.clone()).expect("content");
            other.content = content.replace(from, to).into_bytes();
            other.page = pdf.page.replace(from, to);
            assert_ne!(other.bytes(), pdf.bytes(), "{}: no '{from}'", case.name);
            let mut equal = self::case(
                format!("{}-равн-{ppi}", case.name),
                &other,
                vec![*ppi],
                Expect::Match,
            );
            equal.page_box = case.page_box;
            cases.push(equal);
            other.bytes()
        });
        case.gs_mode.push((*ppi, other));
    }
    cases.insert(0, case);
    cases
}

/// Four resolutions only for pages of at most 100 × 100 pt.
const PPIS: [u32; 4] = [72, 150, 300, 600];

fn ppis(own: u32, small: bool) -> Vec<u32> {
    let mut list = vec![own];
    if small {
        list.extend(PPIS);
    }
    list.sort_unstable();
    list.dedup();
    list
}

fn case(name: impl Into<String>, pdf: &Pdf, ppis: Vec<u32>, expect: Expect) -> Case {
    Case {
        name: name.into(),
        pdf: pdf.bytes(),
        ppis,
        page_box: BoxKind::Media,
        expect,
        group: None,
        gs_mode: Vec::new(),
    }
}

/// All cases in order: §9.3, stroke, G, K, Z, O, Ch.
pub fn all() -> Vec<Case> {
    let mut cases = research21();
    cases.extend(research22());
    cases.extend(geometry());
    cases.extend(quantization());
    cases.extend(fills(FILL_SEED, "З"));
    cases.extend(clips());
    cases.extend(probe_cases());
    cases
}

//

const CASES21: &str = include_str!("cases21.tsv");
const CASES22: &str = include_str!("cases22.tsv");

/// The own resolution of a case of the table §9.3 (`cases21.tsv`, column «ppi»).
pub fn own21(name: &str) -> Option<u32> {
    CASES21
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|cols| cols.first() == Some(&name))
        .and_then(|cols| cols.get(2)?.parse().ok())
}

/// A case of the table §9.3 drawn far out and cut by the test frame (C01, C02, C03, C05,
/// their `-far` relations): whether it crosses the 2²³ px limit depends on the resolution.
pub fn far21(name: &str) -> bool {
    clipped21(name.trim_end_matches("-far")).is_some()
}

/// The page keys and resources from the column 'keys' of the table §9.3.
fn keys21(extra: &str, pdf: &mut Pdf) {
    if let Some(fl) = extra.strip_prefix("/FL ") {
        pdf.resources = format!("/ExtGState << /G0 << /FL {fl} >> >>");
    } else if !extra.is_empty() {
        pdf.page.push(' ');
        pdf.page.push_str(extra);
    }
}

/// The largest |coordinate| of the path of the content, pt.
fn max_coordinate(content: &str) -> f64 {
    content
        .split_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .fold(0.0, |m, v| m.max(v.abs()))
}

/// The same path cut by the test to the box ±10⁶ pt (R4, A2): C01, C02, C03, C05.
fn clipped21(name: &str) -> Option<&'static str> {
    Some(match name {
        "C01" => "0 0 m 1000000 0 l 1000000 10 l 0 10 l h f",
        "C02" | "C03" => "0 0 m 1000000 500000 l 1000000 1000000 l 0 1000000 l h f",
        "C05" => "0 0 m -1000000 0 l -1000000 10 l 50 10 l 50 0 l h f",
        _ => return None,
    })
}

fn research21() -> Vec<Case> {
    let mut cases = Vec::new();
    for line in CASES21.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, media, ppi, extra, content, _] = cols[..] else {
            panic!("row of cases21: {line}")
        };
        let own: u32 = ppi.parse().unwrap();
        let mut pdf = Pdf::new(media, &format!("0 0 0 1 k {content}"));
        keys21(extra, &mut pdf);
        let side: Vec<f64> = media.split(' ').map(|v| v.parse().unwrap()).collect();
        let small = (side[2] - side[0]).abs() <= 100.0 && (side[3] - side[1]).abs() <= 100.0;
        let list = ppis(own, small);
        match name {
            "D13" => cases.push(case(name, &pdf, vec![own], Expect::Match)),
            // C04 (`1e20`) is read as a number under the gs reading and drawn: gs 10.08 draws
            // it at its own resolution as the engine does (`tiffsep` over=0).
            //
            "C04" => cases.push(case(name, &pdf, vec![own], Expect::Match)),
            //
            //
            "H26" => cases.push(case(name, &pdf, vec![own], Expect::Match)),
            _ => {
                if let Some(short) = clipped21(name) {
                    // Where the coordinate is beyond 2²³ px at this resolution: by a relation.
                    let far = max_coordinate(content);
                    let (beyond, inside): (Vec<u32>, Vec<u32>) = list
                        .iter()
                        .partition(|&&d| far * f64::from(d) / 72.0 >= 8_388_608.0);
                    if !inside.is_empty() {
                        cases.push(case(name, &pdf, inside, Expect::Match));
                    }
                    if !beyond.is_empty() {
                        let mut other = pdf.clone();
                        other.content = format!("0 0 0 1 k {short}").into_bytes();
                        cases.push(case(
                            format!("{name}-far"),
                            &pdf,
                            beyond,
                            Expect::Relation(other.bytes()),
                        ));
                    }
                } else {
                    cases.extend(by_gs_mode(case(name, &pdf, list, Expect::Match), &pdf));
                }
            }
        }
    }
    cases
}

/// Without cases with the expectation `NotReady` and with a coordinate beyond 2²³ px at their own
/// resolution.
///
pub fn table21() -> Vec<(String, Vec<u8>, u32, String)> {
    let mut rows = Vec::new();
    for line in CASES21.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, media, ppi, extra, content, outcome] = cols[..] else {
            panic!("row of cases21: {line}")
        };
        let ppi: u32 = ppi.parse().unwrap();
        if matches!(name, "C04" | "D13" | "H26")
            || (clipped21(name).is_some()
                && max_coordinate(content) * f64::from(ppi) / 72.0 >= 8_388_608.0)
        {
            continue;
        }
        let mut pdf = Pdf::new(media, &format!("0 0 0 1 k {content}"));
        keys21(extra, &mut pdf);
        rows.push((name.to_string(), pdf.bytes(), ppi, outcome.to_string()));
    }
    rows
}

/// The §15 cases with a gs complaint about line operators.
pub const REPAIRS22: [&str; 6] = ["В14", "В15", "Г23", "Ж15", "Ж16", "Ж17"];

/// The §15 cases with a thin non-zero stroke at their own resolution: by ISO 32000-1 §10.6.4 every
/// touched pixel, in gs a thin path. Here is the count `stroke_gs_differs`; the drawing is
/// compared with gs on the contour of the pieces by a fill in `tests/stroke.rs` (`S-<name>` at 72
/// and 300 ppi) and in `ifpdf-raster` `tests/stroke_table.rs` (at their own resolution).
///
const THIN22: [&str; 18] = [
    "А18", "А19", "А21", "А22", "А24", "А25", "А27", "А28", "А30", "А36", "З8", "И3", "И5", "И6",
    "И11", "Г25", "Г26", "И16",
];

/// The case is compared by a relation with its own equivalent input, and that one with gs
/// (`S-<name>-ravn`).
///
///
///
/// The √2 band of the bevel limit is as in gs: G9 and G10 are 'matched' with gs directly.
///
const STANDARD22: [(&str, Option<(&str, &str)>); 7] = [
    // §8.4.3.6: a dash finer than the gs threshold gives strokes; the input is the strokes as
    // subpaths.
    (
        "Ж23",
        Some((
            "[0.48828125 0.48828125] 0 d 1.55859375 10 m 4.244140625 10 l",
            "1.55859375 10 m 2.046875 10 l 2.53515625 10 m 3.0234375 10 l 3.51171875 10 m 4 \
             10 l",
        )),
    ),
    (
        "Ж25",
        Some((
            "[0.30078125 0.30078125] 0 d 2.49609375 10 m 4.150390625 10 l",
            "2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l 3.69921875 10 m 4 \
             10 l",
        )),
    ),
    (
        "Ж27",
        Some((
            "[0.24609375 0.24609375] 0 d 2.76953125 10 m 4.123046875 10 l",
            "2.76953125 10 m 3.015625 10 l 3.26171875 10 m 3.5078125 10 l 3.75390625 10 m 4 \
             10 l",
        )),
    ),
    (
        "Ж29",
        Some((
            "[0.30078125 0.30078125] 0 d 2.49609375 10 m 4.150390625 10 l",
            "2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l 3.69921875 10 m 4 \
             10 l",
        )),
    ),
    // §8.4.3.6: the array in order; in gs after a gap a[0] at a vertex it is a[0] instead of
    // a[1]. The input is the same array twice.
    ("Ж41", Some(("[2 1 3] 0 d", "[2 1 3 2 1 3] 0 d"))),
    // §8.4.3.6: a dash finer than the gs threshold at 300 ppi gives strokes, the pixels are the
    // same as for the gs solid line (`ifpdf-raster` `stroke_table.rs` is 'matched' with gs): here
    // the count.
    ("Ж31", None),
    // A fine dash on a rotation: the subpaths of the strokes do not lie exactly on the `fixed`
    // grid.
    ("Ж49", None),
];

//
//
fn research22() -> Vec<Case> {
    let mut cases = Vec::new();
    for line in CASES22.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, media, ppi, gstate, content] = cols[..] else {
            panic!("row of cases22: {line}")
        };
        let mut pdf = Pdf::new(media, content);
        if !gstate.is_empty() {
            pdf.resources = format!("/ExtGState << /G0 << {gstate} >> >>");
        }
        // A gs complaint (`J`, `j` outside the gs codes or fractional, `d` with a negative element
        // or of zeros: 'error executing PDF token', G): 'gs-repair' without the 'draft' (decision of
        // 2026-11-27); in the 'draft' they are compared by `tests/stroke.rs`.
        let standard = STANDARD22.iter().find(|(n, _)| *n == name);
        let ppi: u32 = ppi.parse().unwrap();
        // The initial `/SA` is `false` (ISO 32000-1, table 52); gs below 150 ppi turns the
        // adjustment on itself: a case without `/SA` is compared by a relation with the same
        // stream after an explicit `/SA false`, and that one with gs (`S-<name>-SA`).
        //
        if !REPAIRS22.contains(&name) && !gstate.contains("/SA") && ppi < 150 {
            assert!(standard.is_none(), "{name}");
            let mut sa = pdf.clone();
            sa.resources = if gstate.is_empty() {
                "/ExtGState << /PDFE_SA0 << /SA false >> >>".to_string()
            } else {
                format!("/ExtGState << /PDFE_SA0 << /SA false >> /G0 << {gstate} >> >>")
            };
            sa.content = format!("/PDFE_SA0 gs {content}").into_bytes();
            let sa_expect = if THIN22.contains(&name) {
                Expect::Standard
            } else {
                Expect::Match
            };
            cases.push(case(format!("S-{name}-SA"), &sa, vec![ppi], sa_expect));
            cases.push(case(
                format!("S-{name}"),
                &pdf,
                vec![ppi],
                Expect::Relation(sa.bytes()),
            ));
            continue;
        }
        let expect = if REPAIRS22.contains(&name) {
            Expect::Match
        } else if let Some((_, change)) = standard {
            match change {
                Some((from, to)) => {
                    assert!(content.contains(from), "{name}: no '{from}'");
                    let mut other = pdf.clone();
                    other.content = content.replace(from, to).into_bytes();
                    cases.push(case(
                        format!("S-{name}-равн"),
                        &other,
                        vec![ppi],
                        Expect::Match,
                    ));
                    Expect::Relation(other.bytes())
                }
                None => Expect::Standard,
            }
        } else if THIN22.contains(&name) {
            Expect::Standard
        } else {
            Expect::Match
        };
        let case = case(format!("S-{name}"), &pdf, vec![ppi], expect);
        cases.extend(by_gs_mode(case, &pdf));
    }
    cases
}

// ---------- G: geometry ----------

/// Position marks: asymmetric flags on a grid from −60 to 460 pt every 40 pt and a triangle at the
/// origin.
fn markers() -> String {
    let mut s = String::from("0 0 0 1 k ");
    for i in 0..14 {
        for j in 0..14 {
            let (x, y) = (-60 + 40 * i, -60 + 40 * j);
            s.push_str(&format!("{x} {y} 12 6 re f {x} {y} 4 14 re f "));
        }
    }
    s.push_str("1 0 1 0 k 2 3 m 33 5 l 7 21 l h f");
    s
}

const BOXES: [BoxKind; 5] = [
    BoxKind::Media,
    BoxKind::Crop,
    BoxKind::Trim,
    BoxKind::Bleed,
    BoxKind::Art,
];

fn box_name(b: BoxKind) -> &'static str {
    match b {
        BoxKind::Media => "media",
        BoxKind::Crop => "crop",
        BoxKind::Trim => "trim",
        BoxKind::Bleed => "bleed",
        BoxKind::Art => "art",
    }
}

fn geometry() -> Vec<Case> {
    // Page size by boxes': MediaBox [0 0 200 100] unless said otherwise; page keys, `/Pages`
    // keys, the boxes of the recipe.
    let facts: [(&str, &str, &str, &str, &[BoxKind]); 14] = [
        (
            "bleed_beyond_crop",
            "0 0 200 100",
            "/CropBox [20 20 180 80] /BleedBox [10 10 190 90]",
            "",
            &BOXES,
        ),
        (
            "crop_inherited",
            "0 0 200 100",
            "",
            "/CropBox [10 10 190 90]",
            &BOXES,
        ),
        (
            "trim_beyond_media_crop",
            "0 0 200 100",
            "/CropBox [20 20 180 80] /TrimBox [-10 10 210 90]",
            "",
            &BOXES,
        ),
        (
            "crop_zero",
            "0 0 200 100",
            "/CropBox [10 10 10 90]",
            "",
            &BOXES,
        ),
        (
            "crop_disjoint",
            "0 0 200 100",
            "/CropBox [300 300 400 400]",
            "",
            &BOXES,
        ),
        (
            "trim_disjoint",
            "0 0 200 100",
            "/TrimBox [300 300 400 400]",
            "",
            &BOXES,
        ),
        ("userunit_2", "0 0 200 100", "/UserUnit 2", "", &BOXES),
        (
            "crop_norm_x_out",
            "0 0 200 100",
            "/CropBox [50 10 250 90]",
            "",
            &[BoxKind::Crop],
        ),
        (
            "crop_inv_x_out",
            "0 0 200 100",
            "/CropBox [250 10 50 90]",
            "",
            &[BoxKind::Crop],
        ),
        (
            "crop_norm_partial",
            "0 0 200 100",
            "/CropBox [50 -50 250 150]",
            "",
            &[BoxKind::Crop],
        ),
        (
            "crop_inv_partial",
            "0 0 200 100",
            "/CropBox [250 -50 50 150]",
            "",
            &[BoxKind::Crop],
        ),
        (
            "crop_inv_inside",
            "0 0 200 100",
            "/CropBox [150 10 50 90]",
            "",
            &[BoxKind::Crop],
        ),
        (
            "trim_inv_x_out",
            "0 0 200 100",
            "/TrimBox [250 10 50 90]",
            "",
            &[BoxKind::Trim],
        ),
        (
            "media_inv_crop",
            "200 100 0 0",
            "/CropBox [10 10 110 60]",
            "",
            &[BoxKind::Crop],
        ),
    ];
    let own = [72, 150, 300];
    let mut cases = Vec::new();
    let mut k = 0;
    // An inverted box that reaches beyond the MediaBox: gs takes its corners in the order of the
    // file, the standard in any order (ISO 32000-2 7.9.5), so the case is a relation to the same
    // page with the corners in order.
    let ordered = |name: &str| match name {
        "crop_inv_x_out" => Some("/CropBox [50 10 250 90]"),
        "crop_inv_partial" => Some("/CropBox [50 -50 250 150]"),
        "trim_inv_x_out" => Some("/TrimBox [50 10 250 90]"),
        _ => None,
    };
    for (name, media, page, pages, boxes) in facts {
        for &b in boxes {
            let mut pdf = Pdf::new(media, &markers());
            if !page.is_empty() {
                pdf.page.push(' ');
                pdf.page.push_str(page);
            }
            pdf.pages = pages.to_string();
            let expect = ordered(name).map_or(Expect::Match, |entry| {
                let mut other = Pdf::new(media, &markers());
                other.page.push(' ');
                other.page.push_str(entry);
                Expect::Relation(other.bytes())
            });
            let mut c = case(
                format!("Г-{name}-{}", box_name(b)),
                &pdf,
                vec![own[k % 3]],
                expect,
            );
            c.page_box = b;
            cases.push(c);
            k += 1;
        }
    }
    // Small pages at four resolutions.
    let small: [(&str, &str, &str, BoxKind); 18] = [
        ("rotate-0", "0 0 100 60", "/Rotate 0", BoxKind::Media),
        ("rotate-90", "0 0 100 60", "/Rotate 90", BoxKind::Media),
        ("rotate-180", "0 0 100 60", "/Rotate 180", BoxKind::Media),
        ("rotate-270", "0 0 100 60", "/Rotate 270", BoxKind::Media),
        ("rotate--90", "0 0 100 60", "/Rotate -90", BoxKind::Media),
        ("rotate-450", "0 0 100 60", "/Rotate 450", BoxKind::Media),
        (
            "rotate-90-crop",
            "0 0 100 60",
            "/Rotate 90 /CropBox [10.3 5.7 89.6 50.2]",
            BoxKind::Media,
        ),
        (
            "rotate-270-usecrop",
            "0 0 100 60",
            "/Rotate 270 /CropBox [10 5 90 55]",
            BoxKind::Crop,
        ),
        ("userunit-2.5", "0 0 40 30", "/UserUnit 2.5", BoxKind::Media),
        (
            "userunit-2-crop",
            "0 0 40 30",
            "/UserUnit 2 /CropBox [5 5 35 25]",
            BoxKind::Media,
        ),
        (
            "userunit-2.5-crop-origin",
            "10 20 50 50",
            "/UserUnit 2.5 /CropBox [12 22 40 47]",
            BoxKind::Media,
        ),
        (
            "userunit-2-crop-rotate",
            "10 20 50 50",
            "/UserUnit 2 /Rotate 90 /CropBox [15 25 45 45]",
            BoxKind::Media,
        ),
        ("fraction", "0 0 100.3 50.7", "", BoxKind::Media),
        ("half-72", "0 0 100 100.5", "", BoxKind::Media),
        ("half-600", "0 0 50 65.94", "", BoxKind::Media),
        ("half-150", "0 0 50 60.24", "", BoxKind::Media),
        ("origin", "30 40 130 120", "", BoxKind::Media),
        (
            "reversed",
            "130 120 30 40",
            "/CropBox [40 50 120 110]",
            BoxKind::Media,
        ),
    ];
    for (name, media, page, b) in small {
        let mut pdf = Pdf::new(media, &markers());
        if !page.is_empty() {
            pdf.page.push(' ');
            pdf.page.push_str(page);
        }
        let mut c = case(format!("Г-{name}"), &pdf, ppis(72, true), Expect::Match);
        c.page_box = b;
        cases.extend(by_gs_mode(c, &pdf));
    }
    let a4 = Pdf::new("0 0 841.89 595.28", &markers());
    cases.push(case("Г-a4-fraction", &a4, vec![150], Expect::Match));
    cases
}

// ---------- K: quantisation ----------

/// A ramp: 65 536 cells of 1 × 1 pt of a 256 × 256 pt page, cell u is `prefix(u) x y 1 1 re f`.
fn ramp(prefix: impl Fn(&str) -> String, head: &str) -> String {
    let mut s = String::with_capacity(65536 * 40);
    s.push_str(head);
    for u in 0..65536u32 {
        let c = component_for(u);
        s.push_str(&prefix(&c));
        s.push_str(&format!(" {} {} 1 1 re f\n", u % 256, u / 256));
    }
    s
}

const INTENTS: [&str; 4] = [
    "Perceptual",
    "RelativeColorimetric",
    "Saturation",
    "AbsoluteColorimetric",
];

fn intent_states() -> String {
    let mut s = String::from("/ExtGState << ");
    for name in INTENTS {
        s.push_str(&format!("/{name} << /RI /{name} >> "));
    }
    s.push_str("/RP << /RI /Perceptual >> /RA << /RI /AbsoluteColorimetric >> >>");
    s
}

fn quantization() -> Vec<Case> {
    let mut cases = Vec::new();
    let page = "0 0 256 256";
    let ramps: Vec<(String, String)> = {
        let mut list = vec![
            ("gray-g".to_string(), ramp(|c| format!("{c} g"), "")),
            (
                "gray-cs".to_string(),
                ramp(|c| format!("{c} sc"), "/DeviceGray cs\n"),
            ),
            (
                "cmyk".to_string(),
                ramp(|c| format!("{c} {c} {c} {c} k"), ""),
            ),
        ];
        for name in INTENTS {
            list.push((
                format!("gray-ri-{name}"),
                ramp(|c| format!("{c} g"), &format!("/{name} ri\n")),
            ));
            list.push((
                format!("gray-RI-{name}"),
                ramp(|c| format!("{c} g"), &format!("/{name} gs\n")),
            ));
        }
        list
    };
    for (name, content) in ramps {
        let mut pdf = Pdf::new(page, &content);
        pdf.resources = intent_states();
        cases.push(case(format!("К-{name}"), &pdf, vec![72], Expect::Match));
    }
    // A cell of 10 × 10 pt.
    let g: [(&str, &str); 14] = [
        ("G08", "/Perceptual ri 0 g"),
        ("G09", "/Perceptual ri 0.003921569 g"),
        ("G10", "0.0625 g"),
        ("G11", "/Perceptual ri 0.0625 g"),
        ("G12", "0.5625 g"),
        ("G13", "/Perceptual ri 0.5625 g"),
        ("G14", "/Saturation ri 0.5 g"),
        ("G15", "/AbsoluteColorimetric ri 0.5625 g"),
        ("G16", "/RP gs 0.5625 g"),
        ("G17", "/RA gs 0.0625 g"),
        ("G18", "/Bogus ri 0.0625 g"),
        ("G19", "/Perceptual ri /RelativeColorimetric ri 0.0625 g"),
        ("G24", "/Perceptual ri 1 g"),
        ("G25", "/Perceptual ri 0 0 0 0.5 k"),
    ];
    for (name, ops) in g {
        let mut pdf = Pdf::new("0 0 10 10", &format!("{ops} 0 0 10 10 re f"));
        pdf.resources = intent_states();
        cases.push(case(
            format!("К-{name}"),
            &pdf,
            ppis(72, true),
            Expect::Match,
        ));
    }
    //
    //
    //
    //
    //
    //
    let lookup: String = (0..=255u8).map(|i| format!("{i:02x}")).collect();
    let spaces = format!(
        "/ColorSpace << /XG [/Separation /N /DeviceGray 5 0 R] \
         /IG [/Indexed /DeviceGray 255 <{lookup}>] /ISG [/ICCBased 6 0 R] \
         /IBR [/ICCBased 7 0 R] >>"
    );
    let objects = vec![
        stream("/FunctionType 4 /Domain [0 1] /Range [0 1]", b"{ }"),
        stream("/N 1", GREY),
        stream("/N 1 /Alternate /DeviceGray", b"\0\0\0\0"),
    ];
    let r5: [(&str, &str); 4] = [
        ("G20", "/Perceptual ri /XG cs 0.25 scn"),
        ("G21", "/XG cs 0.25 scn"),
        ("G22", "/Perceptual ri /IG cs 128 sc"),
        ("G23", "/Perceptual ri /ISG cs 0.5625 sc"),
    ];
    for (name, ops) in r5 {
        let mut pdf = Pdf::new("0 0 10 10", &format!("{ops} 0 0 10 10 re f"));
        pdf.resources = spaces.clone();
        pdf.objects = objects.clone();
        cases.push(case(format!("К-{name}"), &pdf, vec![72], Expect::Match));
    }
    let mut pdf = Pdf::new(
        "0 0 10 10",
        "/Perceptual ri /IBR cs 0.5625 sc 0 0 10 10 re f",
    );
    pdf.resources = spaces.clone();
    pdf.objects = objects.clone();
    cases.push(case("К-icc-broken", &pdf, vec![72], Expect::Match));
    // Values outside [0, 1] and long fractions (§5.1).
    let range = "-0.5 g 0 0 5 5 re f 1.5 g 5 0 5 5 re f \
                 -0.25 1.25 0.5 -1 k 0 5 5 5 re f 2 0 -3 0.999 k 5 5 5 5 re f";
    let pdf = Pdf::new("0 0 10 10", range);
    cases.push(case("К-range", &pdf, ppis(72, true), Expect::Match));
    let long = "0.070588235 g 0 0 5 5 re f 0.261699855 g 5 0 5 5 re f \
                0.0705882352941 0.123456789012 0.5000000001 0.99999999 k 0 5 5 5 re f \
                0.261715114 0.257824063 0.257839322 0.0039215 k 5 5 5 5 re f";
    let pdf = Pdf::new("0 0 10 10", long);
    cases.push(case("К-long", &pdf, ppis(72, true), Expect::Match));
    // A repeat of the author's measurement: bands of 1 × 4 pt, a row of `g` and a row of `0 0 0 (1
    // − g) k`, g = i/2000.
    let mut strips = String::new();
    for i in 0..=2000 {
        let g = fmt(f64::from(i) / 2000.0);
        let k = fmt(1.0 - f64::from(i) / 2000.0);
        strips.push_str(&format!(
            "{g} g {i} 4 1 4 re f 0 0 0 {k} k {i} 0 1 4 re f\n"
        ));
    }
    let pdf = Pdf::new("0 0 2001 8", &strips);
    cases.push(case("К-strips", &pdf, vec![72], Expect::Match));
    //
    let mut pdf = Pdf::new("0 0 10 10", "/S1 cs 1 scn 0 0 10 10 re f");
    pdf.resources = "/ColorSpace << /S1 [/Separation /Spot1 /DeviceCMYK \
                     << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >>"
        .into();
    cases.push(case("К-separation", &pdf, vec![72], Expect::Match));
    cases
}

// ---------- Z: fill ----------

/// The seed of the family Z; one more seed, is `PDFE_RENDER_SEED`.
pub const FILL_SEED: u64 = 14;
/// The seed of the family O.
pub const CLIP_SEED: u64 = 15;

/// A polygon of `n` vertices in [lo, hi) pt: on a 1/256 grid or with 2–3 decimal places.
fn polygon(rng: &mut Lcg, n: usize, lo: f64, hi: f64, grid: bool) -> String {
    let mut s = String::new();
    for i in 0..n {
        let (x, y) = if grid {
            (rng.grid(lo, hi), rng.grid(lo, hi))
        } else {
            (rng.decimal(lo, hi), rng.decimal(lo, hi))
        };
        s.push_str(&format!("{x} {y} {} ", if i == 0 { "m" } else { "l" }));
    }
    s.push_str("h ");
    s
}

/// A star {n/2}: self-intersections.
fn star(rng: &mut Lcg, points: usize) -> String {
    let (cx, cy) = (15.0 + 30.0 * rng.unit(), 15.0 + 30.0 * rng.unit());
    let r = 8.0 + 20.0 * rng.unit();
    let turn = rng.unit();
    let mut s = String::new();
    for i in 0..points {
        let k = (i * 2) % points;
        let a = std::f64::consts::TAU * (turn + k as f64 / points as f64);
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        s.push_str(&format!(
            "{} {} {} ",
            fmt((x * 1000.0).round() / 1000.0),
            fmt((y * 1000.0).round() / 1000.0),
            if i == 0 { "m" } else { "l" }
        ));
    }
    s.push_str("h ");
    s
}

/// A circle of radius r of four curves.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = r * 0.5523;
    let p = |x: f64, y: f64| {
        format!(
            "{} {}",
            fmt((x * 100.0).round() / 100.0),
            fmt((y * 100.0).round() / 100.0)
        )
    };
    format!(
        "{} m {} {} {} c {} {} {} c {} {} {} c {} {} {} c h ",
        p(cx + r, cy),
        p(cx + r, cy + k),
        p(cx + k, cy + r),
        p(cx, cy + r),
        p(cx - k, cy + r),
        p(cx - r, cy + k),
        p(cx - r, cy),
        p(cx - r, cy - k),
        p(cx - k, cy - r),
        p(cx, cy - r),
        p(cx + k, cy - r),
        p(cx + r, cy - k),
        p(cx + r, cy),
    )
}

const C: &str = "1000000000 0 0 1000000000 0 0 cm ";

/// Family Z: 50 cases on a 60 × 60 pt page at four resolutions.
pub fn fills(seed: u64, family: &str) -> Vec<Case> {
    let mut rng = Lcg(seed);
    let mut items: Vec<(String, String, String)> = Vec::new();
    let rule = |rng: &mut Lcg| if rng.below(2) == 0 { "f" } else { "f*" };
    for i in 0..10 {
        let n = 3 + rng.below(5) as usize;
        let body = polygon(&mut rng, n, -10.0, 70.0, true);
        let r = rule(&mut rng);
        items.push((format!("grid-{i}"), String::new(), format!("{body}{r}")));
    }
    for i in 0..10 {
        let n = 3 + rng.below(5) as usize;
        let body = polygon(&mut rng, n, -10.0, 70.0, false);
        let r = rule(&mut rng);
        items.push((format!("dec-{i}"), String::new(), format!("{body}{r}")));
    }
    for i in 0..4 {
        let points = [5, 7, 5, 7][i];
        let body = star(&mut rng, points);
        let r = if i % 2 == 0 { "f" } else { "f*" };
        items.push((format!("star-{i}"), String::new(), format!("{body}{r}")));
    }
    for i in 0..3 {
        let outer = format!("{} {} 40 40 re ", rng.grid(2.0, 15.0), rng.grid(2.0, 15.0));
        let inner = polygon(&mut rng, 4, 20.0, 40.0, true);
        let r = ["f", "f*", "f"][i];
        items.push((
            format!("hole-{i}"),
            String::new(),
            format!("{outer}{inner}{r}"),
        ));
    }
    for i in 0..3 {
        let width = [0.05, 0.4, 0.9][i];
        let (x0, y0) = (5.0 + 10.0 * rng.unit(), 5.0 + 10.0 * rng.unit());
        let (x1, y1) = (40.0 + 15.0 * rng.unit(), 30.0 + 25.0 * rng.unit());
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len = (dx * dx + dy * dy).sqrt();
        let (nx, ny) = (-dy / len * width, dx / len * width);
        let q = |v: f64| fmt((v * 10000.0).round() / 10000.0);
        let body = format!(
            "{} {} m {} {} l {} {} l {} {} l h f",
            q(x0),
            q(y0),
            q(x1),
            q(y1),
            q(x1 + nx),
            q(y1 + ny),
            q(x0 + nx),
            q(y0 + ny)
        );
        items.push((format!("slit-{i}"), String::new(), body));
    }
    let zero = [
        format!("{} 20 m 40.5 20 l 25.25 20 l h f", rng.grid(5.0, 10.0)),
        format!("10.5 {} 30 0 re f", rng.grid(10.0, 50.0)),
        format!("{} 10 0 30 re f", rng.grid(10.0, 50.0)),
    ];
    for (i, body) in zero.into_iter().enumerate() {
        items.push((format!("zero-{i}"), String::new(), body));
    }
    // Curves at the thresholds of k (§3.2): height 1.33203125 and 5.33203125 ± 1/256; `i` and
    // `/FL`.
    let heights = ["31.33203125", "31.3359375", "35.33203125", "35.3359375"];
    for (i, h) in heights.iter().enumerate() {
        let x = rng.grid(2.0, 8.0);
        items.push((
            format!("k-{i}"),
            String::new(),
            format!("{x} 30 m 20 {h} 35 {h} 55 30 c h f"),
        ));
    }
    let flat = [
        "0.2 i", "0.5 i", "2 i", "100 i", "/F02 gs", "/F5 gs", "/F100 gs",
    ];
    for (i, f) in flat.iter().enumerate() {
        let r = 10.0 + 18.0 * rng.unit();
        items.push((
            format!("flat-{i}"),
            String::new(),
            format!("{f} {}f", circle(30.0, 30.0, r)),
        ));
    }
    for n in [50, 51] {
        let mut body = String::new();
        for k in 0..n {
            let (cx, cy) = (3.0 + 6.0 * (k % 9) as f64, 3.0 + 6.0 * (k / 9) as f64);
            body.push_str(&circle(cx + rng.unit(), cy + rng.unit(), 2.0 + rng.unit()));
        }
        items.push((format!("subpaths-{n}"), String::new(), format!("{body}f")));
    }
    for i in 0..3 {
        let a = std::f64::consts::TAU * rng.unit();
        let (c, s) = (a.cos(), a.sin());
        let q = |v: f64| fmt((v * 1000.0).round() / 1000.0);
        let w = if i == 2 { "-25.5" } else { "25.5" };
        items.push((
            format!("re-{i}"),
            String::new(),
            format!(
                "{} {} {} {} 30 30 cm -10 -5 {w} 12.25 re f",
                q(c),
                q(s),
                q(-s),
                q(c)
            ),
        ));
    }
    for i in 0..2 {
        let mut body = String::new();
        for k in 0..4 {
            let v = 5.0 + 50.0 * rng.unit();
            let w = 5.0 + 50.0 * rng.unit();
            body.push_str(&format!(
                "{:.9} {:.10} {} ",
                v,
                w,
                if k == 0 { "m" } else { "l" }
            ));
        }
        items.push((format!("long-{i}"), String::new(), format!("{body}h f")));
    }
    // A huge CTM: points beyond ±2²³ px: gs clamps there, we have exact geometry (R4). A relation
    // with the path cut beforehand by the test to the box ±10⁵ pt. A fix after the first
    // comparison.
    //
    let huge = [
        (
            format!("{C}{C}{C}{C}0 0 m 1 0 l 1 1 l h f"),
            "0 0 m 100000 0 l 100000 100000 l h f",
        ),
        (
            format!("{C}{C}{C}{C}-1 -1 m 1 -1 l 0 1 l h f"),
            "-100000 -100000 200000 200000 re f",
        ),
        (format!("{C}{C}{C}{C}-1 -1 m 1 1 l 1 -1 l h f"), ""),
        (format!("{C}{C}{C}{C}{C}-1 -1 m 1 1 l -1 1 l h f"), ""),
    ];
    for (i, (body, clipped)) in huge.into_iter().enumerate() {
        items.push((format!("huge-{i}"), clipped.to_string(), body));
    }
    let states = "/ExtGState << /F02 << /FL 0.2 >> /F5 << /FL 5 >> /F100 << /FL 100 >> >>";
    items
        .into_iter()
        .map(|(name, clipped, body)| {
            let mut pdf = Pdf::new("0 0 60 60", &format!("0 0 0 1 k {body}"));
            pdf.resources = states.into();
            let expect = if clipped.is_empty() {
                Expect::Match
            } else {
                let mut other = pdf.clone();
                other.content = format!("0 0 0 1 k {clipped}").into_bytes();
                Expect::Relation(other.bytes())
            };
            case(format!("{family}-{name}"), &pdf, ppis(72, true), expect)
        })
        .collect()
}

// ---------- Ch: reading numbers and matrix concatenation ----------

/// The seed of the page search of the family Ch.
const PROBE_SEED: u64 = 0x5114_5eac;

/// The search pages: k mod 3 = 0 is `re` without rotation, 1 is `re` under rotation, 2 is two `cm`
/// and a triangle; 40 shapes each, numbers with 3–7 digits.
fn probes(count: usize) -> Vec<String> {
    let q = |rng: &mut Lcg, lo: f64, hi: f64, digits: usize| {
        format!("{:.*}", digits, lo + (hi - lo) * rng.unit())
    };
    let mut rng = Lcg(PROBE_SEED);
    let mut pages = Vec::with_capacity(count);
    for k in 0..count {
        let mut s = String::from("0 0 0 1 k ");
        for _ in 0..40 {
            let digits = 3 + rng.below(5) as usize;
            match k % 3 {
                0 => s.push_str(&format!(
                    "{} {} {} {} re f ",
                    q(&mut rng, 1.0, 40.0, digits),
                    q(&mut rng, 1.0, 40.0, digits),
                    q(&mut rng, 1.0, 20.0, digits),
                    q(&mut rng, 1.0, 20.0, digits)
                )),
                1 => {
                    let a = std::f64::consts::TAU * rng.unit();
                    s.push_str(&format!(
                        "q {:.4} {:.4} {:.4} {:.4} {} {} cm {} {} {} {} re f Q ",
                        a.cos(),
                        a.sin(),
                        -a.sin(),
                        a.cos(),
                        q(&mut rng, 10.0, 50.0, digits),
                        q(&mut rng, 10.0, 50.0, digits),
                        q(&mut rng, -5.0, 5.0, digits),
                        q(&mut rng, -5.0, 5.0, digits),
                        q(&mut rng, 1.0, 10.0, digits),
                        q(&mut rng, 1.0, 10.0, digits)
                    ));
                }
                _ => {
                    let a = std::f64::consts::TAU * rng.unit();
                    let b = std::f64::consts::TAU * rng.unit();
                    s.push_str(&format!(
                        "q {:.5} {:.5} {:.5} {:.5} {} {} cm {:.5} {:.5} {:.5} {:.5} {} {} cm \
                         0 0 m {} {} l {} {} l h f Q ",
                        a.cos() * 1.3,
                        a.sin(),
                        -a.sin(),
                        a.cos() * 0.7,
                        q(&mut rng, 10.0, 50.0, digits),
                        q(&mut rng, 10.0, 50.0, digits),
                        b.cos(),
                        b.sin() * 1.1,
                        -b.sin(),
                        b.cos(),
                        q(&mut rng, -3.0, 3.0, digits),
                        q(&mut rng, -3.0, 3.0, digits),
                        q(&mut rng, 1.0, 8.0, digits),
                        q(&mut rng, -2.0, 2.0, digits),
                        q(&mut rng, -2.0, 2.0, digits),
                        q(&mut rng, 1.0, 8.0, digits)
                    ));
                }
            }
        }
        pages.push(s);
    }
    pages
}

/// Family Ch was added after the first comparison: the rollbacks of A2 '`re` by accumulation → four
/// independent points' and 'concatenation §1.4 → `f32` at each multiplication' were not caught by
/// the families G, K, Z, O. The pages are from the 3 000 search pages [`probes`] on which the
/// rollback changes the planes of the own render at 72, 150 or 300 ppi; the reference is gs.
///
fn probe_cases() -> Vec<Case> {
    // Page numbers: `re` is 385, 538, 925, 1786, 2827, 2845; concatenation is 38, 82, 107, 301,
    // 569, 2585, 2845.
    const PAGES: [usize; 12] = [38, 82, 107, 301, 385, 538, 569, 925, 1786, 2585, 2827, 2845];
    let pages = probes(3000);
    PAGES
        .iter()
        .map(|&k| {
            let pdf = Pdf::new("0 0 60 60", &pages[k]);
            case(format!("Ч-{k}"), &pdf, ppis(72, true), Expect::Match)
        })
        .collect()
}

// ---------- O: clip ----------

fn clips() -> Vec<Case> {
    let mut rng = Lcg(CLIP_SEED);
    let mut cases = Vec::new();
    let page = "0 0 60 60";
    let full = "0 0 60 60 re f";
    let push = |cases: &mut Vec<Case>, name: String, pdf: Pdf, group: Option<String>| {
        let mut c = case(format!("О-{name}"), &pdf, ppis(72, true), Expect::Match);
        c.group = group;
        cases.push(c);
    };
    for i in 0..3 {
        let a = format!(
            "{} {} {} {} re W n",
            rng.grid(0.0, 20.0),
            rng.grid(0.0, 20.0),
            rng.grid(20.0, 45.0),
            rng.grid(20.0, 45.0)
        );
        let b = format!(
            "{} {} {} {} re W n",
            rng.decimal(10.0, 30.0),
            rng.decimal(10.0, 30.0),
            rng.decimal(10.0, 40.0),
            rng.decimal(10.0, 40.0)
        );
        push(
            &mut cases,
            format!("nested-{i}"),
            Pdf::new(page, &format!("0 0 0 1 k {a} {b} {full}")),
            None,
        );
    }
    for i in 0..2 {
        let r = 12.0 + 15.0 * rng.unit();
        let w = if i == 0 { "W" } else { "W*" };
        let fill = polygon(&mut rng, 5, -5.0, 65.0, true);
        push(
            &mut cases,
            format!("curve-{i}"),
            Pdf::new(
                page,
                &format!("0 0 0 1 k {}{w} n {fill}f", circle(30.0, 30.0, r)),
            ),
            None,
        );
    }
    for (i, w) in ["W", "W*"].iter().enumerate() {
        let s = star(&mut rng, 5);
        push(
            &mut cases,
            format!("star-{i}"),
            Pdf::new(page, &format!("0 0 0 1 k {s}{w} n {full}")),
            None,
        );
    }
    for i in 0..6 {
        let mut body = String::from("0 0 0 1 k ");
        for _ in 0..1 + rng.below(2) {
            let n = 3 + rng.below(4) as usize;
            let w = if rng.below(2) == 0 { "W" } else { "W*" };
            body.push_str(&polygon(&mut rng, n, -5.0, 65.0, i % 2 == 0));
            body.push_str(&format!("{w} n "));
        }
        let n = 3 + rng.below(4) as usize;
        body.push_str(&polygon(&mut rng, n, -5.0, 65.0, true));
        body.push_str(if rng.below(2) == 0 { "f" } else { "f*" });
        push(&mut cases, format!("poly-{i}"), Pdf::new(page, &body), None);
    }
    // The BBox of a form against `re W n` and `m l l l h W n`. The numbers are thousandths: the
    // width and height of `re` are exact differences in the file notation.
    //
    for g in 0..3 {
        let mut milli = |lo: u64, hi: u64| lo * 1000 + rng.below((hi - lo) * 1000);
        let (x0, y0, x1, y1) = (milli(2, 20), milli(2, 20), milli(30, 58), milli(30, 58));
        let d = |v: u64| fmt(v as f64 / 1000.0);
        let (sx0, sy0, sx1, sy1) = (d(x0), d(y0), d(x1), d(y1));
        let group = Some(format!("bbox-{g}"));
        let mut form = Pdf::new(page, "0 0 0 1 k /F Do");
        form.resources = "/XObject << /F 5 0 R >>".into();
        form.objects = vec![stream(
            &format!("/Type /XObject /Subtype /Form /BBox [{sx0} {sy0} {sx1} {sy1}]"),
            full.as_bytes(),
        )];
        push(&mut cases, format!("bbox-{g}-form"), form, group.clone());
        push(
            &mut cases,
            format!("bbox-{g}-re"),
            Pdf::new(
                page,
                &format!(
                    "0 0 0 1 k {sx0} {sy0} {} {} re W n {full}",
                    d(x1 - x0),
                    d(y1 - y0)
                ),
            ),
            group.clone(),
        );
        push(
            &mut cases,
            format!("bbox-{g}-path"),
            Pdf::new(
                page,
                &format!(
                    "0 0 0 1 k {sx0} {sy0} m {sx1} {sy0} l {sx1} {sy1} l {sx0} {sy1} l h W n {full}"
                ),
            ),
            group,
        );
    }
    // The `/Matrix` of a form against `cm`.
    for g in 0..2 {
        let a = std::f64::consts::TAU * rng.unit();
        let q = |v: f64| fmt((v * 1000.0).round() / 1000.0);
        let m = format!(
            "{} {} {} {} {} {}",
            q(a.cos()),
            q(a.sin()),
            q(-a.sin()),
            q(a.cos()),
            rng.decimal(20.0, 40.0),
            rng.decimal(20.0, 40.0)
        );
        let bbox = format!(
            "{} {} {} {}",
            rng.decimal(-20.0, -5.0),
            rng.decimal(-20.0, -5.0),
            rng.decimal(5.0, 20.0),
            rng.decimal(5.0, 20.0)
        );
        let b: Vec<&str> = bbox.split(' ').collect();
        let group = Some(format!("matrix-{g}"));
        let mut form = Pdf::new(page, "0 0 0 1 k /F Do");
        form.resources = "/XObject << /F 5 0 R >>".into();
        form.objects = vec![stream(
            &format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Matrix [{m}]"),
            b"-30 -30 60 60 re f",
        )];
        push(&mut cases, format!("matrix-{g}-form"), form, group.clone());
        push(
            &mut cases,
            format!("matrix-{g}-cm"),
            Pdf::new(
                page,
                &format!(
                    "0 0 0 1 k q {m} cm {} {} m {} {} l {} {} l {} {} l h W n -30 -30 60 60 re f Q",
                    b[0], b[1], b[2], b[1], b[2], b[3], b[0], b[3]
                ),
            ),
            group,
        );
    }
    let off = [
        "70 70 20 20 re W n 0 0 60 60 re f",
        "-30 10 20 20 re W n 0 0 60 60 re f",
        "10 20 30 0 re W n 0 0 60 60 re f",
        "20.5 10 0 30 re W n 0 0 60 60 re f",
    ];
    for (i, body) in off.iter().enumerate() {
        push(
            &mut cases,
            format!("off-{i}"),
            Pdf::new(page, &format!("0 0 0 1 k {body}")),
            None,
        );
    }
    cases
}
