//! T7 `bounded`: one test per code path of the bounds of `PageGeometry::new`, `ink`, `edges`
//! and `piece_info`.
mod support;

use ifpdf_geometry::{
    Answer, DEFAULT_BUDGET, Edge, Error, Flow, Hit, InkPaths, Options, PageGeometry, Part, Query,
    Region, Ring, StrokeAs, TreeOptions, Warning, piece_info,
};
use ifpdf_host::Cancel;
use ifpdf_model::Document;
use support::{circle, open, s1, stream, with_content};

fn walk(doc: &Document, options: &Options) -> Result<PageGeometry, Error> {
    let page = doc.page(1).expect("page 1").expect("page");
    PageGeometry::new(doc, &page, options)
}

fn codes(warnings: &[Warning]) -> Vec<&'static str> {
    warnings.iter().map(|w| w.code).collect()
}

fn ask(geometry: &PageGeometry, query: &Query) -> Result<Answer, Error> {
    geometry.edges(query, &mut |_: Hit<'_>| Flow::Continue)
}

#[test]
fn limits_of_the_walk_and_of_ink() {
    let mut options = Options::default();
    options.limits.objects = 2;
    assert_eq!(
        walk(&s1(), &options).expect_err("objects").code(),
        "geometry.limit"
    );
    let mut options = Options::default();
    options.limits.points = 10;
    assert_eq!(
        walk(&s1(), &options).expect_err("points").code(),
        "geometry.limit"
    );
    // Each distinct list counts its ink and each 16 bytes of its name; a list met again counts
    // nothing. 20 rectangles of at most 5 points, room for 5 lists.
    let name = "n".repeat(60_000);
    let shapes = |tint: &dyn Fn(u32) -> f64| {
        let content: String = (0..20)
            .map(|k| format!("/L cs {} scn 0 0 9 9 re f\n", tint(k)))
            .collect();
        open(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R /Resources << \
                 /ColorSpace << /L [/Separation /{name} /DeviceCMYK << /FunctionType 2 \
                 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 0 1] /N 1 >>] >> >> >>"
            )
            .into_bytes(),
            stream("", content.as_bytes()),
        ])
    };
    let mut options = Options::default();
    options.limits.points = 5 * (1 + 60_000 / 16) + 20 * 5;
    let error = walk(&shapes(&|k| f64::from(k) / 20.0), &options).expect_err("20 names");
    assert_eq!(error.code(), "geometry.limit");
    let geometry = walk(&shapes(&|_| 0.5), &options).expect("one list");
    assert_eq!(geometry.objects().len(), 20);
    // 20 cells painted by the page. Where each paints with the one before, the unions read 210
    // records; the paths and the lists are those of cells apart.
    let cells = |nested: bool| {
        let named = |cells: std::ops::Range<usize>| -> String {
            let names = cells.map(|at| format!("/P{at} {} 0 R ", 5 + at));
            format!("/Pattern << {} >>", names.collect::<String>())
        };
        let paint = |at: usize| format!("/Pattern cs /P{at} scn 0 0 9 9 re f\n");
        let mut objects = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R /Resources \
                 << {} >> >>",
                named(0..20)
            )
            .into_bytes(),
            stream("", (0..20).map(paint).collect::<String>().as_bytes()),
        ];
        objects.extend((0..20).map(|at| {
            let (used, content) = match at {
                1.. if nested => (at - 1..at, paint(at - 1)),
                _ => (0..0, String::from("0 0 9 9 re f")),
            };
            stream(
                &format!(
                    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] \
                     /XStep 9 /YStep 9 /Resources << {} >>",
                    named(used)
                ),
                content.as_bytes(),
            )
        }));
        open(&objects)
    };
    let mut options = Options::default();
    options.limits.points = 209;
    walk(&cells(false), &options).expect("cells apart");
    let Err(Error::Limit { what, .. }) = walk(&cells(true), &options) else {
        panic!("210 records");
    };
    assert_eq!(what, "inks and links of the pattern cells of the page");
    let mut options = Options::default();
    options.limits.flattened = 10;
    let geometry = walk(&s1(), &options).expect("a walk");
    let error = geometry
        .ink(b"X", 0.1, &Cancel::new())
        .expect_err("flattened");
    assert_eq!(error.code(), "geometry.limit");
}

/// A page with a `/PieceInfo` of one entry.
fn piece_page() -> Document {
    open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] \
           /PieceInfo << /App << /Private 1 >> >> >>"
            .to_vec(),
    ])
}

#[test]
fn the_cancel_flag() {
    let cancel = Cancel::new();
    cancel.cancel();
    let mut options = Options::default();
    options.cancel = cancel.clone();
    assert_eq!(
        walk(&s1(), &options).expect_err("new").code(),
        "geometry.cancelled"
    );
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let error = geometry.ink(b"X", 0.1, &cancel).expect_err("ink");
    assert_eq!(error.code(), "geometry.cancelled");
    let mut query = Query::default();
    query.cancel = cancel.clone();
    let error = ask(&geometry, &query).expect_err("edges");
    assert_eq!(error.code(), "geometry.cancelled");
    let doc = piece_page();
    let page = doc.page(1).expect("page 1").expect("page");
    let mut options = TreeOptions::default();
    options.cancel = cancel;
    let error = piece_info(&doc, &page, &options).expect_err("piece_info");
    assert_eq!(error.code(), "geometry.cancelled");
}

#[test]
fn tolerances() {
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let doc = piece_page();
    let page = doc.page(1).expect("page 1").expect("page");
    for t in [0.0, -1.0, f64::NAN] {
        let error = geometry.ink(b"X", t, &Cancel::new()).expect_err("ink");
        assert_eq!(error.code(), "geometry.options", "ink at {t}");
        let mut options = TreeOptions::default();
        options.tolerance = t;
        let error = piece_info(&doc, &page, &options).expect_err("piece_info");
        assert_eq!(error.code(), "geometry.options", "piece_info at {t}");
        let mut query = Query::default();
        query.tolerance = t;
        let error = ask(&geometry, &query).expect_err("edges");
        assert_eq!(error.code(), "geometry.options", "edges at {t}");
    }
    // Below the floor: the larger side of /MediaBox (400 pt) / 2^20.
    let found = geometry.ink(b"X", 1e-9, &Cancel::new()).expect("ink");
    assert_eq!(found.tolerance, 400.0 / f64::from(1u32 << 20));
    assert_eq!(codes(&found.warnings), ["geometry.tolerance"]);
    let mut query = Query::default();
    query.tolerance = 1e-9;
    let mut tolerances = Vec::new();
    let answer = geometry
        .edges(&query, &mut |hit: Hit<'_>| {
            tolerances.push(hit.tolerance);
            Flow::Continue
        })
        .expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert_eq!(codes(answer.warnings()), ["geometry.tolerance"]);
    assert!(
        tolerances
            .iter()
            .all(|t| *t >= 400.0 / f64::from(1u32 << 20))
    );
}

#[test]
fn query_regions_and_budget() {
    let geometry = walk(&s1(), &Options::default()).expect("a walk");
    let bad = [
        Region::Rect([10.0, 0.0, 5.0, 10.0]),
        Region::Rect([0.0, 10.0, 10.0, 5.0]),
        Region::Rect([0.0, 0.0, f64::INFINITY, 10.0]),
        Region::Circle {
            center: [10.0, 10.0],
            radius: -1.0,
        },
        Region::Circle {
            center: [10.0, 10.0],
            radius: f64::NAN,
        },
        Region::Circle {
            center: [f64::NAN, 10.0],
            radius: 1.0,
        },
    ];
    for region in bad {
        let mut query = Query::default();
        query.region = region;
        let error = ask(&geometry, &query).expect_err("a region");
        assert_eq!(error.code(), "geometry.options", "{region:?}");
    }
    // A number the page does not have, a list of nothing.
    let mut query = Query::default();
    query.objects = Some(vec![0, geometry.objects().len()]);
    let error = ask(&geometry, &query).expect_err("an unknown object");
    assert_eq!(error.code(), "geometry.options");
    query.objects = Some(Vec::new());
    let answer = ask(&geometry, &query).expect("edges");
    assert!(matches!(answer, Answer::Done { work: 0, .. }), "{answer:?}");
    let mut query = Query::default();
    query.budget = Some(1);
    let answer = ask(&geometry, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    query.budget = None;
    let answer = ask(&geometry, &query).expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert!(answer.work() > 1, "the page's work {}", answer.work());
    // The stroker's dash pieces outside the query are charged. Ten lines of `[0.001 0.001]`
    // across the page, a small circle at their start, the default budget.
    let content: String = (0..10)
        .map(|k| {
            let y = 100.0 + 0.6 * f64::from(k);
            format!("q 0.5 w [0.001 0.001] 0 d 10 {y} m 390 {y} l S Q\n")
        })
        .collect();
    let fine = walk(&with_content(&content), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Circle {
        center: [5.0, 103.0],
        radius: 5.2,
    };
    query.tolerance = 0.05;
    let answer = ask(&fine, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    // The flattening stops at the budget left. 2 000 closed cubics through the circle's centre
    // with control points 70 000 pt away, each about 1 800 steps near it.
    let mut content = String::from("q 1 0 0 1 200 150 cm\n");
    content.push_str(&"0 0 m 70000 70000 -70000 70000 0 0 c h\n".repeat(2_000));
    content.push_str("f Q\n");
    let loops = walk(&with_content(&content), &Options::default()).expect("a walk");
    query.region = Region::Circle {
        center: [200.0, 150.0],
        radius: 8.5,
    };
    let answer = ask(&loops, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    assert!(
        answer.work() <= DEFAULT_BUDGET,
        "the work {}",
        answer.work()
    );
    // A stroke whose matrix to the stroker passes single precision (a CTM of 10^40) gives no
    // outline, with one warning. A `Tr 1` text under a singular CTM is not on the page, so
    // nothing of it is left out.
    let content = "q 1e20 0 0 1e20 0 0 cm 1e20 0 0 1e20 0 0 cm 1e-37 w /CX CS 1 SCN \
                   0 0 m 2e-38 2e-38 l S Q \
                   q 1 0 0 0 0 100 cm BT 1 Tr /F 24 Tf /CX CS 1 SCN (A) Tj ET Q";
    let unmade = walk(&with_content(content), &Options::default()).expect("a walk");
    assert_eq!(unmade.objects().len(), 2, "{:?}", unmade.objects());
    let answer = ask(&unmade, &Query::default()).expect("edges");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert_eq!(codes(answer.warnings()), ["geometry.content"]);
    assert!(
        answer.warnings()[0].text.starts_with("1 stroke"),
        "{:?}",
        answer.warnings()
    );
    // The index's candidates are work. 10 000 small fills in the grid cell of a small circle,
    // none within its box, against a budget of 1 000.
    let content = format!("/CX cs 1 scn\n{}", "5 4 0.01 0.01 re f\n".repeat(10_000));
    let crowd = walk(&with_content(&content), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Circle {
        center: [1.0, 1.0],
        radius: 0.1,
    };
    query.budget = Some(1_000);
    let answer = ask(&crowd, &query).expect("edges");
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
}

/// The hits of a query: object, part, edges, tolerance.
type Got = Vec<(u32, Part, Vec<Edge>, f64)>;

fn hits(geometry: &PageGeometry, query: &Query) -> (Answer, Got) {
    let mut got = Vec::new();
    let answer = geometry
        .edges(query, &mut |hit: Hit<'_>| {
            got.push((hit.object.index, hit.part, hit.edges, hit.tolerance));
            Flow::Continue
        })
        .expect("edges");
    (answer, got)
}

/// A closed polygon of `n` vertices of radius `r` around `(x, y)`, as content.
fn polygon(x: f64, y: f64, r: f64, n: u32) -> String {
    let mut out = String::new();
    for k in 0..n {
        let a = std::f64::consts::TAU * f64::from(k) / f64::from(n);
        let op = if k == 0 { "m" } else { "l" };
        out.push_str(&format!(
            "{:.4} {:.4} {op} ",
            x + r * a.cos(),
            y + r * a.sin()
        ));
    }
    out.push('h');
    out
}

/// 200 cubic bumps 2 pt wide along `y`, from x 0 to 400, as content.
fn bumps(y: f64) -> String {
    let mut out = format!("0 {y} m");
    for i in 0..200 {
        let x = 2.0 * f64::from(i);
        out.push_str(&format!(
            " {} {} {} {} {} {y} c",
            x + 0.5,
            y + 10.0,
            x + 1.5,
            y + 10.0,
            x + 2.0
        ));
    }
    out
}

/// At its own work `W` a query is `Done` with the hits of no budget; at `W - 1` it gives up
/// with no hit and `work <= W - 1`; on a page of every case, a budget below the work gives
/// `work <= budget` and a prefix of the hits.
#[test]
fn budget_bounds_are_exact() {
    let clip = circle(160.0, 60.0, 30.0);
    let glyph_clip = circle(240.0, 50.0, 25.0);
    let width20 = format!("q /CX CS 1 SCN 20 w {} S Q", polygon(60.0, 220.0, 3.0, 40));
    let dashed = "q /CX CS 1 SCN 2 w 1 j [10 190] 0 d \
                  0 260 m 100 260 l 200 260 l 300 260 l 400 260 l S Q";
    let path_clip = format!(
        "q {} W n /CX CS 1 SCN 1 w 120 220 m 200 225 l S Q",
        circle(160.0, 220.0, 30.0)
    );
    // SR2: a thin stroke's segments, charged and bounded; the region in the gap between its two
    // subpaths, so it keeps no mark.
    let thin = "q /CX CS 1 SCN 0 w [0.1 0.1] 0 d 0 280 m 95 280 l 105 280 m 400 280 l S Q";
    let thin_region = Region::Circle {
        center: [100.0, 280.0],
        radius: 3.0,
    };
    let both = [StrokeAs::Outline, StrokeAs::Path];
    let cases: Vec<(&str, String, Region, &[StrokeAs])> = vec![
        (
            "a fill of cubics",
            format!("/CX cs 1 scn {} f", circle(60.0, 60.0, 30.0)),
            Region::Page,
            &both[..1],
        ),
        (
            "a fill under a path clip",
            format!("q {clip} W n /CX cs 1 scn 140 40 50 50 re f Q"),
            Region::Page,
            &both[..1],
        ),
        (
            // Text filled under a text clip has no bounds from the walk: its glyph unions under
            // a path clip.
            "text under a path clip",
            format!("q {glyph_clip} W n BT /F 24 Tf /CX cs 1 scn 220 40 Td (Hi) Tj ET Q"),
            Region::Page,
            &both[..1],
        ),
        (
            "a stroke as a path of cubics, mostly chords",
            format!("q /CX CS 1 SCN 1 w {} S Q", bumps(150.0)),
            Region::Rect([100.0, 140.0, 101.0, 170.0]),
            &both[1..],
        ),
        (
            "a stroke of width 20 along a small polygon",
            width20.clone(),
            Region::Page,
            &both,
        ),
        (
            "a dashed stroke with no mark in the region",
            dashed.to_owned(),
            Region::Circle {
                center: [100.0, 260.0],
                radius: 5.0,
            },
            &both,
        ),
        (
            "a thin dashed stroke with no mark in the region",
            thin.to_owned(),
            thin_region,
            &both[..1],
        ),
        (
            "a stroke under a path clip",
            path_clip.clone(),
            Region::Page,
            &both,
        ),
        (
            "an image",
            "q 30 0 0 30 300 200 cm /Im Do Q".to_owned(),
            Region::Page,
            &both[..1],
        ),
    ];
    for (name, content, region, strokes) in &cases {
        let geometry = walk(&with_content(content), &Options::default()).expect("a walk");
        for &stroke_as in *strokes {
            let mut query = Query::default();
            query.region = *region;
            query.strokes = stroke_as;
            query.budget = None;
            let (answer, full) = hits(&geometry, &query);
            assert!(matches!(answer, Answer::Done { .. }), "{name}: {answer:?}");
            let w = answer.work();
            query.budget = Some(w);
            let (answer, got) = hits(&geometry, &query);
            assert!(
                matches!(answer, Answer::Done { work, .. } if work == w),
                "{name} {stroke_as:?} at its work {w}: {answer:?}"
            );
            assert_eq!(got, full, "{name} {stroke_as:?}: the hits at its work");
            query.budget = Some(w - 1);
            let (answer, got) = hits(&geometry, &query);
            assert!(
                matches!(answer, Answer::GaveUp { work, .. } if work < w),
                "{name} {stroke_as:?} at {}: {answer:?}",
                w - 1
            );
            assert!(got.is_empty(), "{name} {stroke_as:?}: a hit past the stop");
        }
    }
    // SR2: the thin stroke's segments are charged, 2 units each, at least one per dash: a subpath
    // of length `l` under `[0.1 0.1]` holds `l / 0.2` dashes, less one for rounding at its end.
    let geometry = walk(&with_content(thin), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = thin_region;
    query.budget = None;
    let (answer, _) = hits(&geometry, &query);
    let dashes: u64 = [95.0_f64, 295.0]
        .iter()
        .map(|l| (l / 0.2).floor() as u64 - 1)
        .sum();
    assert!(
        answer.work() >= 2 * dashes,
        "the thin stroke's work {} under {dashes} dashes at 2 units",
        answer.work()
    );
    let all: String = cases
        .iter()
        .map(|(_, content, ..)| content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let geometry = walk(&with_content(&all), &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.budget = None;
    let (answer, full) = hits(&geometry, &query);
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    let w = answer.work();
    for k in 1..16 {
        let budget = w * k / 16;
        query.budget = Some(budget);
        let (answer, got) = hits(&geometry, &query);
        assert!(answer.work() <= budget, "at {budget}: {answer:?}");
        assert!(
            got.len() <= full.len() && got[..] == full[..got.len()],
            "at {budget}: the hits are not a prefix"
        );
    }
}

/// The content reading (gs mode) repairs a number in exponent form with `pdf.gs_repair`.
fn exponent_read(warnings: &[Warning]) -> bool {
    warnings
        .iter()
        .any(|w| w.code == "pdf.gs_repair" && w.text.starts_with("number in exponent form"))
}

/// Every edge of the rings.
fn edges(ring: &Ring) -> Vec<([f64; 2], [f64; 2])> {
    let mut out: Vec<_> = ring.points.windows(2).map(|w| (w[0], w[1])).collect();
    if ring.closed && ring.points.len() > 1 {
        out.push((ring.points[ring.points.len() - 1], ring.points[0]));
    }
    out
}

fn to_segment(p: [f64; 2], (a, b): ([f64; 2], [f64; 2])) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = dx * dx + dy * dy;
    let s = if len == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len).clamp(0.0, 1.0)
    };
    (p[0] - a[0] - s * dx).hypot(p[1] - a[1] - s * dy)
}

/// Every point of `from`'s edges, sampled every `t`, lies within `t` of `to`'s edges.
fn within(from: &[([f64; 2], [f64; 2])], to: &[([f64; 2], [f64; 2])], t: f64) -> bool {
    from.iter().all(|&(a, b)| {
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / t).ceil().max(1.0) as usize;
        (0..=n).all(|at| {
            let s = at as f64 / n as f64;
            let p = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
            to.iter().any(|edge| to_segment(p, *edge) <= t)
        })
    })
}

/// The one area of ink `X` on a page of `content`, against the polygon `reference`: each boundary
/// within `t` of the other, sampled.
fn area_is(content: &str, reference: &[[f64; 2]]) -> InkPaths {
    let geometry = walk(&with_content(content), &Options::default()).expect("a walk");
    let t = 0.1;
    let found = geometry.ink(b"X", t, &Cancel::new()).expect("ink");
    assert_eq!(found.paths.len(), 1, "{content}");
    let area = &found.paths[0].area;
    assert_eq!(area.len(), 1, "{area:?}");
    assert!(area[0].holes.is_empty());
    let got = edges(&area[0].outer);
    let want: Vec<_> = reference
        .iter()
        .zip(reference.iter().cycle().skip(1))
        .map(|(a, b)| (*a, *b))
        .collect();
    assert!(within(&got, &want, t), "{content}: {area:?}");
    assert!(within(&want, &got, t), "{content}: {area:?}");
    assert!(
        exponent_read(geometry.warnings()),
        "{:?}",
        geometry.warnings()
    );
    found
}

#[test]
fn far_geometry_is_cut_to_the_working_box() {
    // A CTM overflowing to infinity: the object is dropped.
    let content = format!(
        "q {} /CX cs 1 scn 0 0 1 1 re f Q /CX cs 1 scn 10 10 5 5 re f",
        "1e38 0 0 1e38 0 0 cm ".repeat(9)
    );
    let geometry = walk(&with_content(&content), &Options::default()).expect("a walk");
    assert_eq!(geometry.objects().len(), 1);
    assert!(codes(geometry.warnings()).contains(&"geometry.content"));
    assert!(exponent_read(geometry.warnings()));
    // A stroke at a point whose CTM (entries 10^180) overflows the reach: dropped.
    let content = format!(
        "q {} /CX CS 1 SCN 0 0 m 0 0 l S Q /CX cs 1 scn 10 10 5 5 re f",
        "1e15 0 0 1e15 0 0 cm ".repeat(12)
    );
    let geometry = walk(&with_content(&content), &Options::default()).expect("a walk");
    assert_eq!(geometry.objects().len(), 1, "{:?}", geometry.objects());
    assert!(codes(geometry.warnings()).contains(&"geometry.content"));
    // A far point: the part within W, the /MediaBox [0 0 400 300] grown by 400 on each side.
    let content = format!(
        "q {} /CX cs 1 scn 0 0 m 1 0 l 0 1 l h f Q",
        "1e38 0 0 1 0 0 cm ".repeat(8)
    );
    area_is(
        &content,
        &[[0.0, 0.0], [800.0, 0.0], [800.0, 1.0], [0.0, 1.0]],
    );
    // A small fill under a clip whose corners lie 10^9 pt away.
    area_is(
        "-1e9 -1e9 m 2e9 -1e9 l -1e9 2e9 l h W n /CX cs 1 scn 10 10 20 20 re f",
        &[[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]],
    );
    // A cubic with control points 10^12 pt away, its ends outside a 10 pt clip that it crosses
    // near x = 105: within the clip the area is x from 105 to 110.
    area_is(
        "100 100 10 10 re W n /CX cs 1 scn 105 95 m 105 1e12 115 1e12 115 95 c h f",
        &[
            [105.0, 100.0],
            [110.0, 100.0],
            [110.0, 110.0],
            [105.0, 110.0],
        ],
    );
    // The same cubic in a form of /PieceInfo, flattened with no working box, takes 2^20
    // steps: one `geometry.tolerance` warning for the call.
    let far = "105 95 m 105 1000000000000 115 1000000000000 115 95 c S";
    let doc = open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] \
           /PieceInfo << /App << /Private 4 0 R >> >> >>"
            .to_vec(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
            far.as_bytes(),
        ),
    ]);
    let page = doc.page(1).expect("page 1").expect("page");
    let found = piece_info(&doc, &page, &TreeOptions::default()).expect("a tree");
    assert_eq!(codes(&found.warnings), ["geometry.tolerance"]);
}

#[test]
fn broken_content_never_panics() {
    let doc = open(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 300] /Contents 4 0 R \
           /Resources << /XObject << /Self 5 0 R >> >> >>"
            .to_vec(),
        stream(
            "",
            b"q q 0 0 10 10 re f Q Q Q Q foo 1 (x) re f /Self Do 5 5 m 9 9 l S",
        ),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 50 50] \
             /Resources << /XObject << /Self 5 0 R >> >>",
            b"0 0 5 5 re f /Self Do",
        ),
    ]);
    match walk(&doc, &Options::default()) {
        Ok(geometry) => {
            assert!(!geometry.warnings().is_empty());
            let _ = geometry.ink(b"Black", 0.1, &Cancel::new());
        }
        Err(error) => assert!(!error.code().is_empty()),
    }
}

/// A dash of eight numbers or more counts one point for each eight, once for each array, and is
/// work of a query. A form that sets one of 10 000 numbers and is painted 50 times passes a bound
/// that one such dash and 1 000 strokes keep within.
#[test]
fn a_long_dash_is_counted() {
    let dash = |numbers: usize| format!("[{}] 0 d", "1 ".repeat(numbers));
    let mut options = Options::default();
    options.limits.points = 10_000;
    let strokes = "0 0 m 99 9 l S\n".repeat(1_000);
    let shared = with_content(&format!("{}\n{strokes}", dash(10_000)));
    let geometry = walk(&shared, &options).expect("one dash");
    assert_eq!(geometry.objects().len(), 1_000);
    let page = |content: &str, form: &str| {
        open(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 99 99] /Contents 4 0 R \
               /Resources << /XObject << /Fm 5 0 R >> >> >>"
                .to_vec(),
            stream("", content.as_bytes()),
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 99 99]",
                form.as_bytes(),
            ),
        ])
    };
    let form = format!("{} 0 0 m 99 9 l S", dash(10_000));
    let error = walk(&page(&"/Fm Do\n".repeat(50), &form), &options).expect_err("50 dashes");
    assert_eq!(error.code(), "geometry.limit");
    // The same marks from a dash of two numbers and from one of 10 000.
    let work = |numbers: usize| {
        let doc = page(&format!("{} 0 9 m 99 9 l S", dash(numbers)), "");
        let geometry = walk(&doc, &Options::default()).expect("a walk");
        ask(&geometry, &Query::default()).expect("edges").work()
    };
    let (short, long) = (work(2), work(10_000));
    assert!(long >= short + 10_000 / 8, "{long} against {short}");
}

/// A comb of `teeth` teeth between x 0 and 380, each from y 0 to 100, as the clip `W n`.
fn comb(teeth: usize) -> String {
    let step = 380.0 / teeth as f64;
    let mut out = String::from("0 -10 m ");
    for k in 0..teeth {
        let x = step * k as f64;
        out.push_str(&format!(
            "{x:.4} 0 l {x:.4} 100 l {0:.4} 100 l {0:.4} 0 l ",
            x + step / 2.0
        ));
    }
    out.push_str("380 -10 l h W n\n");
    out
}

/// The spans a clip cuts a line into count in `Limits::flattened`, and their sweep is work past
/// one free part of 65 536 units for the whole query.
#[test]
fn the_spans_of_a_clip_are_bounded() {
    let lines = |teeth: usize, lines: usize| {
        let content: String = (0..lines)
            .map(|k| {
                let y = 10.0 + 80.0 * k as f64 / lines as f64;
                format!("-5 {y:.5} m 395 {y:.5} l S\n")
            })
            .collect();
        with_content(&format!("q {}/CX CS 1 SCN\n{content}Q", comb(teeth)))
    };
    // 10 lines of some 2 000 spans each over a bound of 10 000 points, which the comb itself keeps.
    let mut options = Options::default();
    options.limits.flattened = 10_000;
    let ink = |count| {
        walk(&lines(1_000, count), &options)
            .expect("a walk")
            .ink(b"X", 0.1, &Cancel::new())
    };
    assert_eq!(ink(1).expect("one line").paths.len(), 1);
    let error = ink(10).expect_err("the spans");
    assert_eq!(error.code(), "geometry.limit");
    // A line over a comb of 10 teeth: 21 spans, 20 edges in the range of its y, 20 near it.
    let sweep = 40 * 5;
    let work = |count| {
        let geometry = walk(&lines(10, count), &Options::default()).expect("a walk");
        let mut query = Query::default();
        query.strokes = StrokeAs::Path;
        query.budget = None;
        ask(&geometry, &query).expect("edges").work()
    };
    // Within the free part a line takes what it takes without its sweep.
    let line = (work(20) - work(10)) / 10;
    let count = 400;
    let (half, whole) = (work(count), work(2 * count));
    println!("a line {line}, its sweep {sweep}, {count} lines {half}, twice as many {whole}");
    assert!(
        whole - half >= count as u64 * (line + sweep),
        "{whole} against {half}"
    );
}
