//! T1 `ink_vs_plate`: item 1 against the engine's plate of the ink, rendered at 144 ppi with
//! the layers of the document and with every layer on.
mod support;

use ifpdf_geometry::{InkPaths, Kind, LayerChoice, OcEntry, Options, PageGeometry, Ring, Shape};
use ifpdf_host::Cancel;
use ifpdf_model::{Document, Page};
use ifpdf_render::Samples;

/// One pixel at 144 ppi, in points.
const PX: f64 = 0.5;

/// The plate `X`: painted or not per pixel, rows from the top, and the map from default user
/// space to pixels.
struct Plate {
    width: usize,
    height: usize,
    painted: Vec<bool>,
    device: [f64; 6],
}

fn plate(doc: &Document, page: &Page<'_>, layers: LayerChoice) -> Plate {
    let mut options = ifpdf_render::Options::new(144);
    options.layers = layers;
    let device = ifpdf_render::geometry(page, &options)
        .expect("geometry")
        .value
        .device;
    let rendered = ifpdf_render::render(doc, page, &options).expect("a render");
    let plates = rendered.plates;
    let plane = plates
        .planes
        .iter()
        .find(|plane| plane.name.as_bytes() == b"X")
        .expect("the plate X");
    let painted = match &plane.samples {
        Samples::U8(values) => values.iter().map(|v| *v > 0).collect(),
        Samples::U16(values) => values.iter().map(|v| *v > 0).collect(),
    };
    Plate {
        width: plates.width as usize,
        height: plates.height as usize,
        painted,
        device,
    }
}

impl Plate {
    /// The centre of a pixel in default user space.
    fn centre(&self, col: usize, row: usize) -> [f64; 2] {
        let [a, b, c, d, e, f] = self.device;
        let det = a * d - b * c;
        let (x, y) = (col as f64 + 0.5 - e, row as f64 + 0.5 - f);
        [(x * d - y * c) / det, (y * a - x * b) / det]
    }

    fn to_device(&self, p: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, e, f] = self.device;
        [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
    }

    fn at(&self, col: i64, row: i64) -> bool {
        if col < 0 || row < 0 || col as usize >= self.width || row as usize >= self.height {
            return false;
        }
        self.painted[row as usize * self.width + col as usize]
    }

    /// A painted pixel lies within 1 px of the point.
    fn near(&self, p: [f64; 2]) -> bool {
        let [x, y] = self.to_device(p);
        let (cx, cy) = (x.floor() as i64, y.floor() as i64);
        (cx - 1..=cx + 1).any(|col| {
            (cy - 1..=cy + 1).any(|row| {
                let dx = (col as f64 - x).max(x - col as f64 - 1.0).max(0.0);
                let dy = (row as f64 - y).max(y - row as f64 - 1.0).max(0.0);
                dx.hypot(dy) <= 1.0 && self.at(col, row)
            })
        })
    }
}

fn edges(ring: &Ring) -> Vec<([f64; 2], [f64; 2])> {
    let mut out: Vec<_> = ring.points.windows(2).map(|w| (w[0], w[1])).collect();
    if ring.closed && ring.points.len() > 1 {
        out.push((ring.points[ring.points.len() - 1], ring.points[0]));
    }
    out
}

fn rings(shape: &Shape) -> impl Iterator<Item = &Ring> {
    std::iter::once(&shape.outer).chain(&shape.holes)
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

/// The non-zero winding number of the shapes around `p`.
fn inside(shapes: &[&Shape], p: [f64; 2]) -> bool {
    let mut w = 0;
    for (a, b) in shapes.iter().flat_map(|s| rings(s)).flat_map(edges) {
        let side = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if a[1] <= p[1] && b[1] > p[1] && side > 0.0 {
            w += 1;
        } else if a[1] > p[1] && b[1] <= p[1] && side < 0.0 {
            w -= 1;
        }
    }
    w != 0
}

fn grown(b: [f64; 4], by: f64) -> [f64; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

fn in_box(b: &[f64; 4], p: [f64; 2]) -> bool {
    p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3]
}

#[test]
fn ink_vs_plate() {
    let doc = support::s1();
    let page = doc.page(1).expect("page 1").expect("page");
    let geometry = PageGeometry::new(&doc, &page, &Options::default()).expect("a walk");
    let t = 0.05;
    let found: InkPaths = geometry.ink(b"X", t, &Cancel::new()).expect("ink X");
    assert_eq!(
        geometry.ink(b"X", t, &Cancel::new()).expect("ink X"),
        found,
        "a second call gives an equal value"
    );
    let objects = geometry.objects();
    let painted: Vec<u32> = found.paths.iter().map(|path| path.object).collect();
    // Separation X, DeviceN X > 0, Separation X at tint 0, the rotated CTM, the form's fill, the
    // clips, the even-odd ring, `B`, the two strokes, the optional content paths.
    assert_eq!(
        painted,
        [0, 1, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13, 15, 17, 19, 20],
        "the paths in X: DeviceN at X = 0 and the path in Y left out"
    );
    let apart: Vec<u32> = found.apart.iter().map(|apart| apart.object).collect();
    let others: Vec<u32> = objects
        .iter()
        .filter(|object| matches!(object.kind, Kind::Text | Kind::Image | Kind::Shading))
        .map(|object| object.index)
        .collect();
    assert_eq!(apart, others, "apart: the text, the image and `sh`");
    assert_eq!(apart.len(), 3);
    for path in &found.paths {
        let object = &objects[path.object as usize];
        let fill_in_x = object
            .fill
            .as_ref()
            .is_some_and(|paint| paint.inks.iter().any(|ink| ink.name == b"X"));
        assert_eq!(!path.area.is_empty(), fill_in_x, "object {}", path.object);
        let stroke_in_x = object
            .stroke
            .as_ref()
            .is_some_and(|paint| paint.inks.iter().any(|ink| ink.name == b"X"));
        assert_eq!(
            !path.lines.is_empty(),
            stroke_in_x,
            "object {}",
            path.object
        );
        let named = object
            .oc
            .iter()
            .any(|entry| matches!(entry, OcEntry::Group { name, .. } if &**name == "Off"));
        assert_eq!(
            named, !object.visible,
            "object {}: its group named",
            path.object
        );
    }
    // The open stroke stays open, the closed one closed.
    let lines = |object: u32| {
        &found
            .paths
            .iter()
            .find(|path| path.object == object)
            .expect("a path")
            .lines
    };
    assert!(lines(11).iter().all(|ring| ring.closed));
    assert!(lines(12).iter().all(|ring| !ring.closed));

    let all = plate(&doc, &page, LayerChoice::Absent);
    let shown = plate(&doc, &page, LayerChoice::Document);
    // Left out of the comparison: every stroked part grown by half its width and 1 px (the
    // widths of S1 are at most 4 pt; the bounds hold the stroke's reach already), the objects
    // apart and the fill at tint 0.
    let mut excluded: Vec<[f64; 4]> = Vec::new();
    for object in objects {
        if object.stroke.is_some() {
            excluded.push(grown(object.bounds, 2.0 + PX));
        }
        let tint_0 = object.fill.as_ref().is_some_and(|paint| {
            paint
                .inks
                .iter()
                .all(|ink| ink.name == b"X" && ink.tint == Some(0.0))
        });
        if tint_0 || apart.contains(&object.index) {
            excluded.push(grown(object.bounds, PX));
        }
    }
    let every: Vec<&Shape> = found.paths.iter().flat_map(|path| &path.area).collect();
    let visible: Vec<&Shape> = found
        .paths
        .iter()
        .filter(|path| objects[path.object as usize].visible)
        .flat_map(|path| &path.area)
        .collect();
    let all_edges: Vec<_> = every
        .iter()
        .flat_map(|s| rings(s))
        .flat_map(edges)
        .collect();
    let mut compared = 0;
    for row in 0..all.height {
        for col in 0..all.width {
            let p = all.centre(col, row);
            if excluded.iter().any(|b| in_box(b, p))
                || all_edges.iter().any(|edge| to_segment(p, *edge) <= PX)
            {
                continue;
            }
            compared += 1;
            let at = row * all.width + col;
            assert_eq!(
                all.painted[at],
                inside(&every, p),
                "every layer on, pixel ({col}, {row}) at {p:?}"
            );
            assert_eq!(
                shown.painted[at],
                inside(&visible, p),
                "the document's layers, pixel ({col}, {row}) at {p:?}"
            );
        }
    }
    assert!(compared > 400_000, "{compared} pixels compared");
    // Every point of the lines, sampled every 0.5 px, lies within 1 px of a painted pixel.
    for path in &found.paths {
        for (a, b) in path.lines.iter().flat_map(edges) {
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let n = (len / (PX / 2.0)).ceil().max(1.0) as usize;
            for at in 0..=n {
                let s = at as f64 / n as f64;
                let p = [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
                assert!(all.near(p), "object {}: line point {p:?}", path.object);
            }
        }
    }
}
