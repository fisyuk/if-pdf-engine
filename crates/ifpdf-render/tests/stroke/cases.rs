//
//
//
//
//
//

use crate::common::{Lcg, Pdf, fmt, gs_number};

/// A case: the input, the resolutions, the 'draft'.
#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub pdf: Vec<u8>,
    pub ppis: Vec<u32>,
    /// A render by the 'draft': the page has something not ready that gs does not draw (text in
    /// mode 3, an image outside the page) or a gs complaint about a line operator (G).
    pub draft: bool,
    /// A known difference from gs ([`STANDARD`]).
    pub standard: Option<Standard>,
}

/// A known difference from gs.
///
#[derive(Clone, Debug)]
pub struct Standard {
    pub reason: &'static str,
    /// The input on which gs draws what the standard demands on the original.
    pub gs_input: Equivalent,
    /// The reference is that of the gs mode (ISO 32000-2 10.7.5: a line of an adjusted stroke as
    /// thick as it is wide, a line within a pixel of it more in gs): by default the case and its
    /// gs input give one picture, another than gs.
    pub gs_mode: bool,
    /// The resolutions where the rule fires; `None` is all the resolutions of the case.
    pub ppis: Option<&'static [u32]>,
}

/// The equivalent gs input of a known difference.
#[derive(Clone, Debug)]
pub enum Equivalent {
    /// The own file of the same size (below 150 ppi `stroke.rs` adds `/SA false` to it).
    Bytes(Vec<u8>),
    /// The contour of the pieces of the own stroke by a fill at 72 ppi (`stroke.rs`, `contour`): a
    /// case only of strokes of one colourant K, without a clip and the tolerance `i`.
    Contour,
    /// None: the comparison is only by the count `Spent::stroke_gs_differs`.
    None,
}

/// The synthetic cases where the engine follows the standard and gs does otherwise: the name, the
/// equivalent gs input ([`Change`]), the resolutions (`None` is all), the reason. The other cases
/// have `stroke_gs_differs` = 0 on the input with an explicit `/SA false` (`stroke.rs`).
const SAME: &str = "ISO 32000-1 §8.4.3.6: a dash pattern finer than the gs threshold gives dashes; the pixels are the same as for the solid gs";

/// The equivalent gs input in [`STANDARD`].
#[derive(Clone, Copy)]
enum Change {
    /// A replacement in the stream; an empty one is the case itself (the rule fired, the pixels are
    /// the same).
    Replace(&'static str, &'static str),
    /// [`Equivalent::Contour`].
    Contour,
    /// [`Equivalent::None`].
    None,
    /// The case itself, in the gs mode ([`Standard::gs_mode`]).
    GsMode,
}

//
const WIDTH: &str = "ISO 32000-2 10.7.5: with /SA true a line along an axis is the whole number of pixels nearest to its width, a dot is no less than a pixel; gs draws it up to a pixel thicker, or not at all";

/// A thin non-zero stroke.
const THIN: &str = "ISO 32000-1 §10.6.4: non-zero width — every touched pixel; gs has a thin path; gs input — a contour of pieces by fill";

/// A thin non-zero stroke with adjustment is the thin path, as in gs (ISO 32000-1 §10.6.5), the
/// √2 band is as in gs: S-B53, S-B54 (`/SA true`), L-os-72-S1, L-styki-0, S-G9, S-G10 are
/// 'matched' with gs directly.
const STANDARD: [(&str, Change, Option<&[u32]>, &str); 42] = [
    ("S-Ж31", Change::Contour, None, SAME),
    ("П-порог-72", Change::Contour, None, SAME),
    ("П-порог-300", Change::Replace("", ""), None, SAME),
    (
        "S-Ж32",
        Change::None,
        None,
        "ISO 32000-1 §8.4.3.6: a dash of 0.121 px at 72 ppi gives dashes, gs gives a solid line; the subpaths of the dashes do not fall exactly on the fixed grid",
    ),
    (
        "П-вершина-0",
        Change::Replace("[2 1 3] 0 d", "[2 1 3 2 1 3] 0 d"),
        None,
        "ISO 32000-1 §8.4.3.6: the array in order; gs after a gap at a vertex has a[0] instead of a[1]; the input is the same array twice",
    ),
    ("S-А21", Change::Contour, Some(&[72]), THIN),
    ("S-А22", Change::Contour, Some(&[72]), THIN),
    ("S-А23", Change::Contour, Some(&[72]), THIN),
    ("S-А24", Change::Contour, Some(&[72]), THIN),
    ("S-А25", Change::Contour, Some(&[72]), THIN),
    ("S-А26", Change::Contour, Some(&[72]), THIN),
    ("S-А27", Change::Contour, None, THIN),
    ("S-А28", Change::Contour, None, THIN),
    ("S-А29", Change::Contour, None, THIN),
    ("S-Б47", Change::Contour, Some(&[72]), THIN),
    ("S-Б48", Change::Contour, Some(&[72]), THIN),
    ("S-Б49", Change::Contour, Some(&[72]), THIN),
    ("S-Б50", Change::Contour, Some(&[72]), THIN),
    ("S-Б51", Change::Contour, Some(&[72]), THIN),
    ("S-Б52", Change::Contour, None, THIN),
    ("S-З8", Change::Contour, Some(&[72]), THIN),
    ("S-З18", Change::Contour, Some(&[72]), THIN),
    ("S-И5", Change::Contour, Some(&[300]), THIN),
    ("S-И6", Change::Contour, Some(&[300]), THIN),
    ("S-И11", Change::Contour, Some(&[300]), THIN),
    ("Т-Ш3-4", Change::Contour, None, THIN),
    ("Т-ТЛ-1", Change::Contour, None, THIN),
    ("Т-ТЛ-2", Change::Contour, None, THIN),
    ("Л-порог-72", Change::Contour, None, THIN),
    ("Л-порог-72-пов", Change::Contour, None, THIN),
    ("Л-порог-150", Change::Contour, None, THIN),
    ("Л-порог-150-пов", Change::Contour, None, THIN),
    ("Л-порог-300", Change::Contour, None, THIN),
    ("Л-порог-300-пов", Change::Contour, None, THIN),
    ("Л-порог-600", Change::Contour, None, THIN),
    ("Л-порог-600-пов", Change::Contour, None, THIN),
    ("Л-ось-72-S0", Change::Contour, None, THIN),
    ("Л-матр-неравн", Change::Contour, None, THIN),
    ("Л-матр-выр", Change::Contour, None, THIN),
    ("Л-матр-почти", Change::Contour, None, THIN),
    ("Л-поворот-0", Change::Contour, None, THIN),
    ("Л-поворот-uu", Change::Contour, None, THIN),
];

/// The cases by [`Change::GsMode`], a name with `*` at its end for a family; their reason is
/// [`WIDTH`].
const WIDTHS: &[(&str, Option<&[u32]>)] = &[
    ("S-Е12", Some(&[300])),
    ("S-Е13", Some(&[300])),
    ("З7-*", None),
    ("Л-ось-72-S1", None),
    ("Л-ось-300-S1", None),
    ("Л-гребёнка-*", None),
    ("Л-re0-0", None),
];

/// Whether `name` is the name or of the family `pattern` of [`WIDTHS`].
pub fn named(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    }
}

/// The difference of the case `name` from its equivalent input from `pdf`.
fn standard(name: &str, pdf: &Pdf) -> Option<Standard> {
    let width = WIDTHS.iter().find(|(pattern, _)| named(pattern, name));
    let width = width.map(|(_, ppis)| (&Change::GsMode, ppis, &WIDTH));
    let listed = || STANDARD.iter().find(|(n, ..)| *n == name);
    let (change, ppis, reason) =
        width.or_else(|| listed().map(|(_, change, ppis, reason)| (change, ppis, reason)))?;
    let gs_input = match *change {
        Change::Replace("", _) => Equivalent::Bytes(pdf.bytes()),
        Change::Replace(from, to) => {
            let text = String::from_utf8(pdf.content.clone()).unwrap();
            assert!(text.contains(from), "{name}: no '{from}'");
            let mut other = pdf.clone();
            other.content = text.replace(from, to).into_bytes();
            Equivalent::Bytes(other.bytes())
        }
        Change::Contour => Equivalent::Contour,
        Change::None => Equivalent::None,
        Change::GsMode => Equivalent::Bytes(pdf.bytes()),
    };
    Some(Standard {
        reason,
        gs_input,
        gs_mode: matches!(change, Change::GsMode),
        ppis: *ppis,
    })
}

/// All the names of [`STANDARD`] are among the cases (a typo in the list is an error).
pub fn standard_names() -> impl Iterator<Item = &'static str> {
    let widths = WIDTHS.iter().map(|(n, _)| *n);
    STANDARD.iter().map(|(n, ..)| *n).chain(widths)
}

/// The seeds of the families.
pub const SEED_L: u64 = 0x5124_1a00;
pub const SEED_P: u64 = 0x5124_9a00;

/// All cases in order: §15, the measurements, the measurement of step 4, L, P, 'St'.
pub fn all() -> Vec<Case> {
    let mut cases = section15();
    cases.extend(measured());
    cases.extend(step4());
    cases.extend(family_l(SEED_L, "Л"));
    cases.extend(family_p(SEED_P, "П"));
    cases.extend(standard_cases());
    cases.extend(thin_cases());
    cases
}

/// The family 'St-tonk': a non-zero width thinner than a pixel at 72 ppi (ISO 32000-1 §10.6.4:
/// every touched pixel; in gs it is the thin path). The equivalent gs input is the stroke
/// contour written out here by hand as a fill (the numbers are binary: at 72 ppi they land on
/// the `fixed` grid exactly), without the own stroker.
pub fn thin_cases() -> Vec<Case> {
    // A circle of radius r by four Bézier curves (κ = 0.5522847).
    let circle = |x: f64, y: f64, r: f64| {
        let k = 0.552_284_7 * r;
        format!(
            "{} {y} m {} {} {} {} {x} {} c {} {} {} {} {} {y} c {} {} {} {} {x} {} c {} {} {} \
             {} {} {y} c h",
            x + r,
            x + r,
            y + k,
            x + k,
            y + r,
            y + r,
            x - k,
            y + r,
            x - r,
            y + k,
            x - r,
            x - r,
            y - k,
            x - k,
            y - r,
            y - r,
            x + k,
            y - r,
            x + r,
            y - k,
            x + r
        )
    };
    let rows = [
        (
            "гориз",
            "0.5 w 0 J 10 20.25 m 50 20.25 l S".to_string(),
            "10 20 40 0.5 re f".to_string(),
        ),
        (
            "верт-квадрат",
            "0.25 w 2 J 20.5 10 m 20.5 30 l S".to_string(),
            "20.375 9.875 0.25 20.25 re f".to_string(),
        ),
        (
            "угол",
            "0.25 w 0 J 0 j 10 10 m 30 10 l 30 30 l S".to_string(),
            "10 9.875 m 30.125 9.875 l 30.125 30 l 29.875 30 l 29.875 10.125 l 10 10.125 l h f"
                .to_string(),
        ),
        (
            "точка",
            "0.5 w 1 J 20 20.5 m 20 20.5 l S".to_string(),
            format!("{} f", circle(20.0, 20.5, 0.25)),
        ),
    ];
    rows.into_iter()
        .map(|(name, stroke, fill)| {
            let mut pdf = Pdf::new("0 0 60 40", &format!("/S0 gs 0 G {stroke}"));
            pdf.resources = RESOURCES.into();
            let mut other = pdf.clone();
            other.content = format!("0 g {fill}").into_bytes();
            Case {
                name: format!("Ст-тонк-{name}"),
                pdf: pdf.bytes(),
                ppis: vec![72],
                draft: false,
                standard: Some(Standard {
                    reason: THIN,
                    gs_input: Equivalent::Bytes(other.bytes()),
                    gs_mode: false,
                    ppis: None,
                }),
            }
        })
        .collect()
}

// ---------- the standard is stronger than gs: a fine dash ----------

/// A polyline along the axes with binary numbers: at 72 ppi the dashes land on the `fixed` grid
/// exactly. The vertices are at the distance 50 (inside a dash) and 100 (in a gap).
const POLYLINE: [(f64, f64); 4] = [(10.0, 20.0), (60.0, 20.0), (60.0, 70.0), (20.0, 70.0)];

/// The dashes `[on off] phase` on the subpaths of [`POLYLINE`]: the same drawing by ISO 32000-1
/// §8.4.3.6 (a join only inside a dash, the ends of the dashes by `J`).
fn dashes(on: f64, off: f64, phase: f64) -> String {
    let at = |t: f64| {
        let mut left = t;
        for w in POLYLINE.windows(2) {
            let (a, b) = (w[0], w[1]);
            let len = (b.0 - a.0).abs() + (b.1 - a.1).abs();
            if left <= len {
                let k = left / len;
                return (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            }
            left -= len;
        }
        POLYLINE[3]
    };
    let vertices = [50.0, 100.0];
    let total = 140.0;
    let mut out = String::new();
    let mut k = 0.0;
    loop {
        let start = k * (on + off) - phase;
        if start >= total {
            break;
        }
        let (a, b) = (start.max(0.0), (start + on).min(total));
        let p = at(a);
        out.push_str(&format!("{} {} m ", fmt(p.0), fmt(p.1)));
        for v in vertices {
            if a < v && v < b {
                let q = at(v);
                out.push_str(&format!("{} {} l ", fmt(q.0), fmt(q.1)));
            }
        }
        let q = at(b);
        out.push_str(&format!("{} {} l ", fmt(q.0), fmt(q.1)));
        k += 1.0;
    }
    out
}

/// Family 'St': a dash finer than the gs threshold (§10.2) at 72 ppi. The equivalent gs input is
/// the same strokes as subpaths (they have no threshold); the engine's result on the original must
/// equal the gs result on it byte for byte.
pub fn standard_cases() -> Vec<Case> {
    let path = format!(
        "{} {} m {} {} l {} {} l {} {} l",
        POLYLINE[0].0,
        POLYLINE[0].1,
        POLYLINE[1].0,
        POLYLINE[1].1,
        POLYLINE[2].0,
        POLYLINE[2].1,
        POLYLINE[3].0,
        POLYLINE[3].1
    );
    let explicit = dashes(0.25, 0.125, 0.0625);
    let rows = [
        ("мелкий-плоский", "/S0 gs 0 G 2 w 0 J 0 j"),
        ("мелкий-круглый", "/S0 gs 0 G 2 w 1 J 1 j"),
        ("мелкий-подгонка", "/S1 gs 0 G 2 w 2 J 0 j"),
        ("мелкий-тонкий", "/S0 gs 0 G 0 w 0 J"),
    ];
    rows.into_iter()
        .map(|(name, head)| {
            let mut pdf = Pdf::new(
                "0 0 80 80",
                &format!("{head} [0.25 0.125] 0.0625 d {path} S"),
            );
            pdf.resources = RESOURCES.into();
            let mut other = pdf.clone();
            other.content = format!("{head} {explicit}S").into_bytes();
            Case {
                name: format!("Ст-{name}"),
                pdf: pdf.bytes(),
                ppis: vec![72],
                draft: false,
                standard: Some(Standard {
                    reason: "ISO 32000-1 §8.4.3.6: a dash pattern finer than the gs threshold gives dashes; the gs input is dashes as subpaths",
                    gs_input: Equivalent::Bytes(other.bytes()),
                    gs_mode: name == "мелкий-подгонка",
                    ppis: None,
                }),
            }
        })
        .collect()
}

//

const CASES22: &str = include_str!("../synthetic/cases22.tsv");

//
//
//
const REPAIRS22: [&str; 6] = ["В14", "В15", "Г23", "Ж15", "Ж16", "Ж17"];

/// The page size `0 0 W H` is at most 100 × 100 pt (also 72 and 300 ppi).
fn small(media: &str) -> bool {
    let v: Vec<f64> = media
        .split_whitespace()
        .filter_map(|t| t.parse().ok())
        .collect();
    v.len() == 4 && (v[2] - v[0]).abs() <= 100.0 && (v[3] - v[1]).abs() <= 100.0
}

fn section15() -> Vec<Case> {
    let mut cases = Vec::new();
    for line in CASES22.lines().filter(|l| !l.starts_with('#')) {
        let cols: Vec<&str> = line.split('\t').collect();
        let [name, media, ppi, gstate, content] = cols[..] else {
            panic!("row of cases22: {line}")
        };
        let own: u32 = ppi.parse().unwrap();
        let repair = REPAIRS22.contains(&name);
        let mut ppis: Vec<u32> = if small(media) {
            vec![72, 300]
        } else {
            Vec::new()
        };
        if repair {
            ppis.push(own);
        } else {
            ppis.retain(|&d| d != own);
        }
        ppis.sort_unstable();
        ppis.dedup();
        if ppis.is_empty() {
            continue;
        }
        let mut pdf = Pdf::new(media, content);
        if !gstate.is_empty() {
            pdf.resources = format!("/ExtGState << /G0 << {gstate} >> >>");
        }
        let name = format!("S-{name}");
        cases.push(Case {
            standard: standard(&name, &pdf),
            name,
            pdf: pdf.bytes(),
            ppis,
            draft: false,
        });
    }
    cases
}

// ---------- measurements of the author and of step 0 (the harness table) ----------

const TABLE: &str = include_str!("../../../ifpdf-raster/tests/stroke_table.tsv");

/// The body of `/G0` by column SA of the harness table (`stroke_table.rs`, `extg`).
fn extg(sa: &str) -> Option<String> {
    match sa {
        "true" | "false" => Some(format!("<< /SA {sa} >>")),
        _ if sa.starts_with("/FL ") => Some(format!("<< {sa} >>")),
        _ if sa.starts_with("<<") => Some(sa.to_string()),
        _ => None,
    }
}

fn measured() -> Vec<Case> {
    let section: Vec<&str> = CASES22
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
        .collect();
    let mut cases = Vec::new();
    for line in TABLE
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
    {
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(f.len(), 7, "{line}");
        let (name, w, h, ppi, sa, ops) = (f[0], f[1], f[2], f[3], f[4], f[5]);
        if section.contains(&name) {
            continue;
        }
        let g0 = extg(sa);
        let content = match &g0 {
            Some(_) => format!("/G0 gs {ops}"),
            None => ops.to_string(),
        };
        let mut pdf = Pdf::new(&format!("0 0 {w} {h}"), &content);
        if let Some(body) = g0 {
            pdf.resources = format!("/ExtGState << /G0 {body} >>");
        }
        let label = format!("Т-{name}");
        cases.push(Case {
            standard: standard(&label, &pdf),
            name: label,
            pdf: pdf.bytes(),
            ppis: vec![ppi.parse().unwrap()],
            draft: false,
        });
    }
    cases
}

// ---------- measurement of step 4: the recognizer memory for a stroke without colourant ----------

/// The recognizer memory for strokes that paint nothing. The pair B70 (`2.4 w 0 J`, x = 10.95 and
/// 12.95, 72 ppi): whether the recognizer fired on the second shows in column 14. Between them is
/// an insertion; the first stroke is a visible one, `Separation /None` or an overprint without
/// drawable planes (`OP`, OPM 1, `0 0 0 0 K`).
fn step4() -> Vec<Case> {
    const A: &str = "0 G 2.4 w 0 J 10.95 25 m 10.95 5 l S ";
    const B: &str = "0 G 2.4 w 0 J 12.95 25 m 12.95 5 l S";
    let first = |a: &str| format!("{a}{B}");
    let between = |insert: &str| format!("{A}{insert}{B}");
    let rows = [
        ("видима", first(A)),
        (
            "первая-none",
            first("/NN CS 1 SCN 2.4 w 0 J 10.95 25 m 10.95 5 l S "),
        ),
        (
            "первая-op",
            first("q /OPt gs 0 0 0 0 K 2.4 w 0 J 10.95 25 m 10.95 5 l S Q "),
        ),
        ("точка-на-странице", between("1 J 25 27 m 25 27 l S ")),
        ("точка-за-страницей", between("1 J -9 -9 m -9 -9 l S ")),
        ("точка-none", between("/NN CS 1 SCN 1 J 25 27 m 25 27 l S ")),
        (
            "точка-op",
            between("q /OPt gs 0 0 0 0 K 1 J 25 27 m 25 27 l S Q "),
        ),
        (
            "рамка-у-обтравки",
            between("q 20 20 5 5 re W n 4 w 1 J 26.6 26.6 m 26.6 26.6 l S Q "),
        ),
        ("край-0.45", between("4 w 1 J -2.45 20 m -2.45 20 l S ")),
        ("край-0.5", between("4 w 1 J -2.5 20 m -2.5 20 l S ")),
        ("квадрат-0.6", between("4 w 2 J -12 20 m -2.6 20 l S ")),
        (
            "срез-2.4M",
            between("4 w 0 J 0 j 2.4 M -14 30 m -4 20 l -14 10 l S "),
        ),
        (
            "срез-1.5M",
            between("4 w 0 J 0 j 1.5 M -14 30 m -4 20 l -14 10 l S "),
        ),
        ("тонкая", between("0 w 1 J 22 27 m 27 27 l S ")),
        (
            "отрезок-10M",
            between("4 w 0 J 0 j 10 M -12 20 m -3 20 l S "),
        ),
        (
            "два-отрезка-10M",
            between("4 w 0 J 0 j 10 M -20 20 m -12 20 l -3 20 l S "),
        ),
        ("re-10M", between("4 w 0 J 0 j 10 M -12 18 9 4 re S ")),
        (
            "L-10M",
            between("4 w 0 J 0 j 10 M -12 16 m -3 16 l -3 20 l -6 20 l -6 24 l -12 24 l h S "),
        ),
        (
            "ромб-10M",
            between("4 w 0 J 0 j 10 M -7.5 15 m -3 19.5 l -7.5 24 l -12 19.5 l h S "),
        ),
        (
            "кривая-10M",
            between("4 w 0 J 0 j 10 M -12 20 m -8 21 -5 21 -3 20 c S "),
        ),
    ];
    rows.into_iter()
        .map(|(name, content)| {
            // The adjustment is an explicit `/SA true`: the §5.4 recognizer works only with it, and
            // by default `/SA` is `false` (ISO 32000-1, table 52).
            let mut pdf = Pdf::new("0 0 30 30", &format!("/SAt gs {content}"));
            pdf.resources = "/ExtGState << /OPt << /OP true /OPM 1 >> /SAt << /SA true >> >> \
                 /ColorSpace << /NN [/Separation /None /DeviceGray << /FunctionType 2 \
                 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >>] >>"
                .into();
            let name = format!("З7-{name}");
            Case {
                standard: standard(&name, &pdf),
                name,
                pdf: pdf.bytes(),
                ppis: vec![72],
                draft: false,
            }
        })
        .collect()
}

// ---------- own families ----------

/// Resources of the families: stroke adjust, tolerance, overprint, font, spot colourant.
const RESOURCES: &str = "/ExtGState << /S0 << /SA false >> /S1 << /SA true >> \
     /F5 << /FL 5 >> /F0 << /FL 0.2 >> /OPt << /OP true /OPM 1 >> /OPf << /OP false >> >> \
     /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
     /ColorSpace << /SB [/Separation /SpotB /DeviceCMYK \
     << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0.6 1 0.1] /N 1 >>] >>";

struct Builder {
    family: String,
    cases: Vec<Case>,
}

impl Builder {
    fn push(&mut self, name: &str, media: &str, page: &str, content: String, ppis: &[u32]) {
        self.push_with(name, media, page, content, ppis, false);
    }

    fn push_with(
        &mut self,
        name: &str,
        media: &str,
        page: &str,
        content: String,
        ppis: &[u32],
        draft: bool,
    ) {
        let mut pdf = Pdf::new(media, &content);
        pdf.resources = RESOURCES.into();
        if !page.is_empty() {
            pdf.page = format!("{} {page}", pdf.page);
        }
        let name = format!("{}-{name}", self.family);
        self.cases.push(Case {
            standard: standard(&name, &pdf),
            name,
            pdf: pdf.bytes(),
            ppis: ppis.to_vec(),
            draft,
        });
    }
}

/// A point in [lo, hi)² with a step of 1/256.
fn point(rng: &mut Lcg, lo: f64, hi: f64) -> String {
    format!("{} {}", rng.grid(lo, hi), rng.grid(lo, hi))
}

/// A polyline of `n` points in the square [lo, hi).
fn polyline(rng: &mut Lcg, n: usize, lo: f64, hi: f64) -> String {
    let mut s = String::new();
    for i in 0..n {
        s.push_str(&point(rng, lo, hi));
        s.push_str(if i == 0 { " m " } else { " l " });
    }
    s
}

fn pick<'a>(rng: &mut Lcg, items: &[&'a str]) -> &'a str {
    items[rng.below(items.len() as u64) as usize]
}

/// A circle of four curves.
fn circle(cx: f64, cy: f64, r: f64) -> String {
    let k = 0.5522847498 * r;
    format!(
        "{} {} m {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c {} {} {} {} {} {} c h ",
        fmt(cx + r),
        fmt(cy),
        fmt(cx + r),
        fmt(cy + k),
        fmt(cx + k),
        fmt(cy + r),
        fmt(cx),
        fmt(cy + r),
        fmt(cx - k),
        fmt(cy + r),
        fmt(cx - r),
        fmt(cy + k),
        fmt(cx - r),
        fmt(cy),
        fmt(cx - r),
        fmt(cy - k),
        fmt(cx - k),
        fmt(cy - r),
        fmt(cx),
        fmt(cy - r),
        fmt(cx + k),
        fmt(cy - r),
        fmt(cx + r),
        fmt(cy - k),
        fmt(cx + r),
        fmt(cy)
    )
}

/// Family L: stroke (at least 30 cases).
pub fn family_l(seed: u64, family: &str) -> Vec<Case> {
    let mut rng = Lcg(seed);
    let mut b = Builder {
        family: family.into(),
        cases: Vec::new(),
    };
    let caps = ["0 J", "1 J", "2 J", "3 J"];
    let joins = ["0 j", "1 j", "2 j", "3 j", "4 j"];
    // 1. The thin line thresholds of §4.1 at 72/150/300/600 and `0 w`, straight and rotated.
    let thresholds: [(u32, [&str; 5]); 4] = [
        (72, ["0.999", "1", "1.001", "0.9999", "0"]),
        (150, ["0.48", "0.4801", "0.47", "0.49", "0"]),
        (300, ["0.24", "0.2400001", "0.25", "0.23", "0"]),
        (600, ["0.12", "0.1201", "0.13", "0.11", "0"]),
    ];
    for (ppi, widths) in thresholds {
        for rotate in [false, true] {
            let mut c = String::from("0 G ");
            if rotate {
                c.push_str("0.96 0.28 -0.28 0.96 14 -6 cm ");
            }
            for (k, w) in widths.iter().enumerate() {
                let y = 6.0 + 12.0 * k as f64;
                c.push_str(&format!(
                    "{w} w {} {} {} {} m {} {} l S ",
                    pick(&mut rng, &caps),
                    pick(&mut rng, &joins),
                    rng.grid(2.0, 8.0),
                    fmt(y),
                    rng.grid(30.0, 50.0),
                    fmt(y + rng.below(3) as f64)
                ));
                c.push_str(&format!(
                    "{} {}S ",
                    pick(&mut rng, &caps),
                    polyline(&mut rng, 3, 50.0, 78.0)
                ));
            }
            let name = format!("порог-{ppi}{}", if rotate { "-пов" } else { "" });
            b.push(&name, "0 0 80 70", "", c, &[ppi]);
        }
    }
    // 2. All `J`, `j` with `M` at the threshold and in the √2 band: a right angle and random ones.
    let miters = [
        "1",
        "1.41417",
        "1.41418",
        "1.4142",
        "1.41421356",
        "1.41424",
        "2",
        "10",
    ];
    for (k, j) in joins.iter().enumerate() {
        let mut c = format!("0 G {j} ");
        for (i, cap) in caps.iter().enumerate() {
            let x = 6.0 + 22.0 * i as f64;
            let w = rng.decimal(2.0, 7.0);
            c.push_str(&format!(
                "{w} w {cap} {} M {} 8 m {} 24 l {} 24 l S ",
                pick(&mut rng, &miters),
                fmt(x),
                fmt(x),
                fmt(x + 12.0)
            ));
            c.push_str(&format!(
                "{} w {} M {}S ",
                rng.decimal(1.0, 6.0),
                rng.decimal(1.0, 3.0),
                polyline(&mut rng, 4, 30.0, 90.0)
            ));
        }
        let ppi = [72, 150, 72, 300, 72][k];
        b.push(&format!("стыки-{k}"), "0 0 96 96", "", c, &[ppi]);
    }
    // 3. Axial and nearly axial lines with `/SA` on and off, fractional positions.
    for (ppi, sa) in [(72, "S1"), (72, "S0"), (300, "S1"), (300, "S0"), (150, "")] {
        let mut c = if sa.is_empty() {
            String::from("0 G ")
        } else {
            format!("/{sa} gs 0 G ")
        };
        for i in 0..8 {
            let w = rng.decimal(0.6, 4.0);
            let x = rng.grid(4.0, 56.0);
            let y = rng.grid(4.0, 56.0);
            let cap = pick(&mut rng, &caps);
            let line = match i % 4 {
                0 => format!("{x} {y} m {x} {} l", rng.grid(30.0, 58.0)),
                1 => format!("{x} {y} m {} {y} l", rng.grid(30.0, 58.0)),
                2 => format!(
                    "{x} {y} m {} {} l",
                    fmt(x.parse::<f64>().unwrap() + 0.004),
                    rng.grid(30.0, 58.0)
                ),
                _ => format!(
                    "{x} {y} m {} {y} l",
                    fmt(x.parse::<f64>().unwrap() + rng.unit() * 0.9)
                ),
            };
            c.push_str(&format!("{w} w {cap} {line} S "));
        }
        b.push(&format!("ось-{ppi}-{sa}"), "0 0 60 60", "", c, &[ppi]);
    }
    // 4. 'Combs' for the §5.4 recognizer: touching strokes of `0 J` with a fill, invisible text (`3
    //    Tr`) and an inline image off the page between them: on a page without transparency the
    //    memory is not erased (B72, Z4).
    let between = [
        "",
        "1 0 0 0 k 50 2 3 3 re f ",
        "BT /F1 8 Tf 3 Tr 50 50 Td (x) Tj ET ",
        "q 1 0 0 1 -40 -40 cm BI /W 1 /H 1 /BPC 8 /CS /G /F /AHx ID 80> EI Q ",
    ];
    for (k, insert) in between.iter().enumerate() {
        for dir in [false, true] {
            let ppi = if dir { 72 } else { 100 };
            // The positions are in device pixels, after the pattern of B70 (`2.4 w`, 10.95 and
            // 12.95 at 72 ppi): thickness 2.4 px, step 2 px (a touch with a small overlap, §5.4
            // items 2–3), fraction 0.95: the §5.2 adjustment shifts the stroke by 0.45 px and
            // breaks the touch (item 4), and the firing shifts the far edge across the pixel
            // boundary. A fix after the first comparison with gs: with a step equal to the
            // thickness and random fractions the recognizer did not fire or fired invisibly, and
            // the family did not catch memory rollbacks.
            let scale = f64::from(ppi) / 72.0;
            let w = fmt(2.4 / scale);
            // The adjustment is an explicit `/SA true` (`/S1`): by default `/SA` is `false`.
            let mut c = format!("/S1 gs 0 G {w} w 0 J ");
            let x0 = 6.0 + rng.below(6) as f64 + 0.95;
            for i in 0..6 {
                let x = (x0 + 2.0 * i as f64) / scale;
                let (a, z) = if dir { (5.0, 40.0) } else { (40.0, 5.0) };
                c.push_str(&format!(
                    "{} {} m {} {} l S {insert}",
                    fmt(x),
                    fmt(a),
                    fmt(x),
                    fmt(z)
                ));
            }
            // The horizontal comb: the same along device y (the page top, 60 pt; at 100 ppi
            // the offset of the top is in the fraction).
            let y0 = 2.0 + rng.below(4) as f64 + 0.95;
            for i in 0..4 {
                let y = 60.0 - (y0 + 2.0 * i as f64) / scale;
                let (a, z) = if dir { (58.0, 30.0) } else { (30.0, 58.0) };
                c.push_str(&format!(
                    "{} {} m {} {} l S {insert}",
                    fmt(a),
                    fmt(y),
                    fmt(z),
                    fmt(y)
                ));
            }
            //
            //
            let draft = false;
            b.push_with(
                &format!("гребёнка-{k}{}", if dir { "-вверх" } else { "" }),
                "0 0 60 60",
                "",
                c,
                &[ppi],
                draft,
            );
        }
    }
    // 5. Closed subpaths with `3 j` and others: `h`, `s`, `re`.
    for k in 0..2 {
        let mut c = String::from("0 G ");
        for j in joins {
            let n = 3 + rng.below(3) as usize;
            c.push_str(&format!(
                "{} w {} {j} {}h S ",
                rng.decimal(1.0, 5.0),
                pick(&mut rng, &caps),
                polyline(&mut rng, n, 5.0, 75.0)
            ));
        }
        c.push_str(&format!(
            "3 j 2 J 4 w {} 30 20 re S 3 j 4 w {}s ",
            point(&mut rng, 5.0, 40.0),
            polyline(&mut rng, 4, 40.0, 78.0)
        ));
        b.push(&format!("замкн-{k}"), "0 0 80 80", "", c, &[[72, 300][k]]);
    }
    // 6. `re` with zero sides, all line caps, with the adjustment and without.
    for (k, sa) in ["S1", "S0"].iter().enumerate() {
        let mut c = format!("/{sa} gs 0 G ");
        for (i, cap) in caps.iter().enumerate() {
            let y = fmt(6.0 + 13.0 * i as f64);
            let w = rng.decimal(1.0, 5.0);
            c.push_str(&format!(
                "{w} w {cap} 8 {y} 0 0 re S 20 {y} 0 8 re S 32 {y} 8 0 re S {} {y} 0 0 re S ",
                rng.grid(46.0, 54.0)
            ));
        }
        b.push(&format!("re0-{k}"), "0 0 60 60", "", c, &[[72, 150][k]]);
    }
    // 7. Curves with a wide line: circles, `v`, `y` with `P1 = P0`, `P2 = P3`.
    for (k, ppi) in [72u32, 150, 300].iter().enumerate() {
        let mut c = format!("0 G {} ", pick(&mut rng, &joins));
        c.push_str(&format!(
            "{} w {} {}S ",
            rng.decimal(4.0, 14.0),
            pick(&mut rng, &caps),
            circle(25.0, 25.0, 12.0 + rng.below(8) as f64)
        ));
        let p0 = point(&mut rng, 50.0, 60.0);
        c.push_str(&format!(
            "{} w {} {p0} m {p0} {} {} v S ",
            rng.decimal(3.0, 12.0),
            pick(&mut rng, &caps),
            point(&mut rng, 60.0, 90.0),
            point(&mut rng, 60.0, 90.0)
        ));
        let p3 = point(&mut rng, 10.0, 40.0);
        c.push_str(&format!(
            "{} w 1 j {} m {} {p3} {p3} y S ",
            rng.decimal(3.0, 12.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0)
        ));
        c.push_str(&format!(
            "{} w 0 j {} m {} {} {} c {} {} {} c S ",
            rng.decimal(6.0, 16.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0),
            point(&mut rng, 50.0, 90.0)
        ));
        b.push(&format!("кривые-{k}"), "0 0 96 96", "", c, &[*ppi]);
    }
    // 8. Matrices: non-uniform, rotated, reflected, degenerate and nearly so.
    let matrices = [
        ("неравн", "2 0 0 0.5 0 10 cm"),
        ("пов", "0.8 0.6 -0.6 0.8 30 0 cm"),
        ("отр-x", "-1 0 0 1 60 0 cm"),
        ("отр-y", "1 0 0 -1 0 60 cm"),
        ("сдвиг", "1 0.2 0 1 0 0 cm"),
        ("выр", "1 0 0 0 0 30 cm"),
        ("почти", "1 0 0 0.0001 0 30 cm"),
        ("неравн-пов", "1.688 0.287 0.023 -0.077 5 40 cm"),
    ];
    for (k, (name, m)) in matrices.iter().enumerate() {
        let mut c = format!("0 G q {m} ");
        for _ in 0..3 {
            c.push_str(&format!(
                "{} w {} {} {}S ",
                rng.decimal(0.5, 4.0),
                pick(&mut rng, &caps),
                pick(&mut rng, &joins),
                polyline(&mut rng, 3, 5.0, 55.0)
            ));
        }
        c.push_str(&format!("2 w 1 J {}S Q", circle(30.0, 30.0, 10.0)));
        b.push(
            &format!("матр-{name}"),
            "0 0 60 60",
            "",
            c,
            &[[72, 300][k % 2]],
        );
    }
    // 9. `B`, `b`, `B*`, `b*`: fill and stroke in different colours.
    for k in 0..2 {
        let mut c = String::new();
        for (i, op) in ["B", "b", "B*", "b*"].iter().enumerate() {
            let (x, y) = (5.0 + 45.0 * (i % 2) as f64, 5.0 + 45.0 * (i / 2) as f64);
            c.push_str(&format!(
                "q 1 0 0 1 {} {} cm 0 0.5 0 0 k 1 0 0 0 K {} w {} {}{op} Q ",
                fmt(x),
                fmt(y),
                rng.decimal(1.0, 5.0),
                pick(&mut rng, &joins),
                polyline(&mut rng, 5, 0.0, 40.0)
            ));
        }
        b.push(&format!("B-{k}"), "0 0 96 96", "", c, &[[72, 300][k]]);
    }
    // 10. Clip `W n` and `W S`.
    for k in 0..2 {
        let mut c = String::from("0 G ");
        c.push_str(&format!(
            "q {}h W n {} w {} {}S Q ",
            polyline(&mut rng, 4, 0.0, 60.0),
            rng.decimal(2.0, 8.0),
            pick(&mut rng, &caps),
            polyline(&mut rng, 4, 0.0, 60.0)
        ));
        c.push_str(&format!(
            "q 3 w {}W S {} w {}S Q",
            polyline(&mut rng, 3, 5.0, 55.0),
            rng.decimal(4.0, 10.0),
            polyline(&mut rng, 3, 5.0, 55.0)
        ));
        b.push(&format!("обтр-{k}"), "0 0 60 60", "", c, &[[72, 150][k]]);
    }
    // 11. `/Rotate` 0/90/180/270 and `/UserUnit`.
    let pages = [
        ("0", "/Rotate 0"),
        ("90", "/Rotate 90"),
        ("180", "/Rotate 180"),
        ("270", "/Rotate 270"),
        ("uu", "/UserUnit 2 /Rotate 90"),
    ];
    for (name, keys) in pages {
        let mut c = String::from("0 G ");
        for _ in 0..3 {
            c.push_str(&format!(
                "{} w {} {} {}S ",
                rng.decimal(0.0, 5.0),
                pick(&mut rng, &caps),
                pick(&mut rng, &joins),
                polyline(&mut rng, 3, 3.0, 47.0)
            ));
        }
        c.push_str(&format!(
            "5 w 1 J {} m {} l S 0 w 1 J 20 20.5 m 20 20.5 l S",
            point(&mut rng, 5.0, 45.0),
            point(&mut rng, 5.0, 45.0)
        ));
        b.push(&format!("поворот-{name}"), "0 0 50 40", keys, c, &[72]);
    }
    // 12. Points near the page boundary.
    for k in 0..2 {
        let c = format!(
            "0 G {} w 1 J 0 0 m 0 0 l S 60 60 m 60 60 l S 0 60 m 0 60 l S 2 J 0 {} m 60 {} l S \
             0 J {} 0 m {} 60 l S 0 w -5 30 m 65 31 l S",
            rng.decimal(2.0, 6.0),
            rng.grid(0.0, 1.0),
            rng.grid(0.0, 1.0),
            rng.grid(59.0, 60.0),
            rng.grid(59.0, 60.0),
        );
        b.push(&format!("край-{k}"), "0 0 60 60", "", c, &[[72, 300][k]]);
    }
    // 13. Stroke colour: grey, CMYK, RGB, a spot colourant with overprint.
    for k in 0..2 {
        let c = format!(
            "1 0 0 0 k 5 5 50 50 re f 4 w 0.5 G 10 10 m 50 12 l S 0 0.3 0.7 0.1 K 10 20 m 50 22 l S \
             1 0 0 RG 10 30 m 50 32 l S /OPt gs /SB CS {} SCN 10 40 m 50 42 l S \
             /OPf gs 0 0 0 1 K 1 j {}S",
            rng.decimal(0.2, 1.0),
            polyline(&mut rng, 3, 5.0, 55.0)
        );
        b.push(&format!("цвет-{k}"), "0 0 60 60", "", c, &[[72, 150][k]]);
    }
    b.cases
}

/// f32 as gs reads it, and the writing: the first writing from `candidates` whose reading gives
/// `want`.
fn token_for(want: f32, candidates: impl IntoIterator<Item = String>) -> Option<String> {
    candidates.into_iter().find(|t| gs_number(t) == want)
}

/// Writings with 9–11 digits near `v`.
fn tokens_near(v: f32) -> Vec<String> {
    let mut out = Vec::new();
    for digits in [9, 10, 11, 8] {
        for shift in [0.0, 0.25, -0.25, 0.5, -0.5] {
            let ulp = f64::from(v) * f64::from(f32::EPSILON);
            out.push(format!("{:.*}", digits, f64::from(v) + shift * ulp));
        }
    }
    out
}

/// The §10.2 threshold of a fine dash at the matrix [d 0 0 −d]: a pair (solid, dashed) of
/// neighbouring f32 of the element and their writings, the solid one by the formula of the
/// description (`fma32` in `det`).
fn small_dash_pair(ppi: u32) -> Option<(String, String)> {
    let r = (f64::from(ppi) / 72.0) as f32;
    let det = r.mul_add(-r, -(0f32 * 0f32));
    let solid = |m: f32| (det.abs() * (m * m)) * 65536.0 < 128f32 * 128f32;
    let mut m = 0.5f32 / r;
    for _ in 0..64 {
        if solid(m) {
            break;
        }
        m = f32::from_bits(m.to_bits() - 1);
    }
    while solid(f32::from_bits(m.to_bits() + 1)) {
        m = f32::from_bits(m.to_bits() + 1);
    }
    let next = f32::from_bits(m.to_bits() + 1);
    Some((
        token_for(m, tokens_near(m))?,
        token_for(next, tokens_near(next))?,
    ))
}

/// Family P: dash (at least 15 cases).
pub fn family_p(seed: u64, family: &str) -> Vec<Case> {
    let mut rng = Lcg(seed);
    let mut b = Builder {
        family: family.into(),
        cases: Vec::new(),
    };
    let caps = ["0 J", "1 J", "2 J", "3 J"];
    let joins = ["0 j", "1 j", "2 j", "3 j", "4 j"];
    // 1. Odd arrays, zero elements, negative phases and phases larger than the period.
    let arrays = [
        "[3]",
        "[2 1 3]",
        "[4 0 2]",
        "[0 3]",
        "[1 0 0 3]",
        "[5 2 2]",
        "[0.5 1.5 2.5]",
    ];
    for k in 0..3 {
        let mut c = String::from("0 G ");
        for i in 0..5 {
            let y = 6.0 + 12.0 * i as f64;
            let phase = match rng.below(4) {
                0 => format!("-{}", rng.decimal(0.0, 9.0)),
                1 => rng.decimal(10.0, 40.0),
                2 => "0".into(),
                _ => rng.decimal(0.0, 5.0),
            };
            c.push_str(&format!(
                "{} w {} {} {} {phase} d 4 {} m 30 {} l {} {} l S ",
                rng.decimal(0.8, 4.0),
                pick(&mut rng, &caps),
                pick(&mut rng, &joins),
                pick(&mut rng, &arrays),
                fmt(y),
                fmt(y + rng.below(4) as f64),
                rng.grid(40.0, 76.0),
                fmt(y + 3.0)
            ));
        }
        b.push(
            &format!("массив-{k}"),
            "0 0 80 66",
            "",
            c,
            &[[72, 150, 300][k]],
        );
    }
    // 2. The §10.2 threshold ±1 ulp (an array element) at 72 and 300 ppi, `1 w` and `4 w`.
    for ppi in [72u32, 300] {
        let (solid, dashed) = small_dash_pair(ppi).expect("threshold records");
        let mut c = String::from("0 G 0 J ");
        for (i, m) in [&solid, &dashed, &solid, &dashed].iter().enumerate() {
            let y = 6.0 + 9.0 * i as f64;
            c.push_str(&format!(
                "{} w [{m}] 0 d 3 {} m {} {} l S ",
                if i < 2 { "1" } else { "0.8" },
                fmt(y),
                rng.grid(20.0, 37.0),
                fmt(y)
            ));
        }
        b.push(&format!("порог-{ppi}"), "0 0 40 40", "", c, &[ppi]);
    }
    // 3. Carry across the start of a closed subpath: `re`, `h`, `s`.
    for k in 0..2 {
        let c = format!(
            "0 G {} {} w [{} {}] {} d {} 30 20 re S [{} {}] {} d {}h S [{}] 0 d {}s",
            pick(&mut rng, &joins),
            rng.decimal(1.0, 4.0),
            rng.decimal(2.0, 8.0),
            rng.decimal(1.0, 5.0),
            rng.decimal(0.0, 6.0),
            point(&mut rng, 4.0, 20.0),
            rng.decimal(2.0, 8.0),
            rng.decimal(1.0, 5.0),
            rng.decimal(0.0, 12.0),
            polyline(&mut rng, 4, 30.0, 76.0),
            rng.decimal(3.0, 9.0),
            polyline(&mut rng, 3, 4.0, 76.0)
        );
        b.push(&format!("замкн-{k}"), "0 0 80 80", "", c, &[[72, 150][k]]);
    }
    // 4. The end of a gap at a vertex (the index error `a[0]`, §10.3 item 4).
    for (k, (array, at)) in [("[2 1 3]", 8.0), ("[1 2 3 4]", 3.0), ("[1 2 1 2 3]", 4.0)]
        .iter()
        .enumerate()
    {
        let y = 10.0 + rng.below(20) as f64;
        let c = format!(
            "0 G 2 w {} {array} 0 d 2 {} m {} {} l 40 {} l S 2 {} m {} {} l {} {} l S",
            pick(&mut rng, &joins),
            fmt(y),
            fmt(2.0 + at),
            fmt(y),
            fmt(y),
            fmt(y + 12.0),
            fmt(2.0 + at),
            fmt(y + 12.0),
            fmt(2.0 + at),
            fmt(y + 30.0)
        );
        b.push(&format!("вершина-{k}"), "0 0 44 50", "", c, &[72]);
    }
    // 5. Drift on a long line at 300 and 600 ppi.
    for ppi in [300u32, 600] {
        let c = format!(
            "0 G 0 J 0.5 w [1 1] 0 d 2 10 m 92 10 l S [{} {}] {} d 2 20 m 92 20 l S \
             0 w [0.5 0.5] 0 d 2 30 m 92 30.1 l S",
            rng.decimal(0.3, 2.0),
            rng.decimal(0.3, 2.0),
            rng.decimal(0.0, 2.0)
        );
        b.push(&format!("дрейф-{ppi}"), "0 0 94 40", "", c, &[ppi]);
    }
    // 6. Dash on curves.
    for k in 0..2 {
        let c = format!(
            "0 G {} w {} {} [{} {}] {} d {}S [{} {} {}] 0 d {} m {} {} {} c S",
            rng.decimal(1.0, 6.0),
            pick(&mut rng, &caps),
            pick(&mut rng, &joins),
            rng.decimal(1.0, 9.0),
            rng.decimal(0.5, 5.0),
            rng.decimal(0.0, 10.0),
            circle(30.0, 30.0, 15.0 + rng.below(10) as f64),
            rng.decimal(0.5, 4.0),
            rng.decimal(0.0, 3.0),
            rng.decimal(0.5, 4.0),
            point(&mut rng, 5.0, 75.0),
            point(&mut rng, 5.0, 75.0),
            point(&mut rng, 5.0, 75.0),
            point(&mut rng, 5.0, 75.0)
        );
        b.push(&format!("кривые-{k}"), "0 0 80 80", "", c, &[[72, 300][k]]);
    }
    // 7. A fine dash; zero dashes at height k + ½ (§4.3, §10.5).
    for (k, ppi) in [72u32, 150].iter().enumerate() {
        let c = format!(
            "0 G 0 w [2 2] 0 d 2 4 m 38 4 l S [0 2] 0 d 2 10.5 m 38 10.5 l S \
             [0 2] 1 d 2 16 m 38 16 l S 1 J [0 3] 0 d 2 22.5 m 38 22.5 l S \
             2 w 0 J [0 4] 0 d 2 30 m 38 30 l S 2 J [0 4] {} d 2 35 m 38 {} l S",
            rng.decimal(0.0, 3.0),
            fmt(35.0 + rng.below(3) as f64 * 0.5)
        );
        b.push(&format!("тонкий-{k}"), "0 0 40 40", "", c, &[*ppi]);
    }
    b.cases
}
