//! T4 `outline_vs_plate` and T5 `regions_agree`: item 3 against the engine's plate of the ink at
//! 144 ppi, and its regions against each other and against item 1.
mod support;

use std::collections::{BTreeMap, HashMap};

use ifpdf_geometry::{
    Answer, Edge, Flow, Hit, Kind, Object, Options, PageGeometry, Part, Query, Region, StrokeAs,
};
use ifpdf_host::Cancel;
use ifpdf_render::Samples;

type Poly = (Vec<[f64; 2]>, bool);
/// A segment `(from, to)`.
type Segment = ([f64; 2], [f64; 2]);

/// The cubic `p0 a b c` flattened by D6 at `t`, its points after `p0`.
fn cubic(p0: [f64; 2], [a, b, c]: [[f64; 2]; 3], t: f64, out: &mut Vec<[f64; 2]>) {
    let d = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (p[0] - 2.0 * q[0] + r[0]).hypot(p[1] - 2.0 * q[1] + r[1])
    };
    let dd = d(p0, a, b).max(d(a, b, c));
    let n = if dd == 0.0 {
        1
    } else {
        (3.0 * dd / (4.0 * t)).sqrt().ceil() as usize
    };
    for i in 1..=n {
        let s = i as f64 / n as f64;
        let u = 1.0 - s;
        let w = [u * u * u, 3.0 * u * u * s, 3.0 * u * s * s, s * s * s];
        out.push([
            w[0] * p0[0] + w[1] * a[0] + w[2] * b[0] + w[3] * c[0],
            w[0] * p0[1] + w[1] * a[1] + w[2] * b[1] + w[3] * c[1],
        ]);
    }
}

/// An edge as a polyline: curves flattened by D6 at `t`.
fn poly(edge: &Edge, t: f64) -> Poly {
    match edge {
        Edge::Line { points, closed } => (points.clone(), *closed),
        Edge::Curves {
            start,
            segments,
            closed,
        } => {
            let mut points = vec![*start];
            let mut at = *start;
            for s in segments {
                cubic(at, *s, t, &mut points);
                at = s[2];
            }
            if *closed && points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
            (points, *closed)
        }
        Edge::Hairline { points } => (points.clone(), false),
        _ => panic!("an unknown edge"),
    }
}

fn segments((points, closed): &Poly) -> Vec<([f64; 2], [f64; 2])> {
    let mut out: Vec<_> = points.windows(2).map(|w| (w[0], w[1])).collect();
    if *closed && points.len() > 2 {
        out.push((points[points.len() - 1], points[0]));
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

/// Every hit of a query, by object and part, as polylines; and the answer.
fn hits(
    geometry: &PageGeometry,
    region: Region,
    strokes: StrokeAs,
    t: f64,
) -> (BTreeMap<(u32, u8), Vec<Poly>>, Answer) {
    let mut query = Query::default();
    query.region = region;
    query.strokes = strokes;
    query.tolerance = t;
    query.budget = None;
    let mut found: BTreeMap<(u32, u8), Vec<Poly>> = BTreeMap::new();
    let answer = geometry
        .edges(&query, &mut |hit: Hit<'_>| {
            let part = match hit.part {
                Part::Fill => 0,
                Part::Stroke => 1,
                _ => 2,
            };
            let list = found.entry((hit.object.index, part)).or_default();
            list.extend(hit.edges.iter().map(|e| poly(e, t)));
            Flow::Continue
        })
        .expect("a query");
    (found, answer)
}

/// The segments of polylines bucketed by cells of 1 pt.
struct Near {
    cells: HashMap<(i64, i64), Vec<Segment>>,
}

impl Near {
    fn new(polys: &[Poly]) -> Near {
        let mut cells: HashMap<(i64, i64), Vec<_>> = HashMap::new();
        for s in polys.iter().flat_map(segments) {
            let (x0, x1) = (
                s.0[0].min(s.1[0]).floor() as i64,
                s.0[0].max(s.1[0]).floor() as i64,
            );
            let (y0, y1) = (
                s.0[1].min(s.1[1]).floor() as i64,
                s.0[1].max(s.1[1]).floor() as i64,
            );
            for x in x0..=x1 {
                for y in y0..=y1 {
                    cells.entry((x, y)).or_default().push(s);
                }
            }
        }
        Near { cells }
    }

    fn distance(&self, p: [f64; 2]) -> f64 {
        let (x, y) = (p[0].floor() as i64, p[1].floor() as i64);
        let mut best = f64::INFINITY;
        for cx in x - 1..=x + 1 {
            for cy in y - 1..=y + 1 {
                for s in self.cells.get(&(cx, cy)).into_iter().flatten() {
                    best = best.min(to_segment(p, *s));
                }
            }
        }
        best
    }
}

fn length(polys: &[Poly]) -> f64 {
    polys
        .iter()
        .flat_map(segments)
        .map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1]))
        .sum()
}

/// Two-way: every point of each side, sampled every `t`, within `t / 100` of the other; the
/// lengths equal within `t`.
fn agree(a: &[Poly], b: &[Poly], t: f64, why: &str) {
    for (from, to, side) in [(a, b, "first"), (b, a, "second")] {
        let near = Near::new(to);
        for (p, q) in from.iter().flat_map(segments) {
            let n = ((q[0] - p[0]).hypot(q[1] - p[1]) / t).ceil().max(1.0) as usize;
            for i in 0..=n {
                let s = i as f64 / n as f64;
                let x = [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s];
                let d = near.distance(x);
                assert!(
                    d <= t / 100.0,
                    "{why}: a point {x:?} of the {side} side is {d} away"
                );
            }
        }
    }
    let (la, lb) = (length(a), length(b));
    assert!((la - lb).abs() <= t, "{why}: lengths {la} and {lb}");
}

/// The parts of the polylines within the closed disc.
fn in_disc(polys: &[Poly], c: [f64; 2], r: f64) -> Vec<Poly> {
    let mut out = Vec::new();
    for poly in polys {
        let mut piece: Vec<[f64; 2]> = Vec::new();
        for (p, q) in segments(poly) {
            let (d, f) = ([q[0] - p[0], q[1] - p[1]], [p[0] - c[0], p[1] - c[1]]);
            let a = d[0] * d[0] + d[1] * d[1];
            let b = 2.0 * (f[0] * d[0] + f[1] * d[1]);
            let cc = f[0] * f[0] + f[1] * f[1] - r * r;
            let disc = b * b - 4.0 * a * cc;
            let span = (a > 0.0 && disc >= 0.0).then(|| {
                let root = disc.sqrt();
                (
                    ((-b - root) / (2.0 * a)).max(0.0),
                    ((-b + root) / (2.0 * a)).min(1.0),
                )
            });
            let at = |s: f64| [p[0] + d[0] * s, p[1] + d[1] * s];
            match span {
                Some((s0, s1)) if s0 <= s1 => {
                    if s0 > 0.0 || piece.last() != Some(&p) {
                        if piece.len() >= 2 {
                            out.push((std::mem::take(&mut piece), false));
                        }
                        piece = vec![at(s0)];
                    }
                    piece.push(at(s1));
                    if s1 < 1.0 {
                        out.push((std::mem::take(&mut piece), false));
                    }
                }
                _ => {
                    if piece.len() >= 2 {
                        out.push((std::mem::take(&mut piece), false));
                    }
                    piece.clear();
                }
            }
        }
        if piece.len() >= 2 {
            out.push((piece, false));
        }
    }
    out
}

/// The index of the object of `kind` whose bounds hold `p`.
fn find(objects: &[Object], kind: Kind, p: [f64; 2]) -> u32 {
    objects
        .iter()
        .find(|o| {
            o.kind == kind
                && o.bounds[0] <= p[0]
                && p[0] <= o.bounds[2]
                && o.bounds[1] <= p[1]
                && p[1] <= o.bounds[3]
        })
        .unwrap_or_else(|| panic!("an object of {kind:?} at {p:?}"))
        .index
}

#[test]
fn outline_vs_plate() {
    let doc = support::s2();
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let t = 0.05;
    let (found, answer) = hits(&geometry, Region::Page, StrokeAs::Outline, t);
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    let objects = geometry.objects();
    // The plate X at 144 ppi.
    let options = ifpdf_render::Options::new(144);
    let device = ifpdf_render::geometry(&page, &options)
        .expect("geometry")
        .value
        .device;
    let plates = ifpdf_render::render(&doc, &page, &options)
        .expect("a render")
        .plates;
    let plane = plates
        .planes
        .iter()
        .find(|p| p.name.as_bytes() == b"X")
        .expect("plate X");
    let painted: Vec<bool> = match &plane.samples {
        Samples::U8(v) => v.iter().map(|v| *v > 0).collect(),
        Samples::U16(v) => v.iter().map(|v| *v > 0).collect(),
    };
    let (width, height) = (plates.width as usize, plates.height as usize);
    let to_device = |p: [f64; 2]| {
        let [a, b, c, d, e, f] = device;
        [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
    };
    // A named exception: the `Tr 1` line (S2's object 13) is left out of the pixel check. T5
    // still checks the line's edges.
    //
    //
    let text_stroke = find(objects, Kind::Text, [20.0, 185.0]);
    assert!(
        objects[text_stroke as usize].stroke.is_some(),
        "the `Tr 1` line"
    );
    let left_out = {
        let b = objects[text_stroke as usize].bounds;
        let corners = [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(to_device);
        let fold = |f: fn(f64, f64) -> f64, k: usize, init: f64| {
            corners.iter().map(|p| p[k]).fold(init, f)
        };
        [
            fold(f64::min, 0, f64::INFINITY) - 2.0,
            fold(f64::min, 1, f64::INFINITY) - 2.0,
            fold(f64::max, 0, f64::NEG_INFINITY) + 2.0,
            fold(f64::max, 1, f64::NEG_INFINITY) + 2.0,
        ]
    };
    // The band: pixel centres within 1 px of any edge.
    let mut band = vec![false; width * height];
    let mut hairlines = Vec::new();
    let mut inside = vec![false; width * height];
    for ((object, part), polys) in &found {
        if *object == text_stroke {
            continue;
        }
        let kind = objects[*object as usize].kind;
        for poly in polys {
            let dev: Poly = (poly.0.iter().map(|p| to_device(*p)).collect(), poly.1);
            for (a, b) in segments(&dev) {
                let (x0, x1) = (
                    a[0].min(b[0]).floor() as i64 - 2,
                    a[0].max(b[0]).ceil() as i64 + 2,
                );
                let (y0, y1) = (
                    a[1].min(b[1]).floor() as i64 - 2,
                    a[1].max(b[1]).ceil() as i64 + 2,
                );
                for row in y0.max(0)..y1.min(height as i64) {
                    for col in x0.max(0)..x1.min(width as i64) {
                        let c = [col as f64 + 0.5, row as f64 + 0.5];
                        if to_segment(c, (a, b)) <= 1.0 {
                            band[row as usize * width + col as usize] = true;
                        }
                    }
                }
            }
            if !poly.1 && *part == 1 {
                hairlines.push(dev.0.clone());
            }
        }
        // The painted area: fills, stroke outlines and image bounds, by scanlines.
        if *part == 2 && kind != Kind::Image {
            continue;
        }
        let dev: Vec<Poly> = polys
            .iter()
            .filter(|p| p.1)
            .map(|p| (p.0.iter().map(|q| to_device(*q)).collect(), true))
            .collect();
        for row in 0..height {
            let y = row as f64 + 0.5;
            let mut cross: Vec<(f64, i32)> = Vec::new();
            for (a, b) in dev.iter().flat_map(segments) {
                if (a[1] <= y) != (b[1] <= y) {
                    let x = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                    cross.push((x, if b[1] > a[1] { 1 } else { -1 }));
                }
            }
            cross.sort_by(|p, q| p.0.total_cmp(&q.0));
            let mut w = 0;
            for pair in cross.windows(2) {
                w += pair[0].1;
                if w != 0 {
                    let (from, to) = ((pair[0].0 - 0.5).ceil().max(0.0), (pair[1].0 - 0.5).ceil());
                    for col in from as usize..(to.max(0.0) as usize).min(width) {
                        inside[row * width + col] = true;
                    }
                }
            }
        }
    }
    let mut compared = 0;
    for i in 0..width * height {
        let c = [(i % width) as f64 + 0.5, (i / width) as f64 + 0.5];
        let out = left_out[0] <= c[0] && c[0] <= left_out[2];
        if band[i] || (out && left_out[1] <= c[1] && c[1] <= left_out[3]) {
            continue;
        }
        compared += 1;
        assert_eq!(
            painted[i],
            inside[i],
            "pixel ({}, {}): painted {} inside {}",
            i % width,
            i / width,
            painted[i],
            inside[i]
        );
    }
    assert!(compared > width * height / 2, "{compared} pixels compared");
    // Every hairline point, every 0.5 px, within 1 px of a painted pixel.
    assert!(!hairlines.is_empty(), "the width-0 dashes give hairlines");
    let near = |x: f64, y: f64| {
        let (cx, cy) = (x.floor() as i64, y.floor() as i64);
        (cx - 1..=cx + 1).any(|col| {
            (cy - 1..=cy + 1).any(|row| {
                let dx = (col as f64 - x).max(x - col as f64 - 1.0).max(0.0);
                let dy = (row as f64 - y).max(y - row as f64 - 1.0).max(0.0);
                col >= 0
                    && row >= 0
                    && (col as usize) < width
                    && (row as usize) < height
                    && dx.hypot(dy) <= 1.0
                    && painted[row as usize * width + col as usize]
            })
        })
    };
    for hair in &hairlines {
        for (a, b) in segments(&(hair.clone(), false)) {
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / 0.5).ceil().max(1.0) as usize;
            for i in 0..=n {
                let s = i as f64 / n as f64;
                let (x, y) = (a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s);
                assert!(near(x, y), "a hairline point ({x}, {y}) far from the plate");
            }
        }
    }
    // The `Tr 1` line, out of the pixel check, against its stroked glyph paths: each side within
    // the stroke's reach (0.2 pt times the miter limit 10) plus t of the other.
    let (paths, _) = hits(&geometry, Region::Page, StrokeAs::Path, t);
    let reach = 0.2 * 10.0;
    for (from, to, side) in [
        (
            &found[&(text_stroke, 1)],
            &paths[&(text_stroke, 1)],
            "outline",
        ),
        (&paths[&(text_stroke, 1)], &found[&(text_stroke, 1)], "path"),
    ] {
        let near = Near::new(to);
        for (a, b) in from.iter().flat_map(segments) {
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / t).ceil().max(1.0) as usize;
            for i in 0..=n {
                let s = i as f64 / n as f64;
                let x = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
                let d = near.distance(x);
                assert!(d <= reach + t, "the `Tr 1` {side} at {x:?}: {d} away");
            }
        }
    }
    // The form's bounds: /BBox [0 0 50 50] through /Matrix [0.8 0 0 0.8 10 0] and the CTM
    // [1 0 0 1 250 190] is [260 190 300 230]; the clip [260 200 290 230] cuts it.
    let form = find(objects, Kind::Form, [270.0, 210.0]);
    let bounds = &found[&(form, 2)];
    assert_eq!(bounds.len(), 1);
    let ring = &bounds[0].0;
    let area: f64 = segments(&bounds[0])
        .iter()
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum::<f64>()
        / 2.0;
    let fold =
        |f: fn(f64, f64) -> f64, k: usize, init: f64| ring.iter().map(|p| p[k]).fold(init, f);
    let got = [
        fold(f64::min, 0, f64::INFINITY),
        fold(f64::min, 1, f64::INFINITY),
        fold(f64::max, 0, f64::NEG_INFINITY),
        fold(f64::max, 1, f64::NEG_INFINITY),
    ];
    for (g, e) in got.iter().zip([260.0, 200.0, 290.0, 230.0]) {
        assert!((g - e).abs() < 1e-6, "the form's bounds {got:?}");
    }
    assert!((area.abs() - 900.0).abs() < 1e-6, "the form's area {area}");
}

#[test]
fn regions_agree() {
    let t = 0.2;
    for (name, doc) in [("S1", support::s1()), ("S2", support::s2())] {
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let (whole, _) = hits(&geometry, Region::Page, StrokeAs::Outline, t);
        // A 4 x 4 grid of tiles over [-10 -10 410 310]: lines at x = 95, 200, 305.
        let mut tiles: BTreeMap<(u32, u8), Vec<Poly>> = BTreeMap::new();
        for i in 0..4 {
            for j in 0..4 {
                let (x, y) = (-10.0 + 105.0 * i as f64, -10.0 + 80.0 * j as f64);
                let region = Region::Rect([x, y, x + 105.0, y + 80.0]);
                for (key, polys) in hits(&geometry, region, StrokeAs::Outline, t).0 {
                    tiles.entry(key).or_default().extend(polys);
                }
            }
        }
        let keys: Vec<_> = whole.keys().collect();
        assert_eq!(keys, tiles.keys().collect::<Vec<_>>(), "{name}: the hits");
        for (key, polys) in &whole {
            agree(
                polys,
                &tiles[key],
                t,
                &format!("{name} {key:?}: page and tiles"),
            );
        }
        let objects = geometry.objects();
        if name == "S1" {
            // The fill edges of the objects in X are the rings of `ink`'s areas.
            let ink = geometry.ink(b"X", t, &Cancel::new()).expect("ink");
            for path in ink.paths.iter().filter(|p| !p.area.is_empty()) {
                let rings: Vec<Poly> = path
                    .area
                    .iter()
                    .flat_map(|s| std::iter::once(&s.outer).chain(&s.holes))
                    .map(|r| (r.points.clone(), true))
                    .collect();
                agree(
                    &whole[&(path.object, 0)],
                    &rings,
                    t,
                    &format!("S1 {}: ink", path.object),
                );
            }
            continue;
        }
        // Five circles: across a clip boundary, inside a glyph, on a gap of the dashed closed
        // subpath just after its curve, on a miter join, on bare paper.
        let text = find(objects, Kind::Text, [100.0, 250.0]);
        let glyph = whole[&(text, 0)][0].0[0];
        for (c, r) in [
            ([130.0, 85.0], 4.0),
            (glyph, 0.8),
            ([157.0, 210.0], 2.0),
            ([40.0, 50.0], 3.0),
            ([390.0, 250.0], 5.0),
        ] {
            let region = Region::Circle {
                center: c,
                radius: r,
            };
            let (got, _) = hits(&geometry, region, StrokeAs::Outline, t);
            let mut expected: BTreeMap<(u32, u8), Vec<Poly>> = BTreeMap::new();
            for (key, polys) in &whole {
                let cut = in_disc(polys, c, r);
                if !cut.is_empty() {
                    expected.insert(*key, cut);
                }
            }
            if c == [390.0, 250.0] {
                assert!(got.is_empty(), "bare paper: {got:?}");
            }
            assert_eq!(
                got.keys().collect::<Vec<_>>(),
                expected.keys().collect::<Vec<_>>()
            );
            for (key, polys) in &expected {
                agree(&got[key], polys, t, &format!("circle {c:?} {key:?}"));
            }
        }
        // Béziers: a circle of four cubics alone gives its own segments.
        let mut query = Query::default();
        query.tolerance = t;
        let mut by: HashMap<u32, Vec<Edge>> = HashMap::new();
        geometry
            .edges(&query, &mut |hit: Hit<'_>| {
                if hit.part == Part::Fill {
                    by.insert(hit.object.index, hit.edges.clone());
                }
                Flow::Continue
            })
            .expect("a query");
        let alone = find(objects, Kind::Path, [340.0, 100.0]);
        let k = 0.552_284_749_8 * 15.0;
        let (x, y, r) = (340.0, 100.0, 15.0);
        let own = [
            [[x + r, y + k], [x + k, y + r], [x, y + r]],
            [[x - k, y + r], [x - r, y + k], [x - r, y]],
            [[x - r, y - k], [x - k, y - r], [x, y - r]],
            [[x + k, y - r], [x + r, y - k], [x + r, y]],
        ];
        match by[&alone].as_slice() {
            [
                Edge::Curves {
                    start,
                    segments,
                    closed: true,
                },
            ] => {
                assert_eq!(*start, [x + r, y]);
                assert_eq!(segments.len(), 4);
                for (got, want) in segments.iter().flatten().zip(own.iter().flatten()) {
                    // The content numbers are read as single precision.
                    assert!((got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4);
                }
            }
            other => panic!("the circle alone: {other:?}"),
        }
        for p in [[365.0, 150.0], [65.0, 220.0]] {
            let object = find(objects, Kind::Path, p);
            assert!(
                by[&object].iter().all(|e| matches!(e, Edge::Line { .. })),
                "{p:?}: {:?}",
                by[&object]
            );
        }
    }
}

/// The largest distance of a point of `a`, sampled every `t / 10` and moved by `dy`, from `b`.
fn farthest(a: &[Poly], b: &[Poly], dy: f64, t: f64) -> f64 {
    let near = Near::new(b);
    let mut worst: f64 = 0.0;
    for (p, q) in a.iter().flat_map(segments) {
        let n = ((q[0] - p[0]).hypot(q[1] - p[1]) / (t / 10.0))
            .ceil()
            .max(1.0) as usize;
        for i in 0..=n {
            let s = i as f64 / n as f64;
            let x = [p[0] + (q[0] - p[0]) * s, p[1] + (q[1] - p[1]) * s + dy];
            worst = worst.max(near.distance(x));
        }
    }
    worst
}

/// An undashed stroke's short lines are merged (`merge`) within t / 8 of the renderer's outline:
/// the same path under one dash longer than the path is not merged.
#[test]
fn merged_lines_within_t_8() {
    let t = 0.1;
    // Three quarters of a circle of radius 5 pt in steps of 0.5 degrees.
    let mut arc = String::from("5 0 m");
    for k in 1..=540 {
        let a = (0.5 * f64::from(k)).to_radians();
        arc.push_str(&format!(" {:.6} {:.6} l", 5.0 * a.cos(), 5.0 * a.sin()));
    }
    // A long line ending in a hook of 19 lines of 0.0005 pt, each turning 4.5 degrees.
    let mut hook = String::from("-100 0 m 0 0 l");
    let [mut x, mut y] = [0.0f64, 0.0];
    for k in 1..=19 {
        let a = (4.5 * f64::from(k)).to_radians();
        x += 0.0005 * a.cos();
        y += 0.0005 * a.sin();
        hook.push_str(&format!(" {x:.9} {y:.9} l"));
    }
    for (name, path, line, fewer) in [
        ("arc, butt caps, round joins", &arc, "4 w 0 J 1 j", true),
        ("arc, square caps, miter joins", &arc, "4 w 2 J 0 j", true),
        ("hook, butt caps, round joins", &hook, "20 w 0 J 1 j", false),
    ] {
        let doc = support::with_content(&format!(
            "q 1 0 0 1 200 100 cm {line} {path} S Q\n\
             q 1 0 0 1 200 200 cm {line} [100000 1] 0 d {path} S Q\n"
        ));
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let (found, _) = hits(&geometry, Region::Page, StrokeAs::Outline, t);
        let (merged, whole) = (&found[&(0, 1)], &found[&(1, 1)]);
        let there = farthest(merged, whole, 100.0, t);
        let back = farthest(whole, merged, -100.0, t);
        assert!(
            there <= t / 8.0 && back <= t / 8.0,
            "{name}: {there} and {back} from the unmerged outline"
        );
        let count = |polys: &[Poly]| polys.iter().map(|p| p.0.len()).sum::<usize>();
        if fewer {
            assert!(count(merged) < count(whole), "{name}: nothing merged");
        }
    }
}

/// The rectangle of [`chosen`]: some objects of the pages meet it, some do not.
const WINDOW: [f64; 4] = [15.0, 12.0, 345.0, 280.0];

/// Object, part, edges.
type Given = Vec<(u32, Part, Vec<Edge>)>;

/// The hits of a query with the parts chosen, in order, and its work.
fn chosen(
    geometry: &PageGeometry,
    strokes: StrokeAs,
    [fill, stroke, bounds]: [bool; 3],
) -> (Given, u64) {
    let mut query = Query::default();
    query.strokes = strokes;
    query.parts.fill = fill;
    query.parts.stroke = stroke;
    query.parts.bounds = bounds;
    in_window(geometry, query)
}

/// The hits of `query` over [`WINDOW`] without a budget, in order, and its work.
fn in_window(geometry: &PageGeometry, mut query: Query) -> (Given, u64) {
    query.region = Region::Rect(WINDOW);
    query.budget = None;
    let mut found = Vec::new();
    let answer = geometry
        .edges(&query, &mut |hit: Hit<'_>| {
            found.push((hit.object.index, hit.part, hit.edges));
            Flow::Continue
        })
        .expect("a query");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    (found, answer.work())
}

/// The objects of S1 and S2, a path and a text show filled and stroked.
fn both_pages() -> PageGeometry {
    // Fill and stroke of one path and of one text show, beside the objects of S1 and S2.
    let both = "q /CX cs 1 scn /CY CS 1 SCN 2 w 100 100 60 60 re B \
                BT 2 Tr /F 24 Tf 200 150 Td (Ab) Tj ET Q";
    let content = format!(
        "{}\n{}\n{both}",
        support::s1_content(),
        support::s2_content()
    );
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    PageGeometry::new(&doc, &page, &Options::default()).expect("a walk")
}

/// A query with some parts gives the hits of the whole query in those parts, bit for bit and in
/// the same order, and takes less work.
#[test]
fn parts_leave_the_others_as_they_are() {
    let geometry = both_pages();
    for strokes in [StrokeAs::Outline, StrokeAs::Path] {
        let (all, work) = chosen(&geometry, strokes, [true; 3]);
        for part in [Part::Fill, Part::Stroke, Part::Bounds] {
            assert!(all.iter().any(|h| h.1 == part), "no {part:?} on the page");
        }
        for bits in 0..7u8 {
            let parts = [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0];
            let (some, less) = chosen(&geometry, strokes, parts);
            let kept: Vec<_> = all
                .iter()
                .filter(|h| match h.1 {
                    Part::Fill => parts[0],
                    Part::Stroke => parts[1],
                    _ => parts[2],
                })
                .cloned()
                .collect();
            assert!(some == kept, "{strokes:?} {parts:?}: other hits");
            assert!(less < work, "{strokes:?} {parts:?}: {less} of {work}");
        }
    }
}

/// A query for some objects gives the hits of the whole query for them, bit for bit and in paint
/// order, each once, and takes less work, whatever the order and the repeats of the list.
#[test]
fn objects_leave_the_others_as_they_are() {
    let geometry = both_pages();
    let (all, work) = in_window(&geometry, Query::default());
    let objects = geometry.objects();
    let outside = objects
        .iter()
        .position(|o| {
            let ([x0, y0, x1, y1], [l, b, r, t]) = (o.bounds, WINDOW);
            x1 < l || x0 > r || y1 < b || y0 > t
        })
        .expect("an object outside the rectangle");
    let first = all.first().expect("a hit").0 as usize;
    let last = all.last().expect("a hit").0 as usize;
    assert!(
        first < outside && outside < last,
        "{first} {outside} {last}"
    );
    let mut lists: Vec<Vec<usize>> = (0..objects.len()).map(|at| vec![at]).collect();
    lists.push(vec![last, outside, first, last]);
    for list in lists {
        let mut query = Query::default();
        query.objects = Some(list.clone());
        let (some, less) = in_window(&geometry, query);
        let kept: Vec<_> = all
            .iter()
            .filter(|h| list.contains(&(h.0 as usize)))
            .cloned()
            .collect();
        assert!(some == kept, "{list:?}: other hits");
        assert!(less < work, "{list:?}: {less} of {work}");
    }
}

/// A fill left out takes nothing from the budget, however many contours it has.
#[test]
fn a_fill_left_out_costs_no_budget() {
    let mut content = String::from("/CX cs 1 scn /CX CS 1 SCN 1 w\n");
    for k in 0..1000 {
        let d = 0.1 * f64::from(k);
        let side = 300.0 - 2.0 * d;
        content.push_str(&format!("{d:.1} {d:.1} {side:.1} {side:.1} re\n"));
    }
    content.push_str("f*\n10 20 m 200 20 l S\n");
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Rect([0.0, 0.0, 100.0, 100.0]);
    query.strokes = StrokeAs::Path;
    query.budget = Some(10_000);
    let mut parts = Vec::new();
    let mut ask = |query: &Query| {
        parts.clear();
        let answer = geometry
            .edges(query, &mut |hit: Hit<'_>| {
                parts.push(hit.part);
                Flow::Continue
            })
            .expect("a query");
        (answer, parts.clone())
    };
    let (answer, _) = ask(&query);
    assert!(matches!(answer, Answer::GaveUp { .. }), "{answer:?}");
    query.parts.fill = false;
    let (answer, parts) = ask(&query);
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    assert_eq!(parts, [Part::Stroke]);
}
