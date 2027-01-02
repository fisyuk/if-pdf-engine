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

//
const FINE: f64 = 0.014_173_2;

/// The quarter circle of radius 2 from `(102, 100)` to `(100, 102)`.
const QUARTER: &str = "102 100 m 102 101.1045694997 101.1045694997 102 100 102 c";

/// The outlines of the strokes of a page with `content`, without a budget.
#[derive(Debug)]
struct Outline {
    edges: Vec<Edge>,
    /// The largest [`Hit::tolerance`].
    told: f64,
}

impl Outline {
    fn of(content: &str, t: f64) -> Outline {
        let doc = support::with_content(content);
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let mut query = Query::default();
        query.region = Region::Page;
        query.strokes = StrokeAs::Outline;
        query.tolerance = t;
        query.budget = None;
        let (mut edges, mut told) = (Vec::new(), 0.0f64);
        let answer = geometry
            .edges(&query, &mut |hit: Hit<'_>| {
                told = told.max(hit.tolerance);
                edges.extend(hit.edges);
                Flow::Continue
            })
            .expect("a query");
        assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
        // Below the page's floor the tolerance is the floor.
        let raised = |w: &ifpdf_geometry::Warning| w.code == "geometry.tolerance";
        assert!(answer.warnings().iter().all(raised), "{answer:?}");
        Outline { edges, told }
    }

    /// The rings; every other edge is a line of a stroke without area.
    fn rings(&self) -> Vec<&[[f64; 2]]> {
        let rings = self.edges.iter().filter_map(|edge| match edge {
            Edge::Line {
                points,
                closed: true,
            } => Some(points.as_slice()),
            _ => None,
        });
        rings.collect()
    }

    fn lines(&self) -> Vec<&[[f64; 2]]> {
        let lines = self.edges.iter().filter_map(|edge| match edge {
            Edge::Hairline { points } => Some(points.as_slice()),
            _ => None,
        });
        lines.collect()
    }

    fn sides(&self) -> Vec<Segment> {
        let sides = |ring: &[[f64; 2]]| segments(&(ring.to_vec(), true));
        self.rings().into_iter().flat_map(sides).collect()
    }

    /// The area under the winding of the rings, holes negative.
    fn area(&self) -> f64 {
        let o = self.edges.first().map_or([0.0; 2], |_| self.sides()[0].0);
        let twice = |(a, b): Segment| (a[0] - o[0]) * (b[1] - o[1]) - (b[0] - o[0]) * (a[1] - o[1]);
        self.sides().into_iter().map(twice).sum::<f64>() / 2.0
    }

    fn perimeter(&self) -> f64 {
        let length = |(a, b): Segment| (b[0] - a[0]).hypot(b[1] - a[1]);
        self.sides().into_iter().map(length).sum()
    }

    /// How far a point of the rings lies outside those of `other`.
    fn outside(&self, other: &Outline) -> f64 {
        let sides = other.sides();
        let inside = |p: [f64; 2]| {
            let crossed = |&&(a, b): &&Segment| {
                (a[1] > p[1]) != (b[1] > p[1])
                    && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            };
            sides.iter().filter(crossed).count() % 2 == 1
        };
        let off = |p: &[f64; 2]| {
            let near = sides.iter().map(|&side| to_segment(*p, side));
            near.fold(f64::INFINITY, f64::min)
        };
        let points = self.rings().into_iter().flatten();
        points.filter(|&&p| !inside(p)).map(off).fold(0.0, f64::max)
    }
}

/// An outline goes no farther beyond the cut ends of its stroke than it tells. What the stroke is:
/// its outline at a 64th of the tolerance. One row per rule of the depth: the turn of a curve at
/// its end, dashes, a curve that turns only near its end, one whose last control point is its end,
/// and unequal scales.
#[test]
fn a_cut_end_keeps_the_tolerance() {
    for (content, most) in [
        (format!("3 w {QUARTER} S"), 1.0),
        (format!("3 w [0.6 0.4] 0 d {QUARTER} S"), 1.0),
        ("3 w 100 100 m 102 100 105 103 112 110 c S".to_owned(), 1.0),
        (
            "6.8725 w 96.7127 107.273 m 94.1832 90.8011 98.9199 97.4312 y S".to_owned(),
            2.0,
        ),
        (
            "20 0 0 1 100 100 cm 2 w [0.55 0.3] 0 d 0 0 m 1.755 0 3.452 0.98 4.330 2.5 c S"
                .to_owned(),
            5.0,
        ),
    ] {
        let (outline, fine) = (
            Outline::of(&content, FINE),
            Outline::of(&content, FINE / 64.0),
        );
        let off = outline.outside(&fine);
        assert!(
            off <= outline.told + fine.told && outline.told <= most * FINE,
            "{content}: {} t outside, told {} t, the fine one {} t",
            off / FINE,
            outline.told / FINE,
            fine.told / FINE
        );
    }
    let dashes = Outline::of(&format!("3 w [0.6 0.4] 0 d {QUARTER} S"), FINE);
    assert_eq!(dashes.rings().len(), 4);
    // A half circle that ends on y 100, going down.
    let half = "3 w 102 100 m 102 101.1045694997 101.1045694997 102 100 102 c \
                98.8954305003 102 98 101.1045694997 98 100 c S";
    let low = Outline::of(half, FINE).sides().into_iter().map(|s| s.0[1]);
    let low = low.fold(f64::INFINITY, f64::min);
    assert!(
        low >= 100.0 - FINE,
        "{} t beyond the cut",
        (100.0 - low) / FINE
    );
}

/// A pen wider than the curve sweeps what its chords leave open at the centre of curvature (ISO
/// 32000-2, 8.5.3.2); at a corner between two lines only the notch on the outside is filled
/// (8.4.3.4).
#[test]
fn a_wide_pen_leaves_no_hole() {
    let turn = Outline::of(&format!("10 w {QUARTER} S"), FINE);
    assert_eq!(turn.rings().len(), 1, "{turn:?}");
    let want = std::f64::consts::FRAC_PI_4 * (7.0 * 7.0 + 3.0 * 3.0);
    let off = (turn.area() - want).abs() / turn.perimeter();
    assert!(off <= FINE, "{} for {want}", turn.area());
    // Two pieces of 1 by 10, which meet in the square of 1 by 5 by the corner and hold 15 of its
    // 25, and the bevel's triangle of 12.5 on the outside.
    let corner = Outline::of("10 w 2 j 100 100 m 101 100 l 101 101 l S", FINE);
    assert!((corner.area() - 31.5).abs() < 1.0e-3, "{}", corner.area());
}

/// The pieces of a stroke that share a corner share it in the outline too. A line round a
/// rectangle with rounded corners has an outer and an inner boundary, no crack between them.
#[test]
fn pieces_meet_on_one_grid() {
    let round = "1.0 w 43.40 32.5 m 107.30 32.5 l 109.79 32.5 111.80 34.51 111.80 37.00 c \
                 111.80 54.90 l 111.80 57.39 109.79 59.40 107.30 59.40 c 43.40 59.40 l \
                 40.91 59.40 38.9 57.39 38.9 54.90 c 38.9 37.00 l \
                 38.9 34.51 40.91 32.5 43.40 32.5 c h S";
    let outline = Outline::of(round, 0.1);
    assert_eq!(outline.rings().len(), 2, "{outline:?}");
}

/// A stroke whose box is just under a power of two long, or just under what its tolerance lets the
/// grid hold, is found: the two pixels round the box need room on the grid too.
#[test]
fn a_stroke_as_long_as_its_grid_is_found() {
    for (content, t) in [
        // Far longer than the page, so the tolerance comes from the stroke's box.
        ("0 w -1000.3 100 m 3095.7 100 l S", 0.000_5),
        ("1 w 2 j -1000.3 100 m 3094.2857 100 l S", 0.000_5),
        // The tolerance asked for, 8 pixels of the stroker in it.
        ("0 w -100 100 m 1947.9995 100 l S", 0.003_906_249_5),
    ] {
        assert!(!Outline::of(content, t).edges.is_empty(), "{content}");
    }
}

/// The finer chords of a curve stop before their directions are noise: near a cusp the outline
/// would lose area. The area is that at a 64th of the tolerance.
#[test]
fn a_curve_near_a_cusp_keeps_its_area() {
    let cusp = "3 w [100 1] 0 d 100 100 m 110 106 100.2 106 109.8 100 c S";
    let area = Outline::of(cusp, 0.1).area();
    assert!((area - 39.02).abs() <= 0.5, "{area}");
}

/// Where the depth is bounded the outline tells how far it may lie, and the work and the points
/// stay bounded.
#[test]
fn a_capped_curve_tells_its_tolerance() {
    let content = format!("40 w {QUARTER} S");
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.strokes = StrokeAs::Outline;
    query.tolerance = FINE;
    query.budget = Some(ifpdf_geometry::DEFAULT_BUDGET);
    let answer = geometry.edges(&query, &mut |_| Flow::Continue);
    let answer = answer.expect("a query");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
    let outline = Outline::of(&content, FINE);
    assert!(outline.told > FINE, "{}", outline.told);
    let points = outline.sides().len();
    assert!(points <= 1_200, "{points} points");
}

/// The caps of a dash of length 0 are painted, along the path (ISO 32000-2, 8.5.3.2): butt ends
/// as the line across it, round ones as a disc, square ones as a square.
#[test]
fn a_dash_of_no_length() {
    for (path, along) in [
        ("100 100 m 117 100 l", [1.0, 0.0]),
        ("100 100 m 110.2 113.6 l", [0.6, 0.8]),
    ] {
        let at = |cap: u32| Outline::of(&format!("3 w {cap} J [0 5] 0 d {path} S"), FINE);
        let centre = |k: usize| {
            let far = 5.0 * k as f64;
            [100.0 + far * along[0], 100.0 + far * along[1]]
        };
        let butt = at(0);
        let lines = butt.lines();
        assert_eq!((lines.len(), butt.edges.len()), (4, 4), "{butt:?}");
        for (k, line) in lines.iter().enumerate() {
            let &[a, b] = *line else {
                panic!("{line:?} of {path}");
            };
            let (c, d) = (centre(k), [b[0] - a[0], b[1] - a[1]]);
            // Its middle on the path, 3 pt long, no part of it along the path.
            let middle = [(a[0] + b[0]) / 2.0 - c[0], (a[1] + b[1]) / 2.0 - c[1]];
            let (long, skew) = (d[0].hypot(d[1]), d[0] * along[0] + d[1] * along[1]);
            assert!(
                middle[0].hypot(middle[1]) <= FINE
                    && (long - 3.0).abs() <= FINE
                    && skew.abs() <= FINE,
                "{line:?} of {path}"
            );
        }
        for (cap, area) in [(1, std::f64::consts::PI * 2.25), (2, 9.0)] {
            let caps = at(cap);
            assert_eq!((caps.rings().len(), caps.edges.len()), (4, 4), "{caps:?}");
            let off = (caps.area() - 4.0 * area).abs() / caps.perimeter();
            assert!(off <= FINE, "{} of {path}, cap {cap}", caps.area());
        }
    }
    // Dashes at 0, 2 to 6, 9 and 11 to 15.
    let mixed = Outline::of("3 w [0 2 4 3] 0 d 100 100 m 116 100 l S", FINE);
    assert_eq!((mixed.lines().len(), mixed.rings().len()), (2, 2));

    // Every dash is work, outside the region too. The region is within the reach of the stroke,
    // 15 pt by its miter limit: farther out the stroker is not asked at all.
    let content = "3 w [0 0.001] 0 d 100 100 m 250 100 l S";
    let doc = support::with_content(content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Rect([0.0, 0.0, 300.0, 90.0]);
    query.strokes = StrokeAs::Outline;
    query.tolerance = FINE;
    query.budget = Some(10_000);
    let answer = geometry.edges(&query, &mut |_| Flow::Continue);
    assert!(matches!(answer, Ok(Answer::GaveUp { .. })), "{answer:?}");
}

/// A line of width 0 along a side of a rectangular clip is in the clip, whatever the rounding
/// of the stroker; one that only touches the side, or lies beside it, is not.
#[test]
fn a_thin_line_on_a_side_of_a_clip() {
    let lines = |rest: &str| {
        let content = format!("20 20 13.58 13.58 re W n 0 w {rest} S");
        let outline = Outline::of(&content, FINE);
        let lines: Vec<_> = outline.lines().iter().map(|l| l.to_vec()).collect();
        assert_eq!(lines.len(), outline.edges.len(), "{content}");
        lines
    };
    for (path, want) in [
        ("20 15 m 20 50 l", [[20.0, 20.0], [20.0, 33.58]]),
        ("33.58 15 m 33.58 50 l", [[33.58, 20.0], [33.58, 33.58]]),
        ("15 20 m 50 20 l", [[20.0, 20.0], [33.58, 20.0]]),
        ("15 33.58 m 50 33.58 l", [[20.0, 33.58], [33.58, 33.58]]),
    ] {
        let found = lines(path);
        let near = |p: &[f64; 2], q: &[f64; 2]| {
            (p[0] - q[0]).abs() <= 1.0e-4 && (p[1] - q[1]).abs() <= 1.0e-4
        };
        let same = |line: &Vec<[f64; 2]>| {
            line.len() == 2 && line.iter().zip(&want).all(|(p, q)| near(p, q))
        };
        assert!(
            found.len() == 1 && found.iter().all(same),
            "{path}: {found:?}"
        );
    }
    for path in [
        "10 25 m 20 25 l",
        "33.58 25 m 50 25 l",
        "25 10 m 25 20 l",
        "25 33.58 m 25 50 l",
        // 2 t outside.
        "19.9716 15 m 19.9716 50 l",
        "33.6084 15 m 33.6084 50 l",
    ] {
        assert_eq!(lines(path), Vec::<Vec<[f64; 2]>>::new(), "{path}");
    }
    let dots = lines("[0 5] 0 d 22 25 m 33 25 l");
    assert_eq!(dots.len(), 3, "{dots:?}");
}

/// Stroked text under a `Tm` without an inverse is not on the page: the object stays in the
/// list, its stroke is not found and nothing is said to be left out.
#[test]
fn text_without_an_inverse_has_no_stroke() {
    let content = "BT /F 20 Tf 1 Tr 2 w 1 1 0 0 40 40 Tm (AB) Tj ET 100 200 10 10 re f";
    let doc = support::with_content(content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let text = &geometry.objects()[0];
    assert!(text.kind == Kind::Text && text.stroke.is_some(), "{text:?}");
    for strokes in [StrokeAs::Outline, StrokeAs::Path] {
        let (found, answer) = hits(&geometry, Region::Page, strokes, FINE);
        assert_eq!(found.keys().collect::<Vec<_>>(), [&(1, 0)]);
        assert_eq!(answer.warnings(), []);
    }
}

/// `first` and then `more` curves of 50 pt, on and back within a square beside it.
fn and_curves(first: &str, more: usize) -> String {
    let mut content = first.to_owned();
    for i in 0..more {
        let (from, to) = if i % 2 == 0 { (200, 250) } else { (250, 200) };
        content += &format!(" {from} 200 {to} 200 {to} 250 c");
    }
    content + " S"
}

/// Where the curves are too many to look for the depth of each, the stroke has the renderer's
/// depth and tells what that leaves: here the far end of a dash on the first curve. The stroke
/// itself is that curve alone at a 64th of the tolerance.
#[test]
fn a_stroke_of_many_curves_tells_its_tolerance() {
    let dash = format!("3 w [1.5 100000000] 0 d {QUARTER}");
    let fine = Outline::of(&format!("{dash} S"), FINE / 64.0);
    // 256 chords each at the deepest, in a bound of 2^17.
    let (few, many) = (and_curves(&dash, 400), and_curves(&dash, 600));
    let few = Outline::of(&few, FINE);
    assert!(few.told <= FINE && few.outside(&fine) <= FINE + fine.told);
    // A closed path that ends in a gap: the dash at its start is cut there, and the carry of the
    // dash over the start finds it. Curves that are a point each pass the bound.
    let pen = "1 0 0 1 200 200 cm 18.2998 0 0 1 0 0 cm 2 j 0.5760 w [0.225 0.108] 0 d";
    let rest = "0.5531 -0.3657 -0.3482 -0.4875 v h S";
    let start = "0.2360 -0.4834";
    let closed = Outline::of(&format!("{pen} {start} m {rest}"), FINE / 64.0);
    let points = format!("{start} {start} {start} c ").repeat(16_500);
    let points = format!("{pen} {start} m {points}{rest}");
    for (content, fine) in [(many, fine), (points, closed)] {
        let many = Outline::of(&content, FINE);
        let off = many.outside(&fine);
        assert!(
            off > FINE && off <= many.told + fine.told,
            "{} t outside, told {} t",
            off / FINE,
            many.told / FINE
        );
    }
}

/// A stroke whose segments the renderer's depth keeps within the stroker's limit does not meet it
/// for the cut ends of its curves, in `edges` and in the box of the page. Each segment is charged
/// for every number of the dash.
#[test]
fn finer_curves_do_not_reach_the_limit_of_segments() {
    let gaps = " 1".repeat(998);
    let content = and_curves(&format!("20 w [1 100000000{gaps}] 0 d 200 200 m"), 400);
    assert_eq!(Outline::of(&content, FINE).rings().len(), 1);
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry =
        PageGeometry::for_extent(&doc, &page, &Options::default()).expect("a prepared page");
    let region = [0.0, 0.0, 400.0, 300.0];
    let extent = geometry.extent(&mut ifpdf_geometry::ExtentQuery {
        region,
        lines: region,
        tolerance: FINE,
        white: &mut |_, _| false,
        cancel: ifpdf_host::Cancel::new(),
    });
    assert!(extent.expect("a box").bounds.is_some());
}

/// An ordinary page of thin curves, whose cut ends keep the tolerance as they are, pays for no
/// search: a small region has its answer within the default budget.
#[test]
fn curves_that_need_no_search_pay_for_none() {
    let mut content = String::from("0.5 w");
    // 60 slanted waves, so the box of each meets the region.
    for row in 0..60 {
        let at = |i: f64, off: f64| (4.0 * i, 5.0 * f64::from(row) - 190.0 + 3.0 * i + off);
        let (x, y) = at(0.0, 0.0);
        content += &format!(" {x} {y} m");
        for i in 0..100 {
            let i = f64::from(i);
            for (x, y) in [at(i + 0.25, 4.0), at(i + 0.75, -4.0), at(i + 1.0, 0.0)] {
                content += &format!(" {x} {y}");
            }
            content += " c";
        }
        content += " S";
    }
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Rect([100.0, 100.0, 110.0, 110.0]);
    query.strokes = StrokeAs::Outline;
    query.tolerance = 0.1;
    query.budget = Some(ifpdf_geometry::DEFAULT_BUDGET);
    let answer = geometry.edges(&query, &mut |_| Flow::Continue);
    let answer = answer.expect("a query");
    assert!(matches!(answer, Answer::Done { .. }), "{answer:?}");
}

/// The points the search for the depths makes are charged, past a free part: a small budget gives
/// up, though the one dash of the stroke would cost it little. The default budget holds it.
///
#[test]
fn the_search_for_the_depths_is_charged() {
    let content = and_curves("20 w [1 100000000] 0 d 200 200 m", 500);
    let doc = support::with_content(&content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let ask = |budget: u64| {
        let mut query = Query::default();
        query.region = Region::Page;
        query.strokes = StrokeAs::Outline;
        query.tolerance = FINE;
        query.budget = Some(budget);
        let answer = geometry.edges(&query, &mut |_| Flow::Continue);
        answer.expect("a query")
    };
    assert!(matches!(ask(100_000), Answer::GaveUp { .. }));
    assert!(matches!(
        ask(ifpdf_geometry::DEFAULT_BUDGET),
        Answer::Done { .. }
    ));
}

/// The answer of a page of `content`, its strokes as outlines, within `budget`.
fn within(content: &str, budget: Option<u64>) -> Answer {
    let doc = support::with_content(content);
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let mut query = Query::default();
    query.region = Region::Page;
    query.strokes = StrokeAs::Outline;
    query.tolerance = FINE;
    query.budget = budget;
    let answer = geometry.edges(&query, &mut |_| Flow::Continue);
    answer.expect("a query")
}

/// `strokes` strokes of ten quarter circles of 50 pt each under the pen `pen`, and the same with the
/// curves' points joined by lines.
fn curves_and_lines(pen: &str, strokes: usize) -> [String; 2] {
    let turn = |item: [&str; 3]| {
        let points = "200 227.6 222.4 250 250 250 222.4 250 200 227.6 200 200";
        let points: Vec<&str> = points.split(' ').collect();
        let points = points.chunks(2).zip(item.into_iter().cycle());
        points
            .map(|(p, end)| format!("{} {end}", p.join(" ")))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let path = |turn: String| format!("200 200 m {}S ", (turn + " ").repeat(5));
    let (curves, lines) = (path(turn(["", "", "c"])), path(turn(["l"; 3])));
    [curves, lines].map(|path| format!("20 w {pen} {}", path.repeat(strokes)))
}

/// The walk over the chords of a dashed stroke's curves is charged, in a gap too, where no piece
/// tells of it: a unit a chord, so twice the strokes cost twice. A quarter circle of radius r
/// within t takes at least pi/2 / sqrt(8 t / r) chords. A dash over all of the path costs as much
/// more than the stroke without a dash, which its pieces charge already. Butt and square caps have
/// the depths of their curves looked for, round caps do not: the chords a deeper depth adds are paid too.
#[test]
fn a_dashed_stroke_pays_for_its_gaps() {
    let chords = |pen: &str, strokes: usize| {
        let [curves, lines] = curves_and_lines(pen, strokes).map(|c| within(&c, None).work());
        curves - lines
    };
    let least = std::f64::consts::FRAC_PI_2 / (8.0 * FINE / 50.0).sqrt();
    let caps = ["0 J", "1 J", "2 J"].map(|cap| {
        let gap = format!("{cap} [1 100000000] 10 d");
        // So few that the search for the depths stays within its free part.
        let once = chords(&gap, 4);
        assert!(once as f64 >= 40.0 * least, "{cap}: {once}");
        assert_eq!(chords(&gap, 8), 2 * once, "{cap}");
        once
    });
    let [butt, round, square] = caps;
    assert!(butt > round && square > round, "{caps:?}");
    let of = |pen: &str| within(&curves_and_lines(pen, 10)[0], None).work();
    let more = of("1 J [100000000 1] 0 d") - of("1 J");
    assert_eq!(more, chords("1 J [1 100000000] 10 d", 10));
}

/// Many strokes that lie in a gap of their dash end within a small budget. Round caps: the depths
/// of their curves are not looked for, which has a charge of its own.
#[test]
fn many_strokes_in_a_gap_give_up() {
    let [curves, lines] = curves_and_lines("1 J [1 100000000] 10 d", 100);
    let budget = Some(20_000);
    assert!(matches!(within(&lines, budget), Answer::Done { .. }));
    assert!(matches!(within(&curves, budget), Answer::GaveUp { .. }));
}

/// A straight line written as a curve, its control points off it by less than the finest steps of
/// the stroker show at its fewest pixels, costs what a line does. Beside the pen nothing was left
/// of the curve's tolerance at the finer steps, and it came to thousands of chords.
#[test]
fn a_straight_curve_is_a_line() {
    for dash in ["", "[100 50] 0 d", "1 J"] {
        let content = format!("1 w {dash} 20 50 m 22 50.000005 24 50 26 50 c S");
        let doc = support::with_content(&content);
        let page = doc.page(1).expect("page 1").expect("page");
        let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
        let mut query = Query::default();
        query.region = Region::Page;
        query.strokes = StrokeAs::Outline;
        query.tolerance = FINE;
        query.budget = Some(10_000);
        let answer = geometry.edges(&query, &mut |_| Flow::Continue);
        let answer = answer.expect("a query");
        assert!(matches!(answer, Answer::Done { .. }), "{dash}: {answer:?}");
    }
}
