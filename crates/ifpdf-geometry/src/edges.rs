//! Item 3 (design "Item 3"): the edges of what is painted in a region of the page.
use ifpdf_content::FillRule;
use ifpdf_raster::stroke::record::{Element, Mark};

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

/// The ring is the own subpath's points, cyclically, in either direction, within `eps`.
fn same_ring(ring: &[[f64; 2]], own: &[[f64; 2]], eps: f64) -> bool {
    let n = own.len();
    if n != ring.len() || n < 3 {
        return false;
    }
    let near = |a: Option<&[f64; 2]>, b: Option<&[f64; 2]>| match (a, b) {
        (Some(a), Some(b)) => (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps,
        _ => false,
    };
    (0..n).filter(|&j| near(own.get(j), ring.first())).any(|j| {
        let forward = (0..n).all(|i| near(ring.get(i), own.get((j + i) % n)));
        forward || (0..n).all(|i| near(ring.get(i), own.get((j + n - i) % n)))
    })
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
    /// The thin marks as lines, not cut.
    pub(crate) hairs: Vec<Vec<[f64; 2]>>,
    /// The outline cannot be made: a matrix to the stroker not finite in single precision.
    pub(crate) unmade: bool,
}

impl Stroked {
    fn nothing(t: f64) -> Stroked {
        Stroked {
            t,
            hairs: Vec::new(),
            unmade: false,
        }
    }
}

/// The warning on `count` stroke outlines left out.
pub(crate) fn unmade(count: u64) -> Warning {
    Warning {
        code: "geometry.content",
        text: format!(
            "{count} stroke outline(s) cannot be made (a matrix to the stroker beyond single precision, or a singular CTM under text): left out"
        ),
        object: None,
        offset: None,
    }
}

/// What takes a piece of a stroke: its flattened contours, under non-zero.
type Each<'a> = dyn FnMut(&mut region::Query<'_>, Vec<Vec<[f64; 2]>>) -> Result<(), Error> + 'a;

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
    let merged = if line.dash.is_empty() && !thin {
        let hw = store::half_width(line, ctm);
        merge::lines(user, ctm, t / 16.0, hw, line.cap != 1)
    } else {
        None
    };
    let user = merged.as_deref().unwrap_or(user);
    let ts = t.max(region::side(bounds) / f64::from(1u32 << 20));
    let k = 4.0 / ts;
    let c = [(bounds[0] + bounds[2]) / 2.0, (bounds[1] + bounds[3]) / 2.0];
    let m = store::mul(ctm, &[k, 0.0, 0.0, k, -c[0] * k, -c[1] * k]);
    let m = m.map(|v| v as f32);
    if !m.iter().all(|v| v.is_finite()) {
        return Ok(Stroked {
            unmade: true,
            ..Stroked::nothing(ts)
        });
    }
    let mut path = ifpdf_raster::Path::new(m);
    for seg in user {
        match *seg {
            Seg::Move(p) => path.move_to(p[0], p[1]),
            Seg::Line(p) => path.line_to(p[0], p[1]),
            Seg::Cubic(a, b, e) => path.curve_to(a[0], a[1], b[0], b[1], e[0], e[1]),
            Seg::Close => path.close(),
        }
    }
    let dash: Vec<f32> = line.dash.iter().map(|v| *v as f32).collect();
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
    let s = ifpdf_raster::Stroke {
        width: if thin { 0.0 } else { line.width.abs() as f32 },
        cap: cap(line.cap),
        join: join(line.join),
        miter: line.miter as f32,
        dash: (!dash.is_empty()).then_some(ifpdf_raster::Dash {
            array: &dash,
            phase: line.phase,
        }),
        adjust: false,
        gs_adjust: false,
        gs: false,
        glyph: false,
        output_pixel: 1,
        grid: None,
        flatness: 4.0,
        variant: ifpdf_raster::Variant::Opaque,
        reflected: false,
        clip: &area,
        frame: &frame,
        fill_limits: &fill_limits,
        limits: &limits,
    };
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
    let mut halt = None;
    let mut spent = ifpdf_raster::StrokeWork::default();
    let work = &mut geo.work;
    let got = ifpdf_raster::stroke_marks(&path, &s, Some(window), &mut spent, &mut |mark| {
        let n: u64 = match &mark {
            Mark::Piece(contours) => contours.iter().map(|c| 1 + c.items.len() as u64).sum(),
            Mark::Thin(..) => 2,
        };
        match work.charge(cost::MARK * n) {
            Ok(()) => {
                marks.push(mark);
                Ok(())
            }
            Err(stop) => {
                halt = Some(stop);
                Err(ifpdf_raster::Error::Limit {
                    what: BUDGET,
                    need: 0,
                    limit: 0,
                })
            }
        }
    });
    if let Some(stop) = halt {
        return Err(Halt::Fail(stop));
    }
    let spent = if thin { spent.segments } else { spent.edges };
    match got {
        Err(ifpdf_raster::Error::Limit { what, .. }) if bound && what == bounded => {
            // The query gives up with the stroker's work up to its bound charged, within the
            // budget left (the marks charged since it started may have taken some).
            let done = done(spent).min(geo.work.left());
            geo.work.charge(done)?;
            return Err(Halt::GaveUp);
        }
        Err(ifpdf_raster::Error::Limit { what, need, limit }) => {
            return Err(Halt::Fail(Error::Limit {
                what: what.to_owned(),
                need,
                limit,
            }));
        }
        _ => {}
    }
    geo.work.charge(done(spent))?;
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
                each(geo, rings)?;
            }
            Mark::Thin(a, b) => {
                let (a, b) = (back(a), back(b));
                match hairs.last_mut() {
                    Some(hair) if hair.last() == Some(&a) => hair.push(b),
                    _ => hairs.push(vec![a, b]),
                }
            }
        }
    }
    Ok(Stroked {
        t: ts,
        hairs,
        unmade: false,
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
    /// precision, a singular CTM under text): left out, one `geometry.content` warning.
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
    fn rings(&self, area: &Area, own: &[Own], out: &mut Vec<Edge>) {
        let eps = self.geo.eps;
        for ring in area.iter().flatten() {
            let (pieces, whole) = self.cutter.cut(ring, true, eps);
            if whole {
                if let Some(o) = own.iter().find(|o| same_ring(ring, &o.points, eps)) {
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

    /// The parts of a polyline within the clip region of `clip`.
    fn clip_line(
        &mut self,
        points: &[[f64; 2]],
        clip: Option<u32>,
    ) -> Result<Vec<Vec<[f64; 2]>>, Error> {
        Ok(match self.geo.region(clip)? {
            Clip::Rect(r) if region::empty(r) => Vec::new(),
            Clip::Rect(r) => cut::polyline(points, r).0,
            Clip::Area(a) if a.is_empty() => Vec::new(),
            Clip::Area(a) => {
                let eps = self.geo.eps;
                let pieces = cut::polyline(points, self.qp).0;
                let segments: u64 = pieces
                    .iter()
                    .map(|p| p.len().saturating_sub(1) as u64)
                    .sum();
                let charge = cost::edge_test(segments, cost::vertices(&a));
                self.geo.work.charge(charge)?;
                pieces
                    .iter()
                    .flat_map(|piece| cut::in_area(piece, &a, eps).0)
                    .collect()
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
        self.rings(&area, &own, &mut edges);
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
        self.rings(&area, &own, &mut edges);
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
    /// united, within the clip and cut to the region; thin marks as hairlines. The tolerance of the
    /// edges: `t`, or the stroke's own coarser one.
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
        let made = pieces(&mut self.geo, user, ctm, line, &mut |geo, contours| {
            let rings: Vec<_> = contours
                .iter()
                .map(|contour| cut::contour(contour, qp))
                .filter(|ring| ring.len() >= 3)
                .collect();
            let area = cost::normalize(&mut geo.work, &rings, FillRule::NonZero)?;
            if !area.is_empty() {
                areas.push(area);
            }
            Ok(())
        })?;
        self.unmade += u64::from(made.unmade);
        let union = match areas.len() {
            0 => Area::new(),
            1 => areas.pop().unwrap_or_default(),
            _ => cost::union(&mut self.geo.work, &areas)?,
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
            self.rings(&area, &[], edges);
        }
        let eps = self.geo.eps;
        for hair in made.hairs {
            for piece in self.clip_line(&hair, clip)? {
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
        self.rings(&area, &[], &mut edges);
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
                    for glyph in glyphs {
                        let Some(outline) = self.outlines.get(glyph.outline as usize) else {
                            continue;
                        };
                        let page = store::transform(&outline.segs, &glyph.matrix);
                        let near = store::control_box(&page).is_some_and(|b| {
                            meets(grow(b, store::reach(&stroke.line, ctm)), self.qp)
                        });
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
    /// over stays. [`Query::parts`] leaves fills, strokes or bounds out, their work included.
    /// Every edge is cut to the region; a subpath of the object's own that the clip, the fill rule
    /// and the region leave unchanged comes as [`Edge::Curves`].
    ///
    /// `Flow::Stop` from `out` ends the query ([`Answer::Stopped`]); before a charge that would
    /// pass [`Query::budget`] it gives up ([`Answer::GaveUp`], the hits given are incomplete, the
    /// work at most the budget). The work is counted in the units of [`crate::WORK_PER_MS`], about
    /// 10 ns each on the reference machine; what is charged and the spread measured are stated
    /// there, the cancel latency at [`Query::cancel`]. A tolerance that is not finite or
    /// not above 0, or a region that is not finite (a radius below 0, a rectangle with `x0 > x1`
    /// or `y0 > y1`), is [`Error::Options`]; a tolerance below the page's floor is raised, with a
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
        for id in self.index.find(qp) {
            // Each candidate of the index is work.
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
}
