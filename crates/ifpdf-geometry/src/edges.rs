//! Item 3 (design "Item 3"): the edges of what is painted in a region of the page.
use std::cell::{Cell, RefCell};

use ifpdf_content::FillRule;
use ifpdf_raster::stroke::record::{Element, Mark};

use crate::boolean::Grid;
use crate::clip;
use crate::cost::{self, Work};
use crate::cut::{self, Area};
use crate::flat::{Meter, Metered, meets};
use crate::ink::warning;
use crate::merge;
use crate::region::{self, Region as Clip};
use crate::store::{self, Geometry, LineState, Seg, Stored};
use crate::{
    Answer, Edge, Error, Flow, Hit, Kind, Object, PageGeometry, Part, Parts, Query, Region,
    StrokeAs, Warning,
};

/// The `what` of the raster limit a give-up inside the stroker ends it with.
const BUDGET: &str = "the work budget of an edges query";

/// Why a query ends early.
pub(crate) enum Halt {
    GaveUp,
    Stopped,
    Fail(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Halt {
        Halt::Fail(error)
    }
}

/// The region a query's edges are cut to (D22): a half-open rectangle or a closed disc.
#[derive(Clone, Copy, Debug)]
enum Cutter {
    Rect([f64; 4]),
    Disc([f64; 2], f64),
}

fn sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

impl Cutter {
    /// A coordinate within `eps` of a side of the rectangle is put on it, so an edge the polygon
    /// operation's grid moved off a tile line is on the line in every query.
    fn snap(self, p: [f64; 2], eps: f64) -> [f64; 2] {
        let Cutter::Rect(b) = self else {
            return p;
        };
        let near = |v: f64, a: f64, z: f64| {
            if (v - a).abs() <= eps {
                a
            } else if (v - z).abs() <= eps {
                z
            } else {
                v
            }
        };
        [near(p[0], b[0], b[2]), near(p[1], b[1], b[3])]
    }

    /// The parameter range of the segment `p`–`q` within the region; `None`: outside.
    fn span(self, p: [f64; 2], q: [f64; 2]) -> Option<(f64, f64)> {
        match self {
            Cutter::Rect(b) => {
                let (s0, s1) = cut::segment_in(p, q, b)?;
                let (a, z) = (cut::lerp2(p, q, s0), cut::lerp2(p, q, s1));
                // Half-open: a part on the right or the top side lies outside.
                if a[0] >= b[2] && z[0] >= b[2] || a[1] >= b[3] && z[1] >= b[3] {
                    return None;
                }
                Some((s0, s1))
            }
            Cutter::Disc(c, r) => {
                let (d, f) = (sub(q, p), sub(p, c));
                let a = dot(d, d);
                let cc = dot(f, f) - r * r;
                if a <= 0.0 {
                    return (cc <= 0.0).then_some((0.0, 1.0));
                }
                let b = 2.0 * dot(f, d);
                let disc = b * b - 4.0 * a * cc;
                if disc.is_nan() || disc < 0.0 {
                    return None;
                }
                let root = disc.sqrt();
                let s0 = ((-b - root) / (2.0 * a)).max(0.0);
                let s1 = ((-b + root) / (2.0 * a)).min(1.0);
                (s0 <= s1).then_some((s0, s1))
            }
        }
    }

    /// The parts of a polyline (`closed`: with the segment back to its start) within the region,
    /// and whether nothing was cut away.
    fn cut(self, points: &[[f64; 2]], closed: bool, eps: f64) -> (Vec<Vec<[f64; 2]>>, bool) {
        let points: Vec<[f64; 2]> = points.iter().map(|p| self.snap(*p, eps)).collect();
        let mut pieces: Vec<Vec<[f64; 2]>> = Vec::new();
        let mut whole = true;
        let mut joined = false;
        // The first piece starts at the first point, the last ends at it (a ring cut open).
        let (mut from_start, mut to_start) = (false, false);
        let ends = points.first().copied().filter(|_| closed);
        let segments = points
            .windows(2)
            .map(|w| (w.first().copied(), w.get(1).copied()))
            .chain(std::iter::once((points.last().copied(), ends)));
        for (index, pair) in segments.enumerate() {
            let (Some(p), Some(q)) = pair else {
                continue;
            };
            match self.span(p, q) {
                Some((s0, s1)) => {
                    let a = if s0 <= 0.0 { p } else { cut::lerp2(p, q, s0) };
                    let z = if s1 >= 1.0 { q } else { cut::lerp2(p, q, s1) };
                    if s0 > 0.0 || s1 < 1.0 {
                        whole = false;
                    }
                    if index == 0 {
                        from_start = s0 <= 0.0;
                    }
                    to_start = s1 >= 1.0;
                    cut::extend(&mut pieces, a, z, joined && s0 <= 0.0);
                    joined = s1 >= 1.0;
                }
                None => {
                    whole = false;
                    joined = false;
                    to_start = false;
                }
            }
        }
        if closed && !whole && from_start && to_start && pieces.len() >= 2 {
            let first = pieces.remove(0);
            if let Some(last) = pieces.last_mut() {
                last.extend(first.into_iter().skip(1));
            }
        }
        (pieces, whole)
    }
}

/// A part's own subpath (Béziers, design "Item 3"): its segments as cubics from `start`, and its
/// flattened points without repeats.
struct Own {
    start: [f64; 2],
    cubics: Vec<[[f64; 2]; 3]>,
    points: Vec<[f64; 2]>,
}

/// A subpath as its start and its segments as cubics.
type Cubics = ([f64; 2], Vec<[[f64; 2]; 3]>);

/// The subpaths of a path as cubics, and whether each is closed, in the order of
/// [`crate::flat::Flat::path`].
fn own_subpaths(segs: &[Seg]) -> Vec<(Cubics, bool)> {
    let mut subs = Vec::new();
    let mut open: Option<Cubics> = None;
    let (mut start, mut at) = ([0.0, 0.0], [0.0, 0.0]);
    for seg in segs {
        match *seg {
            Seg::Move(p) => {
                subs.extend(open.take().map(|o| (o, false)));
                open = Some((p, Vec::new()));
                (start, at) = (p, p);
            }
            Seg::Line(p) => {
                let third = |s: f64| cut::lerp2(at, p, s);
                let cubic = [third(1.0 / 3.0), third(2.0 / 3.0), p];
                open.get_or_insert_with(|| (at, Vec::new())).1.push(cubic);
                at = p;
            }
            Seg::Cubic(a, b, e) => {
                open.get_or_insert_with(|| (at, Vec::new()))
                    .1
                    .push([a, b, e]);
                at = e;
            }
            Seg::Close => {
                if let Some(o) = open.take() {
                    subs.push((o, true));
                }
                at = start;
            }
        }
    }
    subs.extend(open.map(|o| (o, false)));
    subs
}

/// The own subpaths of a part by the number and the box of their points: a ring left whole is
/// compared only with those whose box is its own, not with all of them.
struct Unchanged<'o> {
    own: &'o [Own],
    boxes: Vec<[f64; 4]>,
    /// The places in `own` in the order of their keys, those of one key in the order of `own`.
    places: Vec<(Shape, usize)>,
    eps: f64,
}

/// The key of a ring in [`Unchanged`]: the number of its points and the cell of each side of its
/// box.
type Shape = (usize, [i64; 4]);

/// The cells of [`Shape`] are this many `eps` wide: few sides lie near a border.
const CELL: f64 = 1024.0;

/// The box of a ring's points.
fn ring_box(ring: &[[f64; 2]]) -> [f64; 4] {
    ring.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        },
    )
}

impl<'o> Unchanged<'o> {
    fn new(own: &'o [Own], eps: f64) -> Unchanged<'o> {
        let boxes: Vec<_> = own.iter().map(|o| ring_box(&o.points)).collect();
        let mut index = Unchanged {
            own,
            boxes,
            places: Vec::new(),
            eps,
        };
        let shapes = own.iter().zip(&index.boxes);
        let shapes = shapes.map(|(o, b)| (o.points.len(), b.map(|v| index.cell(v))));
        let mut places: Vec<_> = shapes.zip(0..).collect();
        places.sort_unstable();
        index.places = places;
        index
    }

    fn cell(&self, v: f64) -> i64 {
        (v / (CELL * self.eps)).floor() as i64
    }

    /// The first own subpath, in their order, that is the ring ([`same_ring`]). Every box and point
    /// compared is charged, so many subpaths of one box stay within the budget and hear a cancel.
    fn find(&self, ring: &[[f64; 2]], work: &mut Work) -> Result<Option<&'o Own>, Error> {
        // The points of the two are within `eps`, so the sides of their boxes are too; twice that
        // covers the rounding of the differences.
        let off = 2.0 * self.eps;
        let b = ring_box(ring);
        // A side's range is far narrower than a cell: it meets one cell or two.
        let (low, high) = (b.map(|v| self.cell(v - off)), b.map(|v| self.cell(v + off)));
        let mut keys = vec![low];
        for (side, (l, h)) in low.iter().zip(high).enumerate() {
            if *l != h {
                let beside = keys.clone().into_iter().map(|mut key| {
                    if let Some(cell) = key.get_mut(side) {
                        *cell = h;
                    }
                    key
                });
                keys.extend(beside);
            }
        }
        // The places of a key are one run of `places`; the runs are merged by place.
        let mut runs: Vec<&[(Shape, usize)]> = keys
            .into_iter()
            .map(|cells| {
                let shape = (ring.len(), cells);
                let from = self.places.partition_point(|p| p.0 < shape);
                let to = self.places.partition_point(|p| p.0 <= shape);
                self.places.get(from..to).unwrap_or_default()
            })
            .filter(|run| !run.is_empty())
            .collect();
        while let Some(run) = runs
            .iter_mut()
            .min_by_key(|run| run.first().map_or(usize::MAX, |p| p.1))
            && let Some((&(_, place), rest)) = run.split_first()
        {
            *run = rest;
            let (Some(o), Some(own)) = (self.own.get(place), self.boxes.get(place)) else {
                break;
            };
            // A box is two points.
            if !own.iter().zip(&b).all(|(a, z)| (a - z).abs() <= off) {
                work.charge(cost::compared(2))?;
            } else if same_ring(ring, &o.points, self.eps, work)? {
                return Ok(Some(o));
            }
        }
        Ok(None)
    }
}

/// The ring is the own subpath's points, cyclically, in either direction, within `eps`. The points
/// compared are charged, their boxes' two among them.
fn same_ring(
    ring: &[[f64; 2]],
    own: &[[f64; 2]],
    eps: f64,
    work: &mut Work,
) -> Result<bool, Error> {
    /// Charged each time this many are compared: a subpath may pass one point many times.
    const MOST: u64 = 4096;
    let n = own.len();
    if n != ring.len() || n < 3 {
        return Ok(false);
    }
    let near = |a: Option<&[f64; 2]>, b: Option<&[f64; 2]>| match (a, b) {
        (Some(a), Some(b)) => (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps,
        _ => false,
    };
    // How many points of the ring follow the subpath from `j`, ahead or back.
    let met = |j: usize, back: bool| {
        let at = |i: usize| if back { j + n - i } else { j + i } % n;
        (0..n)
            .take_while(|&i| near(ring.get(i), own.get(at(i))))
            .count()
    };
    let mut compared = 2;
    for j in 0..n {
        compared += 1;
        if near(own.get(j), ring.first()) {
            let ahead = met(j, false);
            let back = if ahead < n { met(j, true) } else { 0 };
            compared += (ahead + back) as u64;
            if ahead == n || back == n {
                work.charge(cost::compared(compared))?;
                return Ok(true);
            }
        }
        if compared >= MOST {
            work.charge(cost::compared(compared))?;
            compared = 0;
        }
    }
    work.charge(cost::compared(compared))?;
    Ok(false)
}

/// A ring without the vertices within `eps` of the line through their neighbours, repeats and
/// spikes included: the slivers the polygon operation leaves where the stroke pieces' shared
/// sides, computed apart, nearly coincide, at widths that follow its grid, so a query of another
/// extent would not give them.
fn clean(ring: &[[f64; 2]], eps: f64) -> Vec<[f64; 2]> {
    let off = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = libm::hypot(dx, dy);
        if len <= eps {
            // `a`, `p`, `b` goes out and back: a spike of no area.
            0.0
        } else {
            ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len
        }
    };
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(ring.len());
    for &p in ring {
        out.push(p);
        while out.len() >= 3 {
            let n = out.len();
            let (Some(&a), Some(&v), Some(&b)) = (out.get(n - 3), out.get(n - 2), out.get(n - 1))
            else {
                break;
            };
            if off(v, a, b) > eps {
                break;
            }
            out.remove(n - 2);
        }
    }
    // Around the closing point.
    loop {
        let n = out.len();
        if n < 3 {
            return Vec::new();
        }
        let (Some(&last), Some(&first), Some(&second)) = (out.get(n - 1), out.first(), out.get(1))
        else {
            break;
        };
        let before = out.get(n - 2).copied().unwrap_or(last);
        if off(last, before, first) <= eps {
            out.pop();
        } else if off(first, last, second) <= eps {
            out.remove(0);
        } else {
            break;
        }
    }
    out
}

/// Points without consecutive repeats nor a closing repeat.
fn trimmed(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.dedup();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points
}

pub(crate) fn grow(b: [f64; 4], d: f64) -> [f64; 4] {
    [b[0] - d, b[1] - d, b[2] + d, b[3] + d]
}

fn ring(r: [f64; 4]) -> Vec<[f64; 2]> {
    vec![[r[0], r[1]], [r[2], r[1]], [r[2], r[3]], [r[0], r[3]]]
}

fn cap(code: u8) -> ifpdf_raster::Cap {
    match code {
        1 => ifpdf_raster::Cap::Round,
        2 => ifpdf_raster::Cap::Square,
        _ => ifpdf_raster::Cap::Butt,
    }
}

fn join(code: u8) -> ifpdf_raster::Join {
    match code {
        1 => ifpdf_raster::Join::Round,
        2 => ifpdf_raster::Join::Bevel,
        _ => ifpdf_raster::Join::Miter,
    }
}

/// The inverse of an affine map, `None` when it is singular.
pub(crate) fn invert(m: &[f64; 6]) -> Option<[f64; 6]> {
    let [a, b, c, d, e, f] = *m;
    let det = a * d - b * c;
    if !(det.is_finite() && det != 0.0) {
        return None;
    }
    let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
    Some([ia, ib, ic, id, -(e * ia + f * ic), -(e * ib + f * id)])
}

/// What the stroker makes of a stroke besides its pieces.
pub(crate) struct Stroked {
    /// The tolerance of the pieces: the query's, or the stroke's own coarser one.
    pub(crate) t: f64,
    /// The thin marks as lines, not cut; of a stroke with a width the dashes of length 0 with butt
    /// ends, each across the path.
    pub(crate) hairs: Vec<Vec<[f64; 2]>>,
    /// How far a point of `hairs` may lie from its line: the rounding of the stroker, at most `t`.
    pub(crate) off: f64,
    /// The outline cannot be made: a matrix to the stroker not finite in single precision.
    pub(crate) unmade: bool,
    /// The grid of the pieces; `None`: no piece.
    pub(crate) grid: Option<Grid>,
}

impl Stroked {
    fn nothing(t: f64) -> Stroked {
        Stroked {
            t,
            hairs: Vec::new(),
            off: 0.0,
            unmade: false,
            grid: None,
        }
    }
}

/// The warning on `count` stroke outlines left out.
pub(crate) fn unmade(count: u64) -> Warning {
    Warning {
        code: "geometry.content",
        text: format!(
            "{count} stroke outline(s) cannot be made (a matrix to the stroker beyond single precision): left out"
        ),
        object: None,
        offset: None,
    }
}

/// What takes a piece of a stroke: the grid of the stroke's pieces and the piece's flattened
/// contours, under non-zero.
type Each<'a> =
    dyn FnMut(&mut region::Query<'_>, &Grid, Vec<Vec<[f64; 2]>>) -> Result<(), Error> + 'a;

/// The renderer's pieces of a stroke near the working box, through the marks entry: the contours
/// of each to `each`, under non-zero, flattened and not cut. The path is in user space.
#[allow(clippy::too_many_lines)]
pub(crate) fn pieces(
    geo: &mut region::Query<'_>,
    user: &[Seg],
    ctm: &[f64; 6],
    line: &LineState,
    each: &mut Each<'_>,
) -> Result<Stroked, Halt> {
    let t = geo.flat.t;
    let reach = store::reach(line, ctm);
    let page = store::transform(user, ctm);
    let Some(own) = store::control_box(&page) else {
        return Ok(Stroked::nothing(t));
    };
    let bounds = grow(own, reach);
    if !(bounds.iter().all(|v| v.is_finite()) && meets(bounds, geo.q)) {
        return Ok(Stroked::nothing(t));
    }
    geo.work.charge(cost::FED * store::point_count(user))?;
    let thin = line.width == 0.0 || reach <= t / 2.0;
    // An undashed stroke: runs of short lines merged, eps t / 16, so within t / 8 (`merge`).
    let merged = if line.dash.array.is_empty() && !thin {
        let hw = store::half_width(line, ctm);
        merge::lines(user, ctm, t / 16.0, hw, line.cap != 1)
    } else {
        None
    };
    let user = merged.as_deref().unwrap_or(user);
    // Both bounds leave room for the two pixels the grid has on each side of the box: with them its
    // half side is at most the 2^29 steps [`Grid::new`] holds.
    let ts = t.max(region::side(bounds) / f64::from((1u32 << 20) - 4));
    // The stroker's pixels in the tolerance: 4, or as many times more as its box holds, so
    // its own rounding stays far below the tolerance.
    let fine = [16.0, 8.0, 4.0, 2.0].into_iter();
    let pixels = fine
        .map(|f: f64| 4.0 * f)
        .find(|pixels| region::side(bounds) * pixels / ts <= f64::from((1u32 << 22) - 4))
        .unwrap_or(4.0);
    let c = [(bounds[0] + bounds[2]) / 2.0, (bounds[1] + bounds[3]) / 2.0];
    // The stroker's pixels in a point, the pieces' grid and the path at so many pixels.
    let scaled = |pixels: f64| {
        let k = pixels / ts;
        let m = store::mul(ctm, &[k, 0.0, 0.0, k, -c[0] * k, -c[1] * k]);
        let m = m.map(|v| v as f32);
        // Two pixels of the stroker around the box: a pen it widens to a pixel, and its rounding.
        let grid = Grid::new(c, region::side(bounds) / 2.0 + 2.0 / k, 256.0 * k)?;
        let mut path = ifpdf_raster::Path::new(m);
        for seg in user {
            match *seg {
                Seg::Move(p) => path.move_to(p[0], p[1]),
                Seg::Line(p) => path.line_to(p[0], p[1]),
                Seg::Cubic(a, b, e) => path.curve_to(a[0], a[1], b[0], b[1], e[0], e[1]),
                Seg::Close => path.close(),
            }
        }
        m.iter().all(|v| v.is_finite()).then_some((k, grid, path))
    };
    let unmade = || Stroked {
        unmade: true,
        ..Stroked::nothing(ts)
    };
    let Some((mut k, mut grid, mut path)) = scaled(pixels) else {
        return Ok(unmade());
    };
    // A dash of under eight numbers is free.
    geo.work.charge(cost::dash(line.dash.array.len() as u64))?;
    let dash: Vec<f32> = line.dash.array.iter().map(|v| *v as f32).collect();
    let area = ifpdf_raster::Area::Rect(ifpdf_raster::PixelRect {
        x0: 0,
        y0: 0,
        x1: 1,
        y1: 1,
    });
    let Some(frame) = ifpdf_raster::Frame::new(1, 1) else {
        return Ok(Stroked::nothing(ts));
    };
    // The stroker's piece edges, dash pieces outside the window included, within the budget
    // left over their weight: its hit gives up. A thin stroke makes no piece edges: its
    // segments instead (SR2).
    let fill_limits = ifpdf_raster::Limits::default();
    let mut limits = ifpdf_raster::StrokeLimits::default();
    let left = geo.work.left();
    let bound = if thin {
        let most = left / cost::THIN_SEGMENT;
        let bound = most < limits.segments;
        limits.segments = limits.segments.min(most);
        bound
    } else {
        let most = cost::piece_edges_within(left);
        let bound = most < limits.edges;
        limits.edges = limits.edges.min(most);
        bound
    };
    let bounded = if thin {
        "stroke_segments"
    } else {
        "stroke_edges"
    };
    let done = |n: u64| {
        if thin {
            cost::thin_segments(n)
        } else {
            cost::piece_edges(n)
        }
    };
    let mut s = ifpdf_raster::Stroke {
        width: if thin { 0.0 } else { line.width.abs() as f32 },
        cap: cap(line.cap),
        join: join(line.join),
        miter: line.miter as f32,
        dash: (!dash.is_empty()).then_some(ifpdf_raster::Dash {
            array: &dash,
            phase: line.dash.phase,
        }),
        adjust: false,
        gs_adjust: false,
        gs: false,
        glyph: false,
        output_pixel: 1,
        grid: None,
        flatness: pixels,
        variant: ifpdf_raster::Variant::Opaque,
        reflected: false,
        clip: &area,
        frame: &frame,
        fill_limits: &fill_limits,
        limits: &limits,
    };
    // Whether the curves may be split further for their cut ends is settled before a point of them is
    // made; where they may not, the stroker has its fewest pixels. The budget left does not move it,
    // so that every query gives one outline.
    let whole = ifpdf_raster::StrokeLimits::default();
    let depths = |path: &ifpdf_raster::Path, s: &ifpdf_raster::Stroke<'_>| {
        let limits = &whole;
        ifpdf_raster::stroke_depths(path, &ifpdf_raster::Stroke { limits, ..*s })
    };
    if pixels > 4.0 && !depths(&path, &s) {
        let Some(fewest) = scaled(4.0) else {
            return Ok(unmade());
        };
        (k, grid, path) = fewest;
        s.flatness = 4.0;
    }
    let w = grow(geo.q, reach);
    let limit = (1u64 << 62) as f64;
    let fixed = |v: f64, o: f64| ((v - o) * k * 256.0).clamp(-limit, limit);
    let window = [
        fixed(w[0], c[0]).floor() as i64,
        fixed(w[1], c[1]).floor() as i64,
        fixed(w[2], c[0]).ceil() as i64,
        fixed(w[3], c[1]).ceil() as i64,
    ];
    let mut marks = Vec::new();
    let halt = Cell::new(None);
    let mut spent = ifpdf_raster::StrokeWork::default();
    let mut over = 0;
    let work = RefCell::new(&mut geo.work);
    // Within the stroker: a refused charge ends the stroke.
    let charge = |n: u64| {
        work.borrow_mut().charge(n).map_err(|stop| {
            halt.set(Some(stop));
            ifpdf_raster::Error::Limit {
                what: BUDGET,
                need: 0,
                limit: 0,
            }
        })
    };
    let got = ifpdf_raster::stroke::stroke_marks_charged(
        &path,
        &s,
        Some(window),
        Some(&mut over),
        // A chord of a curve under a dash, one unit: in a gap it makes no piece edge.
        &mut |chords| charge(chords),
        &mut spent,
        &mut |mark| {
            let n: u64 = match &mark {
                Mark::Piece(contours) => contours.iter().map(|c| 1 + c.items.len() as u64).sum(),
                Mark::Thin(..) => 2,
            };
            charge(cost::MARK * n)?;
            marks.push(mark);
            Ok(())
        },
    );
    // The search for the depths, also of a stroke that ends early: then within the budget left.
    let depths = geo.work.depths(spent.depths);
    if let Some(stop) = halt.take() {
        geo.work.charge(depths.min(geo.work.left()))?;
        return Err(Halt::Fail(stop));
    }
    let spent = if thin { spent.segments } else { spent.edges };
    match got {
        Err(ifpdf_raster::Error::Limit { what, .. }) if bound && what == bounded => {
            // The query gives up with the stroker's work up to its bound charged, within the
            // budget left (the chords and marks charged since it started may have taken some).
            let done = done(spent).saturating_add(depths).min(geo.work.left());
            geo.work.charge(done)?;
            return Err(Halt::GaveUp);
        }
        Err(ifpdf_raster::Error::Limit { what, need, limit }) => {
            geo.work.charge(depths.min(geo.work.left()))?;
            return Err(Halt::Fail(Error::Limit {
                what: what.to_owned(),
                need,
                limit,
            }));
        }
        _ => {}
    }
    geo.work.charge(done(spent).saturating_add(depths))?;
    // One step of the stroker's grid and eight roundings to `f32` of the largest number on the way
    // there: the products, their coefficients, the shift, the sum.
    let shift = [ctm[4], ctm[5]];
    let far = bounds.iter().chain(&shift);
    let far = far.fold(0.0, |far: f64, v| far.max(v.abs()));
    let off = (1.0 / (256.0 * k) + far / f64::from(1u32 << 21)).min(ts);
    let back = |p: (i64, i64)| [p.0 as f64 / 256.0 / k + c[0], p.1 as f64 / 256.0 / k + c[1]];
    let mut hairs: Vec<Vec<[f64; 2]>> = Vec::new();
    for mark in marks {
        match mark {
            Mark::Piece(contours) => {
                let mut rings = Vec::new();
                for contour in contours {
                    let mut at = back(contour.start);
                    let mut points = vec![at];
                    for item in contour.items {
                        match item {
                            Element::Line(p) => points.push(back(p)),
                            Element::Curve(a, b, e) => {
                                let curve = [at, back(a), back(b), back(e)];
                                let mut tally = Metered {
                                    meter: &mut geo.meter,
                                    work: &mut geo.work,
                                };
                                let flat = &mut geo.flat;
                                flat.cubic(curve, Some(geo.q), &mut tally, &mut points)?;
                            }
                        }
                        at = points.last().copied().unwrap_or(at);
                    }
                    rings.push(points);
                }
                each(geo, &grid, rings)?;
            }
            Mark::Thin(a, b) => {
                let (a, b) = (back(a), back(b));
                match hairs.last_mut() {
                    // Of a stroke with a width it is a dash of no length, a line of its own.
                    Some(hair) if thin && hair.last() == Some(&a) => hair.push(b),
                    _ => hairs.push(vec![a, b]),
                }
            }
        }
    }
    Ok(Stroked {
        // Where the cut ends go farther than that, they tell it.
        t: ts.max(over as f64 / (256.0 * k)),
        hairs,
        off,
        unmade: false,
        grid: Some(grid),
    })
}

/// One query.
struct Run<'g> {
    geo: region::Query<'g>,
    outlines: &'g [store::GlyphOutline],
    cutter: Cutter,
    qp: [f64; 4],
    t: f64,
    strokes: StrokeAs,
    parts: Parts,
    media: [f64; 4],
    /// Stroke outlines that cannot be made (a matrix to the stroker not finite in single
    /// precision): left out, one `geometry.content` warning.
    unmade: u64,
}

impl Run<'_> {
    /// The own subpaths of `segs` that lie within the region's box (no other can be unchanged).
    fn own(&mut self, segs: &[Seg], out: &mut Vec<Own>) -> Result<(), Error> {
        let inner = match self.cutter {
            Cutter::Rect(b) => b,
            Cutter::Disc(c, r) => [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
        };
        for ((start, cubics), _) in own_subpaths(segs) {
            let mut points = vec![start];
            let within = cubics.iter().all(|c| {
                c.iter()
                    .all(|p| cut::within([p[0], p[1], p[0], p[1]], inner))
            });
            if !within || !cut::within([start[0], start[1], start[0], start[1]], inner) {
                continue;
            }
            let mut at = start;
            for c in &cubics {
                let [a, b, e] = *c;
                let mut tally = Metered {
                    meter: &mut self.geo.meter,
                    work: &mut self.geo.work,
                };
                (self.geo.flat).cubic([at, a, b, e], Some(self.qp), &mut tally, &mut points)?;
                at = e;
            }
            out.push(Own {
                start,
                cubics,
                points: trimmed(points),
            });
        }
        Ok(())
    }

    /// The edges of an area's rings within the region; a ring left whole that is an own subpath
    /// unchanged is given as its curves.
    fn rings(&mut self, area: &Area, own: &[Own], out: &mut Vec<Edge>) -> Result<(), Error> {
        let eps = self.geo.eps;
        let own = Unchanged::new(own, eps);
        for ring in area.iter().flatten() {
            let (pieces, whole) = self.cutter.cut(ring, true, eps);
            if whole {
                if let Some(o) = own.find(ring, &mut self.geo.work)? {
                    out.push(Edge::Curves {
                        start: o.start,
                        segments: o.cubics.clone(),
                        closed: true,
                    });
                    continue;
                }
                if let Some(mut points) = pieces.into_iter().next() {
                    points.pop();
                    out.push(Edge::Line {
                        points,
                        closed: true,
                    });
                }
                continue;
            }
            out.extend(
                pieces
                    .into_iter()
                    .filter(|p| p.len() >= 2)
                    .map(|points| Edge::Line {
                        points,
                        closed: false,
                    }),
            );
        }
        Ok(())
    }

    /// Contours under `rule` within the clip region of `clip` (and `Q′`).
    fn clipped(
        &mut self,
        contours: &[Vec<[f64; 2]>],
        rule: FillRule,
        clip: Option<u32>,
    ) -> Result<Area, Error> {
        Ok(match self.geo.region(clip)? {
            Clip::Rect(r) if region::empty(r) => Area::new(),
            Clip::Rect(r) => {
                let cut: Vec<_> = contours.iter().map(|c| cut::contour(c, r)).collect();
                cost::normalize(&mut self.geo.work, &cut, rule)?
            }
            Clip::Area(a) if a.is_empty() => Area::new(),
            Clip::Area(a) => {
                let cut: Vec<_> = contours.iter().map(|c| cut::contour(c, self.qp)).collect();
                cost::intersect(&mut self.geo.work, &cut, rule, &a)?
            }
        })
    }

    /// The parts of a thin line within the clip region of `clip`, its points up to `off` from the
    /// line painted.
    fn clip_line(
        &mut self,
        points: &[[f64; 2]],
        off: f64,
        clip: Option<u32>,
    ) -> Result<Vec<Vec<[f64; 2]>>, Error> {
        Ok(match self.geo.region(clip)? {
            Clip::Rect(r) if region::empty(r) => Vec::new(),
            Clip::Rect(r) => cut::thin_line(points, r, off, false),
            Clip::Area(a) if a.is_empty() => Vec::new(),
            Clip::Area(a) => {
                let eps = self.geo.eps.max(off);
                let pieces = cut::polyline(points, self.qp).0;
                let segments: u64 = pieces
                    .iter()
                    .map(|p| p.len().saturating_sub(1) as u64)
                    .sum();
                let charge = cost::edge_test(segments, cost::vertices(&a));
                self.geo.work.charge(charge)?;
                let mut inside = Vec::new();
                for piece in &pieces {
                    let (work, meter) = (&mut self.geo.work, &mut self.geo.meter);
                    inside.extend(cut::in_area(piece, &a, eps, work, meter)?.0);
                }
                inside
            }
        })
    }

    /// The fill of a path (D8).
    fn path_fill(
        &mut self,
        segs: &[Seg],
        rule: FillRule,
        clip: Option<u32>,
    ) -> Result<Vec<Edge>, Halt> {
        self.charge(cost::FED * store::point_count(segs))?;
        let area = self.geo.fill_area(segs, rule, clip)?;
        let mut own = Vec::new();
        if !area.is_empty() {
            self.own(segs, &mut own)?;
        }
        let mut edges = Vec::new();
        self.rings(&area, &own, &mut edges)?;
        Ok(edges)
    }

    /// The fill of a text show: the union of its glyphs under non-zero, within the clip.
    fn text_fill(
        &mut self,
        glyphs: &[store::Placed],
        clip: Option<u32>,
    ) -> Result<Vec<Edge>, Halt> {
        let mut placed = Vec::new();
        for glyph in glyphs {
            let Some(outline) = self.outlines.get(glyph.outline as usize) else {
                continue;
            };
            if !outline.may_meet(&glyph.matrix, 0.0, self.qp) {
                continue;
            }
            let segs = store::transform(&outline.segs, &glyph.matrix);
            if store::control_box(&segs).is_some_and(|b| meets(b, self.qp)) {
                self.charge(cost::FED * store::point_count(&segs))?;
                placed.push(segs);
            }
        }
        if placed.is_empty() {
            return Ok(Vec::new());
        }
        let area = match self.geo.region(clip)? {
            Clip::Rect(r) if region::empty(r) => Area::new(),
            Clip::Rect(r) => self.geo.glyphs(glyphs, r)?,
            Clip::Area(a) if a.is_empty() => Area::new(),
            Clip::Area(a) => {
                let union = self.geo.glyphs(glyphs, self.qp)?;
                let rings = region::flat_rings(&union);
                cost::intersect(&mut self.geo.work, &rings, FillRule::NonZero, &a)?
            }
        };
        let mut own = Vec::new();
        if !area.is_empty() {
            for segs in &placed {
                self.own(segs, &mut own)?;
            }
        }
        let mut edges = Vec::new();
        self.rings(&area, &own, &mut edges)?;
        Ok(edges)
    }

    /// A stroke as its path (D9), each line cut to the region; a subpath kept whole by the clip
    /// and the region is given as its curves.
    fn stroke_path(
        &mut self,
        segs: &[Seg],
        clip: Option<u32>,
        edges: &mut Vec<Edge>,
    ) -> Result<(), Halt> {
        self.charge(cost::FED * store::point_count(segs))?;
        let lines = self.geo.stroke_path(segs, clip)?;
        let points: u64 = lines.iter().map(|l| l.points.len() as u64).sum();
        self.charge(cost::POINT * points)?;
        let eps = self.geo.eps;
        let mut own: Option<Vec<_>> = None;
        for line in lines {
            let (pieces, whole) = self.cutter.cut(&line.points, line.closed, eps);
            if whole && let Some(index) = line.sub {
                let subs = own.get_or_insert_with(|| own_subpaths(segs));
                if let Some(((start, cubics), _)) = subs.get(index) {
                    edges.push(Edge::Curves {
                        start: *start,
                        segments: cubics.clone(),
                        closed: line.closed,
                    });
                    continue;
                }
            }
            if whole && line.closed {
                if let Some(mut points) = pieces.into_iter().next() {
                    points.pop();
                    edges.push(Edge::Line {
                        points,
                        closed: true,
                    });
                }
                continue;
            }
            edges.extend(
                pieces
                    .into_iter()
                    .filter(|p| p.len() >= 2)
                    .map(|points| Edge::Line {
                        points,
                        closed: false,
                    }),
            );
        }
        Ok(())
    }

    /// A stroke as its outline (D10): the renderer's pieces ([`pieces`]), each normalised alone,
    /// united, all on one grid, within the clip and cut to the region; thin marks as hairlines. The
    /// tolerance of the edges: `t`, or the stroke's own coarser one.
    fn outline(
        &mut self,
        user: &[Seg],
        ctm: &[f64; 6],
        line: &LineState,
        clip: Option<u32>,
        edges: &mut Vec<Edge>,
    ) -> Result<f64, Halt> {
        let qp = self.qp;
        let mut areas = Vec::new();
        let made = pieces(
            &mut self.geo,
            user,
            ctm,
            line,
            &mut |geo, grid, contours| {
                let b = clip::meet(qp, grid.room);
                let rings: Vec<_> = contours
                    .iter()
                    .map(|contour| cut::contour(contour, b))
                    .filter(|ring| ring.len() >= 3)
                    .collect();
                let area = cost::normalize_piece(&mut geo.work, &rings, grid)?;
                if !area.is_empty() {
                    areas.push(area);
                }
                Ok(())
            },
        )?;
        self.unmade += u64::from(made.unmade);
        let union = match (areas.len(), &made.grid) {
            (2.., Some(grid)) => cost::union_pieces(&mut self.geo.work, areas, grid)?,
            _ => areas.pop().unwrap_or_default(),
        };
        if !union.is_empty() {
            let area = self.clipped(&region::flat_rings(&union), FillRule::NonZero, clip)?;
            // The slivers below a thousandth of the tolerance, so every query gives one outline.
            let eps = self.t / 1000.0;
            let area: Area = area
                .iter()
                .map(|shape| {
                    let rings = shape.iter().map(|r| clean(r, eps));
                    rings.filter(|r| r.len() >= 3).collect::<Vec<_>>()
                })
                .filter(|shape| !shape.is_empty())
                .collect();
            self.rings(&area, &[], edges)?;
        }
        let eps = self.geo.eps;
        for hair in made.hairs {
            for piece in self.clip_line(&hair, made.off, clip)? {
                let (cut, _) = self.cutter.cut(&piece, false, eps);
                edges.extend(
                    cut.into_iter()
                        .filter(|p| p.len() >= 2)
                        .map(|points| Edge::Hairline { points }),
                );
            }
        }
        Ok(made.t)
    }

    /// The bounds of an image, a form or a shading (D12–D14).
    fn bounds(&mut self, stored: &Stored) -> Result<Vec<Edge>, Halt> {
        self.charge(cost::BOUNDS)?;
        let area = match &stored.geometry {
            Geometry::Quad(quad) | Geometry::Shading(Some(quad)) => {
                self.clipped(&[quad.to_vec()], FillRule::NonZero, stored.clip)?
            }
            Geometry::Shading(None) => match (stored.clip, self.geo.region(stored.clip)?) {
                (None, _) => self.clipped(&[ring(self.media)], FillRule::NonZero, None)?,
                (Some(_), Clip::Rect(r)) if region::empty(r) => Area::new(),
                (Some(_), Clip::Rect(r)) => {
                    cost::normalize(&mut self.geo.work, &[ring(r)], FillRule::NonZero)?
                }
                (Some(_), Clip::Area(a)) => {
                    // The clip region's own vertices, as a polygon operation's output.
                    self.charge(cost::OUTPUT * cost::vertices(&a))?;
                    (*a).clone()
                }
            },
            _ => Area::new(),
        };
        let mut edges = Vec::new();
        self.rings(&area, &[], &mut edges)?;
        Ok(edges)
    }

    /// The hits of one object, in the order fill, stroke, bounds; the flattening's hit of the
    /// budget left gives up.
    fn object(
        &mut self,
        object: &Object,
        stored: &Stored,
        out: &mut dyn FnMut(Hit<'_>) -> Flow,
    ) -> Result<(), Halt> {
        self.hits(object, stored, out)
            .map_err(|halt| self.halt(halt))
    }

    /// A refused charge (`geometry.limit` with [`Work::gave_up`]) is a give-up.
    fn halt(&self, halt: Halt) -> Halt {
        match halt {
            Halt::Fail(Error::Limit { .. }) if self.geo.work.gave_up => Halt::GaveUp,
            other => other,
        }
    }

    /// Makes the charge `n` (or refuses it whole: the query gives up).
    fn charge(&mut self, n: u64) -> Result<(), Halt> {
        Ok(self.geo.work.charge(n)?)
    }

    fn hits(
        &mut self,
        object: &Object,
        stored: &Stored,
        out: &mut dyn FnMut(Hit<'_>) -> Flow,
    ) -> Result<(), Halt> {
        if self.geo.work.cancelled() {
            return Err(Halt::Fail(Error::Cancelled));
        }
        let clip = stored.clip;
        let mut hits: Vec<(Part, Vec<Edge>, f64)> = Vec::new();
        match (object.kind, &stored.geometry) {
            (Kind::Path, Geometry::Path { segs, fill }) => {
                if let (true, Some(_), Some(rule)) = (self.parts.fill, &object.fill, fill) {
                    self.geo.meter.reset();
                    let edges = self.path_fill(segs, *rule, clip)?;
                    hits.push((Part::Fill, edges, self.t));
                }
                if let (true, Some(_), Some(stroke)) =
                    (self.parts.stroke, &object.stroke, &stored.stroke)
                {
                    self.geo.meter.reset();
                    let mut edges = Vec::new();
                    let t = match self.strokes {
                        StrokeAs::Path => {
                            self.stroke_path(segs, clip, &mut edges)?;
                            self.t
                        }
                        StrokeAs::Outline => {
                            self.outline(&stroke.user, &stroke.ctm, &stroke.line, clip, &mut edges)?
                        }
                    };
                    hits.push((Part::Stroke, edges, t));
                }
            }
            (Kind::Text, Geometry::Text { glyphs, ctm }) => {
                if self.parts.fill && object.fill.is_some() {
                    self.geo.meter.reset();
                    let edges = self.text_fill(glyphs, clip)?;
                    hits.push((Part::Fill, edges, self.t));
                }
                if let (true, Some(_), Some(stroke)) =
                    (self.parts.stroke, &object.stroke, &stored.stroke)
                {
                    self.geo.meter.reset();
                    let mut edges = Vec::new();
                    let mut t = self.t;
                    let inverse = invert(ctm);
                    let reach = store::reach(&stroke.line, ctm);
                    for glyph in glyphs {
                        let Some(outline) = self.outlines.get(glyph.outline as usize) else {
                            continue;
                        };
                        if !outline.may_meet(&glyph.matrix, reach, self.qp) {
                            continue;
                        }
                        let page = store::transform(&outline.segs, &glyph.matrix);
                        let near = store::control_box(&page)
                            .is_some_and(|b| meets(grow(b, reach), self.qp));
                        if !near {
                            continue;
                        }
                        match (self.strokes, inverse) {
                            (StrokeAs::Path, _) => self.stroke_path(&page, clip, &mut edges)?,
                            (StrokeAs::Outline, Some(inverse)) => {
                                let user = store::transform(&page, &inverse);
                                t = t.max(self.outline(
                                    &user,
                                    ctm,
                                    &stroke.line,
                                    clip,
                                    &mut edges,
                                )?);
                            }
                            (StrokeAs::Outline, None) => self.unmade += 1,
                        }
                    }
                    hits.push((Part::Stroke, edges, t));
                }
            }
            (Kind::Image | Kind::ImageMask | Kind::Shading | Kind::Form, _)
                if self.parts.bounds =>
            {
                self.geo.meter.reset();
                let edges = self.bounds(stored)?;
                hits.push((Part::Bounds, edges, self.t));
            }
            _ => {}
        }
        for (part, edges, tolerance) in hits {
            if edges.is_empty() {
                continue;
            }
            let hit = Hit {
                object,
                part,
                edges,
                tolerance,
            };
            if out(hit) == Flow::Stop {
                return Err(Halt::Stopped);
            }
        }
        Ok(())
    }
}

impl PageGeometry {
    /// Item 3: the edges of what is painted in `query.region`, after the CTM and the clip, as
    /// [`Hit`]s to `out` in paint order (per object: fill, stroke, bounds), optional content that
    /// is off included. Filled paths give the boundary of their fill area, text the boundary of
    /// its glyphs' union; a stroke gives its outline as the renderer paints it, or its path
    /// ([`Query::strokes`]); images, shadings and forms give their clipped bounds. An edge painted
    /// over stays. [`Query::parts`] leaves fills, strokes or bounds out, their work included;
    /// [`Query::objects`] does the same for every object but those of its list.
    /// Every edge is cut to the region; a subpath of the object's own that the clip, the fill rule
    /// and the region leave unchanged comes as [`Edge::Curves`].
    ///
    /// `Flow::Stop` from `out` ends the query ([`Answer::Stopped`]); before a charge that would
    /// pass [`Query::budget`] it gives up ([`Answer::GaveUp`], the hits given are incomplete, the
    /// work at most the budget). The work is counted in the units of [`crate::WORK_PER_MS`], about
    /// 10 ns each on the reference machine; what is charged and the spread measured are stated
    /// there, the cancel latency at [`Query::cancel`]. A tolerance that is not finite or
    /// not above 0, or a region that is not finite (a radius below 0, a rectangle with `x0 > x1`
    /// or `y0 > y1`), or a number of [`Query::objects`] the page does not have, is
    /// [`Error::Options`]; a tolerance below the page's floor is raised, with a
    /// `geometry.tolerance` warning in the [`Answer`]. The flattened points of one hit are bounded
    /// by [`crate::Limits::flattened`].
    pub fn edges(
        &self,
        query: &Query,
        out: &mut dyn FnMut(Hit<'_>) -> Flow,
    ) -> Result<Answer, Error> {
        let (t, raised) = region::tolerance(query.tolerance, self.media)?;
        let mut warnings = Vec::new();
        if raised {
            warnings.push(warning(format!(
                "the tolerance {} pt is below the page's floor: raised to {t} pt",
                query.tolerance
            )));
        }
        let w = region::whole(self.media);
        let (cutter, q) = match query.region {
            Region::Circle { center, radius } => {
                if !(center.iter().all(|v| v.is_finite()) && radius.is_finite() && radius >= 0.0) {
                    return Err(Error::Options(format!(
                        "the circle at {center:?} of radius {radius}: finite numbers and a radius of 0 or more are needed"
                    )));
                }
                let [x, y] = center;
                (
                    Cutter::Disc(center, radius),
                    [x - radius, y - radius, x + radius, y + radius],
                )
            }
            Region::Rect(r) => {
                if !(r.iter().all(|v| v.is_finite()) && r[0] <= r[2] && r[1] <= r[3]) {
                    return Err(Error::Options(format!(
                        "the rectangle {r:?}: finite numbers with x0 <= x1 and y0 <= y1 are needed"
                    )));
                }
                (Cutter::Rect(r), r)
            }
            Region::Page => (Cutter::Rect(w), w),
        };
        let qp = region::bounded(grow(q, 4.0 * t));
        let candidates = match &query.objects {
            Some(asked) => self.asked(asked)?,
            None => self.index.find(qp),
        };
        let meter = Meter::new(
            self.limits.flattened,
            "points flattened by one edges hit",
            query.cancel.clone(),
        );
        let mut geo = region::Query::new(&self.clips, &self.outlines, qp, t, meter);
        geo.work = Work::new(query.budget, query.cancel.clone());
        let mut run = Run {
            geo,
            outlines: &self.outlines,
            cutter,
            qp,
            t,
            strokes: query.strokes,
            parts: query.parts,
            media: self.media,
            unmade: 0,
        };
        let mut ended = Ok(());
        for id in candidates {
            // Each candidate, of the index or of the list, is work.
            if let Err(halt) = run.charge(cost::CANDIDATE) {
                ended = Err(run.halt(halt));
                break;
            }
            let (Some(object), Some(stored)) =
                (self.objects.get(id as usize), self.stored.get(id as usize))
            else {
                continue;
            };
            if !meets(object.bounds, qp) {
                continue;
            }
            if let Err(halt) = run.object(object, stored, out) {
                ended = Err(halt);
                break;
            }
        }
        if run.geo.flat.capped {
            warnings.push(warning(format!(
                "a curve needs more than 2^20 steps at {t} pt: flattened in 2^20, coarser than the tolerance"
            )));
        }
        if run.unmade > 0 {
            warnings.push(unmade(run.unmade));
        }
        let work = run.geo.work.count;
        match ended {
            Ok(()) => Ok(Answer::Done { work, warnings }),
            Err(Halt::GaveUp) => Ok(Answer::GaveUp { work, warnings }),
            Err(Halt::Stopped) => Ok(Answer::Stopped { work, warnings }),
            Err(Halt::Fail(error)) => Err(error),
        }
    }

    /// The numbers of [`Query::objects`] in paint order, each once.
    fn asked(&self, objects: &[usize]) -> Result<Vec<u32>, Error> {
        let count = self.objects.len();
        let mut asked = Vec::with_capacity(objects.len());
        for &number in objects {
            match u32::try_from(number) {
                Ok(id) if number < count => asked.push(id),
                _ => {
                    return Err(Error::Options(format!(
                        "object {number} of the query: the page has {count} objects, numbered from 0"
                    )));
                }
            }
        }
        asked.sort_unstable();
        asked.dedup();
        Ok(asked)
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_host::Cancel;

    use super::*;

    const EPS: f64 = 1.0e-5;

    fn own(points: Vec<[f64; 2]>) -> Own {
        Own {
            start: [0.0, 0.0],
            cubics: Vec::new(),
            points,
        }
    }

    /// A regular polygon of 12 points.
    fn round([x, y]: [f64; 2], r: f64) -> Vec<[f64; 2]> {
        let at = |i: i32| f64::from(i) * std::f64::consts::TAU / 12.0;
        (0..12)
            .map(|i| [x + r * at(i).cos(), y + r * at(i).sin()])
            .collect()
    }

    /// `n` letters of two contours, 40 a row.
    fn letters(n: u32) -> Vec<Own> {
        let at = |i: u32| [f64::from(i % 40) * 12.0, f64::from(i / 40) * 12.0];
        let both = |i| [own(round(at(i), 5.0)), own(round(at(i), 3.0))];
        (0..n).flat_map(both).collect()
    }

    /// The work of finding every one of `subs` as a ring.
    fn work_of(subs: &[Own]) -> u64 {
        let index = Unchanged::new(subs, EPS);
        let mut work = Work::new(None, Cancel::new());
        for o in subs {
            assert!(index.find(&o.points, &mut work).expect("find").is_some());
        }
        work.count
    }

    /// The index gives the first own subpath that a walk over all of them gives.
    #[test]
    fn unchanged_as_by_a_walk() {
        let side = CELL * EPS;
        let mut subs = letters(200);
        // The same contour again, also from another point and turned back.
        for i in [0, 7, 7, 150] {
            let mut points = subs[i].points.clone();
            subs.push(own(points.clone()));
            points.rotate_left(5);
            points.reverse();
            subs.push(own(points));
        }
        // Boxes with sides on the borders of cells, one box for two contours, and a place later in
        // the cells of a lower key.
        for k in 0..4 {
            let (x, y) = (f64::from(k) * side, -f64::from(k) * side);
            let (r, t) = (x + 50.0 * side, y + 70.0 * side);
            let (u, v) = (x + 9.0 * side, y + 9.0 * side);
            subs.push(own(vec![[r, y], [r, t], [x, t], [u, v]]));
            subs.push(own(vec![[x, y], [r, y], [r, t], [x, t]]));
            subs.push(own(vec![[x, y], [r, y], [r, t], [x, t]]));
            let d = EPS * 0.8;
            subs.push(own(vec![[x - d, y], [r, y], [r, t + d], [x, t]]));
        }
        let index = Unchanged::new(&subs, EPS);
        let place = |o: Option<&Own>| o.and_then(|o| subs.iter().position(|s| std::ptr::eq(s, o)));
        let mut work = Work::new(None, Cancel::new());
        let (mut found, mut other) = (0, 0);
        for (i, sub) in subs.iter().enumerate() {
            for off in [0.0, 0.5 * EPS, -0.5 * EPS, 0.9 * EPS, -0.9 * EPS, 3.0 * EPS] {
                let mut ring = sub.points.clone();
                for (k, p) in ring.iter_mut().enumerate() {
                    p[k % 2] += off;
                }
                ring.rotate_left(i % 4);
                if i % 3 == 0 {
                    ring.reverse();
                }
                let walk = subs
                    .iter()
                    .position(|o| same_ring(&ring, &o.points, EPS, &mut work).expect("compare"));
                let by_index = place(index.find(&ring, &mut work).expect("find"));
                assert_eq!(by_index, walk, "subpath {i} moved by {off}");
                found += usize::from(walk.is_some());
                other += usize::from(walk.is_some_and(|w| w != i));
            }
        }
        assert!(
            found > 5 * 400 && other > 40,
            "{found} found, {other} other"
        );
    }

    /// The points compared grow with the rings: a walk over all makes 16 times as many of 4 times
    /// the letters.
    #[test]
    fn comparisons_grow_with_the_rings() {
        let (few, many) = (work_of(&letters(500)), work_of(&letters(2000)));
        assert!(few >= 1000 && many <= 5 * few, "{few}, {many}");
    }

    /// Many contours of one box that are not the ring, and one that passes one point many times:
    /// the budget and the cancel flag end the search inside.
    #[test]
    fn a_crowd_of_one_box_is_bounded() {
        let ring = vec![[0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0]];
        let crowd: Vec<_> = (1..=40_000)
            .map(|k| {
                let x = f64::from(k) * 1.0e-4;
                own(vec![[0.0, x], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0]])
            })
            .chain([own(vec![[0.0, 0.0], [9.0, 9.0], [9.0, 0.0], [0.0, 9.0]])])
            .collect();
        let turns = |last: [f64; 2]| {
            let mut points = [[0.0, 0.0], [9.0, 0.0], [9.0, 9.0]].repeat(700);
            points.push(last);
            points
        };
        let star = [own(turns([0.0, 9.0]))];
        for (name, subs, ring) in [
            ("crowd", &crowd[..], ring),
            ("star", &star, turns([1.0, 9.0])),
        ] {
            let index = Unchanged::new(subs, EPS);
            let mut work = Work::new(None, Cancel::new());
            assert!(index.find(&ring, &mut work).expect("find").is_none());
            let whole = work.count;
            assert!(whole > 30_000, "{name}: {whole}");

            let mut work = Work::new(Some(whole - 1), Cancel::new());
            let error = index.find(&ring, &mut work).err();
            assert!(matches!(error, Some(Error::Limit { .. })), "{name}");
            assert!(work.gave_up && work.count < whole, "{name}");

            let cancel = Cancel::new();
            let mut work = Work::new(None, cancel.clone());
            work.charge(1).expect("the first poll");
            cancel.cancel();
            let error = index.find(&ring, &mut work).err();
            assert!(matches!(error, Some(Error::Cancelled)), "{name}");
            assert!(work.count <= 8192, "{name}: {}", work.count);
        }
    }
}
