//! The stream — through the `ifpdf-content` interpreter (numbers and `cm` as in the engine), the
//! path, clip, fill and stroke — through `ifpdf-raster`. The result is the Black plate canon of §15
//! (a painted pixel — colourant ≥ 1; in all cases the colour is `0 G`/`0 g`), compared with the
//! table. The inputs — `stroke_table.tsv`: the rows of §15 and of the measurements. The cases where
//! the engine by the standard diverges from gs are [`STANDARD`]: the expectation there is the gs
//! result on the equivalent input. gs is not needed by the harness: it runs in CI on Linux and
//! Windows too.
//!

use std::sync::Arc;

use ifpdf_content::{
    Clip, FillRule, Flow, GState, Interpreter, Options, Paint, PaintKind, Segment, Sink,
};
use ifpdf_model::{Bytes, Document, Limits as ModelLimits};
use ifpdf_raster::{
    Area, Cap, Coverage, Dash, Fill, Frame, Gradient, Join, Limits, PixelRect, Rule, Runs, Stroke,
    StrokeLimits, StrokeWork, clip, fill, stroke, stroke_area,
};
use sha2::{Digest, Sha256};

/// A table row.
#[derive(Clone)]
struct Case {
    name: String,
    width: String,
    height: String,
    ppi: u32,
    sa: String,
    ops: String,
    expected: String,
}

fn cases() -> Vec<Case> {
    include_str!("stroke_table.tsv")
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 7, "{line}");
            Case {
                name: f[0].into(),
                width: f[1].into(),
                height: f[2].into(),
                ppi: f[3].parse().unwrap(),
                sa: f[4].into(),
                ops: f[5].into(),
                expected: f[6].into(),
            }
        })
        .collect()
}

/// The body of `/G0` by the SA column (`cases22.py`, `extg_of`).
fn extg(sa: &str) -> Option<String> {
    match sa {
        "true" | "false" => Some(format!("<< /SA {sa} >>")),
        _ if sa.starts_with("/FL ") => Some(format!("<< {sa} >>")),
        _ if sa.starts_with("<<") => Some(sa.to_string()),
        _ => None,
    }
}

fn pdf(case: &Case) -> Vec<u8> {
    let g0 = extg(&case.sa);
    let content = match &g0 {
        Some(_) => format!("/G0 gs {}", case.ops),
        None => case.ops.clone(),
    };
    let resources = match &g0 {
        Some(body) => format!("/ExtGState << /G0 {body} >> "),
        None => String::new(),
    };
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend_from_slice(content.as_bytes());
    stream.extend_from_slice(b"\nendstream");
    ifpdf_cos::testing::document(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << {resources}>> \
             /Contents 4 0 R >>",
            case.width, case.height
        )
        .into_bytes(),
        stream,
    ])
}

/// The page geometry `MediaBox [0 0 W H]` without `/Rotate`: the raster size, the device matrix,
/// the default clip. In step 4 — compared with `ifpdf_render::geometry`.
///
struct Geometry {
    width: u32,
    height: u32,
    device: [f64; 6],
    clip: PixelRect,
}

fn geometry(w: &str, h: &str, ppi: u32) -> Geometry {
    let (w, h) = (
        w.parse::<f64>().unwrap() as f32,
        h.parse::<f64>().unwrap() as f32,
    );
    let ppi = f64::from(ppi);
    let width = (f64::from(w) * ppi / 72.0 + 0.5).floor() as u32;
    let height = (f64::from(h) * ppi / 72.0 + 0.5).floor() as u32;
    let r = (ppi / 72.0) as f32;
    let yy = (-ppi / 72.0) as f32;
    // §1.6: the page top is f32(f32(h·yy) + H), into `fixed` with truncation, then to the pixel
    // with half up.
    let top = (h * yy) + height as f32;
    let top = (((f64::from(top) * 256.0).trunc() as i64 + 128) >> 8) as i32;
    Geometry {
        width,
        height,
        device: [
            f64::from(r),
            0.0,
            0.0,
            f64::from(yy),
            0.0,
            f64::from(height),
        ],
        clip: PixelRect {
            x0: 0,
            y0: top,
            x1: width as i32,
            y1: height as i32,
        },
    }
}

fn raster_path(path: &ifpdf_content::Path, matrix: [f32; 6]) -> ifpdf_raster::Path {
    let mut p = ifpdf_raster::Path::new(matrix);
    for segment in &path.segments {
        match *segment {
            Segment::Move(x, y) => p.move_to(x, y),
            Segment::Line(x, y) => p.line_to(x, y),
            Segment::Curve(a, b, c, d, e, f) => p.curve_to(a, b, c, d, e, f),
            Segment::Rect(x, y, w, h) => p.rect(x, y, w, h),
            Segment::Close => p.close(),
        }
    }
    p
}

fn rule(r: FillRule) -> Rule {
    match r {
        FillRule::NonZero => Rule::NonZero,
        FillRule::EvenOdd => Rule::EvenOdd,
    }
}

/// How to draw the stroke: by direct painting or by an area (R7, A2).
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Direct,
    Area,
}

/// The Black plate: painted or not.
struct Painter {
    geo: Geometry,
    frame: Frame,
    ppi: u32,
    mode: Mode,
    /// gs mode (`Stroke::gs`).
    gs: bool,
    plane: Vec<bool>,
    gradient: Gradient,
    work: StrokeWork,
    error: Option<String>,
}

impl Painter {
    fn new(geo: Geometry, ppi: u32, mode: Mode, gs: bool) -> Painter {
        let frame = Frame::new(geo.width, geo.height).unwrap();
        let plane = vec![false; geo.width as usize * geo.height as usize];
        Painter {
            geo,
            frame,
            ppi,
            mode,
            gs,
            plane,
            gradient: Gradient::default(),
            work: StrokeWork::default(),
            error: None,
        }
    }

    fn paint(&mut self, runs: &Runs) {
        for (row, spans) in runs.rows() {
            for [a, z] in spans {
                for x in *a..*z {
                    let (x, y) = (x as usize, row as usize);
                    if x < self.geo.width as usize && y < self.geo.height as usize {
                        self.plane[y * self.geo.width as usize + x] = true;
                    }
                }
            }
        }
    }

    /// The clip chain area; the flattening tolerance is each node's own, from the moment the clip
    /// was set.
    fn area(&self, node: &Arc<Clip>) -> Area {
        match &**node {
            Clip::Page => Area::Rect(self.geo.clip),
            Clip::Path {
                parent,
                path,
                ctm,
                rule: r,
                flatness,
            } => {
                let old = self.area(parent);
                let p = raster_path(path, ctm.gs);
                match clip::clip(
                    &old,
                    &p,
                    rule(*r),
                    *flatness,
                    &self.frame,
                    &Limits::default(),
                )
                .unwrap()
                {
                    Some((area, _)) => area,
                    None => old,
                }
            }
            Clip::Text { parent, .. } => self.area(parent),
        }
    }

    fn stroke(&mut self, p: &ifpdf_raster::Path, state: &GState<'_>, area: &Area) {
        let line = &state.line;
        let array: Vec<f32> = line.dash.array.iter().map(|v| *v as f32).collect();
        let s = Stroke {
            width: line.width as f32,
            cap: match line.cap {
                0 => Cap::Butt,
                1 => Cap::Round,
                2 => Cap::Square,
                _ => Cap::Triangle,
            },
            join: match line.join {
                0 => Join::Miter,
                1 => Join::Round,
                2 => Join::Bevel,
                3 => Join::None,
                _ => Join::Triangle,
            },
            miter: line.miter as f32,
            dash: (!array.is_empty()).then_some(Dash {
                array: &array,
                phase: line.dash.phase,
            }),
            // The harness repeats the gs device: `/SA` by default is below 150 ppi, as in the §15
            // canon. The default of the standard (`false`) is in the `ifpdf-render` device, its
            // check is `tests/stroke.rs` and `synthetic.rs` on the equivalent input.
            adjust: state.stroke_adjust.unwrap_or(self.ppi < 150),
            gs_adjust: state.stroke_adjust.unwrap_or(self.ppi < 150),
            gs: self.gs,
            glyph: false,
            output_pixel: 1,
            grid: None,
            flatness: state.flatness,
            variant: ifpdf_raster::Variant::Opaque,
            reflected: true,
            clip: area,
            frame: &self.frame,
            fill_limits: &Limits::default(),
            limits: &StrokeLimits::default(),
        };
        let result = match self.mode {
            Mode::Direct => {
                let mut runs_all = Vec::new();
                let r = stroke(p, &s, &mut self.gradient, &mut self.work, &mut |runs| {
                    runs_all.push(runs.clone());
                    Ok(())
                });
                for runs in &runs_all {
                    self.paint(runs);
                }
                r
            }
            Mode::Area => {
                stroke_area(p, &s, &mut self.gradient, &mut self.work).map(|runs| self.paint(&runs))
            }
        };
        if let Err(e) = result {
            self.error = Some(e.to_string());
        }
    }
}

impl Sink for Painter {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        let PaintKind::Path {
            path,
            fill: rule_of,
            stroke: stroked,
            ..
        } = &paint.kind
        else {
            return Flow::Continue;
        };
        if !paint.visible {
            return Flow::Continue;
        }
        let state = paint.state;
        let area = self.area(&state.clip);
        let p = raster_path(path, state.ctm.gs);
        if let Some(r) = rule_of {
            let f = Fill {
                rule: rule(*r),
                coverage: Coverage::AnyPart,
                variant: ifpdf_raster::Variant::Opaque,
                flatness: state.flatness,
                clip: &area,
                frame: &self.frame,
                limits: &Limits::default(),
            };
            let (runs, _) = fill(&p, &f).unwrap();
            Painter::paint(self, &runs);
        }
        if *stroked {
            self.stroke(&p, state, &area);
        }
        Flow::Continue
    }
}

/// The §15 canon: lines `yA-B:x1-x2,…`, identical consecutive ones as one group.
fn canon(w: usize, h: usize, ink: &[bool]) -> String {
    let mut rows = Vec::with_capacity(h);
    for y in 0..h {
        let row = &ink[y * w..(y + 1) * w];
        let mut runs = Vec::new();
        let mut x = 0;
        while x < w {
            if row[x] {
                let s = x;
                while x < w && row[x] {
                    x += 1;
                }
                runs.push(if x - 1 > s {
                    format!("{s}-{}", x - 1)
                } else {
                    format!("{s}")
                });
            } else {
                x += 1;
            }
        }
        rows.push(runs.join(","));
    }
    let mut groups = Vec::new();
    let mut y = 0;
    while y < h {
        if !rows[y].is_empty() {
            let s = y;
            while y + 1 < h && rows[y + 1] == rows[s] {
                y += 1;
            }
            let head = if y > s {
                format!("y{s}-{y}:")
            } else {
                format!("y{s}:")
            };
            groups.push(head + &rows[s]);
        }
        y += 1;
    }
    groups.join("; ")
}

/// The §15 result: a short canon, a long one — the count, the box and the hash.
fn summary(w: usize, h: usize, ink: &[bool]) -> String {
    let c = canon(w, h, ink);
    if c.is_empty() {
        return "пусто".into();
    }
    if c.chars().count() <= 140 {
        return c;
    }
    let points: Vec<(usize, usize)> = ink
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| (i % w, i / w))
        .collect();
    let (x0, x1) = (
        points.iter().map(|p| p.0).min().unwrap(),
        points.iter().map(|p| p.0).max().unwrap(),
    );
    let (y0, y1) = (
        points.iter().map(|p| p.1).min().unwrap(),
        points.iter().map(|p| p.1).max().unwrap(),
    );
    let hash = Sha256::digest(c.as_bytes());
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{} px; x {x0}–{x1}, y {y0}–{y1}; хеш {hex}", points.len())
}

/// The render of a case: the result and the stroke count.
fn render(case: &Case, mode: Mode) -> Result<(String, StrokeWork), String> {
    let (w, h, plane, work) = raster(case, mode)?;
    Ok((summary(w, h, &plane), work))
}

/// The render of a case: the size, the plate, the stroke count.
fn raster(case: &Case, mode: Mode) -> Result<(usize, usize, Vec<bool>, StrokeWork), String> {
    raster_in(case, mode, false)
}

/// The same in gs mode or without it.
fn raster_in(
    case: &Case,
    mode: Mode,
    gs: bool,
) -> Result<(usize, usize, Vec<bool>, StrokeWork), String> {
    let bytes = pdf(case);
    let doc = Document::open(Bytes::from(bytes), &ModelLimits::default()).unwrap();
    let geo = geometry(&case.width, &case.height, case.ppi);
    let options = Options {
        device: geo.device,
        ..Options::default()
    };
    let interpreter = Interpreter::new(&doc, options).unwrap().value;
    let page = doc.page(1).unwrap().unwrap();
    let mut painter = Painter::new(geo, case.ppi, mode, gs);
    interpreter.run(&page, &mut painter).unwrap();
    if let Some(e) = painter.error {
        return Err(e);
    }
    let (w, h) = (painter.geo.width as usize, painter.geo.height as usize);
    Ok((w, h, painter.plane, painter.work))
}

/// The step 2 cases: no curves and no dash.
fn polyline(case: &Case) -> bool {
    let curves = case
        .ops
        .split_whitespace()
        .any(|t| matches!(t, "c" | "v" | "y" | "d"));
    !curves && !case.sa.contains("/D")
}

/// The gs-equivalent input for a known divergence.
enum Equivalent {
    /// A stream of the same size and resolution; the gs result is in [`STANDARD`].
    Ops(&'static str),
    /// A 'contour' table row (the dump `contour_rows` that built it is deleted): its own piece
    /// contour fill at 72 ppi; the gs result is in the row itself.
    Row(&'static str),
    /// No: only the count.
    None,
}

/// The reason for a thin non-zero stroke.
const THIN: &str = "ISO 32000-1 §10.6.4: non-zero width — every touched pixel; gs has a thin path; gs input — a contour of pieces by fill";
/// The same for an axial segment with a non-uniform matrix.
const THIN_AXIS: &str = "ISO 32000-1 §10.6.4: non-zero width — every touched pixel; in gs an axial segment of a non-uniform matrix is thin; gs input — a contour of pieces by fill";

/// Known divergences from gs: the case, the gs-equivalent input (the same picture by the standard,
/// no divergence in gs), the gs result on it (for [`Equivalent::Row`] — in the row), the reason.
/// Our own result on the case and on the equivalent input must equal the gs result; in
/// `StrokeWork::gs_differs` the case is counted, and `StrokeWork::kinds` has the kind of its
/// reason: `dash` for the §8.4.3.6 rows, `thin` for [`THIN`] and [`THIN_AXIS`]. No equivalent input
/// — [`Equivalent::None`]: then only the count and the kind.
///
///
///
/// A thin non-zero width with adjustment — a thin path, as in gs (§10.6.5), the √2 band — as in
/// gs; the cases A18, A19, A30, A36, I3, I5, I11, TL-1, TL-2 (the harness adjustment below 150
/// ppi), G9 and G10 are compared with the gs canon directly. The 'contour' rows of the first nine
/// remain ordinary cases: the contour fill against gs.
///
const STANDARD: [(&str, Equivalent, &str, &str); 16] = [
    (
        "Ж23",
        Equivalent::Ops(
            "0 G 1 w 1.55859375 10 m 2.046875 10 l 2.53515625 10 m 3.0234375 10 l 3.51171875 \
             10 m 4 10 l S",
        ),
        "y9-10:1-3",
        "§8.4.3.6: fine dash pattern — dashes (gs has a solid line, §10.2); the input — dashes as subpaths",
    ),
    (
        "Ж25",
        Equivalent::Ops(
            "0 G 2 w 2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l 3.69921875 \
             10 m 4 10 l S",
        ),
        "y9-10:2-3",
        "§8.4.3.6: fine dash pattern — dashes; the input — dashes as subpaths",
    ),
    (
        "Ж27",
        Equivalent::Ops(
            "0 G 4 w 2.76953125 10 m 3.015625 10 l 3.26171875 10 m 3.5078125 10 l 3.75390625 \
             10 m 4 10 l S",
        ),
        "y8-11:2-3",
        "§8.4.3.6: fine dash pattern — dashes; the input — dashes as subpaths",
    ),
    (
        "Ж29",
        Equivalent::Ops(
            "0 G 2.01 w 2.49609375 10 m 2.796875 10 l 3.09765625 10 m 3.3984375 10 l \
             3.69921875 10 m 4 10 l S",
        ),
        "y8-11:2-3",
        "§8.4.3.6: fine dash pattern — dashes; the input — dashes as subpaths",
    ),
    (
        "Ж41",
        Equivalent::Ops("0 G 1 w [2 1 3 2 1 3] 0 d 2 30 m 10 30 l 30 30 l S"),
        "y9-10:2-3,5-7,10,14-15,17-19,22,26-27,29",
        "§8.4.3.6: the array goes in order; in gs after a vertex a[0] instead of a[1] (§10.3 item 4); the input — the same array twice (even, no error)",
    ),
    (
        "Ж49",
        Equivalent::None,
        "",
        "§8.4.3.6: fine dash pattern at a rotation — dashes; there is no equivalent input: the subpaths of dashes in a rotated space do not lie exactly on the `fixed` grid",
    ),
    ("А21", Equivalent::Row("А21-контур"), "", THIN),
    ("А22", Equivalent::Row("А22-контур"), "", THIN),
    ("А24", Equivalent::Row("А24-контур"), "", THIN),
    ("А25", Equivalent::Row("А25-контур"), "", THIN),
    ("А27", Equivalent::Row("А27-контур"), "", THIN),
    ("А28", Equivalent::Row("А28-контур"), "", THIN),
    ("З8", Equivalent::Row("З8-контур"), "", THIN),
    ("Г25", Equivalent::Row("Г25-контур"), "", THIN_AXIS),
    ("Г26", Equivalent::Row("Г26-контур"), "", THIN_AXIS),
    ("И16", Equivalent::Row("И16-контур"), "", THIN),
];

/// The rows of the table with `/SA true`, given or by the harness, that hold a line along an axis or
/// a dot a pixel wide and wider, or a dot under a pixel.
const PLACED: usize = 159;

/// Whether every pixel of `a` is in `b` or beside one of it, over a corner too.
fn within(w: usize, a: &[bool], b: &[bool]) -> bool {
    let h = b.len() / w.max(1);
    (0..a.len()).filter(|&at| a[at]).all(|at| {
        let (x, y) = (at % w, at / w);
        (y.saturating_sub(1)..(y + 2).min(h))
            .any(|y| (x.saturating_sub(1)..(x + 2).min(w)).any(|x| b[y * w + x]))
    })
}

/// A row that takes the rule of ISO 32000-2 10.7.5 for a line with `/SA true`
/// ([`ifpdf_raster::StrokeKinds::width`]) is not compared with the gs canon, whose lines are a
/// pixel thicker: its ink lies within a pixel of the canon's (that of `gs`, the row or its
/// equivalent input, in the gs mode), and the canon's within a pixel of it, so no line is lost.
fn placed_as_gs(case: &Case, gs: &Case) -> Result<(), String> {
    let (w, _, ours, _) = raster(case, Mode::Direct)?;
    let (_, _, theirs, _) = raster_in(gs, Mode::Direct, true)?;
    match (within(w, &ours, &theirs), within(w, &theirs, &ours)) {
        (true, true) => Ok(()),
        (near, whole) => Err(format!("near the canon {near}, all of it {whole}")),
    }
}

/// The rows compared, those of them by [`placed_as_gs`], and the ones that failed.
fn check(select: impl Fn(&Case) -> bool) -> (usize, usize, Vec<String>) {
    let mut total = 0;
    let mut placed = 0;
    let mut bad = Vec::new();
    let all = cases();
    for case in all.iter().filter(|c| select(c)) {
        total += 1;
        if let Some((_, equivalent, expected, reason)) =
            STANDARD.iter().find(|(name, ..)| *name == case.name)
        {
            let ours = render(case, Mode::Direct);
            // The kind of the reason; a row may carry a second kind.
            let kind = |work: &StrokeWork| {
                if reason.starts_with("§8.4.3.6") {
                    work.kinds.dash
                } else if *reason == THIN || *reason == THIN_AXIS {
                    work.kinds.thin
                } else {
                    panic!("{}: no kind for its reason", case.name)
                }
            };
            let counted = matches!(&ours, Ok((_, work)) if work.gs_differs >= 1 && kind(work));
            let other = match equivalent {
                Equivalent::Ops(ops) => Some(Case {
                    ops: ops.to_string(),
                    ..case.clone()
                }),
                Equivalent::Row(row) => Some(
                    all.iter()
                        .find(|c| c.name == *row)
                        .unwrap_or_else(|| panic!("no row {row}"))
                        .clone(),
                ),
                Equivalent::None => None,
            };
            let expected = match equivalent {
                Equivalent::Row(_) => other.as_ref().map_or("", |c| c.expected.as_str()),
                _ => expected,
            };
            if let Ok((ours, work)) = &ours
                && work.kinds.width
            {
                placed += 1;
                let input = other.as_ref().unwrap_or(case);
                let same = other.as_ref().is_none_or(
                    |other| matches!(render(other, Mode::Direct), Ok((got, _)) if got == *ours),
                );
                let near = placed_as_gs(case, input);
                if !(counted && same && near.is_ok()) {
                    bad.push(format!(
                        "{} (by the standard, placed): counted {counted}, as its input {same}, \
                         {near:?}: {ours}",
                        case.name
                    ));
                }
                continue;
            }
            let same = match &other {
                Some(other) => {
                    let theirs = render(other, Mode::Direct);
                    matches!((&ours, &theirs), (Ok((a, _)), Ok((b, w)))
                        if a == expected && b == expected && w.gs_differs == 0)
                }
                None => true,
            };
            if !(counted && same) {
                bad.push(format!(
                    "{} (by the standard): {:?}, expected {expected}",
                    case.name,
                    ours.map(|(got, work)| (got, work.gs_differs, work.kinds))
                ));
            }
            continue;
        }
        match render(case, Mode::Direct) {
            Ok((got, work)) if work.kinds.width => {
                placed += 1;
                if let Err(e) = placed_as_gs(case, case) {
                    bad.push(format!(
                        "{} (placed): {e}\n  canon: {}\n  got:   {got}",
                        case.name, case.expected
                    ));
                }
            }
            Ok((got, _)) if got == case.expected => {}
            Ok((got, _)) => bad.push(format!(
                "{}\n  expected: {}\n  got:      {got}",
                case.name, case.expected
            )),
            Err(e) => bad.push(format!("{}: {e}", case.name)),
        }
    }
    (total, placed, bad)
}

/// Step 3: all cases of the table — §15 and the measurements of the author and of step 0.
#[test]
fn table_all() {
    let (total, placed, bad) = check(|_| true);
    eprintln!(
        "table: matched {} of {total}, placed {placed}",
        total - bad.len()
    );
    assert!(total >= 384, "{total}");
    assert_eq!(placed, PLACED, "rows with a line or a dot of 10.7.5");
    assert!(
        bad.is_empty(),
        "did not match {} of {total}:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn table_polylines() {
    let (total, _, bad) = check(polyline);
    assert!(total > 150, "{total}");
    assert!(
        bad.is_empty(),
        "did not match {} of {total}:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// With adjustment a non-zero width thinner than a pixel is a single-pixel line (ISO 32000-1
/// §10.6.5), the gs thin path. The diagonal A30 (`0.9999 w` at 53°, 72 ppi, harness adjustment) —
/// a pixel per row, the gs canon §15, no count. The same stream without adjustment (`/SA false`) —
/// every touched pixel (§10.6.4): more than a pixel in a row, count 1. The rollback (the thin path
/// only for `0 w`) fails the test.
#[test]
fn thin_with_adjust_is_single_pixel_line() {
    let all = cases();
    let case = all.iter().find(|c| c.name == "А30").unwrap();
    assert_eq!(case.sa, "умолч.");
    let rows = |case: &Case| {
        let (w, h, ink, work) = raster(case, Mode::Direct).unwrap();
        let per_row: Vec<usize> = (0..h)
            .map(|y| ink[y * w..(y + 1) * w].iter().filter(|&&b| b).count())
            .filter(|&n| n > 0)
            .collect();
        (per_row, work.gs_differs)
    };
    let (adjusted, counted) = rows(case);
    assert!(
        adjusted.len() > 10 && adjusted.iter().all(|&n| n == 1),
        "{adjusted:?}"
    );
    assert_eq!(counted, 0);
    assert_eq!(render(case, Mode::Direct).unwrap().0, case.expected);
    let plain = Case {
        sa: "false".into(),
        ..case.clone()
    };
    let (pieces, counted) = rows(&plain);
    assert!(pieces.iter().any(|&n| n > 1), "{pieces:?}");
    assert_eq!(counted, 1);
}

/// gs mode: each table row — both the [`STANDARD`] cases and the 'contour' rows — in gs mode
/// equals the gs canon from the table, count 0. The rasterizer switches: a fine dash (Zh23, Zh25,
/// Zh27, Zh29, Zh49), the `a[0]` error (Zh41), a thin path without adjustment (A21, A22 at 150
/// ppi, A24…A28 above, Z8, G25, G26, I16 — with `/SA false` or without `/SA` at 150 ppi and
/// above). The rollback of any of the three fails the test (`a[0]` — on Zh41).
///
#[test]
fn gs_mode_equals_gs_canon() {
    let all = cases();
    let mut bad = Vec::new();
    for case in &all {
        match raster_in(case, Mode::Direct, true) {
            Ok((w, h, ink, work)) => {
                let got = summary(w, h, &ink);
                if got != case.expected || work.gs_differs != 0 {
                    bad.push(format!(
                        "{}: count {}\n  expected: {}\n  result:   {got}",
                        case.name, work.gs_differs, case.expected
                    ));
                }
            }
            Err(e) => bad.push(format!("{}: {e}", case.name)),
        }
    }
    eprintln!(
        "gs mode: equal to the canon {} of {}",
        all.len() - bad.len(),
        all.len()
    );
    assert!(all.len() >= 384, "{}", all.len());
    assert!(
        bad.is_empty(),
        "not equal to the gs canon {} of {}:\n{}",
        bad.len(),
        all.len(),
        bad.join("\n")
    );
}

/// R7, A2: the union of pieces = the pixel set of direct painting, on all cases.
#[test]
fn area_equals_direct_paint() {
    for case in &cases() {
        let direct = render(case, Mode::Direct).map(|r| r.0);
        let area = render(case, Mode::Area).map(|r| r.0);
        assert_eq!(direct, area, "{}", case.name);
    }
}

/// A7: the Windows target is MSVC only (`mul_add` UCRT; on `windows-gnu` it is wrong,
/// rust-lang/rust#140515).
#[test]
fn windows_target_is_msvc() {
    let (windows, msvc) = std::hint::black_box((cfg!(windows), cfg!(target_env = "msvc")));
    assert!(!windows || msvc, "Windows target — x86_64-pc-windows-msvc");
}
