//! Tensor patch division: curve samples (§6.4), the fill order (§6.5), the quadrilateral
//! (§6.6), the triangle, the edge bands (§4.2) and wedges (§6.7).

use std::cell::Cell;
use std::rc::Rc;

use super::color::{Col, Colors};
use super::fill::{self, Canvas, Edge};
use super::num::{P, mid_p};
use crate::Error;

/// The nesting of shading recursions, one for all: splitting a band, a patch, a quadrilateral
/// and a triangle, closing lists, an edge band and the §7.6 fallback path together. On A3, A2
/// and A6 at most 35; a frame is about 5 KB without optimization and 1.3 KB in release.
///
pub const SHADE_DEPTH: u32 = 64;

/// A pixel in `fixed`.
const PX: i64 = 256;

/// A patch: the poles `P[v][u]` in `fixed`, the corner colours `C[v][u]` (§6.1).
#[derive(Clone, Debug)]
pub(crate) struct Patch {
    pub(crate) p: [[P; 4]; 4],
    pub(crate) c: [[Col; 2]; 2],
}

/// The control points of a straight edge at the thirds (§6.1): (2a + b)/3 and (a + 2b)/3,
/// truncation.
pub(crate) fn thirds(a: P, b: P) -> (P, P) {
    (
        P::new((2 * a.x + b.x) / 3, (2 * a.y + b.y) / 3),
        P::new((a.x + 2 * b.x) / 3, (a.y + 2 * b.y) / 3),
    )
}

/// The interior poles by Coons (§6.1): in integers, division by 9 with truncation.
pub(crate) fn coons(p: &mut [[P; 4]; 4]) {
    let l1 = |a: i64, b: i64| 2 * a + b;
    let l2 = |a: i64, b: i64| a + 2 * b;
    // The four interior poles by one coordinate (`pick` — the x or y of a pole).
    let inner = |pick: fn(&P) -> i64| {
        let g = p.map(|row| row.map(|q| pick(&q)));
        let [
            [g00, g01, g02, g03],
            [g10, _, _, g13],
            [g20, _, _, g23],
            [g30, g31, g32, g33],
        ] = g;
        [
            (3 * (l1(g01, g31) + l1(g10, g13)) - l1(l1(g00, g03), l1(g30, g33))) / 9,
            (3 * (l1(g02, g32) + l2(g10, g13)) - l1(l2(g00, g03), l2(g30, g33))) / 9,
            (3 * (l2(g01, g31) + l1(g20, g23)) - l2(l1(g00, g03), l1(g30, g33))) / 9,
            (3 * (l2(g02, g32) + l2(g20, g23)) - l2(l2(g00, g03), l2(g30, g33))) / 9,
        ]
    };
    let [x11, x12, x21, x22] = inner(|q| q.x);
    let [y11, y12, y21, y22] = inner(|q| q.y);
    p[1][1] = P::new(x11, y11);
    p[1][2] = P::new(x12, y12);
    p[2][1] = P::new(x21, y21);
    p[2][2] = P::new(x22, y22);
}

/// The band edges (§4.2, the edge band): ±0.5 pixel from the segment q0–q1 (q0.y ≤ q1.y, in its own
/// axes), extended by 0.5 pixel beyond the ends; at an axis swap the right edge is shifted by
/// 1/256.
fn band_edges(q0: P, q1: P, swap: bool) -> (Edge, Edge) {
    let adj = i64::from(swap);
    (
        Edge {
            a: P::new(q0.x - 128, q0.y - 128),
            b: P::new(q1.x - 128, q1.y + 128),
        },
        Edge {
            a: P::new(q0.x + 128 + adj, q0.y - 128),
            b: P::new(q1.x + 128 + adj, q1.y + 128),
        },
    )
}

/// The pole column `P[*][u]` (u — 0…3).
fn column(p: &[[P; 4]; 4], u: usize) -> [P; 4] {
    p.map(|row| row.get(u).copied().unwrap_or_default())
}

/// ⌊log₂ n⌋, 0 for 0.
fn binary_exponent(n: i64) -> u32 {
    if n <= 0 { 0 } else { 63 - n.leading_zeros() }
}

/// The curve samples (§6.4): 2^max(k_flat, k_len); `k_len = binary_exponent(L / 256 / len_div)`,
/// where `len_div` is 256, for type 1 — 2^⌈30·S⌉ (§6.4, §9 item 4).
pub(crate) fn samples(c: &[P; 4], fl: i64, len_div: i64) -> u64 {
    let pts = c.map(|p| (p.x, p.y));
    let k_flat = ifpdf_raster::curve_split_depth(&pts, fl);
    let l: i64 = c
        .windows(2)
        .map(|w| match w {
            [a, b] => (b.x - a.x).abs() + (b.y - a.y).abs(),
            _ => 0,
        })
        .sum();
    let k_len = binary_exponent(l / PX / len_div.max(1));
    1u64 << k_flat.max(k_len).min(62)
}

/// The divisor of `k_len` for type 1 (§6.4): 2^⌈30·S⌉.
pub(crate) fn len_div_function(s: f64) -> i64 {
    let k = (30.0 * s).ceil().clamp(0.0, 40.0) as u32;
    1i64 << k
}

/// The side of a mesh triangle after which it is divided by 4 before §6.6 item 7 (§11.3 item 2):
/// 2²¹ `fixed` by Manhattan.
const BIG_SIDE: i64 = 1 << 21;

/// Halving a curve by de Casteljau with the midpoint of §6.5.
pub(crate) fn split(c: &[P; 4]) -> ([P; 4], [P; 4]) {
    let p01 = mid_p(c[0], c[1]);
    let p12 = mid_p(c[1], c[2]);
    let p23 = mid_p(c[2], c[3]);
    let p012 = mid_p(p01, p12);
    let p123 = mid_p(p12, p23);
    let p = mid_p(p012, p123);
    ([c[0], p01, p012, p], [p, p123, p23, c[3]])
}

/// A node of the list of side division points (§19.4 item 2): the segment `a → b`; for a divided
/// one — the midpoint, the counter of neighbours that divided at it (1 or 2) and the nodes of the
/// halves.
#[derive(Clone, Copy, Debug)]
struct Node {
    a: P,
    b: P,
    mid: Option<(P, u8, usize, usize)>,
}

/// The division point lists (§19.4 item 2): the nodes and the free slots (closed lists).
#[derive(Debug, Default)]
pub(crate) struct Lists {
    nodes: Vec<Node>,
    free: Vec<usize>,
}

/// A piece side: the list node and the direction (`rev` — the piece goes along the side from `b` to
/// `a`; the node is directed as the first visitor sees it); `second` — the piece here is the second
/// visitor (§20.4 item 2): dividing across the side, it closes it right after its halves.
#[derive(Clone, Copy, Debug)]
struct Side {
    node: usize,
    rev: bool,
    second: bool,
}

impl Side {
    fn rev(self) -> Side {
        Side {
            rev: !self.rev,
            ..self
        }
    }

    fn second(self) -> Side {
        Side {
            second: true,
            ..self
        }
    }
}

/// The `pdf.by_standard` text: the colours of the wedges at the ends of the lists (§20.4 item 4).
const STANDARD_LIST_COLORS: &str = "shading: wedges at the joints of pieces use the colour of the shading at the point per ISO 32000-1 §8.7.4.5";

/// The piece flags (§6.6 items 2–3, §6.8): 'monotonic' and 'linear' — set on the piece, apply to
/// its parts and to the wedges it draws when closing the lists (§20.3 item 2, §20.4 item 3); for a
/// patch band both are cleared (types 2 and 3 always have a function).
#[derive(Clone, Copy, Debug, Default)]
struct Flags {
    mono: bool,
    lin: bool,
}

/// The sides of a quadrilateral `Q[v][u]`: v = 0 (`Q00 → Q01`), u = 1 (`Q01 → Q11`), v = 1 (`Q10 →
/// Q11`), u = 0 (`Q00 → Q10`).
#[derive(Clone, Copy, Debug)]
struct Sides {
    v0: Side,
    u1: Side,
    v1: Side,
    u0: Side,
}

/// The fill of shading pieces: the device, the colour, `R` in `fixed`, the flattening tolerance,
/// the count.
pub(crate) struct Filler<'c, 'a, 'd> {
    pub(crate) canvas: Canvas<'c>,
    pub(crate) colors: Colors<'a, 'd>,
    /// `R` in `fixed`: x0, y0, x1, y1.
    pub(crate) r: [i64; 4],
    /// The culling rectangle in `fixed`, read by [`Self::touches`] alone: `R`, in the coverage pass
    /// of a type 1 shading the drawing rectangle ([`super::func::cover`]).
    pub(crate) cull: [i64; 4],
    pub(crate) fl: i64,
    pub(crate) pieces: u64,
    pub(crate) piece_limit: u64,
    pub(crate) pieces_before: u64,
    pub(crate) error: Option<Error>,
    /// A point beyond the `fixed` limit (§1.1, §7.6): outside the gs reference.
    pub(crate) far: bool,
    /// Drawn by the gs reading where the standard is silent or the input is degenerate (R7):
    /// `pdf.gs_reading` with this text.
    pub(crate) gs_reading: Option<&'static str>,
    /// Drawn by the standard against gs (decision of 2026-11-29 'The standard is stronger than
    /// gs'): `pdf.by_standard` with this text.
    pub(crate) by_standard: Option<&'static str>,
    /// An Indexed index of a mesh vertex was not the truncated number of gs: `pdf.by_standard` with
    /// [`super::mesh::INDEX_BY_STANDARD`], beside the one text of [`Self::by_standard`].
    ///
    pub(crate) index_by_standard: bool,
    /// The lists of side division points of the pieces (§19.4 item 2).
    pub(crate) lists: Lists,
    /// The nesting of shading recursions ([`Filler::enter`]).
    pub(crate) nesting: Rc<Cell<u32>>,
    /// The flag 'piece inside `R`' (§20.2): set for a patch band and for a patch before division by
    /// the frame of the control points, for a divided quadrilateral — by the frame of the corners;
    /// it applies to the parts of the piece and is cleared at exit from it. Without it a solid
    /// quadrilateral is trimmed by the frame `R`.
    pub(crate) inside: bool,
    /// The divisor `k_len` (§6.4): 256, for type 1 — [`len_div_function`].
    pub(crate) len_div: i64,
    /// A mesh patch 6, 7 'may overlap itself' (§12.2, §6.6 item 6, §21.12 item 3): a quadrilateral
    /// leaf — four triangles around the centre with the corner colours ([`Self::leaf`]).
    pub(crate) overlap: bool,
}

/// A shading recursion frame: on drop — exit from the nesting.
pub(crate) struct Nest(Rc<Cell<u32>>);

impl Drop for Nest {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

impl Filler<'_, '_, '_> {
    /// The draw stops: an error, a function or conversion refusal, or a probe that found a segment
    /// leaving the frame ([`super::fill::Canvas::stopped`]).
    pub(crate) fn stopped(&self) -> bool {
        self.error.is_some() || self.canvas.stopped() || self.colors.stopped()
    }

    /// A piece into the count `shade_pieces`.
    pub(crate) fn piece(&mut self) -> bool {
        if self.stopped() {
            return false;
        }
        self.pieces += 1;
        if self.pieces > self.piece_limit {
            self.error = Some(Error::Limit {
                what: "shade_pieces",
                need: self.pieces_before.saturating_add(self.pieces),
                limit: self.pieces_before.saturating_add(self.piece_limit),
            });
            return false;
        }
        true
    }

    /// Entry into a shading recursion: one nesting counter for all recursions of a piece (band,
    /// patch, quadrilateral and triangle division, closing lists, edge band, the fallback path of
    /// the axial), the limit — [`SHADE_DEPTH`] frames. Beyond the limit or after an error — `None`;
    /// exit — on drop of [`Nest`].
    pub(crate) fn enter(&mut self) -> Option<Nest> {
        if self.stopped() {
            return None;
        }
        let level = self.nesting.get() + 1;
        if level > SHADE_DEPTH {
            self.error = Some(Error::Limit {
                what: "shade_depth",
                need: u64::from(level),
                limit: u64::from(SHADE_DEPTH),
            });
            return None;
        }
        self.nesting.set(level);
        Some(Nest(Rc::clone(&self.nesting)))
    }

    /// The point frame lies in `R`, the boundaries inclusive (§20.2).
    fn within(&self, pts: impl IntoIterator<Item = P>) -> bool {
        let [rx0, ry0, rx1, ry1] = self.r;
        pts.into_iter()
            .all(|p| p.x >= rx0 && p.x <= rx1 && p.y >= ry0 && p.y <= ry1)
    }

    /// The flag 'inside' (§20.2) for the time of a piece with the points `pts`: the former value —
    /// for return on exit.
    fn mark_inside(&mut self, pts: impl IntoIterator<Item = P>) -> bool {
        let saved = self.inside;
        if !saved && self.within(pts) {
            self.inside = true;
        }
        saved
    }

    /// The point frame extended by `pad` touches the culling rectangle.
    fn touches(&self, pts: impl IntoIterator<Item = P>, pad: i64) -> bool {
        let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
        for p in pts {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        let [rx0, ry0, rx1, ry1] = self.cull;
        x1 + pad > rx0 && x0 - pad < rx1 && y1 + pad > ry0 && y0 - pad < ry1
    }

    // ---- §6.5 ----

    /// A whole patch (§6.5).
    pub(crate) fn patch(&mut self, patch: &Patch) {
        let p = &patch.p;
        let col = |u: usize| column(p, u);
        let (fl, ld) = (self.fl, self.len_div);
        let v_steps0 = samples(&col(0), fl, ld);
        let v_steps3 = samples(&col(3), fl, ld);
        let v_steps = v_steps0
            .max(v_steps3)
            .max(samples(&col(1), fl, ld))
            .max(samples(&col(2), fl, ld));
        let u_steps0 = samples(&p[0], fl, ld);
        let u_steps3 = samples(&p[3], fl, ld);
        let u_steps = u_steps0
            .max(u_steps3)
            .max(samples(&p[1], fl, ld))
            .max(samples(&p[2], fl, ld));
        let c = &patch.c;
        // §19.2 item 2: on each of the `u_steps0` pieces of the row v = 0 — the edge band and the
        // wedges of the piece before flattening into `u_steps/u_steps0` parts; likewise the row v =
        // 3 after the patch.
        self.curve_band(
            &p[0],
            &c[0][0],
            &c[0][1],
            u_steps0.min(u_steps),
            u_steps / u_steps0.max(1),
        );
        self.fill_v(patch.clone(), v_steps, v_steps0, v_steps3);
        self.curve_band(
            &p[3],
            &c[1][0],
            &c[1][1],
            u_steps3.min(u_steps),
            u_steps / u_steps3.max(1),
        );
    }

    /// The edge band along a curve: divided into `pieces` by bisection, on each piece — a band
    /// along the straight line between the ends and, if `ratio ≥ 2`, the wedges of the piece before
    /// flattening into `ratio` parts (§19.2 item 2).
    fn curve_band(&mut self, c: &[P; 4], a: &Col, b: &Col, pieces: u64, ratio: u64) {
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.touches(c.iter().copied(), PX) {
            return;
        }
        if pieces <= 1 {
            self.band(c[0], c[3], a, b);
            if ratio >= 2 {
                self.row_wedges(c, a, b, 1, ratio);
            }
            return;
        }
        let (l, r) = split(c);
        let m = self.colors.mid(a, b);
        self.curve_band(&l, a, &m, pieces / 2, ratio);
        self.curve_band(&r, &m, b, pieces / 2, ratio);
    }

    /// Division by v (§6.5 item 3).
    fn fill_v(&mut self, patch: Patch, v_steps: u64, v_steps0: u64, v_steps3: u64) {
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.touches(patch.p.iter().flatten().copied(), PX / 2) {
            return;
        }
        if v_steps <= 1 && !(bent(&patch) && !narrow(&patch)) {
            self.stripe(&patch);
            return;
        }
        let saved = self.mark_inside(patch.p.iter().flatten().copied());
        let (lo, hi) = self.split_v(&patch);
        // §19.2 item 1: the wedges are put by the divided patch by its `v_steps0`, `v_steps3` —
        // before the halves.
        if v_steps0 <= 1 {
            self.side_wedge(&patch, &lo, 0);
        }
        if v_steps3 <= 1 {
            self.side_wedge(&patch, &lo, 3);
        }
        for half in [lo, hi] {
            self.fill_v(half, v_steps / 2, v_steps0 / 2, v_steps3 / 2);
        }
        self.inside = saved;
    }

    /// A wedge along the side u = 0 or 3 of a divided patch (§19.2 item 1): the start of the side,
    /// its end and the division point (the end of the side for the lower half); the colours — the
    /// patch corners and the midpoint.
    fn side_wedge(&mut self, patch: &Patch, lo: &Patch, u: usize) {
        let c = column(&patch.p, u);
        let m = column(&lo.p, u)[3];
        let ([a0, a1], [b0, b1], [m0, m1]) = (&patch.c[0], &patch.c[1], &lo.c[1]);
        let (a, b, cm) = if u == 3 { (a1, b1, m1) } else { (a0, b0, m0) };
        self.wedge_triangle(c[0], m, c[3], a, cm, b, Flags::default());
    }

    /// The halves of a patch by v.
    fn split_v(&mut self, patch: &Patch) -> (Patch, Patch) {
        let mut lo = patch.clone();
        let mut hi = patch.clone();
        for u in 0..4 {
            let (l, r) = split(&column(&patch.p, u));
            for (v, (&a, &b)) in l.iter().zip(&r).enumerate() {
                if let Some(slot) = lo.p.get_mut(v).and_then(|row| row.get_mut(u)) {
                    *slot = a;
                }
                if let Some(slot) = hi.p.get_mut(v).and_then(|row| row.get_mut(u)) {
                    *slot = b;
                }
            }
        }
        let c = &patch.c;
        let m0 = self.colors.mid(&c[0][0], &c[1][0]);
        let m1 = self.colors.mid(&c[0][1], &c[1][1]);
        lo.c[1][0] = m0.clone();
        lo.c[1][1] = m1.clone();
        hi.c[0][0] = m0;
        hi.c[0][1] = m1;
        (lo, hi)
    }

    /// A patch band (§6.5 item 4 [2026-11-29]): the wedges of the row v = 0, the edge bands u = 0
    /// and u = 3, the quadrilaterals, the wedges of the row v = 3; `u_steps0`, `u_steps3` — by the
    /// rows of the band.
    fn stripe(&mut self, patch: &Patch) {
        let p = &patch.p;
        let c = &patch.c;
        let u_steps0 = samples(&p[0], self.fl, self.len_div);
        let u_steps3 = samples(&p[3], self.fl, self.len_div);
        let n = u_steps0.max(u_steps3);
        let saved = self.mark_inside(p.iter().flatten().copied());
        self.row_wedges(&p[0], &c[0][0], &c[0][1], u_steps0, n);
        self.band(p[0][0], p[3][0], &c[0][0], &c[1][0]);
        self.band(p[0][3], p[3][3], &c[0][1], &c[1][1]);
        self.stripe_part(
            &p[0],
            &p[3],
            [
                [c[0][0].clone(), c[0][1].clone()],
                [c[1][0].clone(), c[1][1].clone()],
            ],
            n,
        );
        self.row_wedges(&p[3], &c[1][0], &c[1][1], u_steps3, n);
        self.inside = saved;
    }

    /// The wedges of a pole row (§6.5 item 4, §6.7): triangles (start, end, division point) where
    /// division into `fine` parts introduces a point that division into `coarse` does not have;
    /// first the triangle of the piece, then its halves.
    fn row_wedges(&mut self, c: &[P; 4], a: &Col, b: &Col, coarse: u64, fine: u64) {
        if fine <= coarse {
            return;
        }
        let Some(_nest) = self.enter() else {
            return;
        };
        // The wedges of a piece lie in the frame of its poles.
        if !self.touches(c.iter().copied(), PX) {
            return;
        }
        let (l, r) = split(c);
        let m = self.colors.mid(a, b);
        if coarse <= 1 {
            self.wedge_triangle(c[0], l[3], c[3], a, &m, b, Flags::default());
        }
        let coarse = (coarse / 2).max(1);
        self.row_wedges(&l, a, &m, coarse, fine / 2);
        self.row_wedges(&r, &m, b, coarse, fine / 2);
    }

    /// Division of a band by u into `n` parts by bisection of the pole rows v = 0 and v = 3 (§6.5
    /// item 4), in order of increasing u; a part whose pole frame does not touch `R` is skipped; a
    /// part — a quadrilateral from the corner poles (§6.6).
    fn stripe_part(&mut self, r0: &[P; 4], r3: &[P; 4], c: [[Col; 2]; 2], n: u64) {
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.touches(r0.iter().chain(r3).copied(), 0) {
            return;
        }
        if n <= 1 {
            // A top-level piece is the only visitor of its lists (§20.4 item 1); they are directed
            // in circular order Q00 → Q01 → Q11 → Q10 → Q00.
            let q = [[r0[0], r0[3]], [r3[0], r3[3]]];
            let sides = Sides {
                v0: self.list(q[0][0], q[0][1]),
                u1: self.list(q[0][1], q[1][1]),
                v1: self.list(q[1][1], q[1][0]).rev(),
                u0: self.list(q[1][0], q[0][0]).rev(),
            };
            let stripe = Flags::default();
            self.quadrangle(q, c.clone(), sides, stripe);
            // The side lists of a piece — in circular order Q00 → Q01 → Q11 → Q10 → Q00; the wedges
            // — with the band flags (§20.4 item 3).
            let [[c00, c01], [c10, c11]] = &c;
            self.close(sides.v0, c00, c01, stripe);
            self.close(sides.u1, c01, c11, stripe);
            self.close(sides.v1.rev(), c11, c10, stripe);
            // §20.4 item 4: gs closes this side with the colours (C10, C01). An uncut
            // operation: its `pixels` growth is the uncut draw's.
            let drawing = self.canvas.uncut();
            let before = self.canvas.pixels;
            self.close(sides.u0.rev(), c10, c00, stripe);
            self.list_colors_by_standard(before, c01, c00);
            self.canvas.recut(drawing);
            return;
        }
        let (l0, h0) = split(r0);
        let (l3, h3) = split(r3);
        let [[a0, b0], [a3, b3]] = c;
        let m0 = self.colors.mid(&a0, &b0);
        let m3 = self.colors.mid(&a3, &b3);
        self.stripe_part(&l0, &l3, [[a0, m0.clone()], [a3, m3.clone()]], n / 2);
        self.stripe_part(&h0, &h3, [[m0, b0], [m3, b3]], n / 2);
    }

    // ---- §19.4 item 2: division point lists and wedges ----

    /// A new empty list of the side `a → b`.
    fn list(&mut self, a: P, b: P) -> Side {
        let node = Node { a, b, mid: None };
        let index = match self.lists.free.pop() {
            Some(i) => {
                if let Some(slot) = self.lists.nodes.get_mut(i) {
                    *slot = node;
                }
                i
            }
            None => {
                self.lists.nodes.push(node);
                self.lists.nodes.len() - 1
            }
        };
        Side {
            node: index,
            rev: false,
            second: false,
        }
    }

    /// The midpoint `m` of the side `s` — into its list (the neighbour counter +1); the halves of
    /// the side in the direction of the piece: from the start to `m` and from `m` to the end.
    fn halve(&mut self, s: Side, m: P) -> (Side, Side) {
        let Some(node) = self.lists.nodes.get(s.node).copied() else {
            return (s, s);
        };
        let (lo, hi) = match node.mid {
            Some((pm, count, lo, hi)) => {
                if let Some(n) = self.lists.nodes.get_mut(s.node) {
                    n.mid = Some((pm, count.saturating_add(1).min(2), lo, hi));
                }
                (lo, hi)
            }
            None => {
                let lo = self.list(node.a, m).node;
                let hi = self.list(m, node.b).node;
                if let Some(n) = self.lists.nodes.get_mut(s.node) {
                    n.mid = Some((m, 1, lo, hi));
                }
                (lo, hi)
            }
        };
        let side = |node| Side { node, ..s };
        if s.rev {
            (side(hi), side(lo))
        } else {
            (side(lo), side(hi))
        }
    }

    /// Closing the list `s` by the one that started it (§19.4 item 2): the wedges of the node
    /// ([`Self::close_node`]) with the colours of the start and end of the side in the direction of
    /// the piece `ca`, `cb` and the flags `fl` of the piece that closes the list (§20.4 item 3);
    /// the node is freed.
    fn close(&mut self, s: Side, ca: &Col, cb: &Col, fl: Flags) {
        self.close_side(s, ca, cb, fl);
        self.lists.free.push(s.node);
    }

    /// Closing the side `s` of a piece without freeing its node: it is held by the parent list.
    /// This is how the second visitor closes a side (§20.4 item 2).
    fn close_side(&mut self, s: Side, ca: &Col, cb: &Col, fl: Flags) {
        let (a, b) = if s.rev { (cb, ca) } else { (ca, cb) };
        self.close_node(s.node, a, b, fl);
    }

    /// The wedges of a list node in its direction (§19.4 item 2, §20.4 item 2), `ca`, `cb` — the
    /// colours of its start and end: a half at the start, then at the end, then, if only one
    /// neighbour divided at the middle, — a wedge (start, middle, end). The interior points are
    /// dropped: a segment closed earlier by the second visitor draws nothing more.
    fn close_node(&mut self, node: usize, ca: &Col, cb: &Col, fl: Flags) {
        let Some(_nest) = self.enter() else {
            return;
        };
        let Some(n) = self.lists.nodes.get(node).copied() else {
            return;
        };
        let Some((m, count, lo, hi)) = n.mid else {
            return;
        };
        if self.stopped() {
            return;
        }
        let cm = self.colors.mid(ca, cb);
        self.close_node(lo, ca, &cm, fl);
        self.close_node(hi, &cm, cb, fl);
        if count == 1 {
            self.wedge_triangle(n.a, m, n.b, ca, &cm, cb, fl);
        }
        if let Some(x) = self.lists.nodes.get_mut(node) {
            x.mid = None;
        }
        self.lists.free.push(lo);
        self.lists.free.push(hi);
    }

    /// The wedges of a list closed with the colours by the standard drew something, and in gs the
    /// colour there is `gs` instead of `own` (§20.4 item 4; we do not repeat) —
    /// `pdf.by_standard`.
    fn list_colors_by_standard(&mut self, before: u64, gs: &Col, own: &Col) {
        if self.canvas.pixels > before && gs.c != own.c && self.by_standard.is_none() {
            self.by_standard = Some(STANDARD_LIST_COLORS);
        }
    }

    // ---- §6.6 ----

    /// A quadrilateral `Q[v][u]` with the colours `C[v][u]`.
    fn quadrangle(&mut self, q: [[P; 2]; 2], c: [[Col; 2]; 2], sides: Sides, fl: Flags) {
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.piece() {
            return;
        }
        if !self.touches(q.iter().flatten().copied(), 0) {
            return;
        }
        let d = |a: P, b: P| (a.x - b.x).abs().max((a.y - b.y).abs());
        let s = |a: P, b: P| (a.x - b.x).abs() + (a.y - b.y).abs();
        let span_u = d(q[0][0], q[0][1]).max(d(q[1][0], q[1][1]));
        let span_v = d(q[0][0], q[1][0]).max(d(q[0][1], q[1][1]));
        let big_u = span_u > PX;
        let big_v = span_v > PX;
        if !big_u && !big_v {
            self.leaf(&q, &c, sides, fl);
            return;
        }
        // §18.3, rows 3–7 of the table: the division flags; the priority of the rows decides, not
        // the order of the checks.
        let mut div_u = false;
        let mut div_v = false;
        let mut monotonic = fl.mono;
        if !monotonic {
            // One query along the diagonal C00 → C11 (§6.8).
            let mask = self.colors.monotonic(&c[0][0], &c[1][1]);
            div_u = mask & 1 != 0 && big_u;
            div_v = mask & 2 != 0 && big_v;
            if !div_u && !div_v {
                monotonic = true;
            }
        }
        let sum_u = s(q[0][0], q[0][1]) + s(q[1][0], q[1][1]);
        let sum_v = s(q[0][0], q[1][0]) + s(q[0][1], q[1][1]);
        let mut linear = fl.lin;
        if monotonic && !linear {
            if sum_u > sum_v {
                div_u = !(self.colors.linear(&c[0][0], &c[0][1])
                    && self.colors.linear(&c[1][0], &c[1][1]));
            }
            if big_v {
                div_v = !(self.colors.linear(&c[0][0], &c[1][0])
                    && self.colors.linear(&c[0][1], &c[1][1]));
            }
            if big_u
                && big_v
                && !(self.colors.linear(&c[0][0], &c[1][1])
                    && self.colors.linear(&c[0][1], &c[1][0]))
            {
                // Non-linear diagonals override both flags.
                div_u = sum_u > sum_v;
                div_v = !div_u;
            }
            if !div_u && !div_v {
                linear = true;
            }
        }
        // The flags of a piece after the decisions of §6.6 items 2–3 — to its parts and its wedges.
        let fl = Flags {
            mono: monotonic,
            lin: linear,
        };
        if !linear {
            // §18.3: rows 3 and 6 (by v) are above rows 4 and 7 (by u) — with both flags, by v.
            if div_v {
                self.halve_v(q, c, sides, fl);
            } else if div_u {
                self.halve_u(q, c, sides, fl);
            } else {
                self.leaf(&q, &c, sides, fl);
            }
            return;
        }
        let limit = self.colors.s / 8.0;
        let du = self
            .colors
            .span(&c[0][0], &c[0][1])
            .max(self.colors.span(&c[1][0], &c[1][1]));
        let dv = self
            .colors
            .span(&c[0][0], &c[1][0])
            .max(self.colors.span(&c[0][1], &c[1][1]));
        if du <= limit && dv <= limit {
            self.leaf(&q, &c, sides, fl);
            return;
        }
        if du <= limit || dv <= limit {
            // The diagonal Q11 → Q00 is a shared list of two triangles; the second triangle is its
            // second visitor (§21.10 item 4).
            let d = self.list(q[1][1], q[0][0]);
            self.triangle(
                [q[0][0], q[0][1], q[1][1]],
                [&c[0][0], &c[0][1], &c[1][1]],
                [sides.v0, sides.u1, d],
                fl,
            );
            self.triangle(
                [q[1][1], q[1][0], q[0][0]],
                [&c[1][1], &c[1][0], &c[0][0]],
                [sides.v1.rev(), sides.u0.rev(), d.rev().second()],
                fl,
            );
            self.close(d.rev(), &c[0][0], &c[1][1], fl);
            return;
        }
        let twist = c[0][1]
            .c
            .iter()
            .zip(&c[0][0].c)
            .zip(c[1][1].c.iter().zip(&c[1][0].c))
            .zip(&self.colors.domain)
            .map(|(((a01, a00), (a11, a10)), d)| f64::from(((a01 - a00) - (a11 - a10)).abs()) / d)
            .fold(0.0, f64::max);
        if twist <= self.colors.s {
            self.four(&q, &c, sides, fl);
            return;
        }
        let by_u = if du != dv {
            du > dv
        } else if span_u != span_v {
            span_u > span_v
        } else {
            big_u
        };
        if by_u && big_u {
            self.halve_u(q, c, sides, fl);
        } else if big_v {
            self.halve_v(q, c, sides, fl);
        } else if big_u {
            self.halve_u(q, c, sides, fl);
        } else {
            self.leaf(&q, &c, sides, fl);
        }
    }

    /// The midpoint `(a + b)/2` with truncation (§6.6 item 5).
    fn half(a: P, b: P) -> P {
        P::new((a.x + b.x) / 2, (a.y + b.y) / 2)
    }

    /// Division by u (§6.6 item 5): the midpoints of the sides v = 0 and v = 1 — into their lists,
    /// the cut line — a new list (directed from v = 0, the first visitor — the left half). After
    /// both halves — the sides v = 0, then v = 1, where the piece is the second visitor, then the
    /// cut (§20.4 item 2).
    fn halve_u(&mut self, q: [[P; 2]; 2], c: [[Col; 2]; 2], sides: Sides, fl: Flags) {
        let saved = self.mark_inside(q.iter().flatten().copied());
        let q0 = Self::half(q[0][0], q[0][1]);
        let q1 = Self::half(q[1][0], q[1][1]);
        let c0 = self.colors.mid(&c[0][0], &c[0][1]);
        let c1 = self.colors.mid(&c[1][0], &c[1][1]);
        let (v0a, v0b) = self.halve(sides.v0, q0);
        let (v1a, v1b) = self.halve(sides.v1, q1);
        let cut = self.list(q0, q1);
        let [[q00, q01], [q10, q11]] = q;
        let corners = c.clone();
        let [[c00, c01], [c10, c11]] = c;
        let left = Sides {
            v0: v0a,
            u1: cut,
            v1: v1a,
            u0: sides.u0,
        };
        let right = Sides {
            v0: v0b,
            u1: sides.u1,
            v1: v1b,
            u0: cut.second(),
        };
        self.quadrangle(
            [[q00, q0], [q10, q1]],
            [[c00, c0.clone()], [c10, c1.clone()]],
            left,
            fl,
        );
        self.quadrangle(
            [[q0, q01], [q1, q11]],
            [[c0.clone(), c01], [c1.clone(), c11]],
            right,
            fl,
        );
        let [[c00, c01], [c10, c11]] = &corners;
        if sides.v0.second {
            self.close_side(sides.v0, c00, c01, fl);
        }
        if sides.v1.second {
            self.close_side(sides.v1, c10, c11, fl);
        }
        self.close(cut, &c0, &c1, fl);
        self.inside = saved;
    }

    /// Division by v (§6.6 item 5): the midpoints of the sides u = 0 and u = 1 — into their lists,
    /// the cut line — a new list (directed from u = 1, the first visitor — the lower half). After
    /// both halves — the sides u = 1, then u = 0, where the piece is the second visitor, then the
    /// cut (§20.4 item 2); the cut colours — by its direction (the standard; gs permutes them,
    /// §20.4 item 4).
    fn halve_v(&mut self, q: [[P; 2]; 2], c: [[Col; 2]; 2], sides: Sides, fl: Flags) {
        let saved = self.mark_inside(q.iter().flatten().copied());
        let q0 = Self::half(q[0][0], q[1][0]);
        let q1 = Self::half(q[0][1], q[1][1]);
        let c0 = self.colors.mid(&c[0][0], &c[1][0]);
        let c1 = self.colors.mid(&c[0][1], &c[1][1]);
        let (u0a, u0b) = self.halve(sides.u0, q0);
        let (u1a, u1b) = self.halve(sides.u1, q1);
        let cut = self.list(q1, q0).rev();
        let [[q00, q01], [q10, q11]] = q;
        let corners = c.clone();
        let [[c00, c01], [c10, c11]] = c;
        let low = Sides {
            v0: sides.v0,
            u1: u1a,
            v1: cut,
            u0: u0a,
        };
        let high = Sides {
            v0: cut.second(),
            u1: u1b,
            v1: sides.v1,
            u0: u0b,
        };
        self.quadrangle(
            [[q00, q01], [q0, q1]],
            [[c00, c01], [c0.clone(), c1.clone()]],
            low,
            fl,
        );
        self.quadrangle(
            [[q0, q1], [q10, q11]],
            [[c0.clone(), c1.clone()], [c10, c11]],
            high,
            fl,
        );
        let [[c00, c01], [c10, c11]] = &corners;
        if sides.u1.second {
            self.close_side(sides.u1, c01, c11, fl);
        }
        if sides.u0.second {
            self.close_side(sides.u0, c00, c10, fl);
        }
        // §20.4 item 4: gs closes the cut by v with the colours permuted by its direction. An uncut
        // operation: its `pixels` growth is the uncut draw's.
        let drawing = self.canvas.uncut();
        let before = self.canvas.pixels;
        self.close(cut, &c0, &c1, fl);
        self.list_colors_by_standard(before, &c0, &c1);
        self.canvas.recut(drawing);
        self.inside = saved;
    }

    /// Four triangles around the centre (§6.6 item 4).
    fn four(&mut self, q: &[[P; 2]; 2], c: &[[Col; 2]; 2], sides: Sides, fl: Flags) {
        let mu0 = Self::half(q[0][0], q[0][1]);
        let mu1 = Self::half(q[1][0], q[1][1]);
        let center = Self::half(mu0, mu1);
        let a = self.colors.mid(&c[0][0], &c[0][1]);
        let b = self.colors.mid(&c[1][0], &c[1][1]);
        let cc = self.colors.mid(&a, &b);
        // The spokes to the centre are shared lists of adjacent triangles (§19.4 item 2). The
        // second visitor of a spoke (§21.11 item 2): Q01 → c and c → Q00 — after the first
        // triangle, Q11 → c — after the second, Q10 → c — after the third; a divided second one
        // closes it itself, the remainder is closed at the end (item 3).
        let s00 = self.list(q[0][0], center);
        let s01 = self.list(q[0][1], center);
        let s11 = self.list(q[1][1], center);
        let s10 = self.list(q[1][0], center);
        self.triangle(
            [q[0][0], q[0][1], center],
            [&c[0][0], &c[0][1], &cc],
            [sides.v0, s01, s00.rev()],
            fl,
        );
        self.triangle(
            [q[0][1], q[1][1], center],
            [&c[0][1], &c[1][1], &cc],
            [sides.u1, s11, s01.rev().second()],
            fl,
        );
        self.triangle(
            [q[1][1], q[1][0], center],
            [&c[1][1], &c[1][0], &cc],
            [sides.v1.rev(), s10, s11.rev().second()],
            fl,
        );
        self.triangle(
            [q[1][0], q[0][0], center],
            [&c[1][0], &c[0][0], &cc],
            [sides.u0.rev(), s00.second(), s10.rev().second()],
            fl,
        );
        self.close(s01.rev(), &cc, &c[0][1], fl);
        self.close(s11.rev(), &cc, &c[1][1], fl);
        self.close(s10.rev(), &cc, &c[1][0], fl);
        self.close(s00, &c[0][0], &cc, fl);
    }

    /// A quadrilateral leaf — the 'solid' outcome of §6.6 items 1, 4–6 (§18.3, rows 2 and 8). For a
    /// mesh patch that may overlap itself (§12.2) — four triangles around the centre with the
    /// corner colours (§21.12 item 3, §21.11): each — §6.6 item 7, with the sides of the piece and
    /// its flags `fl`. Otherwise — a solid quadrilateral ([`Self::solid_quad`]).
    fn leaf(&mut self, q: &[[P; 2]; 2], c: &[[Col; 2]; 2], sides: Sides, fl: Flags) {
        if self.overlap {
            self.four(q, c, sides, fl);
        } else {
            self.solid_quad(q, c);
        }
    }

    /// A solid quadrilateral (§6.6 item 6): the colour — the midpoint of the midpoints.
    fn solid_quad(&mut self, q: &[[P; 2]; 2], c: &[[Col; 2]; 2]) {
        let a = self.colors.mid(&c[0][0], &c[0][1]);
        let b = self.colors.mid(&c[1][0], &c[1][1]);
        let m = self.colors.mid(&a, &b);
        let cv = self.colors.solid(&m);
        if self.stopped() {
            return;
        }
        // §20.2: a leaf does not check itself — it only inherits the flag 'inside'.
        let clip = (!self.inside).then_some(self.r);
        fill::solid_quadrangle(
            &mut self.canvas,
            [q[0][0], q[0][1], q[1][1], q[1][0]],
            &cv,
            clip,
        );
    }

    /// A triangle (§6.6 item 7) at the vertices of the piece: the largest side `sd` — by them; `fl`
    /// — the flags of the piece it lies in (the triangle does not set them).
    fn triangle(&mut self, p: [P; 3], c: [&Col; 3], e: [Side; 3], fl: Flags) {
        let side = |a: P, b: P| (a.x - b.x).abs().max((a.y - b.y).abs());
        let sd = side(p[0], p[1]).max(side(p[1], p[2])).max(side(p[2], p[0]));
        self.triangle_sd(p, c, e, sd, fl);
    }

    /// A triangle (§6.6 item 7); `sd` — the largest side, for the quarters — half of the parent's
    /// by integer division, not by their own vertices (§19.2 item 5). The sides `e`: p0 → p1, p1 →
    /// p2, p2 → p0; division by 4 keeps their lists and three lists of cut lines (§19.4 item 2).
    fn triangle_sd(&mut self, p: [P; 3], c: [&Col; 3], e: [Side; 3], sd: i64, fl: Flags) {
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.piece() {
            return;
        }
        if !self.touches(p, 0) {
            return;
        }
        if self.colors.linear3(c[0], c[1], c[2]) {
            let [c0, c1, c2] = c;
            let d = [
                self.colors.device(c0),
                self.colors.device(c1),
                self.colors.device(c2),
            ];
            if self.stopped() {
                return;
            }
            let [d0, d1, d2] = &d;
            fill::triangle(&mut self.canvas, p, [d0, d1, d2]);
            return;
        }
        if sd < PX {
            // §6.6 item 7 [2026-11-29]: midpoint(p1, midpoint(p2, p0)).
            let m20 = self.colors.mid(c[2], c[0]);
            let m = self.colors.mid(&m20, c[1]);
            let cv = self.colors.solid(&m);
            if !self.stopped() {
                fill::solid_polygon(&mut self.canvas, &p, &cv);
            }
            return;
        }
        let p01 = Self::half(p[0], p[1]);
        let p12 = Self::half(p[1], p[2]);
        let p20 = Self::half(p[2], p[0]);
        let c01 = self.colors.mid(c[0], c[1]);
        let c12 = self.colors.mid(c[1], c[2]);
        let c20 = self.colors.mid(c[2], c[0]);
        // The vertex order of the parts — §6.6 item 7 [2026-11-29]: the solid colour depends on it.
        let sd = sd / 2;
        let (e0a, e0b) = self.halve(e[0], p01);
        let (e1a, e1b) = self.halve(e[1], p12);
        let (e2a, e2b) = self.halve(e[2], p20);
        let cut_a = self.list(p01, p20);
        let cut_b = self.list(p12, p01);
        let cut_c = self.list(p20, p12);
        self.triangle_sd(
            [p[0], p01, p20],
            [c[0], &c01, &c20],
            [e0a, cut_a, e2b],
            sd,
            fl,
        );
        self.triangle_sd(
            [p[1], p12, p01],
            [c[1], &c12, &c01],
            [e1a, cut_b, e0b],
            sd,
            fl,
        );
        self.triangle_sd(
            [p[2], p20, p12],
            [c[2], &c20, &c12],
            [e2a, cut_c, e1b],
            sd,
            fl,
        );
        // The centre is the second visitor of the cuts (§21.10 item 1).
        self.triangle_sd(
            [p01, p12, p20],
            [&c01, &c12, &c20],
            [
                cut_b.rev().second(),
                cut_c.rev().second(),
                cut_a.rev().second(),
            ],
            sd,
            fl,
        );
        // §21.10 item 1.3 (§20.4 item 2): a divided triangle after its parts closes the sides p0 →
        // p1, p1 → p2, p2 → p0 on which it is the second visitor.
        let [e0, e1, e2] = e;
        let [c0, c1, c2] = c;
        for (side, ca, cb) in [(e0, c0, c1), (e1, c1, c2), (e2, c2, c0)] {
            if side.second {
                self.close_side(side, ca, cb, fl);
            }
        }
        // The cut lines — from the side of the central triangle (the second neighbour).
        self.close(cut_a.rev(), &c20, &c01, fl);
        self.close(cut_b.rev(), &c01, &c12, fl);
        self.close(cut_c.rev(), &c12, &c20, fl);
    }

    // ---- §11.3: a mesh 4, 5 triangle ----

    /// A mesh triangle (§11.3): the edge bands (a, b), (b, c), (c, a), then the triangle itself —
    /// with a side longer than 2²¹ `fixed` by Manhattan it is divided by 4, otherwise §6.6 item 7.
    /// The top triangle starts three lists of its own and closes them itself (§20.4 item 1).
    pub(crate) fn grid_triangle(&mut self, p: [P; 3], c: [&Col; 3]) {
        if self.stopped() {
            return;
        }
        // The bands and the triangle entirely outside `R` — nothing.
        if !self.touches(p, PX) {
            return;
        }
        self.band(p[0], p[1], c[0], c[1]);
        self.band(p[1], p[2], c[1], c[2]);
        self.band(p[2], p[0], c[2], c[0]);
        let fl = Flags::default();
        let e = [
            self.list(p[0], p[1]),
            self.list(p[1], p[2]),
            self.list(p[2], p[0]),
        ];
        self.big_triangle(p, c, e, fl);
        for (side, ca, cb) in [(e[0], c[0], c[1]), (e[1], c[1], c[2]), (e[2], c[2], c[0])] {
            self.close(side, ca, cb, fl);
        }
    }

    /// A mesh triangle with a side longer than [`BIG_SIDE`] by Manhattan — into 4 by the midpoints
    /// of the sides with wedges (§11.3 item 2; the order of the parts and lists — as §6.6 item 7,
    /// division by 4 is not checked by measurement, §16 item 5), otherwise §6.6 item 7.
    fn big_triangle(&mut self, p: [P; 3], c: [&Col; 3], e: [Side; 3], fl: Flags) {
        let manhattan = |a: P, b: P| (a.x - b.x).abs() + (a.y - b.y).abs();
        let big = manhattan(p[0], p[1]) > BIG_SIDE
            || manhattan(p[1], p[2]) > BIG_SIDE
            || manhattan(p[2], p[0]) > BIG_SIDE;
        if !big {
            self.triangle(p, c, e, fl);
            return;
        }
        let Some(_nest) = self.enter() else {
            return;
        };
        if !self.piece() || !self.touches(p, PX) {
            return;
        }
        let p01 = Self::half(p[0], p[1]);
        let p12 = Self::half(p[1], p[2]);
        let p20 = Self::half(p[2], p[0]);
        let c01 = self.colors.mid(c[0], c[1]);
        let c12 = self.colors.mid(c[1], c[2]);
        let c20 = self.colors.mid(c[2], c[0]);
        let (e0a, e0b) = self.halve(e[0], p01);
        let (e1a, e1b) = self.halve(e[1], p12);
        let (e2a, e2b) = self.halve(e[2], p20);
        let cut_a = self.list(p01, p20);
        let cut_b = self.list(p12, p01);
        let cut_c = self.list(p20, p12);
        self.big_triangle([p[0], p01, p20], [c[0], &c01, &c20], [e0a, cut_a, e2b], fl);
        self.big_triangle([p[1], p12, p01], [c[1], &c12, &c01], [e1a, cut_b, e0b], fl);
        self.big_triangle([p[2], p20, p12], [c[2], &c20, &c12], [e2a, cut_c, e1b], fl);
        self.big_triangle(
            [p01, p12, p20],
            [&c01, &c12, &c20],
            [
                cut_b.rev().second(),
                cut_c.rev().second(),
                cut_a.rev().second(),
            ],
            fl,
        );
        let [e0, e1, e2] = e;
        let [c0, c1, c2] = c;
        for (side, ca, cb) in [(e0, c0, c1), (e1, c1, c2), (e2, c2, c0)] {
            if side.second {
                self.close_side(side, ca, cb, fl);
            }
        }
        self.close(cut_a.rev(), &c20, &c01, fl);
        self.close(cut_b.rev(), &c01, &c12, fl);
        self.close(cut_c.rev(), &c12, &c20, fl);
    }

    // ---- §4.2, §6.7 ----

    /// The edge band p0–p1 (§4.2, the edge band).
    pub(crate) fn band(&mut self, p0: P, p1: P, c0: &Col, c1: &Col) {
        if !self.piece() {
            return;
        }
        let swap = (p1.x - p0.x).abs() > (p1.y - p0.y).abs();
        let own = |p: P| if swap { P::new(p.y, p.x) } else { p };
        let (a, b) = (own(p0), own(p1));
        let (q0, q1, ca, cb) = if a.y < b.y {
            (a, b, c0, c1)
        } else {
            (b, a, c1, c0)
        };
        let (left, right) = band_edges(q0, q1, swap);
        let (ca, cb) = (ca.clone(), cb.clone());
        // The flags of a patch band (§20.3 item 2).
        self.band_piece(
            swap,
            left,
            right,
            q0.y - 128,
            q1.y + 128,
            &ca,
            &cb,
            Flags::default(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn band_piece(
        &mut self,
        swap: bool,
        left: Edge,
        right: Edge,
        ya: i64,
        yb: i64,
        ca: &Col,
        cb: &Col,
        fl: Flags,
    ) {
        let Some(_nest) = self.enter() else {
            return;
        };
        // §20.3 item 2: a piece below a pixel — the solid colour of the middle; without the flag
        // 'monotonic' — a monotonicity query on the segment of the end colours (§6.8), monotonic —
        // the flag; monotonic without the flag 'linear' — a linearity check (§6.3, §6.9), linear —
        // the flag; with the flag 'linear' — a linear fill (§5); otherwise division in half by its
        // own y, the flags — to the parts.
        if yb - ya < PX {
            let m = self.colors.mid(ca, cb);
            let cv = self.colors.solid(&m);
            if !self.stopped() {
                fill::solid_trapezoid(&mut self.canvas, swap, left, right, ya, yb, &cv);
            }
            return;
        }
        let mut fl = fl;
        if !fl.mono && self.colors.monotonic(ca, cb) == 0 {
            fl.mono = true;
        }
        if fl.mono && !fl.lin && self.colors.linear(ca, cb) {
            fl.lin = true;
        }
        if fl.lin {
            let (da, db) = (self.colors.device(ca), self.colors.device(cb));
            if !self.stopped() {
                fill::wedge(
                    &mut self.canvas,
                    swap,
                    left,
                    right,
                    ya,
                    yb,
                    (ya, yb),
                    &da,
                    &db,
                );
            }
            return;
        }
        // §21.2 R1: the middle of a narrow trapezoid — (ya + yb)/2 by division with truncation
        // toward zero, not the middle of the curve of §6.5 (that one is 1 larger at an odd sum).
        let ym = (ya + yb) / 2;
        let m = self.colors.mid(ca, cb);
        self.band_piece(swap, left, right, ya, ym, ca, &m, fl);
        self.band_piece(swap, left, right, ym, yb, &m, cb, fl);
    }

    /// A wedge (§6.7): the triangle (a, m, b) with a colour linear along the side a–b; of zero area
    /// — not drawn; `fl` — the flags of the piece that draws it (§20.4 item 3).
    #[allow(clippy::too_many_arguments)]
    fn wedge_triangle(&mut self, a: P, m: P, b: P, ca: &Col, cm: &Col, cb: &Col, fl: Flags) {
        let cross = i128::from(m.x - a.x) * i128::from(b.y - a.y)
            - i128::from(m.y - a.y) * i128::from(b.x - a.x);
        if cross == 0 || !self.piece() {
            return;
        }
        // Two narrow trapezoids: a–m and m–b against the chord a–b, the colour along the side.
        let swap = (b.x - a.x).abs() > (b.y - a.y).abs();
        let own = |p: P| if swap { P::new(p.y, p.x) } else { p };
        let (a2, m2, b2) = (own(a), own(m), own(b));
        let ((a2, ca), (b2, cb)) = if a2.y <= b2.y {
            ((a2, ca), (b2, cb))
        } else {
            ((b2, cb), (a2, ca))
        };
        let chord = Edge { a: a2, b: b2 };
        // m to the left of the chord (a2 below b2): the exact sign of the cross product, without
        // division with truncation.
        let m_left = i128::from(m2.x - a2.x) * i128::from(b2.y - a2.y)
            < i128::from(m2.y - a2.y) * i128::from(b2.x - a2.x);
        let (ca, cm, cb) = (ca.clone(), cm.clone(), cb.clone());
        for (lo, hi, clo, chi) in [(a2, m2, &ca, &cm), (m2, b2, &cm, &cb)] {
            // §21.3 item 4: m below a (or above b) in its own axes — a degenerate trapezoid [hi.y,
            // lo.y) between the same side and the chord, the colour by y from `chi` to `clo`.
            let (lo, hi, clo, chi) = if lo.y > hi.y {
                (hi, lo, chi, clo)
            } else {
                (lo, hi, clo, chi)
            };
            if lo.y == hi.y {
                continue;
            }
            let side = Edge { a: lo, b: hi };
            let (l, mut r) = if m_left { (side, chord) } else { (chord, side) };
            // §21.2 R2: in swapped axes the right edge is +1 fixed at both ends, as for the edge
            // band (§4.2).
            if swap {
                r.a.x += 1;
                r.b.x += 1;
            }
            // 'Wedge mode' (§5, §6.7, §20.3 item 2) — by the same path as the edge band (§4.2),
            // with the flags of the piece that draws the wedge.
            self.band_piece(swap, l, r, lo.y, hi.y, clo, chi, fl);
        }
    }
}

fn cross(o: P, a: P, b: P) -> i128 {
    i128::from(a.x - o.x) * i128::from(b.y - o.y) - i128::from(a.y - o.y) * i128::from(b.x - o.x)
}

/// A patch is 'bent' (§19.2 item 3): the reference sign — the first non-zero of the sixteen
/// orientations of the triples of the poles `P[v][u]` in the gs order; 'bent' if there is an
/// orientation with the opposite sign.
fn bent(patch: &Patch) -> bool {
    let p = &patch.p;
    let o = |a: (usize, usize), b: (usize, usize), c: (usize, usize)| -> i128 {
        let at = |(v, u): (usize, usize)| {
            p.get(v)
                .and_then(|row| row.get(u))
                .copied()
                .unwrap_or_default()
        };
        cross(at(a), at(b), at(c)).signum()
    };
    let list = [
        o((0, 0), (0, 1), (1, 0)),
        o((0, 1), (0, 2), (1, 1)),
        o((0, 2), (0, 3), (1, 2)),
        -o((0, 3), (0, 2), (1, 3)),
        o((1, 1), (1, 2), (2, 1)),
        o((1, 1), (1, 2), (2, 1)),
        o((1, 2), (1, 3), (2, 2)),
        -o((1, 3), (1, 2), (2, 3)),
        o((2, 1), (2, 2), (3, 1)),
        o((2, 1), (2, 2), (3, 1)),
        o((2, 2), (2, 3), (3, 2)),
        -o((2, 3), (2, 2), (3, 3)),
        -o((3, 1), (3, 2), (2, 1)),
        -o((3, 1), (3, 2), (2, 1)),
        -o((3, 2), (3, 3), (2, 2)),
        o((3, 3), (3, 2), (2, 3)),
    ];
    let Some(&s) = list.iter().find(|&&x| x != 0) else {
        return false;
    };
    list.iter().any(|&b| s * b < 0)
}

/// A patch is 'narrow' (§19.2 item 4): **all** four pole columns fit into 1 pixel both in x and in
/// y.
fn narrow(patch: &Patch) -> bool {
    (0..4).all(|u| {
        let c = column(&patch.p, u);
        let xs = c.iter().map(|q| q.x);
        let ys = c.iter().map(|q| q.y);
        let wx = xs.clone().max().unwrap_or(0) - xs.min().unwrap_or(0);
        let wy = ys.clone().max().unwrap_or(0) - ys.min().unwrap_or(0);
        wx <= PX && wy <= PX
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Coons (§6.1) for a parallelogram with edges at the thirds gives poles at the thirds.
    #[test]
    fn coons_of_parallelogram() {
        let mut p = [[P::default(); 4]; 4];
        let v = [
            P::new(0, 0),
            P::new(900, 0),
            P::new(900, 900),
            P::new(0, 900),
        ];
        p[0][0] = v[0];
        p[3][0] = v[1];
        p[3][3] = v[2];
        p[0][3] = v[3];
        (p[1][0], p[2][0]) = thirds(v[0], v[1]);
        (p[3][1], p[3][2]) = thirds(v[1], v[2]);
        (p[2][3], p[1][3]) = thirds(v[2], v[3]);
        (p[0][2], p[0][1]) = thirds(v[3], v[0]);
        coons(&mut p);
        assert_eq!(p[1][1], P::new(300, 300));
        assert_eq!(p[2][2], P::new(600, 600));
        assert_eq!(p[1][2], P::new(300, 600));
    }

    /// §6.4: a straight edge — by length; 512 pixels — 1 sample, more — 2.
    #[test]
    fn length_samples() {
        let line = |len: i64| {
            let (a, b) = (P::new(0, 0), P::new(len * PX, 0));
            let (p1, p2) = thirds(a, b);
            [a, p1, p2, b]
        };
        assert_eq!(samples(&line(100), 256, PX), 1);
        assert_eq!(samples(&line(511), 256, PX), 1);
        assert_eq!(samples(&line(512), 256, PX), 2);
        assert_eq!(samples(&line(1024), 256, PX), 4);
    }

    //
    //
    #[test]
    fn band_columns() {
        let columns = |x: f64| {
            let fx = (x * 256.0) as i64;
            let (l, r) = band_edges(P::new(fx, 0), P::new(fx, 2560), false);
            let yc = 128 + 256;
            (
                fill::first_pixel(l.below(yc)),
                fill::first_pixel(r.below(yc)) - 1,
            )
        };
        for x in [50.0f64, 50.3, 49.9, 50.5, 150.0, 150.6, 150.1] {
            // The column k with the centre k + 0.5 ∈ [x − 0.5; x + 0.5) is the only one: k = ⌈x⌉ −
            // 1.
            let k = x.ceil() as i64 - 1;
            assert_eq!(columns(x), (k, k), "edge {x}");
        }
    }

    /// The pole grid of a parallelogram: `P[v][u] = (u·w, v·h)`.
    fn grid(w: i64, h: i64) -> Patch {
        let col = Col {
            t: 0.0,
            s: 0.0,
            c: Vec::new().into(),
        };
        let mut p = [[P::default(); 4]; 4];
        for (v, row) in p.iter_mut().enumerate() {
            for (u, q) in row.iter_mut().enumerate() {
                *q = P::new(u as i64 * w, v as i64 * h);
            }
        }
        Patch {
            p,
            c: [[col.clone(), col.clone()], [col.clone(), col]],
        }
    }

    /// §19.2 item 3: 'bent' — by the sixteen gs triples. The pole `P[2][0]` is not in these
    /// triples: moving it past its neighbours does not make the patch 'bent', and moving `P[1][1]`
    /// does (for the triangles of mesh cells both moves would give 'bent').
    #[test]
    fn bent_by_gs_triples() {
        let flat = grid(1000, 1000);
        assert!(!bent(&flat));
        let mut moved = flat.clone();
        // The cell (1, 0) changes sign, the gs triples do not have it.
        moved.p[2][0] = P::new(0, 500);
        assert!(!bent(&moved));
        let mut folded = flat.clone();
        // `o(P11, P12, P21)` changes sign, `o(P01, P02, P11)` does not.
        folded.p[1][1] = P::new(3000, 1000);
        assert!(bent(&folded));
    }

    /// §19.2 item 4: 'narrow' only if all four columns are no wider than a pixel in x and y.
    #[test]
    fn narrow_needs_all_columns() {
        assert!(narrow(&grid(60, 60)));
        let mut one_wide = grid(60, 60);
        for row in &mut one_wide.p {
            row[3].x += 2 * PX;
            row[3].y += 2 * PX * (row[3].y / 60);
        }
        assert!(!narrow(&one_wide));
        // Even one narrow column (u = 0 collapsed to a point) is not yet 'narrow'.
        let mut one_narrow = grid(1000, 1000);
        for row in &mut one_narrow.p {
            row[0] = P::new(0, 0);
        }
        assert!(!narrow(&one_narrow));
    }

    /// De Casteljau with the midpoint of §6.5: a straight line is divided at the middle.
    #[test]
    fn split_line() {
        let (l, r) = split(&[P::new(0, 0), P::new(1, 0), P::new(2, 0), P::new(3, 0)]);
        assert_eq!(l[3], r[0]);
        // m(1, 2) = 2, m(2, 3) = 3; then m(2, 3) = 3 — the midpoint m is shifted up.
        assert_eq!(l[3], P::new(3, 0));
        assert_eq!(l[1], P::new(1, 0));
    }
}
