//! `(u, v)` of the pixels of a patch of types 6 and 7: the parameter square in a grid of cells,
//! each two triangles, whose map is within [`BOUND`] of the patch. Where the patch folds, the
//! largest `v` counts, then the largest `u` (ISO 32000-2, 8.7.4.5.7). What a pixel gets depends on
//! the patch and on the pixel alone. Nothing here knows a colour or an order of patches.
//!

use ifpdf_host::Cancel;

/// A point of the raster of the geometry, pixels.
pub(super) type Point = [f64; 2];

/// The poles `P[v][u]` of a patch.
pub(super) type Poles = [[Point; 4]; 4];

/// The largest distance between a point of the patch and that of its cell, pixels.
const BOUND: f64 = 1.0 / 16.0;

/// The cells of a block, at most.
const BLOCK: u64 = 16;

/// How far from a pixel its nearest point is looked for: on the border first, then on the cells.
const BORDER_REACH: f64 = 1.0;
const CELL_REACH: f64 = 2.0;
/// Most pixels of a strip are nearer to the border than this.
const STRIP: f64 = 0.75;

/// The steps of the search of [`farther`] that one unit of `shade_pieces` stands for.
pub(super) const STEPS: u64 = 16;

/// Beside a reach, against rounding in the hull of a block.
const SLACK: f64 = 1.0 / 256.0;

/// A box: the least x and y, the greatest x and y.
pub(super) type Hull = [f64; 4];

fn hull<'p>(points: impl IntoIterator<Item = &'p Point>) -> Hull {
    let mut out = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in points {
        out = [
            out[0].min(p[0]),
            out[1].min(p[1]),
            out[2].max(p[0]),
            out[3].max(p[1]),
        ];
    }
    out
}

/// Whether the boxes are no farther than `reach` from each other along each axis.
fn meets(a: Hull, b: Hull, reach: f64) -> bool {
    a[0] <= b[2] + reach && b[0] <= a[2] + reach && a[1] <= b[3] + reach && b[1] <= a[3] + reach
}

fn half(a: Point, b: Point) -> Point {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

/// The two halves of a curve.
fn halves([a, b, c, d]: [Point; 4]) -> ([Point; 4], [Point; 4]) {
    let (x, y, z) = (half(a, b), half(b, c), half(c, d));
    let (s, t) = (half(x, y), half(y, z));
    let middle = half(s, t);
    ([a, x, s, middle], [middle, t, z, d])
}

/// The poles the other way: those of a column as a row.
fn turned(p: &Poles) -> Poles {
    let column = |k: usize| p.map(|row| row.get(k).copied().unwrap_or_default());
    [column(0), column(1), column(2), column(3)]
}

/// The weights of the poles of a curve at `t`.
fn weights(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
}

/// The point of the curve `p` with these weights.
fn point(w: &[f64; 4], p: &[Point; 4]) -> Point {
    let of = |k: usize| {
        let of = |p: &Point| p.get(k).copied().unwrap_or_default();
        w[0] * of(&p[0]) + w[1] * of(&p[1]) + w[2] * of(&p[2]) + w[3] * of(&p[3])
    };
    [of(0), of(1)]
}

fn length(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}

/// The cells of a patch: `u × v` of them, the same whatever pixels are asked.
#[derive(Clone, Copy)]
pub(super) struct Grid<'p> {
    poles: &'p Poles,
    u: u32,
    v: u32,
}

/// `us × vs` cells from the cell `(u, v)` on, and the poles of their part of the patch.
struct Block {
    poles: Poles,
    u: u32,
    v: u32,
    us: u32,
    vs: u32,
}

/// The points of a [`Block`] of at most [`BLOCK`] cells: rows of `us + 1`.
type Dots = [Point; 34];

impl<'p> Grid<'p> {
    /// The least powers of two at which the second derivatives keep a cell within [`BOUND`]. The
    /// points are finite and within `fixed`, so it ends.
    pub(super) fn new(poles: &'p Poles) -> Grid<'p> {
        let bend = |p: &Poles| {
            let second = |a: Point, b: Point, c: Point| {
                length(a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1])
            };
            p.iter().fold(0f64, |most, [a, b, c, d]| {
                most.max(second(*a, *b, *c)).max(second(*b, *c, *d))
            })
        };
        let (uu, vv) = (6.0 * bend(poles), 6.0 * bend(&turned(poles)));
        let mut uv = 0f64;
        for (low, high) in poles.iter().zip(poles.iter().skip(1)) {
            for (a, b) in low.windows(2).zip(high.windows(2)) {
                if let ([a, b], [c, d]) = (a, b) {
                    let of = |k: usize| {
                        let of = |p: &Point| p.get(k).copied().unwrap_or_default();
                        of(a) - of(b) - of(c) + of(d)
                    };
                    uv = uv.max(9.0 * length(of(0), of(1)));
                }
            }
        }
        let (mut u, mut v) = (1u32, 1u32);
        loop {
            let (hu, hv) = (1.0 / f64::from(u), 1.0 / f64::from(v));
            let (along_u, along_v) = (hu * hu * uu, hv * hv * vv);
            // Not a number, or no room for more: the end too.
            let over = (along_u + 2.0 * hu * hv * uv + along_v) / 8.0 > BOUND;
            if !over || u.max(v) >= 1 << 24 {
                return Grid { poles, u, v };
            }
            if along_u > along_v || (along_u == along_v && u <= v) {
                u *= 2;
            } else {
                v *= 2;
            }
        }
    }

    fn cells(&self) -> u64 {
        u64::from(self.u) * u64::from(self.v)
    }

    /// The blocks of [`BLOCK`] cells that meet `frame`: no other is ever divided into cells for a
    /// pixel of it. Of a patch inside the frame its cells by the block, rounded down, without a walk;
    /// one of fewer cells has none. No further than `most`, and one.
    pub(super) fn price(&self, frame: Hull, most: u64) -> u64 {
        let own = hull(self.poles.iter().flatten());
        let inside = (own[0] >= frame[0] && own[1] >= frame[1])
            && (own[2] <= frame[2] && own[3] <= frame[3]);
        if inside || self.cells() < BLOCK {
            return self.cells() / BLOCK;
        }
        let mut met = 0;
        self.blocks(frame, CELL_REACH, &mut Vec::new(), |_| {
            met += 1;
            met <= most
        });
        met
    }

    /// Every block of at most [`BLOCK`] cells whose hull is within `reach` of `frame`, handed to
    /// `each` until it says `false`. `stack`: room for the walk.
    fn blocks(
        &self,
        frame: Hull,
        reach: f64,
        stack: &mut Vec<Block>,
        mut each: impl FnMut(&Block) -> bool,
    ) -> bool {
        stack.clear();
        stack.push(Block {
            poles: *self.poles,
            u: 0,
            v: 0,
            us: self.u,
            vs: self.v,
        });
        while let Some(b) = stack.pop() {
            if !meets(hull(b.poles.iter().flatten()), frame, reach + SLACK) {
                continue;
            }
            if u64::from(b.us) * u64::from(b.vs) <= BLOCK {
                if !each(&b) {
                    return false;
                }
                continue;
            }
            let along_u = b.us >= b.vs;
            let poles = if along_u { b.poles } else { turned(&b.poles) };
            let (mut one, mut two) = (poles, poles);
            for ((row, one), two) in poles.iter().zip(&mut one).zip(&mut two) {
                (*one, *two) = halves(*row);
            }
            let (us, vs) = if along_u {
                (b.us / 2, b.vs)
            } else {
                (one, two) = (turned(&one), turned(&two));
                (b.us, b.vs / 2)
            };
            let (u, v) = if along_u {
                (b.u + us, b.v)
            } else {
                (b.u, b.v + vs)
            };
            for (poles, u, v) in [(two, u, v), (one, b.u, b.v)] {
                stack.push(Block {
                    poles,
                    u,
                    v,
                    us,
                    vs,
                });
            }
        }
        true
    }

    /// The points of the block, each by the poles of the patch: a point shared by two blocks is one.
    fn dots(&self, b: &Block, out: &mut Dots) {
        let width = b.us as usize + 1;
        let mut along = [[0.0; 4]; BLOCK as usize + 1];
        for (w, i) in along.iter_mut().zip(b.u..=b.u + b.us) {
            *w = weights(f64::from(i) / f64::from(self.u));
        }
        let columns = turned(self.poles);
        for (row, j) in out.chunks_exact_mut(width).zip(b.v..=b.v + b.vs) {
            let w = weights(f64::from(j) / f64::from(self.v));
            let across = [
                point(&w, &columns[0]),
                point(&w, &columns[1]),
                point(&w, &columns[2]),
                point(&w, &columns[3]),
            ];
            for (dot, w) in row.iter_mut().zip(&along) {
                *dot = point(w, &across);
            }
        }
    }

    /// The cells of the block: the corners `(u, v)`, `(u + 1, v)`, `(u + 1, v + 1)`, `(u, v + 1)`.
    fn each_cell(&self, b: &Block, mut each: impl FnMut([End; 4])) {
        let mut dots: Dots = [[0.0; 2]; 34];
        self.dots(b, &mut dots);
        let width = b.us as usize + 1;
        let lines = dots.chunks_exact(width);
        for ((low, high), j) in lines.clone().zip(lines.skip(1)).zip(b.v..b.v + b.vs) {
            let (v0, v1) = (self.at_v(j), self.at_v(j + 1));
            for ((low, high), i) in low.windows(2).zip(high.windows(2)).zip(b.u..) {
                let (u0, u1) = (self.at_u(i), self.at_u(i + 1));
                if let (&[a, b], &[d, c]) = (low, high) {
                    each([(a, [u0, v0]), (b, [u1, v0]), (c, [u1, v1]), (d, [u0, v1])]);
                }
            }
        }
    }

    fn at_u(&self, i: u32) -> f64 {
        f64::from(i) / f64::from(self.u)
    }

    fn at_v(&self, j: u32) -> f64 {
        f64::from(j) / f64::from(self.v)
    }

    /// The four curves of the border.
    fn border(&self) -> [Curve; 4] {
        let columns = turned(self.poles);
        [
            (self.poles[0], Along::U(0.0), self.u),
            (self.poles[3], Along::U(1.0), self.u),
            (columns[0], Along::V(0.0), self.v),
            (columns[3], Along::V(1.0), self.v),
        ]
        .map(|(poles, along, count)| Curve {
            whole: poles,
            poles,
            along,
            of: count,
            at: 0,
            count,
        })
    }
}

/// A corner of a cell: its point and its `(u, v)`.
type End = (Point, [f64; 2]);

/// The parameter that runs along a curve of the border, with the value of the other one.
#[derive(Clone, Copy)]
enum Along {
    U(f64),
    V(f64),
}

/// `count` sides of cells from the side `at` on, of the `of` of a curve of the border.
#[derive(Clone, Copy)]
struct Curve {
    /// The poles of the curve and those of its part.
    whole: [Point; 4],
    poles: [Point; 4],
    along: Along,
    of: u32,
    at: u32,
    count: u32,
}

impl Curve {
    /// The end `i` of a side: the point of the grid there.
    fn end(&self, i: u32) -> End {
        let t = f64::from(i) / f64::from(self.of);
        let at = match self.along {
            Along::U(v) => [t, v],
            Along::V(u) => [u, t],
        };
        (point(&weights(t), &self.whole), at)
    }

    fn halves(&self) -> [Curve; 2] {
        let (one, two) = halves(self.poles);
        let count = self.count / 2;
        [(one, self.at), (two, self.at + count)].map(|(poles, at)| Curve {
            poles,
            at,
            count,
            ..*self
        })
    }
}

/// The least pixel whose centre is not below `x`.
fn first(x: f64) -> i32 {
    (x - 0.5).ceil() as i32
}

/// A pixel that no cell holds yet.
const BARE: [f32; 2] = [-1.0; 2];

/// In [`Cells::far`]: the pixel has its value.
const DONE: f32 = -1.0;

/// The pixels `[x0, x1)` of a row, the first at `at` of the values.
#[derive(Clone, Copy)]
struct Span {
    x0: i32,
    x1: i32,
    at: usize,
}

/// The pixels of a patch that are asked, with the room for the search of their `(u, v)`: kept from
/// patch to patch.
#[derive(Default)]
pub(super) struct Cells {
    asked: Asked,
    /// `(u, v)` of each pixel in the order of its spans.
    uv: Vec<[f32; 2]>,
    /// The square of the distance of a bare pixel to the nearest point so far, or [`DONE`].
    far: Vec<f32>,
    stack: Vec<Block>,
    /// The curves still to be looked at in [`farther`], each with the square of its distance.
    curves: Vec<(f64, Curve)>,
}

/// The spans asked, by rows.
#[derive(Default)]
struct Asked {
    /// The first row, and for each row the first of its spans; one more at the end.
    top: i32,
    rows: Vec<u32>,
    spans: Vec<Span>,
    /// The least and the greatest column, that one not in it.
    x0: i32,
    x1: i32,
    pixels: usize,
}

impl Asked {
    /// The spans of the row, and none of a row outside.
    fn row(&self, y: i32) -> &[Span] {
        let k = y.wrapping_sub(self.top) as usize;
        match self.rows.get(k..).unwrap_or_default() {
            [from, to, ..] => (self.spans)
                .get(*from as usize..*to as usize)
                .unwrap_or_default(),
            _ => &[],
        }
    }

    /// The spans of the row that meet the columns `[x0, x1)`, the first found by a search.
    fn met(&self, y: i32, x0: i32, x1: i32) -> impl Iterator<Item = &Span> {
        let row = self.row(y);
        let from = row.partition_point(|s| s.x1 <= x0);
        let rest = row.get(from..).unwrap_or_default();
        rest.iter().take_while(move |s| s.x0 < x1 && x0 < x1)
    }

    /// The row after the last one.
    fn bottom(&self) -> i32 {
        self.top + self.rows.len().saturating_sub(1) as i32
    }

    /// The box of the centres of the pixels.
    fn frame(&self) -> Hull {
        [
            f64::from(self.x0) + 0.5,
            f64::from(self.top) + 0.5,
            f64::from(self.x1) - 0.5,
            f64::from(self.bottom()) - 0.5,
        ]
    }

    /// The pixels of the box, those within half a pixel beside it too: `each` gets the centre's y
    /// and x and the index of the value.
    fn within(&self, b: Hull, mut each: impl FnMut(f64, f64, usize)) {
        let (y0, y1) = (first(b[1]).max(self.top), first(b[3]).saturating_add(1));
        let (x0, x1) = (first(b[0]).max(self.x0), first(b[2]).saturating_add(1));
        for y in y0..y1.min(self.bottom()) {
            for s in self.met(y, x0, x1) {
                crate::limits::looked();
                let from = x0.max(s.x0);
                let at = s.at + from.abs_diff(s.x0) as usize;
                for (x, at) in (from..x1.min(s.x1)).zip(at..) {
                    each(f64::from(y) + 0.5, f64::from(x) + 0.5, at);
                }
            }
        }
    }
}

/// A side of a triangle, from its lower end, of two equally low ones from the left one: so its
/// crossings are the same numbers in both triangles it belongs to.
#[derive(Clone, Copy)]
struct Edge {
    x: f64,
    low: f64,
    high: f64,
    slope: f64,
}

impl Edge {
    fn new(a: Point, b: Point) -> Edge {
        let (a, b) = if (a[1], a[0]) <= (b[1], b[0]) {
            (a, b)
        } else {
            (b, a)
        };
        Edge {
            x: a[0],
            low: a[1],
            high: b[1],
            // Read only in a row that crosses the side.
            slope: (b[0] - a[0]) / (b[1] - a[1]),
        }
    }
}

/// `(u, v)` of a triangle at the asked pixels whose centres it holds, where they are above what
/// stands there.
fn triangle(asked: &Asked, uv: &mut [[f32; 2]], t: [End; 3]) {
    let [(a, qa), (b, qb), (c, qc)] = t;
    let y0 = first(a[1].min(b[1]).min(c[1])).max(asked.top);
    let y1 = first(a[1].max(b[1]).max(c[1])).min(asked.bottom());
    if y0 >= y1 {
        return;
    }
    let edges = [Edge::new(a, b), Edge::new(b, c), Edge::new(c, a)];
    let (ab, ac) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let area = ab[0] * ac[1] - ac[0] * ab[1];
    // The change along x and y, the least and the greatest value.
    let slope = |a: f64, b: f64, c: f64| {
        let (db, dc) = (b - a, c - a);
        (
            (db * ac[1] - dc * ab[1]) / area,
            (dc * ab[0] - db * ac[0]) / area,
            a.min(b).min(c) as f32,
            a.max(b).max(c) as f32,
        )
    };
    let (u, v) = (slope(qa[0], qb[0], qc[0]), slope(qa[1], qb[1], qc[1]));
    for y in y0..y1 {
        let centre = f64::from(y) + 0.5;
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        for e in &edges {
            if e.low <= centre && centre < e.high {
                let x = e.x + (centre - e.low) * e.slope;
                left = left.min(x);
                right = right.max(x);
            }
        }
        let (x0, x1) = (first(left), first(right));
        if x0 >= x1 {
            continue;
        }
        let dy = centre - a[1];
        let (own_u, own_v) = (qa[0] + u.1 * dy, qa[1] + v.1 * dy);
        for s in asked.met(y, x0, x1) {
            crate::limits::looked();
            let (from, to) = (x0.max(s.x0), x1.min(s.x1));
            let at = s.at + from.abs_diff(s.x0) as usize;
            let own = uv.get_mut(at..at + from.abs_diff(to) as usize);
            for (k, held) in own.unwrap_or_default().iter_mut().enumerate() {
                let dx = f64::from(from + k as i32) + 0.5 - a[0];
                // Without an area: a number that is none, so the least value.
                let new = [
                    ((own_u + u.0 * dx) as f32).max(u.2).min(u.3),
                    ((own_v + v.0 * dx) as f32).max(v.2).min(v.3),
                ];
                let above = (new[1] > held[1]) | ((new[1] == held[1]) & (new[0] > held[0]));
                *held = if above { new } else { *held };
            }
        }
    }
}

/// The point of the side nearest to `p`: the square of the distance and `(u, v)`.
fn nearest((a, qa): End, (b, qb): End, p: Point) -> (f64, [f32; 2]) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let (px, py) = (p[0] - a[0], p[1] - a[1]);
    let s = (px * dx + py * dy) / (dx * dx + dy * dy);
    // No length: the start of the side.
    let s = if s.is_nan() { 0.0 } else { s.clamp(0.0, 1.0) };
    let (x, y) = (px - s * dx, py - s * dy);
    let of = |a: f64, b: f64| (a + s * (b - a)) as f32;
    (x * x + y * y, [of(qa[0], qb[0]), of(qa[1], qb[1])])
}

/// The nearer of two points, of equally near ones that with the larger `v`, then `u`.
fn nearer(far: &mut f32, held: &mut [f32; 2], (square, at): (f64, [f32; 2])) {
    let square = square as f32;
    if square < *far || (square == *far && (at[1], at[0]) > (held[1], held[0])) {
        (*far, *held) = (square, at);
    }
}

impl Cells {
    /// The next patch: no pixel is asked.
    pub(super) fn clear(&mut self) {
        self.asked.rows.clear();
        self.asked.spans.clear();
        self.asked.pixels = 0;
    }

    /// Asks the pixels `[x0, x1)` of the row `y`; the spans come by rising rows.
    pub(super) fn ask(&mut self, y: i32, x0: i32, x1: i32) {
        let asked = &mut self.asked;
        if asked.rows.is_empty() {
            (asked.top, asked.x0, asked.x1) = (y, x0, x1);
        }
        let rows = y.abs_diff(asked.top) as usize;
        while asked.rows.len() <= rows {
            asked.rows.push(asked.spans.len() as u32);
        }
        asked.x0 = asked.x0.min(x0);
        asked.x1 = asked.x1.max(x1);
        asked.spans.push(Span {
            x0,
            x1,
            at: asked.pixels,
        });
        asked.pixels += x0.abs_diff(x1) as usize;
    }

    /// The last [`Cells::values`].
    pub(super) fn made(&self) -> &[[f32; 2]] {
        &self.uv
    }

    /// `(u, v)` of the pixels asked, in their order; `None`: cancelled, or `pay` says `false`. It gets
    /// the price of each pixel whose nearest point is searched on the whole border, in units of
    /// `shade_pieces`: a function of the patch and the pixel alone.
    pub(super) fn values(
        &mut self,
        poles: &Poles,
        cancel: &Cancel,
        pay: impl FnMut(u64) -> bool,
    ) -> Option<&[[f32; 2]]> {
        let Cells {
            asked,
            uv,
            far,
            stack,
            curves,
        } = self;
        asked.rows.push(asked.spans.len() as u32);
        uv.clear();
        uv.resize(asked.pixels, BARE);
        let grid = Grid::new(poles);
        let frame = asked.frame();
        let goes = grid.blocks(frame, CELL_REACH, stack, |b| {
            grid.each_cell(b, |[a, b, c, d]| {
                triangle(asked, uv, [a, b, c]);
                triangle(asked, uv, [a, c, d]);
            });
            !cancel.is_cancelled()
        });
        if !goes {
            return None;
        }
        if uv.iter().any(|at| at[0] < 0.0) {
            strip(&grid, asked, (uv, far), (stack, curves), cancel, pay)?;
        }
        Some(uv)
    }
}

/// The nearest points of the pixels that no cell holds.
fn strip(
    grid: &Grid<'_>,
    asked: &Asked,
    (uv, far): (&mut [[f32; 2]], &mut Vec<f32>),
    (stack, curves): (&mut Vec<Block>, &mut Vec<(f64, Curve)>),
    cancel: &Cancel,
    mut pay: impl FnMut(u64) -> bool,
) -> Option<()> {
    let state = |at: &[f32; 2]| if at[0] < 0.0 { f32::INFINITY } else { DONE };
    far.clear();
    far.extend(uv.iter().map(state));
    let mut frame = asked.frame();
    for reach in [STRIP, BORDER_REACH] {
        for curve in grid.border() {
            pieces(&curve, frame, reach, &mut |a, b| {
                offer(asked, uv, far, (a, b), reach);
            });
        }
        match settled(asked, far) {
            Some(rest) => frame = rest,
            None => return Some(()),
        }
    }
    let goes = grid.blocks(frame, CELL_REACH, stack, |b| {
        grid.each_cell(b, |[a, b, c, d]| {
            if meets(hull([&a.0, &b.0, &c.0, &d.0]), frame, CELL_REACH) {
                for side in [(a, b), (b, c), (c, a), (c, d), (d, a)] {
                    offer(asked, uv, far, side, CELL_REACH);
                }
            }
        });
        !cancel.is_cancelled()
    });
    if !goes {
        return None;
    }
    let Some(frame) = settled(asked, far) else {
        return Some(());
    };
    // One pixel takes at most twice the sides of the border, 2^19 steps, so the flag is asked
    // before each and not in the search.
    let mut goes = true;
    asked.within(frame, |y, x, at| {
        if goes
            && let (Some(far), Some(uv)) = (far.get_mut(at), uv.get_mut(at))
            && *far > 0.0
        {
            goes = !cancel.is_cancelled()
                && pay(farther(grid, [x, y], (far, uv), curves).div_ceil(STEPS));
        }
    });
    goes.then_some(())
}

/// The sides of the curve near the frame.
fn pieces(curve: &Curve, frame: Hull, reach: f64, each: &mut impl FnMut(End, End)) {
    if !meets(hull(&curve.poles), frame, reach + SLACK) {
        return;
    }
    if u64::from(curve.count) > BLOCK {
        // No deeper than a grid has powers of two.
        for part in curve.halves() {
            pieces(&part, frame, reach, each);
        }
        return;
    }
    let mut from = curve.end(curve.at);
    for i in curve.at..curve.at + curve.count {
        let to = curve.end(i + 1);
        each(from, to);
        from = to;
    }
}

/// The side to every bare pixel within `reach` of it.
fn offer(asked: &Asked, uv: &mut [[f32; 2]], far: &mut [f32], (a, b): (End, End), reach: f64) {
    let [x0, y0, x1, y1] = hull([&a.0, &b.0]);
    let around = [x0 - reach, y0 - reach, x1 + reach, y1 + reach];
    asked.within(around, |y, x, at| {
        if let (Some(far), Some(uv)) = (far.get_mut(at), uv.get_mut(at))
            && *far >= 0.0
        {
            let found = nearest(a, b, [x, y]);
            if found.0 <= reach * reach {
                nearer(far, uv, found);
            }
        }
    });
}

/// The pixels with a nearest point keep it. The box of the centres of the others; `None`: no more.
fn settled(asked: &Asked, far: &mut [f32]) -> Option<Hull> {
    let mut rest = hull([]);
    let mut any = false;
    asked.within(asked.frame(), |y, x, at| {
        if let Some(far) = far.get_mut(at) {
            if *far < f32::INFINITY {
                *far = DONE;
            } else {
                any = true;
                rest = [
                    rest[0].min(x),
                    rest[1].min(y),
                    rest[2].max(x),
                    rest[3].max(y),
                ];
            }
        }
    });
    any.then_some(rest)
}

/// The nearest point of the border, by halves of its curves: one whose hull is farther than the
/// nearest point so far is passed over. A border that lies about equally far from the pixel, an arc
/// round it or a side that is one point, is gone through whole: so the steps are counted. How many.
fn farther(
    grid: &Grid<'_>,
    p: Point,
    (far, held): (&mut f32, &mut [f32; 2]),
    stack: &mut Vec<(f64, Curve)>,
) -> u64 {
    let away = |c: &Curve| {
        let [x0, y0, x1, y1] = hull(&c.poles);
        let x = (x0 - p[0]).max(p[0] - x1).max(0.0);
        let y = (y0 - p[1]).max(p[1] - y1).max(0.0);
        x * x + y * y
    };
    stack.clear();
    stack.extend(grid.border().map(|c| (away(&c), c)));
    // The nearest first: it is taken from the end.
    stack.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut steps = 0;
    while let Some((square, curve)) = stack.pop() {
        steps += 1;
        // The hull is rounded, and so is the square kept.
        if square > f64::from(*far) * (1.0 + 1e-6) + SLACK {
            continue;
        }
        if curve.count <= 1 {
            nearer(
                far,
                held,
                nearest(curve.end(curve.at), curve.end(curve.at + 1), p),
            );
            continue;
        }
        let mut parts = curve.halves().map(|c| (away(&c), c));
        if parts[0].0 < parts[1].0 {
            parts.swap(0, 1);
        }
        stack.extend(parts);
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::super::mesh::{RawPatch, Shape};
    use super::*;

    const SIDE: i32 = 64;

    /// `[0, 1)`, the same numbers in every run.
    struct Seed(u32);

    impl Seed {
        fn next(&mut self) -> f64 {
            (self.0) = (self.0).wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(self.0 >> 8) / f64::from(1 << 24)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() * n as f64) as usize
        }
    }

    /// The poles of patch `k` in a box of 60 pixels: every third one folded, some without an area.
    fn poles(k: usize, seed: &mut Seed) -> Poles {
        let jitter = if k.is_multiple_of(3) { 40.0 } else { 5.0 };
        let mut p: Poles = [0.0, 1.0, 2.0, 3.0].map(|v| {
            [0.0, 1.0, 2.0, 3.0].map(|u| {
                let mut at =
                    |t: f64| (2.0 + 20.0 * t + jitter * (2.0 * seed.next() - 1.0)).clamp(2.0, 62.0);
                [at(u), at(v)]
            })
        });
        match k {
            0 => p = [[[30.3, 20.6]; 4]; 4],
            1 => p = p.map(|row| row.map(|q| [q[0], 0.4 * q[0] + 7.0])),
            2 => p[0] = [p[0][0]; 4],
            4 => p = p.map(|row| [row[0]; 4]),
            5 => (p[0][0], p[3][3]) = (p[3][3], p[0][0]),
            7 => (p[0][0], p[0][3]) = (p[0][3], p[0][0]),
            _ => {}
        }
        p
    }

    type Pixel = (i32, i32);

    /// The values of the pixels, sorted by rows and columns, asked in pieces that end after a pixel
    /// where `cut` says so.
    fn values(
        poles: &Poles,
        pixels: &[Pixel],
        mut cut: impl FnMut(Pixel) -> bool,
    ) -> Vec<[f32; 2]> {
        let mut cells = Cells::default();
        let mut out = Vec::new();
        for piece in pixels.chunk_by(|&a, _| !cut(a)) {
            cells.clear();
            for run in piece.chunk_by(|a, b| a.0 == b.0 && a.1 + 1 == b.1) {
                cells.ask(run[0].0, run[0].1, run[0].1 + run.len() as i32);
            }
            out.extend_from_slice(cells.values(poles, &Cancel::new(), |_| true).unwrap());
        }
        assert_eq!(out.len(), pixels.len());
        out
    }

    fn map(p: &Poles, [u, v]: [f32; 2]) -> Point {
        point(
            &weights(f64::from(v)),
            &p.map(|row| point(&weights(f64::from(u)), &row)),
        )
    }

    fn away(a: Point, b: Point) -> f64 {
        length(a[0] - b[0], a[1] - b[1])
    }

    fn centre((y, x): Pixel) -> Point {
        [f64::from(x) + 0.5, f64::from(y) + 0.5]
    }

    /// (a) and (c) of [`every_pixel_has_its_place`]: the values, whole and in pieces.
    fn alike(p: &Poles, pixels: &[Pixel], seed: &mut Seed, name: &str) -> Vec<[f32; 2]> {
        let whole = values(p, pixels, |_| false);
        for (at, pixel) in whole.iter().zip(pixels) {
            assert!(
                at.iter().all(|v| (0.0..=1.0).contains(v)),
                "{name}, {pixel:?}: {at:?}"
            );
        }
        let bits = |v: Vec<[f32; 2]>| v.concat().iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        let whole_bits = bits(whole.clone());
        let ends: std::collections::BTreeSet<Pixel> = (pixels
            .chunk_by(|a, b| a.0 == b.0)
            .filter_map(|row| row.last().copied()))
        .collect();
        let rows = values(p, pixels, |a| ends.contains(&a));
        assert!(bits(rows) == whole_bits, "{name}: by rows");
        let cut = values(p, pixels, |_| seed.next() < 0.05);
        assert!(bits(cut) == whole_bits, "{name}: by pieces");
        whole
    }

    /// The search of [`farther`] pays for each of its steps, looks at `cancel` before each pixel and
    /// ends where nothing is left. Its worst border is equally far from the pixel all along: here the
    /// side `v = 0` is one point, and the other sides lie farther away, so all halves of its `u`
    /// parts, `2u - 1`, are looked at for each of the 64 pixels.
    #[test]
    fn a_far_search_is_paid_and_ends() {
        let row = |y: f64, x: [f64; 4]| x.map(|x| [x, y]);
        let poles: Poles = [
            [[100.0; 2]; 4],
            row(4e4, [100.0, 3e4, 6e4, 9e4]),
            row(8e4, [100.0, 6e4, 1.2e5, 1.8e5]),
            row(1.2e5, [100.0, 2e6, -2e6, 2.7e5]),
        ];
        let grid = Grid::new(&poles);
        let mut cells = Cells::default();
        // `most`: the pixels that are paid; `last`: the one after which the call is cancelled.
        let mut run = |most: usize, last: usize| {
            let cancel = Cancel::new();
            let mut paid = Vec::new();
            cells.clear();
            (40..48).for_each(|y| cells.ask(y, 50, 58));
            let done = cells.values(&poles, &cancel, |units| {
                paid.push(units);
                if paid.len() == last {
                    cancel.cancel();
                }
                paid.len() <= most
            });
            (done.map(<[_]>::len), paid)
        };
        let (done, paid) = run(64, 0);
        assert_eq!((done, paid.len()), (Some(64), 64));
        let nodes = 2 * u64::from(grid.u) - 1;
        let all = 4 * u64::from(grid.u + grid.v);
        assert!(grid.u >= 1 << 12, "{} x {}", grid.u, grid.v);
        for units in paid {
            assert!(
                (nodes..=all + STEPS).contains(&(units * STEPS)),
                "{units}: {nodes} to {all}"
            );
        }
        for (most, last, pixels) in [(4, 0, 5), (64, 3, 3)] {
            let (done, paid) = run(most, last);
            assert_eq!((done, paid.len()), (None, pixels));
        }
    }

    /// A triangle and a box find the spans asked that they meet by a search.
    #[test]
    fn spans_asked_are_searched() {
        let mut asked = Asked::default();
        for y in 0..64u32 {
            asked.rows.push(1000 * y);
            asked.spans.extend((0..1000).map(|k| Span {
                x0: 2 * k,
                x1: 2 * k + 1,
                at: (1000 * y) as usize + k as usize,
            }));
        }
        asked.rows.push(64_000);
        asked.x1 = 1999;
        let looked = |name: &str, run: &mut dyn FnMut()| {
            crate::limits::LOOKED.set(0);
            run();
            let n = crate::limits::LOOKED.get();
            assert!(n < 64 * 32, "{name}: {n}");
        };
        let mut uv = vec![BARE; 64_000];
        let end = |x: f64, y: f64| ([x, y], [0.5, 0.5]);
        looked("a triangle", &mut || {
            let t = [end(1997.0, -1.0), end(2001.0, -1.0), end(2001.0, 500.0)];
            triangle(&asked, &mut uv, t);
        });
        assert!(uv[999] != BARE && uv[997] == BARE);
        let mut met = 0;
        looked("a box", &mut || {
            asked.within([1997.5, 0.0, 1999.5, 64.0], |_, _, _| met += 1);
        });
        assert_eq!(met, 64);
    }

    /// T2. (a) Every value lies in the parameter square. (b) The map at the value of a pixel that a
    /// cell holds is within the bound of the grid and 1/256 pixel of its centre. (c) The values are the
    /// same bits whatever pixels are asked together. (d) The map at the value of a pixel that no cell
    /// holds is no farther than the nearest point of the step that applies, found by brute force, and
    /// 1/8 pixel; near the limit of a step either will do.
    #[test]
    fn every_pixel_has_its_place() {
        let mut seed = Seed(398);
        let (mut held_by_cells, mut bare, mut by_cells) = (0, 0, 0);
        for k in 0..300 {
            let p = poles(k, &mut seed);
            let grid = Grid::new(&p);
            // The pixels that a cell holds, those within 2 pixels of them and 16 more.
            let mut asked = Asked::default();
            let mut uv = vec![BARE; (SIDE * SIDE) as usize];
            for y in 0..SIDE {
                asked.rows.push(y as u32);
                asked.spans.push(Span {
                    x0: 0,
                    x1: SIDE,
                    at: (y * SIDE) as usize,
                });
            }
            asked.rows.push(SIDE as u32);
            asked.x1 = SIDE;
            let mut cells = Vec::new();
            grid.blocks([-1e3, -1e3, 1e3, 1e3], 0.0, &mut Vec::new(), |b| {
                grid.each_cell(b, |cell| cells.push(cell));
                true
            });
            assert_eq!(cells.len() as u64, grid.cells(), "patch {k}");
            for &[a, b, c, d] in &cells {
                triangle(&asked, &mut uv, [a, b, c]);
                triangle(&asked, &mut uv, [a, c, d]);
            }
            let held = |(y, x): Pixel| {
                (0..SIDE).contains(&x)
                    && (0..SIDE).contains(&y)
                    && uv[(y * SIDE + x) as usize][0] >= 0.0
            };
            let near =
                |(y, x): Pixel| (y - 2..=y + 2).any(|y| (x - 2..=x + 2).any(|x| held((y, x))));
            let mut pixels: std::collections::BTreeSet<Pixel> = (0..SIDE)
                .flat_map(|y| (0..SIDE).map(move |x| (y, x)))
                .filter(|&pixel| near(pixel))
                .collect();
            for _ in 0..16 {
                pixels.insert((
                    seed.below(SIDE as usize) as i32,
                    seed.below(SIDE as usize) as i32,
                ));
            }
            let pixels: Vec<Pixel> = pixels.into_iter().collect();
            let found = alike(&p, &pixels, &mut seed, &format!("patch {k}"));
            let border: Vec<Point> = (0..=1024)
                .flat_map(|i| {
                    let t = i as f32 / 1024.0;
                    [[t, 0.0], [t, 1.0], [0.0, t], [1.0, t]].map(|at| map(&p, at))
                })
                .collect();
            for (&pixel, &at) in pixels.iter().zip(&found) {
                let c = centre(pixel);
                let d = away(map(&p, at), c);
                if held(pixel) {
                    held_by_cells += 1;
                    assert!(d <= BOUND + 1.0 / 256.0, "patch {k}, {pixel:?}: {d}");
                    continue;
                }
                // The search over all cells is long: 30 patches, 10 of them folded.
                if k >= 30 {
                    continue;
                }
                bare += 1;
                let to = |(a, b): (Point, Point)| nearest((a, [0.0; 2]), (b, [0.0; 2]), c).0;
                let sides = border.windows(5).map(|w| (w[0], w[4]));
                let to_border = sides.map(to).fold(f64::MAX, f64::min).sqrt();
                let sides = (cells.iter()).flat_map(|&[a, b, c, d]| {
                    [(a, b), (b, c), (c, a), (c, d), (d, a)].map(|(a, b)| (a.0, b.0))
                });
                let to_cells = sides.map(to).fold(f64::MAX, f64::min).sqrt();
                let slack = 0.125;
                let mut most = f64::MIN;
                if to_border <= BORDER_REACH + slack {
                    most = most.max(to_border);
                }
                if to_border >= BORDER_REACH - slack {
                    if to_cells <= CELL_REACH + slack {
                        most = most.max(to_cells);
                        by_cells += u32::from(to_border > 2.0 * CELL_REACH);
                    }
                    if to_cells >= CELL_REACH - slack {
                        most = most.max(to_border);
                    }
                }
                assert!(
                    d <= most + slack,
                    "patch {k}, {pixel:?}: {d}, border {to_border}, cells {to_cells}"
                );
            }
        }
        assert!(
            held_by_cells > 100_000 && bare > 3000 && by_cells > 10,
            "{held_by_cells}, {bare}, {by_cells}"
        );
        // One corner far away and at infinity: the points are those that `mesh.rs` gives.
        for far in [1e8, f32::INFINITY] {
            let mut points = [
                (0.0, 0.0),
                (0.0, 100.0),
                (0.0, 200.0),
                (0.0, 300.0),
                (100.0, 300.0),
                (200.0, 300.0),
                (300.0, 300.0),
                (300.0, 200.0),
                (300.0, 100.0),
                (300.0, 0.0),
                (200.0, 0.0),
                (100.0, 0.0),
            ];
            points[6] = (far, far);
            let raw = RawPatch {
                points,
                colors: Default::default(),
                inner: None,
            };
            let own = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
            let shape = Shape::new(&raw, &own, &own.map(f64::from));
            assert!(
                shape.far
                    && shape
                        .exact
                        .as_flattened()
                        .concat()
                        .iter()
                        .all(|v| v.is_finite())
            );
            let pixels: Vec<Pixel> = (40..48)
                .flat_map(|y| (60..68).map(move |x| (y, x)))
                .collect();
            alike(
                &shape.exact,
                &pixels,
                &mut seed,
                &format!("a corner at {far}"),
            );
        }
    }
}
