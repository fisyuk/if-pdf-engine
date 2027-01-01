//! The colour of the pixels of mesh elements: what is painted waits in a batch in painting order,
//! its plate values are computed in pieces, and the calling thread writes the segments in their
//! order. Nothing here knows how an element covers its pixels.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use ifpdf_color::function::{Fault, Quirks};
use ifpdf_color::{ImageFork, Ink, Reading, Tints};
use ifpdf_content::ColorSpace;
use ifpdf_host::Cancel;

use super::cells::{Cells, Grid, Point, Poles};
use super::color::{Funcs, adjust};
use super::cover::Cover;
use super::func::skipped;
use super::num::P;
use super::patch::Filler;
use crate::ahead::colors::{MESH_WINDOW, Make, Measure};

/// What a batch holds at most, bytes: its elements, its segments and the plate values of its
/// pixels, of these no more than are made at a time ([`MESH_WINDOW`]). Charged to the memory of a
/// mesh shading before it is read.
pub(super) const BATCH: u64 = 8 << 20;

/// The pixels of a piece.
const PIECE: u32 = 8192;

/// The pixels of a batch, at most: at its end the workers wait for its last piece, so few large
/// batches are faster than many small ones.
const MOST: u64 = 1 << 23;

/// The `function_ops` of a batch, at most, but not below [`LEAST`] pixels: a batch that needs more
/// than are left goes pixel by pixel on the calling thread.
const CALLS: u64 = 1 << 30;
const LEAST: u64 = 1 << 20;

/// The `pdf.by_standard` text: the function value at a mesh pixel is adjusted to the space.
const PIXEL_BY_STANDARD: &str = "shading: the colour of a mesh pixel is limited by the space per ISO 32000-1 Tables 82, 83, also for type 5 and for an array of functions";

/// The exact device points of a triangle.
pub(super) type Points = [Point; 3];

/// The pixels `[x0, x1)` of a device row that the element shows.
#[derive(Clone, Copy, Debug)]
struct Segment {
    row: i32,
    x0: i32,
    x1: i32,
    element: u32,
}

/// The painted pixels of some elements, in painting order.
struct Batch {
    /// What it holds at most, bytes: [`BATCH`].
    limit: u64,
    /// The numbers of a vertex: `t`, or the components.
    numbers: usize,
    kind: Kind,
    /// The bytes of the plate values of a pixel.
    pixel: u64,
    /// The most pixels.
    most: u64,
    /// The elements, and the points of each, one after another.
    elements: usize,
    points: Vec<Point>,
    /// [`Kind::corners`]` × numbers` an element.
    values: Vec<f32>,
    segments: Vec<Segment>,
    pixels: u64,
    /// The element in hand is the last one.
    open: bool,
}

/// The elements of a mesh: triangles, types 4 and 5, or patches, types 6 and 7.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Triangle,
    Patch,
}

impl Kind {
    /// That of a mesh of this shading type.
    pub(super) fn of(kind: u8) -> Kind {
        if kind < 6 {
            Kind::Triangle
        } else {
            Kind::Patch
        }
    }

    /// The points of an element: the vertices, or the poles `P[v][u]` by rows.
    fn points(self) -> usize {
        match self {
            Kind::Triangle => 3,
            Kind::Patch => 16,
        }
    }

    /// The colours of an element: the vertices, or the corners `(u, v)` = (0, 0), (1, 0), (0, 1),
    /// (1, 1).
    fn corners(self) -> usize {
        match self {
            Kind::Triangle => 3,
            Kind::Patch => 4,
        }
    }
}

/// The capacity of a list after `add` more items.
fn grown<T>(list: &Vec<T>, add: usize) -> usize {
    let need = list.len() + add;
    if need <= list.capacity() {
        list.capacity()
    } else {
        need.max(2 * list.capacity())
    }
}

/// Room for a list's capacity `to`, not more.
fn grow<T>(list: &mut Vec<T>, to: usize) {
    if to > list.capacity() {
        list.reserve_exact(to - list.len());
    }
}

impl Batch {
    fn new(limit: u64, kind: Kind, numbers: usize, planes: usize, most: u64) -> Batch {
        Batch {
            limit,
            most: most.max(1),
            numbers,
            kind,
            pixel: 2 * planes.max(1) as u64,
            elements: 0,
            points: Vec::new(),
            values: Vec::new(),
            segments: Vec::new(),
            pixels: 0,
            open: false,
        }
    }

    /// The bytes of lists of these capacities, of the plate values of `pixels` made at a time, and
    /// of the list of the pieces.
    fn sum(&self, points: usize, values: usize, segments: usize, pixels: u64) -> u64 {
        (points * size_of::<Point>() + values * 4 + segments * size_of::<Segment>()) as u64
            + PIECES
            + pixels.saturating_mul(self.pixel).min(MESH_WINDOW)
    }

    /// What the batch holds, bytes.
    fn bytes(&self) -> u64 {
        self.sum(
            self.points.capacity(),
            self.values.capacity(),
            self.segments.capacity(),
            self.pixels,
        )
    }

    /// Appends the pixels `[x0, x1)` of the device row `row`, as many from the left as fit, of the
    /// element in hand, which is appended with its first ones. How many: 0, the batch is to be
    /// closed first. An empty batch takes at least one.
    fn push(&mut self, points: &[Point], values: &[f32], (row, x0, x1): (i32, i32, i32)) -> i32 {
        let new = usize::from(!self.open);
        let lists = (
            grown(&self.points, new * points.len()),
            grown(&self.values, new * values.len()),
            grown(&self.segments, 1),
        );
        // With all the pixels of the segment, or with those whose values fit beside the lists.
        let whole = self.pixels + u64::from(x1.abs_diff(x0));
        let room = if self.sum(lists.0, lists.1, lists.2, whole) <= self.limit {
            self.most.saturating_sub(self.pixels)
        } else {
            let fixed = self.sum(lists.0, lists.1, lists.2, self.pixels);
            (self.limit.saturating_sub(fixed) / self.pixel)
                .min(self.most.saturating_sub(self.pixels))
        };
        let room = room.max(u64::from(self.pixels == 0));
        let count = i32::try_from(room).unwrap_or(i32::MAX).min(x1 - x0);
        if count <= 0 {
            return 0;
        }
        if new > 0 {
            grow(&mut self.points, lists.0);
            grow(&mut self.values, lists.1);
            self.points.extend_from_slice(points);
            self.elements += 1;
            self.values.extend_from_slice(values);
            self.open = true;
        }
        grow(&mut self.segments, lists.2);
        self.segments.push(Segment {
            row,
            x0,
            x1: x0 + count,
            element: self.elements.saturating_sub(1) as u32,
        });
        self.pixels += count as u64;
        count
    }

    /// Empties the batch; lists that would leave the next one little room go too.
    fn clear(&mut self) {
        self.elements = 0;
        self.points.clear();
        self.values.clear();
        self.segments.clear();
        self.pixels = 0;
        self.open = false;
        if self.bytes() > self.limit / 4 {
            self.points = Vec::new();
            self.values = Vec::new();
            self.segments = Vec::new();
        }
    }

    /// The pieces of the batch, in painting order.
    fn pieces(&self) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut left = 0;
        for (k, s) in self.segments.iter().enumerate() {
            let mut at = 0;
            let length = s.x1.abs_diff(s.x0);
            while at < length {
                if left == 0 {
                    out.push(Piece { segment: k, at });
                    left = PIECE;
                }
                let step = left.min(length - at);
                at += step;
                left -= step;
            }
        }
        out
    }

    /// The segments of a piece, cut to it.
    fn cuts(&self, piece: Piece) -> impl Iterator<Item = Segment> + use<'_> {
        let mut at = piece.at as i32;
        let mut left = PIECE as i32;
        (self
            .segments
            .get(piece.segment..)
            .unwrap_or_default()
            .iter())
        .map_while(move |s| {
            if left == 0 {
                return None;
            }
            let x0 = s.x0 + std::mem::take(&mut at);
            let x1 = s.x1.min(x0.saturating_add(left));
            left -= x1 - x0;
            Some(Segment { x0, x1, ..*s })
        })
    }

    /// The pixels of a piece.
    fn length(&self, piece: Piece) -> usize {
        self.cuts(piece)
            .fold(0, |sum, s| sum + s.x1.abs_diff(s.x0) as usize)
    }

    /// The points and the values of the element `k`.
    fn element(&self, k: u32) -> Option<(&[Point], &[f32])> {
        let k = k as usize;
        let (points, values) = (self.kind.points(), self.kind.corners() * self.numbers);
        Some((
            self.points.get(k * points..(k + 1) * points)?,
            self.values.get(k * values..(k + 1) * values)?,
        ))
    }

    /// The segments of a piece of triangles, cut to it, each with the values of its element.
    fn parts(&self, piece: Piece) -> impl Iterator<Item = (Segment, Plane<'_>)> {
        self.cuts(piece)
            .map_while(|s| Some((s, self.plane(s.element)?)))
    }

    fn plane(&self, k: u32) -> Option<Plane<'_>> {
        let (points, values) = self.element(k)?;
        Some(Plane::new(points.first_chunk()?, values, self.numbers))
    }

    /// The numbers of the pixels of a piece of patches, one after another; `shift`:
    /// [`Recipe::shift`]; `purse`: what the searches of its pixels may cost.
    fn sheets<'b, 'w>(
        &'b self,
        piece: Piece,
        shift: (i32, i32),
        kept: &'w mut Kept,
        (purse, cancel): (&'w Purse, &'w Cancel),
    ) -> Sheets<'b, 'w, impl Iterator<Item = Segment> + use<'b>> {
        kept.at = 0;
        kept.end = 0;
        kept.searched = 0;
        Sheets {
            batch: self,
            cuts: self.cuts(piece).peekable(),
            shift,
            kept,
            purse,
            cancel,
        }
    }
}

/// The bytes of the most pieces of a batch and of their numbers.
const PIECES: u64 = MOST.div_ceil(PIECE as u64) * (size_of::<Piece>() + 4) as u64;

/// A run of [`PIECE`] pixels of a batch: the segment it starts in and the pixel of it.
#[derive(Clone, Copy, Debug)]
struct Piece {
    segment: usize,
    at: u32,
}

/// The numbers of an element as a function of the point (D1).
struct Plane<'b> {
    points: &'b Points,
    ab: [f64; 2],
    ac: [f64; 2],
    /// Twice the signed area.
    area: f64,
    a: &'b [f32],
    b: &'b [f32],
    c: &'b [f32],
}

/// The weights of the vertices b and c.
type Weights = (f64, f64);

impl<'b> Plane<'b> {
    fn new(points: &'b Points, values: &'b [f32], numbers: usize) -> Plane<'b> {
        let [a, b, c] = *points;
        let (va, rest) = values.split_at_checked(numbers).unwrap_or_default();
        let (vb, vc) = rest.split_at_checked(numbers).unwrap_or_default();
        let ab = [b[0] - a[0], b[1] - a[1]];
        let ac = [c[0] - a[0], c[1] - a[1]];
        Plane {
            points,
            ab,
            ac,
            area: ab[0] * ac[1] - ac[0] * ab[1],
            a: va,
            b: vb,
            c: vc,
        }
    }

    /// The weights at the point `p`; outside the triangle, and where it has no area, those of the
    /// nearest point of its sides. A number that is not finite leaves the triangle's own numbers.
    fn weights(&self, p: [f64; 2]) -> Weights {
        let d = [p[0] - self.points[0][0], p[1] - self.points[0][1]];
        let b = (d[0] * self.ac[1] - self.ac[0] * d[1]) / self.area;
        let c = (self.ab[0] * d[1] - d[0] * self.ab[1]) / self.area;
        if b >= 0.0 && c >= 0.0 && b + c <= 1.0 {
            return (b, c);
        }
        self.nearest(p)
    }

    /// The weights of the point of the sides nearest to `p`, a tie to the later side of ab, bc, ca.
    fn nearest(&self, p: [f64; 2]) -> Weights {
        let [a, b, c] = *self.points;
        let mut best = (f64::INFINITY, (0.0, 0.0));
        for (k, (from, to)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
            let square = dx * dx + dy * dy;
            let s = ((p[0] - from[0]) * dx + (p[1] - from[1]) * dy) / square;
            // No length, or not finite: the start of the side.
            let s = if s.is_nan() { 0.0 } else { s.clamp(0.0, 1.0) };
            let (x, y) = (from[0] + s * dx - p[0], from[1] + s * dy - p[1]);
            let far = x * x + y * y;
            if far <= best.0 {
                let at = match k {
                    0 => (s, 0.0),
                    1 => (1.0 - s, s),
                    _ => (0.0, 1.0 - s),
                };
                best = (far, at);
            }
        }
        best.1
    }

    /// The numbers at `p`, between the least and the greatest of the vertices.
    fn at(&self, p: [f64; 2], out: &mut [f32]) {
        let (wb, wc) = self.weights(p);
        for (((slot, &a), &b), &c) in out.iter_mut().zip(self.a).zip(self.b).zip(self.c) {
            let (low, high) = (a.min(b).min(c), a.max(b).max(c));
            let (a, b, c) = (f64::from(a), f64::from(b), f64::from(c));
            *slot = ((a + wb * (b - a) + wc * (c - a)) as f32)
                .max(low)
                .min(high);
        }
    }
}

/// The pixels whose weights [`Plane::lanes`] computes together.
const LANES: usize = 32;

impl Plane<'_> {
    /// [`Plane::at`] of the points `p`, `p + (1, 0)` and so on, one after another in `out`.
    fn run(&self, p: [f64; 2], out: &mut [f32]) {
        match self.a.len() {
            1 => self.lanes(p, out),
            3 => self.pixels::<3>(p, out),
            4 => self.pixels::<4>(p, out),
            numbers => {
                for (k, out) in out.chunks_exact_mut(numbers.max(1)).enumerate() {
                    self.at([p[0] + k as f64, p[1]], out);
                }
            }
        }
    }

    /// The parts of the weights that a row shares, for [`Plane::inside`].
    fn row(&self, y: f64) -> [f64; 2] {
        let dy = y - self.points[0][1];
        [self.ac[0] * dy, self.ab[0] * dy]
    }

    /// The weights at `x` of the row, and whether the point lies in the triangle, where they are
    /// those of [`Plane::weights`].
    #[inline(always)]
    fn inside(&self, [ac, ab]: [f64; 2], x: f64) -> (f64, f64, bool) {
        let dx = x - self.points[0][0];
        let b = (dx * self.ac[1] - ac) / self.area;
        let c = (ab - dx * self.ab[1]) / self.area;
        (b, c, (b >= 0.0) & (c >= 0.0) & (b + c <= 1.0))
    }

    /// [`Plane::run`] of one number.
    fn lanes(&self, p: [f64; 2], out: &mut [f32]) {
        let row = self.row(p[1]);
        let one = |v: &[f32]| v.first().copied().unwrap_or(0.0);
        let (va, vb, vc) = (one(self.a), one(self.b), one(self.c));
        let (low, high) = (va.min(vb).min(vc), va.max(vb).max(vc));
        let (va, vb, vc) = (f64::from(va), f64::from(vb), f64::from(vc));
        let (vb, vc) = (vb - va, vc - va);
        let mut first = p[0];
        for out in out.chunks_mut(LANES) {
            let mut weights = [(0f64, 0f64); LANES];
            let mut all = true;
            for (k, weights) in weights.iter_mut().take(out.len()).enumerate() {
                let (b, c, inside) = self.inside(row, first + k as f64);
                *weights = (b, c);
                all &= inside;
            }
            if !all {
                for (k, weights) in weights.iter_mut().take(out.len()).enumerate() {
                    *weights = self.weights([first + k as f64, p[1]]);
                }
            }
            for (v, (b, c)) in out.iter_mut().zip(weights) {
                *v = ((va + b * vb + c * vc) as f32).max(low).min(high);
            }
            first += LANES as f64;
        }
    }

    /// [`Plane::run`] of `N` numbers.
    fn pixels<const N: usize>(&self, p: [f64; 2], out: &mut [f32]) {
        let row = self.row(p[1]);
        let of = |v: &[f32]| <[f32; N]>::try_from(v).unwrap_or([0.0; N]);
        let (a, b, c) = (of(self.a), of(self.b), of(self.c));
        let each = |f: fn(f32, f32, f32) -> f32| {
            let mut out = a;
            (out.iter_mut().zip(b).zip(c)).for_each(|((a, b), c)| *a = f(*a, b, c));
            out
        };
        let low = each(|a, b, c| a.min(b).min(c));
        let high = each(|a, b, c| a.max(b).max(c));
        let (a, b, c) = (a.map(f64::from), b.map(f64::from), c.map(f64::from));
        let (mut ab, mut ac) = (b, c);
        ab.iter_mut().zip(a).for_each(|(b, a)| *b -= a);
        ac.iter_mut().zip(a).for_each(|(c, a)| *c -= a);
        for (k, out) in out.as_chunks_mut::<N>().0.iter_mut().enumerate() {
            let x = p[0] + k as f64;
            let (mut wb, mut wc, inside) = self.inside(row, x);
            if !inside {
                (wb, wc) = self.weights([x, p[1]]);
            }
            let ends = a.iter().zip(&ab).zip(&ac).zip(low.iter().zip(&high));
            for (v, (((a, b), c), (&low, &high))) in out.iter_mut().zip(ends) {
                *v = ((a + wb * b + wc * c) as f32).max(low).min(high);
            }
        }
    }
}

/// The numbers of the pixels of a piece of patches: `(u, v)` by the [`Cells`], a patch after
/// another, then the bilinear value of the corners.
struct Sheets<'b, 'w, I: Iterator<Item = Segment>> {
    batch: &'b Batch,
    cuts: std::iter::Peekable<I>,
    shift: (i32, i32),
    kept: &'w mut Kept,
    purse: &'w Purse,
    cancel: &'w Cancel,
}

/// What is left of `shade_pieces` for the searches of [`Cells::values`], and what they have cost:
/// one for the pieces of a batch that the workers compute, so that together they do not go on over
/// the limit; one for each piece of the calling thread, which alone charges it, in the order of the
/// pieces, and names the limit.
struct Purse {
    left: u64,
    spent: AtomicU64,
}

impl Purse {
    fn new(f: &Filler<'_, '_, '_>) -> Purse {
        Purse {
            left: f.piece_limit.saturating_sub(f.pieces),
            spent: AtomicU64::new(0),
        }
    }

    /// `false`: there is not as much left.
    fn pay(&self, units: u64) -> bool {
        let before = self.spent.fetch_add(units, Ordering::Relaxed);
        before.saturating_add(units) <= self.left
    }
}

/// What a thread keeps for [`Sheets`] from piece to piece.
#[derive(Default)]
struct Kept {
    cells: Cells,
    corners: Vec<Bilinear>,
    /// The pixel of the patch in hand that is next, and how many it has in the piece.
    at: usize,
    end: usize,
    /// The price of the searches of the piece, in units of `shade_pieces`.
    searched: u64,
}

/// A number of a patch: `q0 + u·q1 + v·(q2 + u·q3)`, between the least and the greatest corner.
#[derive(Clone, Copy, Default)]
struct Bilinear {
    q: [f32; 4],
    low: f32,
    high: f32,
}

impl Bilinear {
    /// Of the corners `(u, v)` = (0, 0), (1, 0), (0, 1), (1, 1).
    fn new([a, b, c, d]: [f32; 4]) -> Bilinear {
        Bilinear {
            q: [a, b - a, c - a, a - b - c + d],
            low: a.min(b).min(c).min(d),
            high: a.max(b).max(c).max(d),
        }
    }

    #[inline(always)]
    fn at(&self, [u, v]: [f32; 2]) -> f32 {
        let [q0, q1, q2, q3] = self.q;
        (q0 + u * q1 + v * (q2 + u * q3))
            .max(self.low)
            .min(self.high)
    }
}

impl<I: Iterator<Item = Segment>> Sheets<'_, '_, I> {
    /// The numbers of the next pixels, as many as `out` has room for. `None`: cancelled, an empty
    /// purse, or no such pixels.
    fn next(&mut self, mut out: &mut [f32]) -> Option<()> {
        let numbers = self.batch.numbers.max(1);
        while !out.is_empty() {
            if self.kept.at >= self.kept.end {
                self.patch()?;
            }
            let Kept {
                cells,
                corners,
                at,
                end,
                ..
            } = &mut *self.kept;
            let count = (out.len() / numbers).min(*end - *at);
            let (own, rest) = out.split_at_mut_checked(count * numbers)?;
            let uv = cells.made().get(*at..*at + count)?;
            match numbers {
                1 => bilinear::<1>(corners, uv, own)?,
                3 => bilinear::<3>(corners, uv, own)?,
                4 => bilinear::<4>(corners, uv, own)?,
                _ => {
                    for (out, &uv) in own.chunks_exact_mut(numbers).zip(uv) {
                        (out.iter_mut().zip(&*corners)).for_each(|(v, own)| *v = own.at(uv));
                    }
                }
            }
            if count == 0 {
                return None;
            }
            *at += count;
            out = rest;
        }
        Some(())
    }

    /// `(u, v)` and the corners of the next patch of the piece.
    fn patch(&mut self) -> Option<()> {
        let k = self.cuts.peek()?.element;
        let (points, values) = self.batch.element(k)?;
        let kept = &mut *self.kept;
        kept.cells.clear();
        while let Some(s) = self.cuts.next_if(|s| s.element == k) {
            let (x, y) = self.shift;
            kept.cells.ask(s.row - y, s.x0 - x, s.x1 - x);
        }
        let mut poles: Poles = [[[0.0; 2]; 4]; 4];
        (poles.iter_mut().flatten().zip(points)).for_each(|(to, from)| *to = *from);
        kept.at = 0;
        let (purse, searched) = (self.purse, &mut kept.searched);
        let pay = |units| {
            *searched += units;
            purse.pay(units)
        };
        kept.end = kept.cells.values(&poles, self.cancel, pay)?.len();
        let of = |corner: usize, k: usize| {
            let k = corner * self.batch.numbers + k;
            values.get(k).copied().unwrap_or(0.0)
        };
        kept.corners.clear();
        kept.corners
            .extend((0..self.batch.numbers).map(|k| Bilinear::new([0, 1, 2, 3].map(|c| of(c, k)))));
        Some(())
    }
}

/// `N` numbers at each `(u, v)`.
fn bilinear<const N: usize>(corners: &[Bilinear], uv: &[[f32; 2]], out: &mut [f32]) -> Option<()> {
    let corners: &[Bilinear; N] = corners.first_chunk()?;
    for (out, &uv) in out.as_chunks_mut::<N>().0.iter_mut().zip(uv) {
        for (v, own) in out.iter_mut().zip(corners) {
            *v = own.at(uv);
        }
    }
    Some(())
}

/// How the numbers of a pixel become the components of its colour.
struct Recipe {
    funcs: Funcs,
    /// The components of the space and the two stages of their clamp ([`super::Limits`]).
    n: usize,
    pair: Vec<(f32, f32)>,
    bound: Vec<(f32, f32)>,
    /// The shift of the raster of the geometry ([`super::fill::Canvas::shift`]).
    shift: (i32, i32),
    reading: Reading,
}

/// What the pixels of a piece met beside their colours.
#[derive(Default)]
struct Met {
    /// The quirks of the calls of the functions, in a worker also of the tint functions, and how
    /// many calls gave them, in the order of their first meeting.
    quirks: Vec<(Quirks, u32)>,
    /// A result of a function was adjusted to the space; the bound of the encoding changed it.
    changed: bool,
    limited: bool,
}

impl Met {
    /// `true`: the first call with these quirks.
    fn quirk(&mut self, quirks: Quirks) {
        if quirks.is_empty() {
            return;
        }
        match self.quirks.iter_mut().find(|(met, _)| *met == quirks) {
            Some((_, times)) => *times = times.saturating_add(1),
            None => self.quirks.push((quirks, 1)),
        }
    }

    /// One call with these quirks less.
    fn known(&mut self, quirks: Quirks) {
        if let Some((_, times)) = self.quirks.iter_mut().find(|(met, _)| *met == quirks) {
            *times = times.saturating_sub(1);
        }
    }
}

impl Recipe {
    /// The centre of the device pixel `(x, row)` in the raster of the geometry.
    fn centre(&self, x: i32, row: i32) -> [f64; 2] {
        [
            f64::from(x) - f64::from(self.shift.0) + 0.5,
            f64::from(row) - f64::from(self.shift.1) + 0.5,
        ]
    }

    /// The components `c` of the numbers of a pixel: `call` for each function, then the range of
    /// the space. Without a function the numbers are in it.
    fn color<E>(
        &self,
        numbers: &[f32],
        c: &mut [f32],
        met: &mut Met,
        mut call: impl FnMut(&ifpdf_color::function::Function, &[f32], &mut [f32]) -> Result<Quirks, E>,
    ) -> Result<(), E> {
        match &self.funcs {
            Funcs::None => {
                c.copy_from_slice(numbers);
                return Ok(());
            }
            Funcs::One(f) => {
                c.fill(0.0);
                met.quirk(call(f, numbers, c)?);
            }
            Funcs::Many(list) => {
                c.fill(0.0);
                for (f, slot) in list.iter().zip(c.iter_mut()) {
                    met.quirk(call(f, numbers, std::slice::from_mut(slot))?);
                }
            }
        }
        self.restrict(c, met);
        Ok(())
    }

    /// [`Recipe::color`] of the pixels whose numbers lie one after another in `numbers`.
    fn colors(&self, numbers: &[f32], c: &mut [f32], met: &mut Met) -> Result<(), Fault> {
        match &self.funcs {
            Funcs::None => {
                c.copy_from_slice(numbers);
                return Ok(());
            }
            Funcs::One(f) => {
                if f.outputs() < self.n {
                    c.fill(0.0);
                }
                f.eval_run(numbers, (c, self.n), self.reading, &mut |q| met.quirk(q))?;
            }
            // Its functions tell their quirks in turns.
            Funcs::Many(_) => return Err(Fault::StackUnderflow),
        }
        let mut within = true;
        for c in c.chunks_exact(self.n.max(1)) {
            for ((v, own), bound) in c.iter().zip(&self.pair).zip(&self.bound) {
                within &= (own.0 <= *v) & (*v <= own.1) & (bound.0 <= *v) & (*v <= bound.1);
            }
        }
        if !within {
            for c in c.chunks_exact_mut(self.n.max(1)) {
                self.restrict(c, met);
            }
        }
        Ok(())
    }

    /// The components of a pixel into the range of the space.
    fn restrict(&self, c: &mut [f32], met: &mut Met) {
        let outside = |v: &f32, (lo, hi): &(f32, f32)| !(lo..=hi).contains(&v);
        met.changed |= (c.iter().zip(self.pair.iter().zip(&self.bound)))
            .any(|(v, (own, bound))| outside(v, own) || outside(v, bound));
        met.limited |= adjust(c, &self.pair, &self.bound);
    }

    /// The pixels a worker computes together, for a batch of `numbers` a vertex; 0: it goes one by
    /// one, for an array of functions, and for a function so long that the flag of the call is
    /// asked before each evaluation.
    fn together(&self, numbers: usize) -> usize {
        if matches!(self.funcs, Funcs::Many(_)) || self.cost() > LONG {
            return 0;
        }
        (ROOM / (numbers + self.n).max(1)).min(256)
    }

    /// The `function_ops` of a pixel.
    fn cost(&self) -> u64 {
        (self.funcs.list().iter()).fold(0, |sum, f| sum.saturating_add(f.cost()))
    }
}

/// The pixels of a segment that are not worth a run.
const SHORT: i32 = 8;

/// The numbers and components a worker keeps for the pixels it computes together, at most.
const ROOM: usize = 2048;

/// The `function_ops` of a pixel, about nanoseconds, above which it is computed alone.
const LONG: u64 = 4096;

/// The painting of the elements of one mesh: the coverage of each, then its
/// pixels into the batch.
pub(super) struct Painter {
    cover: Cover,
    batch: Batch,
    recipe: Arc<Recipe>,
    /// The components of the last colour the converter gave ink for: a sample for a fork.
    sample: Vec<f32>,
    /// The space has no fork: the calling thread computes every piece.
    alone: bool,
    /// gs does not adjust the values of the functions to the space: type 5 and an array of
    /// functions, but where the conversion to the device does it (DeviceGray, DeviceRGB).
    ///
    free: bool,
    /// The first evaluation of a cubic table is behind (it is charged the scan of the nodes).
    primed: bool,
    /// The first fault and the first refusal of a pixel: the pixel stays unpainted and the drawing
    /// goes on (D4).
    fault: Option<&'static str>,
    refused: Option<ifpdf_color::Painted>,
    /// The room of the calling thread for the pieces of patches it computes.
    kept: Kept,
}

impl Painter {
    /// `numbers`: how many a vertex has; `kind`: the type of the shading.
    pub(super) fn begin(f: &mut Filler<'_, '_, '_>, numbers: usize, kind: u8) -> Painter {
        let colors = &f.colors;
        let free = (kind == 5 || kind == 4 && matches!(colors.funcs, Funcs::Many(_)))
            && !matches!(
                *colors.space,
                ColorSpace::DeviceGray | ColorSpace::DeviceRGB
            );
        let recipe = Recipe {
            funcs: colors.funcs.clone(),
            n: colors.n,
            pair: colors.pair.clone(),
            bound: colors.bound.clone(),
            shift: f.canvas.shift,
            reading: colors.conv.reading(),
        };
        let planes = f.canvas.drawn.len();
        let most = (CALLS / recipe.cost().max(1)).clamp(LEAST, MOST);
        let hands = f.hands.as_ref();
        let (limit, most) = hands.map_or((BATCH, most), |hands| hands.batch(BATCH, most));
        Painter {
            batch: Batch::new(limit, Kind::of(kind), numbers, planes, most),
            primed: !recipe.funcs.cubic(kind),
            free,
            recipe: Arc::new(recipe),
            sample: Vec::new(),
            alone: false,
            cover: Cover::begin(f),
            fault: None,
            refused: None,
            kept: Kept::default(),
        }
    }

    /// Walks the triangle `p` of the geometry. `true`: it has pixels, for [`Painter::add`].
    pub(super) fn covers(&self, f: &mut Filler<'_, '_, '_>, p: [P; 3]) -> bool {
        self.goes(f) && self.cover.triangle(f, p) && !f.stopped()
    }

    /// [`Painter::covers`] of a patch with these poles, in `fixed` and exact. One that has pixels
    /// pays for its cells in `shade_pieces`: the patch of a line has them too.
    pub(super) fn covers_patch(
        &self,
        f: &mut Filler<'_, '_, '_>,
        p: &[[P; 4]; 4],
        exact: &Poles,
    ) -> bool {
        if !(self.goes(f) && self.cover.patch(f, p)) || f.stopped() {
            return false;
        }
        let r = f.canvas.r;
        let frame = [r.x0, r.y0, r.x1, r.y1].map(f64::from);
        let left = f.piece_limit.saturating_sub(f.pieces);
        f.pieces_more(Grid::new(exact).price(frame, left))
    }

    fn goes(&self, f: &mut Filler<'_, '_, '_>) -> bool {
        // An element without a segment asks nobody: a mesh outside the window stops too.
        if f.canvas.cancel.is_cancelled() && f.canvas.error.is_none() {
            f.canvas.error = Some(crate::Error::Cancelled);
        }
        !f.stopped()
    }

    /// The pixels of the element that [`Painter::covers`] walked, with the exact points and the
    /// numbers of its corners; `limited`: the bound of the encoding changed a component.
    pub(super) fn add(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        points: &[Point],
        values: &[f32],
        limited: bool,
    ) {
        if limited {
            f.colors.limit();
        }
        self.batch.open = false;
        Cover::take(f, |f, (row, mut x0, x1)| {
            // Once for the segment: the size of a batch is not in the count.
            if x0 < x1 && !f.canvas.count_computed((x1 - x0) as u64) {
                return false;
            }
            while x0 < x1 {
                let taken = self.batch.push(points, values, (row, x0, x1));
                x0 += taken;
                if x0 < x1 {
                    self.close(f);
                    if f.stopped() {
                        return false;
                    }
                }
            }
            true
        });
    }

    /// The end of the mesh: the last batch, the filler as it was.
    pub(super) fn end(mut self, f: &mut Filler<'_, '_, '_>) {
        if !f.stopped() {
            self.close(f);
        }
        self.cover.end(f);
        f.colors.fault = f.colors.fault.or(self.fault);
        f.colors.painted = f.colors.painted.or(self.refused);
    }

    /// Computes and writes the batch, and empties it.
    fn close(&mut self, f: &mut Filler<'_, '_, '_>) {
        let whole = self.charge(f);
        if !f.stopped() {
            let empty = Batch::new(self.batch.limit, self.batch.kind, 0, 0, 0);
            let batch = std::mem::replace(&mut self.batch, empty);
            self.batch = self.paint(f, batch, whole);
            f.colors.row_end();
        }
        self.batch.clear();
    }

    /// Computes and writes the pieces of the batch, which it gives back: with the workers where
    /// there are any, the batch has their floor, its calls are charged (`whole`) and the space has a
    /// fork; else alone.
    fn paint(&mut self, f: &mut Filler<'_, '_, '_>, batch: Batch, whole: bool) -> Batch {
        let pieces = batch.pieces();
        let mut rest = pieces.iter().copied();
        let shared = whole
            && !self.alone
            && pieces.len() > 1
            && (f.hands.as_ref()).is_some_and(|hands| hands.takes(batch.pixels));
        let mut fork = None;
        if shared {
            // A fork needs a colour the converter converted: that of an earlier batch, or of the
            // first piece.
            if self.sample.is_empty()
                && let Some(first) = rest.next()
                && !self.piece(f, &batch, first, whole)
            {
                return batch;
            }
            fork = self.fork(f, batch.pixels);
        }
        let Some(fork) = fork else {
            for piece in rest {
                if !self.piece(f, &batch, piece, whole) {
                    break;
                }
            }
            return batch;
        };
        let first = (pieces.len() - rest.len()) as u32;
        let last = pieces.len() as u32;
        let planes = f.canvas.drawn.len();
        let work = Arc::new(Work {
            batch: RwLock::new(Some(batch)),
            pieces,
            recipe: Arc::clone(&self.recipe),
            planes,
            cancel: f.canvas.cancel.clone(),
            purse: Purse::new(f),
            fork: Mutex::new(fork),
        });
        let make = Arc::clone(&work);
        let Some(hands) = f.hands.as_mut() else {
            return work.end();
        };
        let mut ahead = hands.start(
            f.canvas.cancel,
            measure(planes, self.batch.kind),
            first..last,
            make,
        );
        let mut counts = [0; 2];
        if let Some(batch) = &*work.batch() {
            for (j, &piece) in (first..last).zip(work.pieces.iter().skip(first as usize)) {
                let goes = match ahead.take(j) {
                    // Over the limit: the calling thread goes to the pixel that passes it.
                    Some(Some(made)) if made.searched <= Purse::new(f).left => {
                        counts[0] += 1;
                        self.made(f, batch, piece, made)
                    }
                    made => {
                        counts[1] += u64::from(made.is_some());
                        self.piece(f, batch, piece, whole)
                    }
                };
                if !goes {
                    break;
                }
            }
        }
        // No piece is claimed any more: the batch waits for those in work alone.
        drop(ahead);
        if let Some(hands) = f.hands.as_mut() {
            for (sum, count) in hands.call.counts.pieces.iter_mut().zip(counts) {
                *sum = sum.saturating_add(count);
            }
        }
        work.end()
    }

    /// A fork of the converter for the workers, made anew for each batch: the converter may have
    /// moved on. `None` for good where the space has none.
    fn fork(&mut self, f: &mut Filler<'_, '_, '_>, pixels: u64) -> Option<ImageFork> {
        if self.sample.is_empty() {
            return None;
        }
        let colors = &mut f.colors;
        colors.row_end();
        let fork = colors
            .conv
            .with_default_mark(colors.default_in_mask, |conv| {
                conv.shade_fork(&colors.space, &self.sample, colors.intent, pixels)
            });
        self.alone = fork.is_none();
        fork
    }

    /// Writes a piece a worker computed, with what it met. `false`: the drawing stops.
    fn made(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        batch: &Batch,
        piece: Piece,
        mut made: Made,
    ) -> bool {
        if f.canvas.cancel.is_cancelled() {
            f.canvas.error = Some(crate::Error::Cancelled);
            return false;
        }
        // The calls of the tint functions are charged here, as the converter does it at each colour
        // that is not a repeat.
        let colors = &mut f.colors;
        let added = colors
            .conv
            .with_default_mark(colors.default_in_mask, |conv| {
                conv.add_tints(&colors.space, made.tints)
            });
        match added {
            Ok(known) => known.into_iter().for_each(|quirks| made.met.known(quirks)),
            Err(error) => {
                f.colors.error = Some(error.into());
                return false;
            }
        }
        for &(quirks, times) in &made.met.quirks {
            f.colors.conv.shading_quirks(quirks, times.min(1));
        }
        f.colors.conv.add_image_marks(made.marks);
        let planes = f.canvas.drawn.len();
        let mut left = made.values.as_slice();
        for s in batch.cuts(piece) {
            let length = s.x1.abs_diff(s.x0) as usize * planes;
            let (own, after) = left.split_at_checked(length).unwrap_or((left, &[]));
            f.canvas.pixel_row(s.row, s.x0, s.x1, own);
            left = after;
            if f.stopped() {
                break;
            }
        }
        self.met(f, &made.met);
        f.pieces_more(made.searched)
    }

    /// The notes of a piece after its pixels: the repeats of its quirks and the adjusted colours.
    fn met(&self, f: &mut Filler<'_, '_, '_>, met: &Met) {
        for &(quirks, times) in &met.quirks {
            f.colors
                .conv
                .shading_quirks(quirks, times.saturating_sub(1));
        }
        noted(f, met, self.free);
    }

    /// Charges `function_ops` for every pixel of the batch. `false`: they do not fit, so each call
    /// is charged by itself and the error names that call.
    fn charge(&mut self, f: &mut Filler<'_, '_, '_>) -> bool {
        let purse = Purse::new(f);
        let conv = &mut *f.colors.conv;
        let mut calls = self.batch.pixels;
        if !std::mem::replace(&mut self.primed, true) && self.batch.pixels > 0 {
            // The first pixel's calls: the scan of the nodes with them.
            let mut t = [0f32];
            let first = Piece { segment: 0, at: 0 };
            match self.batch.kind {
                Kind::Triangle => {
                    if let Some((s, plane)) = self.batch.parts(first).next() {
                        plane.at(self.recipe.centre(s.x0, s.row), &mut t);
                    }
                }
                Kind::Patch => {
                    let (shift, ends) = (self.recipe.shift, (&purse, f.canvas.cancel));
                    let mut sheets = (self.batch).sheets(first, shift, &mut self.kept, ends);
                    if sheets.next(&mut t).is_none() {
                        // The piece itself charges its searches; here they are only named.
                        if f.pieces_more(self.kept.searched) {
                            f.canvas.error = Some(crate::Error::Cancelled);
                        }
                        return false;
                    }
                }
            }
            let mut out = vec![0f32; self.recipe.n];
            for function in self.recipe.funcs.list() {
                if let Err(error) = conv.shading_sum(function.cost()) {
                    f.colors.error = Some(error.into());
                    return false;
                }
                let _ = function.eval(&t, &mut out, self.recipe.reading);
            }
            calls = calls.saturating_sub(1);
        }
        let ops = calls.saturating_mul(self.recipe.cost());
        ops == 0 || conv.shading_sum(ops).is_ok()
    }

    /// Computes and writes a piece on the calling thread; `whole`: its calls are charged. `false`:
    /// the drawing stops.
    fn piece(
        &mut self,
        f: &mut Filler<'_, '_, '_>,
        batch: &Batch,
        piece: Piece,
        whole: bool,
    ) -> bool {
        let Painter {
            recipe,
            sample,
            fault,
            refused,
            kept,
            ..
        } = self;
        let cancel = f.canvas.cancel;
        // Triangles by segment, patches by the piece.
        kept.searched = 0;
        let purse = Purse::new(f);
        let mut sheets = (batch.kind == Kind::Patch)
            .then(|| batch.sheets(piece, recipe.shift, kept, (&purse, cancel)));
        let mut numbers = vec![0f32; batch.numbers];
        let mut c = vec![0f32; recipe.n];
        let mut out = vec![0u16; f.canvas.drawn.len()];
        let mut values: Vec<u16> = Vec::new();
        let mut met = Met::default();
        let mut told = 0;
        let (mut goes, mut found_all) = (true, true);
        'parts: for s in batch.cuts(piece) {
            let plane = match sheets {
                None => batch.plane(s.element),
                Some(_) => None,
            };
            // The run of painted pixels `[start, x)`, its values in `values`.
            values.clear();
            let mut start = s.x0;
            for x in s.x0..s.x1 {
                // One function call may be long: the flag is asked before each.
                let found = match (&plane, &mut sheets) {
                    (Some(plane), _) => {
                        plane.at(recipe.centre(x, s.row), &mut numbers);
                        Some(())
                    }
                    (None, Some(sheets)) => sheets.next(&mut numbers),
                    _ => None,
                };
                if found.is_none() || cancel.is_cancelled() {
                    (goes, found_all) = (false, false);
                    break 'parts;
                }
                let colors = &mut f.colors;
                let conv = &mut *colors.conv;
                let result = recipe.color(&numbers, &mut c, &mut met, |function, t, out| {
                    if whole {
                        return (function.eval(t, out, recipe.reading))
                            .map_err(|fault| Ok(fault.name()));
                    }
                    match conv.shading_eval(function, t, out) {
                        // Its notes are given.
                        Ok(Ok(_)) => Ok(Quirks::NONE),
                        Ok(Err(fault)) => Err(Ok(fault.name())),
                        Err(error) => Err(Err(error)),
                    }
                });
                // The first note of a kind of quirks at its pixel, the others after the piece.
                while let Some(&(quirks, _)) = met.quirks.get(told) {
                    conv.shading_quirks(quirks, 1);
                    told += 1;
                }
                match result {
                    Ok(()) => colors.convert(&c, &mut out),
                    Err(Ok(fault)) => colors.fault = Some(fault),
                    Err(Err(error)) => colors.error = Some(error.into()),
                }
                if f.colors.stopped() {
                    f.canvas.pixel_row(s.row, start, x, &values);
                    if !skipped(f, fault, refused) {
                        goes = false;
                        break 'parts;
                    }
                    values.clear();
                    start = x + 1;
                    continue;
                }
                values.extend_from_slice(&out);
                if sample.is_empty() {
                    sample.extend_from_slice(&c);
                }
            }
            f.canvas.pixel_row(s.row, start, s.x1, &values);
            if f.stopped() {
                goes = false;
                break;
            }
        }
        drop(sheets);
        if !f.stopped() && f.pieces_more(kept.searched) && !found_all {
            f.canvas.error = Some(crate::Error::Cancelled);
        }
        self.met(f, &met);
        goes && !f.stopped()
    }
}

/// The measures of a piece for the workers: its plate values and what it met, at most, and what a
/// worker keeps beside its piece.
pub(super) fn measure(planes: usize, kind: Kind) -> Measure {
    let kept = match kind {
        Kind::Triangle => KEPT,
        Kind::Patch => KEPT + PATCHES_KEPT,
    };
    Measure {
        samples: Some(u64::from(PIECE)),
        row: u64::from(PIECE) * 2 * planes.max(1) as u64 + kept,
        worker: kept,
    }
}

/// What the [`Cells`] of a piece of patches hold, at most: 8 bytes of `(u, v)` and 4 of a distance a
/// pixel, and for a piece of segments of one pixel 24 bytes a segment and 4 a row.
const PATCHES_KEPT: u64 = PIECE as u64 * (8 + 4 + 24 + 4);

/// The numbers and components of the pixels computed together ([`ROOM`], 8 KiB), those that wait in
/// a fork for its link and what it makes of them (4 KiB); the rest, the ink of a pixel, the quirks
/// of a piece and the record of a fork's last colour, is far below the 4 KiB left.
const KEPT: u64 = 1 << 14;

/// A batch at work (D3): what the workers of a call compute its pieces from.
struct Work {
    /// Taken out at the batch's end ([`Work::end`]): a late ticket holds none of it.
    batch: RwLock<Option<Batch>>,
    pieces: Vec<Piece>,
    recipe: Arc<Recipe>,
    planes: usize,
    cancel: Cancel,
    purse: Purse,
    /// The fork each worker clones.
    fork: Mutex<ImageFork>,
}

/// A piece a worker computed.
struct Made {
    /// The plate values of its pixels.
    values: Vec<u16>,
    marks: u16,
    tints: Tints,
    met: Met,
    /// [`Kept::searched`].
    searched: u64,
}

impl Work {
    fn batch(&self) -> std::sync::RwLockReadGuard<'_, Option<Batch>> {
        self.batch.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The batch back, once no piece of it is in work.
    fn end(&self) -> Batch {
        let mut batch = self.batch.write().unwrap_or_else(PoisonError::into_inner);
        batch
            .take()
            .unwrap_or_else(|| Batch::new(BATCH, Kind::Triangle, 0, 0, 0))
    }
}

impl Make for Arc<Work> {
    /// The fork, the numbers and the components of up to 256 pixels, the ink of one, the room for
    /// patches.
    type Worker = (ImageFork, Vec<f32>, Ink, Kept);
    /// `None`, an event: the piece alone is the calling thread's, which meets the fault, the note
    /// or the count at its place in the order.
    type Row = Option<Made>;

    fn worker(&self) -> Self::Worker {
        let fork = self.fork.lock().unwrap_or_else(PoisonError::into_inner);
        // Written at every pixel: beside the lists of another worker, their cache line would go from
        // core to core.
        (
            fork.clone(),
            Vec::with_capacity(64),
            Ink::default(),
            Kept::default(),
        )
    }

    fn row(&self, worker: &mut Self::Worker, j: u32) -> Option<Option<Made>> {
        let made = self.piece(worker, j as usize);
        if made.is_none() {
            // Those of the pixels before the event: the calling thread leaves its own.
            worker.0.take_shade_marks();
            worker.0.take_tints();
        }
        Some(made)
    }
}

impl Work {
    /// Piece `j`, the calls of its shading function charged already; `None`: an event, or a cancelled call.
    fn piece(
        &self,
        (fork, numbers, ink, kept): &mut (ImageFork, Vec<f32>, Ink, Kept),
        j: usize,
    ) -> Option<Made> {
        let batch = self.batch();
        let batch = batch.as_ref()?;
        let recipe = &*self.recipe;
        let together = match fork.plain() {
            true => recipe.together(batch.numbers),
            false => 0,
        };
        let room = together.max(1);
        numbers.clear();
        numbers.resize(room * (batch.numbers + recipe.n), 0.0);
        let (numbers, c) = numbers.split_at_mut_checked(room * batch.numbers)?;
        let mut met = Met::default();
        let mut values = Vec::with_capacity(PIECE as usize * self.planes);
        let piece = *self.pieces.get(j)?;
        let triangles = (batch.kind == Kind::Triangle).then(|| batch.parts(piece));
        for (s, plane) in triangles.into_iter().flatten() {
            let mut start = s.x0;
            while together > 0 && s.x1 - start >= SHORT {
                if self.cancel.is_cancelled() {
                    return None;
                }
                let end = s.x1.min(start.saturating_add(together as i32));
                let count = start.abs_diff(end) as usize;
                let numbers = numbers.get_mut(..count * batch.numbers)?;
                let c = c.get_mut(..count * recipe.n)?;
                plane.run(recipe.centre(start, s.row), numbers);
                recipe.colors(numbers, c, &mut met).ok()?;
                fork.shade_run((c, recipe.n), ink, self.planes, &mut values)
                    .ok()?;
                start = end;
            }
            let numbers = numbers.get_mut(..batch.numbers)?;
            let c = c.get_mut(..recipe.n)?;
            for x in start..s.x1 {
                if self.cancel.is_cancelled() {
                    return None;
                }
                plane.at(recipe.centre(x, s.row), numbers);
                self.pixel(fork, (numbers, c, ink), &mut met, &mut values)?;
            }
        }
        if batch.kind == Kind::Patch {
            // The runs go over the segments and the patches: a small patch has only short ones.
            let ends = (&self.purse, &self.cancel);
            let mut sheets = batch.sheets(piece, recipe.shift, kept, ends);
            let mut left = batch.length(piece);
            while together > 0 && left >= SHORT as usize {
                if self.cancel.is_cancelled() {
                    return None;
                }
                let count = left.min(together);
                let numbers = numbers.get_mut(..count * batch.numbers)?;
                let c = c.get_mut(..count * recipe.n)?;
                sheets.next(numbers)?;
                recipe.colors(numbers, c, &mut met).ok()?;
                fork.shade_run((c, recipe.n), ink, self.planes, &mut values)
                    .ok()?;
                left -= count;
            }
            let numbers = numbers.get_mut(..batch.numbers)?;
            let c = c.get_mut(..recipe.n)?;
            for _ in 0..left {
                if self.cancel.is_cancelled() {
                    return None;
                }
                sheets.next(numbers)?;
                self.pixel(fork, (numbers, c, ink), &mut met, &mut values)?;
            }
        }
        fork.shade_end(self.planes, &mut values).ok()?;
        Some(Made {
            values,
            marks: fork.take_shade_marks(),
            tints: fork.take_tints(),
            met,
            searched: kept.searched,
        })
    }

    /// The plate values of one pixel with these numbers; `None`: an event.
    fn pixel(
        &self,
        fork: &mut ImageFork,
        (numbers, c, ink): (&[f32], &mut [f32], &mut Ink),
        met: &mut Met,
        values: &mut Vec<u16>,
    ) -> Option<()> {
        let recipe = &*self.recipe;
        (recipe.color(numbers, c, met, |function, t, out| {
            function.eval(t, out, recipe.reading)
        }))
        .ok()?;
        fork.shade_to(c, ink, self.planes, values).ok()?;
        fork.tint_quirks().iter().for_each(|&q| met.quirk(q));
        Some(())
    }
}

/// The notes of adjusted colours; `free`: gs does not adjust them.
fn noted(f: &mut Filler<'_, '_, '_>, met: &Met, free: bool) {
    if met.limited {
        f.colors.limit();
    }
    if met.changed && free && f.by_standard.is_none() {
        f.by_standard = Some(PIXEL_BY_STANDARD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one number of the triangle `points` with `values` at `p`.
    fn at(points: &Points, values: &[f32; 3], p: [f64; 2]) -> f32 {
        let mut out = [f32::NAN];
        Plane::new(points, values, 1).at(p, &mut out);
        out[0]
    }

    /// Outside a triangle the value is that of its nearest point; without an area it is that of the
    /// later of the nearest sides, all points equal the last vertex's side start; in thin triangles
    /// it stays between the values of the vertices.
    #[test]
    fn value_of_the_nearest_point() {
        let right = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
        let v = [0.0, 1.0, 3.0];
        for (p, want) in [
            // Inside; at the middle of the side bc.
            ([2.0, 1.0], 0.2 + 0.3),
            ([5.0, 5.0], 2.0),
            // Off the corners a, b, c.
            ([-3.0, -4.0], 0.0),
            ([25.0, -1.0], 1.0),
            ([-1.0, 30.0], 3.0),
            // Off the sides ab, ca, bc.
            ([4.0, -2.0], 0.4),
            ([-2.0, 4.0], 1.2),
            ([8.0, 8.0], 2.0),
        ] {
            let got = at(&right, &v, p);
            assert!((f64::from(got) - want).abs() < 1e-6, "{p:?}: {got}, {want}");
        }
        // On one line, c between a and b: the side ab and one of the sides at c are equally near;
        // the later one, with the value of c, counts.
        let line = [[0.0, 0.0], [10.0, 0.0], [4.0, 0.0]];
        assert_eq!(at(&line, &v, [4.0, 1.0]), 3.0);
        assert_eq!(at(&line, &v, [7.0, -1.0]), 2.0);
        assert_eq!(at(&line, &v, [2.0, 0.5]), 1.5);
        // All points equal: a finite value of the element.
        let point = [[4.0, 4.0]; 3];
        assert!(v.contains(&at(&point, &v, [4.5, 3.5])));
        // Thin triangles, the pixel anywhere near: within the values of the vertices.
        let mut seed = 398u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            f64::from(seed >> 8) / f64::from(1 << 24)
        };
        for k in 0..1000 {
            let (dx, dy) = (200.0 * next() - 100.0, 200.0 * next() - 100.0);
            let (s, off) = (next(), 1e-3 * next() * f64::from(k % 7));
            let thin = [[0.0, 0.0], [dx, dy], [s * dx - off * dy, s * dy + off * dx]];
            let v = [next() as f32, next() as f32, next() as f32];
            let (low, high) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
            let p = [1.5 * dx * next() + next(), 1.5 * dy * next() - next()];
            let got = at(&thin, &v, p);
            assert!((low..=high).contains(&got), "{thin:?} {v:?} {p:?}: {got}");
            // C6: the points from there on, computed together, have the bits of each alone, inside
            // and outside, for each way of [`Plane::run`].
            for numbers in [1, 2, 3, 4] {
                let v: Vec<f32> = (0..3 * numbers).map(|_| next() as f32).collect();
                let plane = Plane::new(&thin, &v, numbers);
                let mut run = vec![f32::NAN; 70 * numbers];
                plane.run(p, &mut run);
                for (i, own) in run.chunks_exact(numbers).enumerate() {
                    let mut one = vec![f32::NAN; numbers];
                    plane.at([p[0] + i as f64, p[1]], &mut one);
                    let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
                    assert_eq!(bits(own), bits(&one), "{thin:?} {p:?} + {i}");
                }
            }
        }
    }

    /// Elements of 30 components and a pixel each on one plate, whose lists hold two hundred times what
    /// their plate values do: the batch stays within [`BATCH`]. The capacities double: by 30 components
    /// 16,384 patches fit without their points, 8,192 with them.
    #[test]
    fn batch_counts_its_lists() {
        for kind in [Kind::Triangle, Kind::Patch] {
            let mut batch = Batch::new(BATCH, kind, 30, 1, MOST);
            let points = vec![[0.0; 2]; kind.points()];
            let values = vec![0.5; 30 * kind.corners()];
            let (mut held, mut closed, mut pixels) = (0, 0, 0);
            for k in 0..100_000 {
                batch.open = false;
                if batch.push(&points, &values, (k, 0, 1)) == 0 {
                    pixels += batch.pixels;
                    batch.clear();
                    closed += 1;
                    assert_eq!(batch.push(&points, &values, (k, 0, 1)), 1);
                }
                // Counted here apart from [`Batch::bytes`].
                let lists = batch.points.capacity() * 16
                    + batch.values.capacity() * 4
                    + batch.segments.capacity() * size_of::<Segment>();
                held = held.max(lists as u64 + 2 * batch.pixels);
            }
            assert!(held <= BATCH, "{kind:?}: {held}");
            assert!(closed > 4 && held > BATCH / 4, "{kind:?}: {closed}, {held}");
            assert_eq!(pixels + batch.pixels, 100_000);
        }
        let (points, values) = ([[0.0; 2]; 3], [0.5; 3]);
        // Rows of large elements on four plates: of the values only those made at a time count, so
        // the batch takes MOST pixels, or as many as its lists leave room for.
        for (width, by_lists) in [(4_000, false), (40, true)] {
            let mut batch = Batch::new(BATCH, Kind::Triangle, 1, 4, MOST);
            let mut row = 0;
            while batch.push(&points, &values, (row, 0, width)) == width {
                row += 1;
                batch.open = row % 100 != 0;
            }
            let lists = batch.points.capacity() * 16
                + batch.values.capacity() * 4
                + batch.segments.capacity() * size_of::<Segment>()
                + batch.pieces().len() * (size_of::<Piece>() + 4);
            let held = lists as u64 + (8 * batch.pixels).min(MESH_WINDOW);
            assert!(held <= BATCH, "{width}: {held}");
            assert!(8 * batch.pixels > MESH_WINDOW, "{width}");
            assert_eq!(batch.pixels < MOST, by_lists, "{width}: {}", batch.pixels);
        }
    }
}
