//! A line along the slanted edges of a clip gives the part inside, in every question that cuts
//! lines to a clip: `ink`, `edges` and `extent`.
mod support;

use ifpdf_geometry::{
    Edge, ExtentQuery, Flow, Hit, Options, PageGeometry, Query, Region, StrokeAs,
};
use support::with_content;

fn page(content: &str) -> PageGeometry {
    let doc = with_content(content);
    let page = doc.page(1).expect("page 1").expect("a page");
    PageGeometry::new(&doc, &page, &Options::default()).expect("a prepared page")
}

/// The path of a comb of 3 teeth of width 1 at distance 1, from a foot at y -1 to tops at y 8, each
/// of its points by `at`.
fn comb(at: impl Fn(f64, f64) -> [f64; 2]) -> String {
    let mut points = vec![at(0.0, -1.0)];
    for x in [0.0, 2.0, 4.0] {
        points.extend([at(x, 0.0), at(x, 8.0), at(x + 1.0, 8.0), at(x + 1.0, 0.0)]);
    }
    points.push(at(6.0, -1.0));
    polygon(&points)
}

fn polygon(points: &[[f64; 2]]) -> String {
    let steps = points.iter().enumerate().map(|(k, [x, y])| {
        let step = if k == 0 { "m" } else { "l" };
        format!("{x} {y} {step} ")
    });
    steps.collect::<String>() + "h"
}

fn line([a, b]: [[f64; 2]; 2]) -> String {
    format!("{} {} m {} {} l", a[0], a[1], b[0], b[1])
}

fn length(points: &[[f64; 2]]) -> f64 {
    let steps = points.windows(2);
    steps
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// The length of the edges a query gives: lines and hairlines, nothing else.
fn edges(geometry: &PageGeometry, query: &Query) -> f64 {
    let mut sum = 0.0;
    let answer = geometry.edges(query, &mut |hit: Hit<'_>| {
        for edge in &hit.edges {
            let (Edge::Line { points, .. } | Edge::Hairline { points }) = edge else {
                panic!("{edge:?}");
            };
            sum += length(points);
        }
        Flow::Continue
    });
    answer.expect("an answer");
    sum
}

/// The box of the marks, curves and strokes at a tolerance of 0.01.
fn extent(content: &str) -> Option<[f64; 4]> {
    let doc = with_content(content);
    let page = doc.page(1).expect("page 1").expect("a page");
    let geometry = PageGeometry::for_extent(&doc, &page, &Options::default());
    let mut query = ExtentQuery {
        region: [0.0, 0.0, 400.0, 300.0],
        lines: [0.0, 0.0, 399.99, 299.99],
        tolerance: 0.01,
        white: &mut |_, _| false,
        cancel: ifpdf_host::Cancel::new(),
    };
    let found = geometry.expect("a prepared page").extent(&mut query);
    found.expect("a box").bounds
}

fn near(found: Option<[f64; 4]>, want: [f64; 4], off: f64) -> bool {
    found.is_some_and(|b| b.iter().zip(want).all(|(a, b)| (a - b).abs() <= off))
}

/// T2: each place that cuts a line to a clip, in whole numbers.
#[test]
fn a_line_along_slanted_clip_edges_is_the_part_inside() {
    let at = |x: f64, y: f64| [20.0 + 7.0 * x, 37.0 + 3.0 * x + y];
    let unit = 58.0f64.sqrt();
    let clip = comb(at);
    let stroke = line([at(-100.0, 8.0), at(186.0, 8.0)]);
    let path = page(&format!("q {clip} W n /CX CS 1 SCN {stroke} S Q"));
    let thin = page(&format!("q {clip} W n /CX CS 1 SCN 0 w {stroke} S Q"));
    let ink = path
        .ink(b"X", 0.1, &ifpdf_host::Cancel::new())
        .expect("the ink");
    let ink = ink.paths.iter().flat_map(|path| &path.lines);
    let mut as_path = Query::default();
    as_path.strokes = StrokeAs::Path;
    let mut in_circle = as_path.clone();
    in_circle.region = Region::Circle {
        center: at(3.5, 8.0),
        radius: 2.6 * unit,
    };
    let fill = line([at(-1.0, 8.0), at(6.0, 8.0)]);
    let found = extent(&format!("q {clip} W n 0 g {fill} f Q"));
    let lengths = [
        ("ink", ink.map(|line| length(&line.points)).sum(), 3.0),
        ("edges as path", edges(&path, &as_path), 3.0),
        ("edges as outline", edges(&thin, &Query::default()), 3.0),
        ("edges in a circle", edges(&path, &in_circle), 2.1),
    ];
    println!("{lengths:?}, in units of {unit}; {found:?}");
    for (name, found, want) in lengths {
        assert!((found - want * unit).abs() < 1e-3, "{name}: {found} pt");
    }
    assert!(near(found, [20.0, 45.0, 55.0, 60.0], 1e-3), "{found:?}");
}

/// T3: the boundary of a thin line holds the rounding of the stroker, and no more than the tolerance.
#[test]
fn a_thin_line_along_slanted_clip_edges_is_the_part_inside() {
    let thin = |cm: &str, clip: &str, stroke: [[f64; 2]; 2]| {
        let stroke = line(stroke);
        format!("q {cm} cm {clip} W n /CX CS 1 SCN 0 w {stroke} S Q")
    };
    let at = |shift: f64| move |x: f64, y: f64| [shift + x, shift + y];
    // (c) The box, where the clip and the line end far from the origin.
    let (shift, place) = (2000.0, at(2000.0));
    let found = extent(&thin(
        "6.49519 3.75 -2 3.4641 -8930.38 -14368.2",
        &comb(place),
        [[shift + 6.0, shift + 8.0], [shift - 1.0, shift + 8.0]],
    ));
    // (a)
    let place = at(200.0);
    let content = thin(
        "7.12 3.33 -1.31 5.17 -1051.63 -1639.82",
        &comb(place),
        [place(-1.0, 8.0), place(6.0, 8.0)],
    );
    let along = edges(&page(&content), &Query::default());
    // (b) A line 3.2 pt outside, where single precision is a whole point.
    let far = 8_388_608.0;
    let moved = |p: [f64; 2]| p.map(|v| v + far);
    let content = thin(
        &format!("1 0 0 1 {} {}", -far, -far),
        &polygon(&[[40.0, 40.0], [200.0, 160.0], [200.0, 40.0]].map(moved)),
        [[40.0, 44.0], [200.0, 164.0]].map(moved),
    );
    let outside = edges(&page(&content), &Query::default());
    // (d) Along the level top of an L, where the line comes to lie just outside the clip's box.
    let corners = [
        [50.0, 40.0],
        [90.0, 40.0],
        [90.0, 60.0],
        [70.0, 60.0],
        [70.0, 80.0],
        [50.0, 80.0],
    ];
    let top = extent(&thin(
        "0.3374 0 0 0.3374 3.87 16.504",
        &polygon(&corners),
        [[45.0, 80.0], [75.0, 80.0]],
    ));
    println!("(a) {along} pt, (b) {outside} pt, (c) {found:?}, (d) {top:?}");
    let want = 3.0 * 7.12f64.hypot(3.33);
    assert!((along - want).abs() < 1e-3, "(a) {along} pt, not {want}");
    assert!(outside == 0.0, "(b) {outside} pt");
    let want = [44.0, 87.7128, 76.47595, 106.4628];
    assert!(near(found, want, 8e-4), "(c) {found:?}, not {want:?}");
    let want = [20.74, 43.496, 27.488, 43.496];
    assert!(near(top, want, 1e-3), "(d) {top:?}, not {want:?}");
}
