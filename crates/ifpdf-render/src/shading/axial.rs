//! Type 2, axial: a patch by the frame `R`, extensions, trimming of §7.4.

use super::color::Col;
use super::num::{Inverse, P, mid, to_fixed};
use super::patch::{Filler, Patch, coons, thirds};

/// The text `pdf.gs_reading`: a zero axis.
const GS_ZERO_AXIS: &str =
    "axial shading: a zero-length axis draws nothing (the standard does not define the result)";

/// A type 2 dictionary by the gs reading.
#[derive(Clone, Debug)]
pub(crate) struct Axial {
    pub(crate) coords: [f32; 4],
    pub(crate) domain: [f32; 2],
    pub(crate) extend: [bool; 2],
}

/// The strip of an axial shading over the drawing rectangle (§7.1): its frame, the range `tp`…`tq`
/// of the axis over the rectangle, and `t0`…`t1`, the main region's part of it.
struct Strip {
    geo: Geo,
    tp: f64,
    tq: f64,
    t0: f64,
    t1: f64,
}

/// The strip of `a` over `rect_user`; `None` — a zero axis (§7.5).
fn strip(a: &Axial, rect_user: [f64; 4]) -> Option<Strip> {
    let [x0, y0, x1, y1] = a.coords;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let inv = Inverse::of(&[dy, -dx, dx, dy, x0, y0])?;
    let [u0, tp, u1, tq] = inv.rect(rect_user[0], rect_user[1], rect_user[2], rect_user[3]);
    Some(Strip {
        geo: Geo {
            x0: f64::from(x0),
            y0: f64::from(y0),
            dx: f64::from(dx),
            dy: f64::from(dy),
            u0,
            u1,
        },
        tp,
        tq,
        // t0 = min(max(tp, 0), 1), t1 = max(min(tq, 1), 0) (§7.1 item 3; NaN — 0 and 1).
        t0: if tp.is_nan() { 0.0 } else { tp.clamp(0.0, 1.0) },
        t1: if tq.is_nan() { 1.0 } else { tq.clamp(0.0, 1.0) },
    })
}

/// The axis is not zero and every corner of the strip of `a` over `rect_user`, extensions
/// included, is in the fixed range. The regions of a drawing rectangle inside `rect_user` lie in
/// the hull of these corners, so none takes [`far_region`].
pub(crate) fn within_fixed(a: &Axial, m: &[f32; 6], rect_user: [f64; 4]) -> bool {
    strip(a, rect_user).is_some_and(|s| {
        [(s.tp, s.tq), (s.t0, s.t1)].iter().all(|&(v0, v1)| {
            s.geo
                .corners(v0, v1)
                .iter()
                .all(|&(x, y)| to_fixed(m, x, y).is_some())
        })
    })
}

/// Drawing (§7.1–7.3): the main region, then the extensions.
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    a: &Axial,
    m: &[f32; 6],
    rect_user: [f64; 4],
    standard: bool,
) {
    let Some(Strip {
        geo,
        tp,
        tq,
        t0,
        t1,
    }) = strip(a, rect_user)
    else {
        // A zero axis (§7.5): nothing even with `Extend`, as gs; the standard does not define the
        // result (x' in ISO 32000-1 §8.7.4.5.3 is a division by zero).
        f.gs_reading = Some(GS_ZERO_AXIS);
        return;
    };
    let [d0, d1] = a.domain;
    let dd = d1 - d0;
    // §7.1 item 5 [2026-11-29]: t·dd + d0 fused (§18.5).
    let ta = t0.mul_add(f64::from(dd), f64::from(d0)) as f32;
    let tb = t1.mul_add(f64::from(dd), f64::from(d0)) as f32;
    region(f, &geo, m, t0, t1, ta, tb, standard);
    if a.extend[0] && t0 > tp {
        region(f, &geo, m, tp, t0, ta, ta, standard);
    }
    if a.extend[1] && t1 < tq {
        region(f, &geo, m, t1, tq, tb, tb, standard);
    }
}

struct Geo {
    x0: f64,
    y0: f64,
    dx: f64,
    dy: f64,
    u0: f64,
    u1: f64,
}

impl Geo {
    /// The corners of the region v0…v1 in the shading space (§7.1 item 4).
    fn corners(&self, v0: f64, v1: f64) -> [(f64, f64); 4] {
        // §18.2 item 5: the axis points — fused; the transverse shifts and sums — ordinary.
        let (px0, py0) = (self.dx.mul_add(v0, self.x0), self.dy.mul_add(v0, self.y0));
        let (px1, py1) = (self.dx.mul_add(v1, self.x0), self.dy.mul_add(v1, self.y0));
        [
            (px0 + self.dy * self.u0, py0 - self.dx * self.u0),
            (px1 + self.dy * self.u0, py1 - self.dx * self.u0),
            (px1 + self.dy * self.u1, py1 - self.dx * self.u1),
            (px0 + self.dy * self.u1, py0 - self.dx * self.u1),
        ]
    }
}

/// The region v0…v1 (§7.1 item 4).
#[allow(clippy::too_many_arguments)]
fn region(
    f: &mut Filler<'_, '_, '_>,
    g: &Geo,
    m: &[f32; 6],
    v0: f64,
    v1: f64,
    ta: f32,
    tb: f32,
    standard: bool,
) {
    if f.stopped() {
        return;
    }
    let user = g.corners(v0, v1);
    let k = [ta, tb, tb, ta];
    let mut c = [P::default(); 4];
    for (slot, &(x, y)) in c.iter_mut().zip(&user) {
        match to_fixed(m, x, y) {
            Some(p) => *slot = p,
            None => {
                far_region(f, m, user, k);
                return;
            }
        }
    }
    near_region(f, c, k, standard);
}

/// The division depth of §7.6 in gs: deeper — a gs error (the gs limit, R13: further — by the
/// standard).
const GS_FAR_DEPTH: u32 = 32;

/// The text `pdf.by_standard`: a huge CTM, trimming of the parts of the fallback path (§20.6).
const STANDARD_FAR_TRIM: &str = "axial shading with corners outside fixed: the trimmed parts of the fallback path are coloured by their place, by ISO 32000-1 §8.7.4.5.3";

/// The text `pdf.by_standard`: a huge CTM, a gs units error (§19.7 item 2).
const STANDARD_FAR: &str =
    "axial shading with corners outside fixed: every part drawn by ISO 32000-1 §8.7.4.5.3";

/// A device point in `f64` (§7.6).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct D {
    x: f64,
    y: f64,
}

/// §7.6: a corner outside `fixed` — the corners in the device `f64`, the trimming of §7.4 in `f64`,
/// then division into four equal parts until the corners of a part fit into `fixed`; a part — by
/// the ordinary path.
fn far_region(f: &mut Filler<'_, '_, '_>, m: &[f32; 6], user: [(f64, f64); 4], mut k: [f32; 4]) {
    // The order as in the forward transform of §1.2, but in `f64` (to measure: §7.6 does not name
    // the order of the terms).
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let mut c = user.map(|(x, y)| D {
        x: (x * xx + tx) + if yx != 0.0 { y * yx } else { 0.0 },
        y: (y * yy + ty) + if xy != 0.0 { x * xy } else { 0.0 },
    });
    if c.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        f.far = true;
        return;
    }
    let r = f.r.map(|v| v as f64 / 256.0);
    // §19.7 item 2: gs takes here the frame `R` in fixed (256 per pixel) and compares it with the
    // corners in pixels; where this frame drops the whole piece and by the standard it is drawn —
    // `pdf.by_standard` (we do not repeat the error).
    //
    let stretched = f.r.map(|v| v as f64);
    let (mut gc, mut gk) = (c, k);
    let gs_drops = !trim(&mut gc, &mut gk, stretched, false);
    // §7.6 item 3: the gs division would go to the 32nd level — `pdf.gs_limit` as a condition on
    // the input (an estimate by the width of a part after 31 divisions; 'no error' — only below the
    // boundary).
    if !gs_drops && gs_split_too_deep(&gc, stretched) {
        f.far = true;
    }
    // §20.6: the gs trimming (in `f64` and for parts in `fixed`) assigns `t` to the corners not by
    // their place, and the colour diverges from the exact one (s76-003, s76-004); we draw by the
    // standard — `t` follows the point, across — a quarter, `pdf.by_standard`, where the gs corners
    // are different and the part drew something.
    let gs_differs = gs_trim_off(f, c, k, r);
    if !trim(&mut c, &mut k, r, true) {
        return;
    }
    // An uncut operation: the `pixels` growth of the path and of each of its parts is the uncut
    // draw's.
    let drawing = f.canvas.uncut();
    let before = f.canvas.pixels;
    let parts_differ = far_parts(f, (c, k), r);
    f.canvas.recut(drawing);
    if f.canvas.pixels > before {
        if gs_drops {
            f.by_standard = Some(STANDARD_FAR);
        } else if gs_differs || parts_differ {
            f.by_standard = Some(STANDARD_FAR_TRIM);
        }
    }
}

/// The gs division by §7.6 item 3 could reach the 32nd level: along one of the axes the width of a
/// part after 31 divisions, w = (|e₁| + |e₂|)/2³¹ (e₁, e₂ — the sides from the corner c0), no less
/// than 2²³ − (the far edge of the stretched frame `stretched`).
fn gs_split_too_deep(c: &[D; 4], stretched: [f64; 4]) -> bool {
    let levels = f64::from(1u32 << (GS_FAR_DEPTH - 1));
    let limit = f64::from(1u32 << 23);
    let (e1, e2) = (
        (c[1].x - c[0].x, c[1].y - c[0].y),
        (c[3].x - c[0].x, c[3].y - c[0].y),
    );
    let wx = (e1.0.abs() + e2.0.abs()) / levels;
    let wy = (e1.1.abs() + e2.1.abs()) / levels;
    let fx = stretched[0].abs().max(stretched[2].abs());
    let fy = stretched[1].abs().max(stretched[3].abs());
    wx >= limit - fx || wy >= limit - fy
}

/// A part of the fallback path division: the corners in the device `f64` and their parameters.
type Part = ([D; 4], [f32; 4]);

/// Four parts (§7.6 item 3): the new points — the midpoints of the sides and the centre (the
/// midpoint of the segment between the midpoints of the sides c0c3 and c1c2); the parameter on the
/// sides c0c3 and c1c2 — its own, on the middle line — the average in `f32`. The parts — at the
/// corners c0, c1, c2, c3; for each, c0 and c3 — the start along the axis, c0 and c1 — the side u0.
fn quarters((c, k): Part) -> [Part; 4] {
    let half = |a: D, b: D| D {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
    };
    let (m01, m12, m23, m30) = (
        half(c[0], c[1]),
        half(c[1], c[2]),
        half(c[2], c[3]),
        half(c[3], c[0]),
    );
    let o = half(m30, m12);
    let ka = (k[0] + k[1]) * 0.5;
    let kb = (k[3] + k[2]) * 0.5;
    [
        ([c[0], m01, o, m30], [k[0], ka, ka, k[3]]),
        ([m01, c[1], m12, o], [ka, k[1], k[2], ka]),
        ([o, m12, c[2], m23], [ka, k[1], k[2], kb]),
        ([m30, o, m23, c[3]], [k[0], ka, kb, k[3]]),
    ]
}

/// A corner is in `fixed` if both coordinates are in [−2²³, 2²³) pixels (§7.6 item 3): v·256 with
/// truncation toward zero.
fn fixed_corner(p: D) -> Option<P> {
    const EDGE: f64 = (1u32 << 23) as f64;
    let fits = |v: f64| (-EDGE..EDGE).contains(&v);
    (fits(p.x) && fits(p.y)).then(|| P::new((p.x * 256.0) as i64, (p.y * 256.0) as i64))
}

/// The fallback path patch division by the standard (R5): the parts lying entirely beyond one edge
/// of `r` (pixels) are dropped; a part that has entered `fixed` is drawn by the ordinary path with
/// trimming 'by the standard'; the others are divided further. A patch is divided at least once.
/// The walk — depth-first with an explicit stack, the stack level — [`Filler::enter`], each part —
/// [`Filler::piece`]. The result — the gs trimming of some drawn part would give the corners a
/// colour beyond the level ([`gs_trim_off`]).
fn far_parts(f: &mut Filler<'_, '_, '_>, root: Part, r: [f64; 4]) -> bool {
    let outside = |c: &[D; 4]| {
        c.iter().all(|p| p.x < r[0])
            || c.iter().all(|p| p.x > r[2])
            || c.iter().all(|p| p.y < r[1])
            || c.iter().all(|p| p.y > r[3])
    };
    let mut differ = false;
    let Some(nest) = f.enter() else {
        return differ;
    };
    let mut stack = vec![(quarters(root), 0usize, nest)];
    while let Some(top) = stack.last_mut() {
        let Some(&part) = top.0.get(top.1) else {
            stack.pop();
            continue;
        };
        top.1 += 1;
        if !f.piece() {
            return differ;
        }
        let (c, k) = part;
        if outside(&c) {
            continue;
        }
        if let [Some(a), Some(b), Some(d), Some(e)] = c.map(fixed_corner) {
            let fixed = [a, b, d, e];
            let before = f.canvas.pixels;
            near_region(f, fixed, k, true);
            // R5: we check the gs trimming only for a part that drew pixels.
            if f.canvas.pixels > before {
                differ |= gs_trim_off(f, fixed, k, f.r);
            }
            if f.stopped() {
                return differ;
            }
            continue;
        }
        let Some(nest) = f.enter() else {
            return differ;
        };
        stack.push((quarters(part), 0, nest));
    }
    differ
}

/// The gs trimming by `r` of a fallback path part (§7.4, §7.6: the `t` of a corner — not by its
/// place) gives some corner a colour different from the exact one (the `t` of the part is affine by
/// the corners), by more than a level of 8 bits (§20.6: for s76-001 this does not happen — gs there
/// equals the formula ±1).
fn gs_trim_off<T: Point>(f: &mut Filler<'_, '_, '_>, c: [T; 4], k: [f32; 4], r: [T::N; 4]) -> bool {
    let (mut gc, mut gk) = (c, k);
    if !trim(&mut gc, &mut gk, r, false) {
        return false;
    }
    // t(p) = k0 + a·(k1 − k0) + b·(k3 − k0), where p − c0 = a·(c1 − c0) + b·(c3 − c0).
    let v = |p: T| (p.get(Axis::X).to_f64(), p.get(Axis::Y).to_f64());
    let (o, e1, e3) = (v(c[0]), v(c[1]), v(c[3]));
    let (ux, uy, wx, wy) = (e1.0 - o.0, e1.1 - o.1, e3.0 - o.0, e3.1 - o.1);
    let det = ux * wy - uy * wx;
    if det == 0.0 {
        return false;
    }
    let (k0, k1, k3) = (f64::from(k[0]), f64::from(k[1]), f64::from(k[3]));
    for (&p, &t) in gc.iter().zip(&gk) {
        let (px, py) = (v(p).0 - o.0, v(p).1 - o.1);
        let a = (px * wy - py * wx) / det;
        let b = (ux * py - uy * px) / det;
        let exact = (k0 + a * (k1 - k0) + b * (k3 - k0)) as f32;
        let (cg, ce) = (f.colors.at(t), f.colors.at(exact));
        let (dg, de) = (f.colors.solid(&cg), f.colors.solid(&ce));
        if dg
            .iter()
            .zip(&de)
            .any(|(&x, &y)| (i32::from(x) - i32::from(y)).abs() > 257)
        {
            return true;
        }
    }
    false
}

/// The ordinary path of §7.4: trimming in `fixed`, a patch with straight edges.
fn near_region(f: &mut Filler<'_, '_, '_>, mut c: [P; 4], mut k: [f32; 4], standard: bool) {
    if !trim(&mut c, &mut k, f.r, standard) {
        return;
    }
    let ca = f.colors.at(k[0]);
    let cb = if k[1].to_bits() == k[0].to_bits() {
        ca.clone()
    } else {
        f.colors.at(k[1])
    };
    let cc = if k[2].to_bits() == k[1].to_bits() {
        cb.clone()
    } else {
        f.colors.at(k[2])
    };
    let cd = if k[3].to_bits() == k[0].to_bits() {
        ca.clone()
    } else {
        f.colors.at(k[3])
    };
    f.patch(&straight(c, [ca, cb, cc, cd]));
}

/// A patch with straight edges: the vertices c0…c3 in circular order, the vertex colours.
pub(crate) fn straight(c: [P; 4], col: [Col; 4]) -> Patch {
    let mut p = [[P::default(); 4]; 4];
    p[0][0] = c[0];
    p[3][0] = c[1];
    p[3][3] = c[2];
    p[0][3] = c[3];
    (p[1][0], p[2][0]) = thirds(c[0], c[1]);
    (p[3][1], p[3][2]) = thirds(c[1], c[2]);
    (p[2][3], p[1][3]) = thirds(c[2], c[3]);
    (p[0][2], p[0][1]) = thirds(c[3], c[0]);
    coons(&mut p);
    let [c0, c1, c2, c3] = col;
    Patch {
        p,
        c: [[c0, c3], [c1, c2]],
    }
}

/// The axis of a corner coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

/// A coordinate number: `i64` in `fixed` or the device `f64`.
trait Num: Copy + PartialOrd {
    fn to_f64(self) -> f64;
}

impl Num for i64 {
    fn to_f64(self) -> f64 {
        self as f64
    }
}

impl Num for f64 {
    fn to_f64(self) -> f64 {
        self
    }
}

/// A patch corner for the trimming of §7.4: in `fixed` ([`P`]) or in the device `f64` ([`D`], §7.6
/// item 2).
trait Point: Copy + PartialEq {
    type N: Num;
    /// The reserves of the right and bottom frame edges: for the half step and for the quarter
    /// step.
    const SLACK: [Self::N; 2];
    fn get(self, axis: Axis) -> Self::N;
    /// `v` is to the right of (below) the edge `edge` by more than `slack`.
    fn past(v: Self::N, edge: Self::N, slack: Self::N) -> bool;
    /// The half step: both coordinates — to the middle of the segment to the partner `to`.
    fn halfway(self, to: Self) -> Self;
    /// The quarter step to the partner `to` along the axis `axis`, across the edge: the new corner
    /// and its parameter (`k` — its own, `k_to` — the partner's); `None` — there is no step on this
    /// path. `left_across` — a transverse patch edge at the left frame edge; `standard` — the
    /// variant by the standard (R6).
    fn quarter(
        self,
        to: Self,
        k: f32,
        k_to: f32,
        axis: Axis,
        left_across: bool,
        standard: bool,
    ) -> Option<(Self, f32)>;
}

impl Point for P {
    type N = i64;
    const SLACK: [i64; 2] = [1, 3];

    fn get(self, axis: Axis) -> i64 {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }

    fn past(v: i64, edge: i64, slack: i64) -> bool {
        v > edge.saturating_add(slack)
    }

    fn halfway(self, to: P) -> P {
        P::new(mid(self.x, to.x), mid(self.y, to.y))
    }

    /// Along the axis of the edge — ¼ of the way (middle to middle); the second coordinate —
    /// likewise, except for a transverse patch edge at the left frame edge in the gs variant: there
    /// the middle (§7.4, error (b)). The parameter: in gs — ¾ of the way, f32(3·k_n + k)·0.25 with
    /// one rounding of the sum, although the corner is shifted by ¼ (§7.4 item 3, error (a);
    /// §18.5); by the standard it follows the point — ¼ of the way.
    fn quarter(
        self,
        to: P,
        k: f32,
        k_to: f32,
        axis: Axis,
        left_across: bool,
        standard: bool,
    ) -> Option<(P, f32)> {
        let q = |a: i64, b: i64| mid(a, mid(a, b));
        let (x, y) = (q(self.x, to.x), q(self.y, to.y));
        if standard {
            return Some((P::new(x, y), (3.0 * k + k_to) * 0.25));
        }
        let p = match (left_across, axis) {
            (true, Axis::X) => P::new(x, mid(self.y, to.y)),
            (true, Axis::Y) => P::new(mid(self.x, to.x), y),
            (false, _) => P::new(x, y),
        };
        Some((p, 3.0f32.mul_add(k_to, k) * 0.25))
    }
}

impl Point for D {
    type N = f64;
    const SLACK: [f64; 2] = [0.0001, 0.0003];

    fn get(self, axis: Axis) -> f64 {
        match axis {
            Axis::X => self.x,
            Axis::Y => self.y,
        }
    }

    fn past(v: f64, edge: f64, slack: f64) -> bool {
        v > edge + slack
    }

    fn halfway(self, to: D) -> D {
        D {
            x: (self.x + to.x) / 2.0,
            y: (self.y + to.y) / 2.0,
        }
    }

    /// §7.6 item 2: there is no quarter step in `f64` — it is never accepted (the point at ¾ of the
    /// way lies beyond the middle, and the middle is no longer beyond the edge with a reserve).
    fn quarter(self, _: D, _: f32, _: f32, _: Axis, _: bool, _: bool) -> Option<(D, f32)> {
        None
    }
}

/// The frame edge.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Patch edges: pairs (corner, partner). Transverse ones — the corners at one end of the axis, the
/// partner — at the other end of the same side; longitudinal ones — the corners of one side, the
/// partner — on the other side of the same end.
const ACROSS: [[(usize, usize); 2]; 2] = [[(0, 1), (3, 2)], [(1, 0), (2, 3)]];
const ALONG: [[(usize, usize); 2]; 2] = [[(0, 3), (1, 2)], [(3, 0), (2, 1)]];

/// The steps of the round of §7.4 item 4 along an axis: the frame edge and the patch edge
/// (transverse — `true`).
const X_STEPS: [(Side, bool); 4] = [
    (Side::Left, true),
    (Side::Right, true),
    (Side::Left, false),
    (Side::Right, false),
];
const Y_STEPS: [(Side, bool); 4] = [
    (Side::Top, false),
    (Side::Bottom, false),
    (Side::Top, true),
    (Side::Bottom, true),
];

/// The limit of trimming rounds: for a patch the rounds end in a few passes; the limit protects
/// from looping on an arbitrary quadruple of corners.
const TRIM_ROUNDS: u32 = 4096;

/// Trimming a patch by the frame `r` = `[x0, y0, x1, y1]` (in `f64` — §7.6 item 2): bands lying
/// entirely beyond an edge are cut off the patch. `false` — nothing to draw. `standard` — the
/// variant by the standard (R6): at the quarter step the parameter follows the point (¼), the
/// second coordinate also ¼; otherwise — as gs, with errors (a) and (b).
fn trim<T: Point>(c: &mut [T; 4], k: &mut [f32; 4], r: [T::N; 4], standard: bool) -> bool {
    // An empty `R` is not checked separately: there are no pixels beyond it, and the result of the
    // trimming is given by the round checks (the 'before' snapshot).
    let [x0, y0, x1, y1] = r;
    for _ in 0..TRIM_ROUNDS {
        let mut moved = false;
        for (axis, lo, hi, steps) in [(Axis::X, x0, x1, X_STEPS), (Axis::Y, y0, y1, Y_STEPS)] {
            if c.iter().all(|p| p.get(axis) <= lo) || c.iter().all(|p| p.get(axis) >= hi) {
                return false;
            }
            for (side, across) in steps {
                moved |= trim_side(c, k, r, side, across, standard);
            }
        }
        if !moved {
            break;
        }
    }
    true
}

/// Trimming one patch edge from the frame edge `side` (§7.4 items 2–3): an edge both corners of
/// which are beyond the frame edge is moved to the partners — first by half, then by a quarter,
/// while the new points are beyond the edge with a reserve. The parameter is computed by the same
/// formula for a longitudinal patch edge too: for a patch its partners have the same parameter, and
/// it does not change. The result — a corner moved.
///
fn trim_side<T: Point>(
    c: &mut [T; 4],
    k: &mut [f32; 4],
    r: [T::N; 4],
    side: Side,
    across: bool,
    standard: bool,
) -> bool {
    let [x0, y0, x1, y1] = r;
    let (axis, edge, far) = match side {
        Side::Left => (Axis::X, x0, false),
        Side::Right => (Axis::X, x1, true),
        Side::Top => (Axis::Y, y0, false),
        Side::Bottom => (Axis::Y, y1, true),
    };
    // Beyond the edge: on the left and above — strictly less than the edge, on the right and below
    // — greater than the edge with a reserve (`None` — without a reserve).
    let out = |p: T, slack: Option<T::N>| {
        let v = p.get(axis);
        match (far, slack) {
            (false, _) => v < edge,
            (true, None) => v > edge,
            (true, Some(s)) => T::past(v, edge, s),
        }
    };
    let pairs = if across { ACROSS } else { ALONG };
    let beyond = |c: &[T; 4], pair: &[(usize, usize); 2], slack: Option<T::N>| {
        pair.iter()
            .all(|&(i, _)| c.get(i).is_some_and(|&p| out(p, slack)))
    };
    let Some(&pair) = pairs.iter().find(|pair| beyond(c, pair, None)) else {
        return false;
    };
    let [half_slack, quarter_slack] = T::SLACK;
    let mut moved = false;
    for (quarter, slack) in [(false, half_slack), (true, quarter_slack)] {
        loop {
            let (mut next, mut next_k) = (*c, *k);
            for &(i, j) in &pair {
                let (Some(&a), Some(&b), Some(&ka), Some(&kb)) =
                    (c.get(i), c.get(j), k.get(i), k.get(j))
                else {
                    return moved;
                };
                let step = if quarter {
                    a.quarter(b, ka, kb, axis, across && side == Side::Left, standard)
                } else {
                    Some((a.halfway(b), (ka + kb) * 0.5))
                };
                let Some((p, kp)) = step else {
                    return moved;
                };
                if let Some(slot) = next.get_mut(i) {
                    *slot = p;
                }
                if let Some(slot) = next_k.get_mut(i) {
                    *slot = kp;
                }
            }
            if next == *c || !beyond(&next, &pair, Some(slack)) {
                break;
            }
            (*c, *k) = (next, next_k);
            moved = true;
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §7.4: a point to the left of R is moved to the middle while the middle is further left; a
    /// quarter moves the point by ¼ and `t` by ¾ (the gs error), 'std.' — by ¼.
    #[test]
    fn trim_left_pair() {
        let r = [100 * 256, 0, 200 * 256, 200 * 256];
        let base = [
            P::new(0, 0),
            P::new(0, 150 * 256),
            P::new(150 * 256, 150 * 256),
            P::new(150 * 256, 0),
        ];
        // The axis along y (v), across — x: the left pair by x is the 'rotated' (0, 1).
        let mut c = base;
        let mut k = [0.0, 1.0, 1.0, 0.0];
        assert!(trim(&mut c, &mut k, r, false));
        assert!(c[0].x < r[0] && c[0].x >= r[0] - 3 * 256 * 38);
        // For the 'rotated' pair t along c0–c3 does not change.
        assert_eq!(k, [0.0, 1.0, 1.0, 0.0]);
        // The axis along x: the 'straight' pair (0, 3) is to the left of R.
        let mut c = [
            P::new(0, 0),
            P::new(150 * 256, 0),
            P::new(150 * 256, 150 * 256),
            P::new(0, 150 * 256),
        ];
        let mut k = [0.0, 1.0, 1.0, 0.0];
        let mut cs = c;
        let mut ks = k;
        assert!(trim(&mut c, &mut k, r, false));
        assert!(trim(&mut cs, &mut ks, r, true));
        assert_eq!(c[0].x, cs[0].x);
        // 0 → 75 → 112.5 (≥ 100: stop of the middles) → a quarter 0..75: 75 + 18.75 = 93.75.
        assert_eq!(c[0].x, 24000);
        assert_eq!(k[0], 0.5 + 0.375);
        assert_eq!(ks[0], 0.5 + 0.125);
    }

    /// A 200×200 pt page: an axial CMYK along the axis (0, 50)–(0, 150) under the content
    /// `content`.
    fn axial_page(content: &str) -> Vec<u8> {
        use ifpdf_cos::testing::{CATALOG, PAGES, document};
        let stream = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len() + 1
        );
        document(&[
            CATALOG.to_vec(),
            PAGES.to_vec(),
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
              /Resources << /Shading << /Sh0 5 0 R >> >> /Contents 4 0 R >>"
                .to_vec(),
            stream.into_bytes(),
            b"<< /ShadingType 2 /ColorSpace /DeviceCMYK /Coords [0 50 0 150] \
              /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] \
              /C0 [.2 0 0 0] /C1 [.8 0 0 0] /N 1 >> >>"
                .to_vec(),
        ])
    }

    /// The shading pieces and samples on the page and the render result at the limit `limit`.
    fn pieces(pdf: &[u8], limit: u64) -> (u64, u64, Result<crate::Rendered, crate::Error>) {
        let doc = ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(pdf.to_vec()),
            &ifpdf_model::Limits::default(),
        )
        .unwrap();
        let page = doc.page(1).unwrap().unwrap();
        let mut o = crate::Options::new(72);
        o.limits.shade_pieces = limit;
        let (r, spent, _) = crate::render_measured(&doc, &page, &o);
        (spent.shade_pieces, spent.pixels, r)
    }

    /// R5: each division part of a far path is a piece in the count `shade_pieces`. At s = 10¹⁰ and
    /// 72 ppi a patch about 4·10¹² pixels wide enters fixed (±2²³) no earlier than the 18th
    /// division level: the depth-first walk passes at least 18 parts before the first drawn part,
    /// and at the limit 16 the render ends with `Error::Limit("shade_pieces")` without writing a
    /// single sample.
    #[test]
    fn far_parts_count_as_pieces() {
        let far = axial_page("10000000000 0 -10000000000 1 0 0 cm /Sh0 sh");
        let (spent, pixels, r) = pieces(&far, 16);
        match r {
            Err(crate::Error::Limit { what, .. }) => assert_eq!(what, "shade_pieces"),
            other => panic!("{:?}", other.map(|_| spent)),
        }
        assert_eq!(pixels, 0);
    }
}
