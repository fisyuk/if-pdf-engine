//! T8 `dense_query_time` (brief S1-253): `edges` queries on a dense A4 page built here, timed;
//! the K-row `budget_tracks_time` (brief S1-260): units of work per ms over a batch of pages and
//! synthetic ones. Release only, one per run:
//! `cargo test --release -p ifpdf-geometry --test timing -- --ignored --exact dense_query_time --nocapture`,
//! `cargo test --release -p ifpdf-geometry --test timing -- --ignored --exact budget_tracks_time --nocapture`
//! (the batch directory in `IFPDF_GEOMETRY_BATCH`: its top-level PDFs, page 1 each); T9
//! `marked_prepare_time` (brief S1-262): `PageGeometry::new` with `Options::marked` off and on,
//! `sh docs/ci/timed.sh cargo test --offline --release -p ifpdf-geometry --test timing -- --ignored --exact marked_prepare_time --nocapture`.
mod support;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ifpdf_geometry::{
    Answer, DEFAULT_BUDGET, Edge, Flow, Hit, Limits, Options, PageGeometry, Query, Region,
    StrokeAs, WORK_PER_MS,
};
use ifpdf_model::{Bytes, Document};

/// An A4 page with `content` and the font `F`, the spaces of page S1.
fn page(content: &str) -> Document {
    page_with(content, "")
}

/// [`page`] with `extra` after the font in its resources (empty: the same bytes).
fn page_with(content: &str, extra: &str) -> Document {
    support::open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R \
             /Resources << /ColorSpace << {} >> \
             /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>{extra} >> >>",
            support::SPACES
        )
        .into_bytes(),
        support::stream("", content.as_bytes()),
        b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>".to_vec(),
        support::stream(
            "/FunctionType 4 /Domain [0 1 0 1] /Range [0 1 0 1 0 1 0 1]",
            b"{ add 0 0 0 4 -1 roll }",
        ),
    ])
}

/// A closed path of 8 cubics: a circle of radius `r` around the origin, an arc of 45° each.
fn blob(r: f64) -> String {
    let k = 4.0 / 3.0 * (std::f64::consts::PI / 16.0).tan() * r;
    let at = |i: usize| {
        let a = i as f64 * std::f64::consts::FRAC_PI_4;
        ([r * a.cos(), r * a.sin()], [-a.sin(), a.cos()])
    };
    let mut out = format!("{:.2} 0 m", r);
    for i in 0..8 {
        let ((p, u), (q, v)) = (at(i), at(i + 1));
        let _ = write!(
            out,
            " {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c",
            p[0] + k * u[0],
            p[1] + k * u[1],
            q[0] - k * v[0],
            q[1] - k * v[1],
            q[0],
            q[1]
        );
    }
    out.push_str(" h");
    out
}

/// Text of `n` glyphs, deterministic.
fn letters(n: usize, from: usize) -> String {
    let words = b"lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor ";
    (0..n)
        .map(|i| words[(from + i) % words.len()] as char)
        .collect()
}

/// The dense page of T8: 20 000 fills of 8 cubics under 200 nested rectangle clips, 5 000
/// dashed strokes with round joins, 30 000 glyphs at 6 pt, a text clip of 500 glyphs over a
/// fill, a crossing hatch field and one stroked path of 10^5 segments across the page.
fn dense() -> String {
    dense_marked(false)
}

/// The marked content of T9 around each painted object of the dense page: `/T1 <</K n>> BDC`,
/// every 8th also inside `/T2 /P0 BDC`; off, nothing is written.
struct Wrap {
    on: bool,
    n: u64,
}

impl Wrap {
    fn open(&self, c: &mut String) {
        if self.on {
            if self.n.is_multiple_of(8) {
                c.push_str("/T2 /P0 BDC ");
            }
            let _ = write!(c, "/T1 <</K {}>> BDC ", self.n);
        }
    }

    fn close(&mut self, c: &mut String) {
        if self.on {
            c.push_str(if self.n.is_multiple_of(8) {
                " EMC EMC"
            } else {
                " EMC"
            });
            self.n += 1;
        }
    }
}

/// The dense page of T8; with `marked`, each painted object in its own level (T9).
fn dense_marked(marked: bool) -> String {
    let mut w = Wrap { on: marked, n: 0 };
    let mut c = String::with_capacity(16 << 20);
    for i in 0..200 {
        let d = f64::from(i) * 0.02;
        let _ = writeln!(
            c,
            "q {d:.2} {d:.2} {:.2} {:.2} re W n",
            595.0 - 2.0 * d,
            842.0 - 2.0 * d
        );
    }
    let shape = blob(1.8);
    c.push_str("0.5 g\n");
    for j in 0..200 {
        for i in 0..100 {
            let (x, y) = (8.0 + f64::from(i) * 5.8, 8.0 + f64::from(j) * 4.1);
            w.open(&mut c);
            let _ = writeln!(c, "q 1 0 0 1 {x:.2} {y:.2} cm {shape} f Q");
            w.close(&mut c);
        }
    }
    c.push_str(&"Q\n".repeat(200));
    c.push_str("q /CX CS 1 SCN 0.4 w 1 j [1.5 1] 0 d\n");
    for j in 0..100 {
        for i in 0..50 {
            let (x, y) = (6.0 + f64::from(i) * 11.6, 6.0 + f64::from(j) * 8.3);
            w.open(&mut c);
            let _ = writeln!(c, "q 1 0 0 1 {x:.2} {y:.2} cm 0 0 m 3 2 l 6 0 l 9 2 l S Q");
            w.close(&mut c);
        }
    }
    c.push_str("Q\n");
    c.push_str("BT /F 6 Tf 4.1 TL 0 g 12 828 Td\n");
    for line in 0..200 {
        w.open(&mut c);
        let _ = writeln!(c, "({}) Tj T*", letters(150, line * 7));
        w.close(&mut c);
    }
    c.push_str("ET\n");
    // The text clip of 500 glyphs over a fill.
    c.push_str("q BT 7 Tr /F 18 Tf 20 TL 60 400 Td\n");
    for line in 0..10 {
        let _ = writeln!(c, "({}) Tj T*", letters(50, line * 11));
    }
    c.push_str("ET /CY cs 1 scn ");
    w.open(&mut c);
    c.push_str("40 180 520 250 re f");
    w.close(&mut c);
    c.push_str(" Q\n");
    // The hatch: 100 bars at 45° and 100 at -45°, 0.5 pt wide, crossing in one fill.
    c.push_str("0.2 g\n");
    w.open(&mut c);
    for i in 0..100 {
        let x = 300.0 + f64::from(i) * 2.5;
        let _ = write!(
            c,
            "{x:.1} 50 m {:.1} 300 l {:.1} 300 l {:.1} 50 l h ",
            x - 250.0,
            x - 249.5,
            x + 0.5
        );
        let _ = write!(
            c,
            "{:.1} 50 m {:.1} 300 l {:.1} 300 l {:.1} 50 l h ",
            x - 250.0,
            x,
            x + 0.5,
            x - 249.5
        );
    }
    c.push('f');
    w.close(&mut c);
    c.push('\n');
    // One path of 10^5 segments across the page.
    c.push_str("q 0.3 w 0 G ");
    w.open(&mut c);
    c.push_str("10 600 m\n");
    for i in 1..=100_000 {
        let x = 10.0 + f64::from(i) * 0.00575;
        let y = 600.0 + 4.0 * (x / 20.0 * std::f64::consts::TAU).sin();
        let _ = writeln!(c, "{x:.4} {y:.3} l");
    }
    c.push('S');
    w.close(&mut c);
    c.push_str(" Q\n");
    c
}

/// T9 (brief S1-262): `PageGeometry::new` on T8's dense page with each painted object in its own
/// `BDC` (one distinct level and one tree per object), with `Options::marked` off and on,
/// interleaved twice; the smaller of each pair counts, and on/off is at most 1.25.
#[test]
#[ignore = "timing: release only"]
fn marked_prepare_time() {
    let doc = page_with(&dense_marked(true), " /Properties << /P0 << /K 0 >> >>");
    let page1 = doc.page(1).expect("page 1").expect("page");
    let mut marked = Options::default();
    marked.marked = true;
    let time = |options: &Options| {
        let start = Instant::now();
        let geometry = PageGeometry::new(&doc, &page1, options).expect("a walk");
        (start.elapsed(), geometry)
    };
    let (off1, plain) = time(&Options::default());
    let (on1, kept) = time(&marked);
    let (off2, _) = time(&Options::default());
    let (on2, _) = time(&marked);
    let (off, on) = (ms(off1.min(off2)), ms(on1.min(on2)));
    let objects = kept.objects().len();
    println!(
        "T9 marked: prepare off {:.1} and {:.1} ms, on {:.1} and {:.1} ms; on/off {:.3}; objects \
         {objects}, levels {}",
        ms(off1),
        ms(off2),
        ms(on1),
        ms(on2),
        on / off,
        kept.marked().len()
    );
    // Each object under its own level, every 8th under the shared `T2` level too.
    assert_eq!(plain.objects().len(), objects);
    assert!(kept.objects().iter().all(|object| object.marked.is_some()));
    assert_eq!(kept.marked().len(), objects + 1);
    assert!(on / off <= 1.25, "on/off {:.3} over 1.25", on / off);
}

/// A query of radius 8.5 pt (3 mm) at `center`, `t` = 0.05 pt.
fn circle(center: [f64; 2], budget: Option<u64>) -> Query {
    let mut query = Query::default();
    query.region = Region::Circle {
        center,
        radius: 8.5,
    };
    query.tolerance = 0.05;
    query.strokes = StrokeAs::Outline;
    query.budget = budget;
    query
}

fn run(geometry: &PageGeometry, query: &Query) -> (Answer, Duration) {
    let start = Instant::now();
    let answer = geometry
        .edges(query, &mut |_: Hit<'_>| Flow::Continue)
        .expect("a query");
    (answer, start.elapsed())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "timing: release only"]
fn dense_query_time() {
    let doc = page(&dense());
    let page1 = doc.page(1).expect("page 1").expect("page");
    let start = Instant::now();
    let geometry = PageGeometry::new(&doc, &page1, &Options::default()).expect("a walk");
    let prepare = start.elapsed();
    // 900 queries on a 30 x 30 grid over the page, 100 on a 10 x 10 grid in the text clip.
    let mut centers = Vec::new();
    for j in 0..30 {
        for i in 0..30 {
            centers.push([10.0 + f64::from(i) * 19.3, 10.0 + f64::from(j) * 28.0]);
        }
    }
    for j in 0..10 {
        for i in 0..10 {
            centers.push([70.0 + f64::from(i) * 45.0, 232.0 + f64::from(j) * 17.0]);
        }
    }
    let mut times = Vec::new();
    let mut works = Vec::new();
    let mut gave_up = 0;
    for center in &centers {
        let (answer, time) = run(&geometry, &circle(*center, Some(DEFAULT_BUDGET)));
        gave_up += usize::from(!matches!(answer, Answer::Done { .. }));
        times.push(time);
        works.push(answer.work());
    }
    times.sort();
    works.sort_unstable();
    let at = |q: usize| times[(times.len() * q).div_ceil(100) - 1];
    let work_p99 = works[(works.len() * 99).div_ceil(100) - 1];
    let work_max = works[works.len() - 1];
    println!(
        "T8 dense: prepare {:.0} ms; queries {}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms; work \
         p99 {work_p99}, max {work_max}; gave up {gave_up}",
        ms(prepare),
        centers.len(),
        ms(at(50)),
        ms(at(99)),
        ms(times[times.len() - 1]),
    );
    // The give-up query: one path of DEFAULT_BUDGET / 2 segments, all within the circle (at least
    // 3 units each before the fill's normalize runs: fed in, line, normalize vertex), on its own
    // page with `Limits::points` raised, and the interpreter's segments of open paths.
    let n = DEFAULT_BUDGET / 2;
    let mut long = String::with_capacity(n as usize * 12);
    long.push_str("0 g 300 400 m\n");
    for i in 1..=n {
        let _ = writeln!(long, "{} {} l", 300 + i % 5, 400 + (i / 5) % 5);
    }
    long.push_str("h f\n");
    let doc2 = page(&long);
    let page2 = doc2.page(1).expect("page 1").expect("page");
    let mut options = Options::default();
    let mut limits = Limits::default();
    limits.points = 4 * n;
    limits.content.segments = 2 * n as usize;
    options.limits = limits;
    let big = PageGeometry::new(&doc2, &page2, &options).expect("a walk");
    let (answer, give_up) = run(&big, &circle([302.0, 402.0], Some(DEFAULT_BUDGET)));
    println!(
        "T8: prepare {:.0} ms; queries {}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms; work p99 \
         {work_p99}, max {work_max}; gave up {gave_up}; DEFAULT_BUDGET {DEFAULT_BUDGET}; the \
         give-up query ({n} segments): gave up {} after {:.3} ms, work {}",
        ms(prepare),
        centers.len(),
        ms(at(50)),
        ms(at(99)),
        ms(times[times.len() - 1]),
        matches!(answer, Answer::GaveUp { .. }),
        ms(give_up),
        answer.work()
    );
    assert_eq!(gave_up, 0, "no query gives up at DEFAULT_BUDGET");
    assert!(
        ms(at(99)) <= 8.0,
        "p99 {:.3} ms over 8 ms (half a 60 Hz frame)",
        ms(at(99))
    );
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
}

/// The work and time of a set of queries.
#[derive(Clone, Copy, Debug, Default)]
struct Rate {
    work: u64,
    ms: f64,
    gave_up: usize,
    max_ms: f64,
}

impl Rate {
    fn add(&mut self, answer: &Answer, ms: f64) {
        self.work += answer.work();
        self.ms += ms;
        self.gave_up += usize::from(!matches!(answer, Answer::Done { .. }));
        self.max_ms = self.max_ms.max(ms);
    }

    fn per_ms(&self) -> f64 {
        self.work as f64 / self.ms.max(1e-9)
    }
}

impl std::fmt::Display for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "work {}, {:.2} ms, {:.0} units/ms, gave up {}, largest {:.2} ms",
            self.work,
            self.ms,
            self.per_ms(),
            self.gave_up,
            self.max_ms
        )
    }
}

/// The points of the edges, in order: a curve's start and its segments' ends.
fn edge_points(edges: &[Edge], out: &mut Vec<[f64; 2]>) {
    for edge in edges {
        match edge {
            Edge::Line { points, .. } | Edge::Hairline { points } => out.extend(points),
            Edge::Curves {
                start, segments, ..
            } => {
                out.push(*start);
                out.extend(segments.iter().map(|s| s[2]));
            }
            _ => {}
        }
    }
}

/// The whole page with no budget, `strokes`, t 0.1, best of 2; the edge points of the first run.
fn whole(geometry: &PageGeometry, strokes: StrokeAs) -> (Rate, Vec<[f64; 2]>) {
    let mut query = Query::default();
    query.strokes = strokes;
    query.budget = None;
    let mut points = Vec::new();
    let start = Instant::now();
    let answer = geometry
        .edges(&query, &mut |hit: Hit<'_>| {
            edge_points(&hit.edges, &mut points);
            Flow::Continue
        })
        .expect("a query");
    let first = ms(start.elapsed());
    let (_, second) = run(geometry, &query);
    let mut rate = Rate::default();
    rate.add(&answer, first.min(ms(second)));
    (rate, points)
}

fn sum(geometry: &PageGeometry, queries: &[Query]) -> Rate {
    let mut rate = Rate::default();
    for query in queries {
        let (answer, time) = run(geometry, query);
        rate.add(&answer, ms(time));
    }
    rate
}

/// 10 x 10 circles of radius 8.5 pt over `media`, t 0.05, `DEFAULT_BUDGET`.
fn circles(media: [f64; 4]) -> Vec<Query> {
    let at = |a: f64, z: f64, k: u32| a + (z - a) * (f64::from(k) + 0.5) / 10.0;
    let mut out = Vec::new();
    for j in 0..10 {
        for i in 0..10 {
            let center = [at(media[0], media[2], i), at(media[1], media[3], j)];
            out.push(circle(center, Some(DEFAULT_BUDGET)));
        }
    }
    out
}

/// 8 x 8 rectangle tiles of `media`, t 0.1, a budget of 8 ms.
fn tiles(media: [f64; 4]) -> Vec<Query> {
    let at = |a: f64, z: f64, k: u32| a + (z - a) * f64::from(k) / 8.0;
    let mut out = Vec::new();
    for j in 0..8 {
        for i in 0..8 {
            let mut query = Query::default();
            query.region = Region::Rect([
                at(media[0], media[2], i),
                at(media[1], media[3], j),
                at(media[0], media[2], i + 1),
                at(media[1], media[3], j + 1),
            ]);
            query.budget = Some(8 * WORK_PER_MS);
            out.push(query);
        }
    }
    out
}

/// View's strips (design "P1 form"): 25 of them on the points `k * P / 25` of `points`, each the
/// axis-aligned box of a 48 x 14 px rectangle turned by `angle` degrees, t 0.25 px, at `ppi`.
fn strips(points: &[[f64; 2]], ppi: f64, angle: f64) -> Vec<Query> {
    let px = 72.0 / ppi;
    let (sin, cos) = angle.to_radians().sin_cos();
    let (w, h) = (24.0 * px, 7.0 * px);
    let (hx, hy) = (w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs());
    (0..25)
        .filter_map(|k| points.get(k * points.len() / 25))
        .map(|c| {
            let mut query = Query::default();
            query.region = Region::Rect([c[0] - hx, c[1] - hy, c[0] + hx, c[1] + hy]);
            query.tolerance = 0.25 * px;
            query
        })
        .collect()
}

/// The shapes of the K-row whose rates over the batch are held to a factor of 3; the strips at
/// 600 ppi to 3.3 (the coordinator's rulings after run 4: 3.04x, 3.11x and 3.22x measured).
const PPI: [f64; 3] = [50.0, 150.0, 600.0];
const ANGLES: [f64; 2] = [0.0, 24.0];

/// The rows of one batch page, printed; its rates by shape for the targets.
fn batch_page(index: usize, geometry: &PageGeometry, media: [f64; 4]) -> Vec<(String, Rate)> {
    let mut rows = Vec::new();
    let (w, points) = whole(geometry, StrokeAs::Outline);
    rows.push(("W".to_owned(), w));
    rows.push(("WP".to_owned(), whole(geometry, StrokeAs::Path).0));
    rows.push(("C".to_owned(), sum(geometry, &circles(media))));
    let t = sum(geometry, &tiles(media));
    println!("P{index:02} T: {t}");
    rows.push(("T".to_owned(), t));
    for ppi in PPI {
        for angle in ANGLES {
            let rate = sum(geometry, &strips(&points, ppi, angle));
            rows.push((format!("V{ppi}/{angle}"), rate));
        }
    }
    for (shape, rate) in &rows {
        if shape != "T" {
            println!("P{index:02} {shape}: {rate}");
        }
    }
    rows
}

/// A page of one fill: `path` and its operator.
fn one_fill(path: &str, op: &str) -> PageGeometry {
    let doc = page(&format!("0 g {path} {op}\n"));
    let page1 = doc.page(1).expect("page 1").expect("page");
    PageGeometry::new(&doc, &page1, &Options::default()).expect("a walk")
}

/// The star polygon {n/((n-1)/2)} of radius 250 pt at the page's centre.
fn star(n: u64) -> String {
    let m = (n - 1) / 2;
    let mut out = String::new();
    for k in 0..n {
        let a = std::f64::consts::TAU * ((k * m) % n) as f64 / n as f64;
        let op = if k == 0 { "m" } else { "l" };
        let _ = write!(
            out,
            "{:.4} {:.4} {op} ",
            297.5 + 250.0 * a.cos(),
            421.0 + 250.0 * a.sin()
        );
    }
    out.push('h');
    out
}

/// 360 triangles at the page's centre, each to two points 0.5 degrees apart at radius 250 pt.
fn sunburst() -> String {
    let mut out = String::new();
    let p = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        (297.5 + 250.0 * c, 421.0 + 250.0 * s)
    };
    for k in 0..360 {
        let (a, b) = (p(f64::from(k)), p(f64::from(k) + 0.5));
        let _ = write!(
            out,
            "297.5 421 m {:.4} {:.4} l {:.4} {:.4} l h ",
            a.0, a.1, b.0, b.1
        );
    }
    out
}

/// 400 parallelograms 200 pt long at 45 degrees, 0.5 pt wide, 1 pt apart.
fn stripes() -> String {
    let d = 200.0 / std::f64::consts::SQRT_2;
    let mut out = String::new();
    for k in 0..400 {
        let x = 20.0 + f64::from(k);
        let _ = write!(
            out,
            "{x:.4} 300 m {:.4} 300 l {:.4} {:.4} l {:.4} {:.4} l h ",
            x + 0.5,
            x + 0.5 + d,
            300.0 + d,
            x + d,
            300.0 + d
        );
    }
    out
}

/// `rate` within a factor `k` of `WORK_PER_MS`.
fn near(rate: f64, k: f64) -> bool {
    let unit = WORK_PER_MS as f64;
    rate >= unit / k && rate <= unit * k
}

/// The synthetic rows: T8 printed, S and N asserted (misses to `misses`).
fn synthetic(misses: &mut Vec<String>) {
    let doc = page(&dense());
    let page1 = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page1, &Options::default()).expect("a walk");
    let (w, _) = whole(&geometry, StrokeAs::Outline);
    println!("T8 W: {w}");
    println!(
        "T8 C: {}",
        sum(&geometry, &circles([0.0, 0.0, 595.0, 842.0]))
    );
    for n in [201, 601] {
        let (w, _) = whole(&one_fill(&star(n), "f*"), StrokeAs::Outline);
        println!("S n {n} W: {w}");
        if !near(w.per_ms(), 10.0) {
            misses.push(format!("S n {n}: {:.0} units/ms", w.per_ms()));
        }
    }
    for (name, path) in [("sunburst", sunburst()), ("stripes", stripes())] {
        let geometry = one_fill(&path, "f");
        let (w, _) = whole(&geometry, StrokeAs::Outline);
        println!("N {name} W: {w}");
        if !near(w.per_ms(), 10.0) {
            misses.push(format!("N {name}: {:.0} units/ms", w.per_ms()));
        }
        if w.work > DEFAULT_BUDGET {
            misses.push(format!("N {name}: work {} over DEFAULT_BUDGET", w.work));
        }
        if name == "sunburst" {
            let (answer, time) = run(&geometry, &circle([297.5, 421.0], Some(DEFAULT_BUDGET)));
            println!("N {name} centre: {answer:?}, {:.2} ms", ms(time));
            if !matches!(answer, Answer::Done { .. }) {
                misses.push(format!("N {name}: the centre circle gave up"));
            }
        }
    }
}

/// The batch's top-level PDFs in byte order of their names.
fn batch(dir: &str) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the batch directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort_by(|a, b| {
        let name = |p: &PathBuf| p.file_name().map(|n| n.as_encoded_bytes().to_vec());
        name(a).cmp(&name(b))
    });
    files
}

#[test]
#[ignore = "timing: release only"]
fn budget_tracks_time() {
    let mut misses = Vec::new();
    synthetic(&mut misses);
    let Ok(dir) = std::env::var("IFPDF_GEOMETRY_BATCH") else {
        println!("IFPDF_GEOMETRY_BATCH is not set: the batch rows are skipped");
        assert!(misses.is_empty(), "{}", misses.join("\n"));
        return;
    };
    let mut by_shape: Vec<(String, Vec<f64>)> = Vec::new();
    let mut slowest_tile: f64 = 0.0;
    for (index, path) in batch(&dir).iter().enumerate() {
        let bytes = std::fs::read(path).expect("a batch file");
        let Ok(doc) = Document::open(Bytes::from(bytes), &ifpdf_model::Limits::default()) else {
            println!("P{index:02}: not opened");
            continue;
        };
        let Some(Ok(page1)) = doc.page(1) else {
            println!("P{index:02}: no page 1");
            continue;
        };
        let m = page1.media_box();
        let media = [m.left, m.bottom, m.right, m.top];
        let Ok(geometry) = PageGeometry::new(&doc, &page1, &Options::default()) else {
            println!("P{index:02}: not walked");
            continue;
        };
        for (shape, rate) in batch_page(index, &geometry, media) {
            if shape == "T" {
                slowest_tile = slowest_tile.max(rate.max_ms);
                continue;
            }
            if rate.ms < 1.0 {
                continue;
            }
            match by_shape.iter_mut().find(|(s, _)| *s == shape) {
                Some((_, rates)) => rates.push(rate.per_ms()),
                None => by_shape.push((shape, vec![rate.per_ms()])),
            }
        }
    }
    let mut pooled = Vec::new();
    for (shape, rates) in &by_shape {
        let lo = rates.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = rates.iter().copied().fold(0.0, f64::max);
        println!(
            "{shape}: {} rows, {lo:.0} to {hi:.0} units/ms, {:.2}x",
            rates.len(),
            hi / lo
        );
        let factor = if shape.starts_with("V600/") { 3.3 } else { 3.0 };
        if hi > factor * lo {
            misses.push(format!("{shape}: {lo:.0} to {hi:.0} units/ms"));
        }
        pooled.extend(rates);
    }
    pooled.sort_by(f64::total_cmp);
    if let (Some(lo), Some(hi)) = (pooled.first(), pooled.last()) {
        let median = pooled[pooled.len() / 2];
        println!(
            "pooled: {} rows, {lo:.0} to {hi:.0} units/ms, {:.2}x, median {median:.0}",
            pooled.len(),
            hi / lo
        );
        if hi > &(4.0 * lo) {
            misses.push(format!("pooled: {lo:.0} to {hi:.0} units/ms"));
        }
        if !near(median, 1.5) {
            misses.push(format!("pooled median: {median:.0} units/ms"));
        }
    }
    println!("T: the slowest tile {slowest_tile:.2} ms");
    if slowest_tile > 20.0 {
        misses.push(format!("T: a tile of {slowest_tile:.2} ms"));
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
