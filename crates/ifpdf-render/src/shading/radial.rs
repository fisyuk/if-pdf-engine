//! Type 3, radial: a tube of four patches (§8.2), extensions (§8.3), optimization by the frame
//! (§8.4), the tangent tube (§8.6). Transcendental functions — `libm`.
//!

use super::color::Col;
use super::fill;
use super::num::{P, to_fixed_saturated};
use super::patch::{Filler, Patch, coons};

/// A type 3 dictionary by the gs reading (§8.1).
#[derive(Clone, Debug)]
pub(crate) struct Radial {
    pub(crate) c0: [f32; 2],
    pub(crate) r0: f64,
    pub(crate) c1: [f32; 2],
    pub(crate) r1: f64,
    pub(crate) domain: [f32; 2],
    pub(crate) extend: [bool; 2],
}

/// The `pdf.by_standard` text: the frame before circle 0 or beyond circle 1 without `Extend`.
const STANDARD_LARGE: &str = "radial shading: a box wholly before circle 0 or beyond circle 1 without /Extend is empty per ISO 32000-1 §8.7.4.5.4";

/// The `pdf.by_standard` text: a tangent tube without the empty gs band (§8.6 item 2).
const STANDARD_TANGENT: &str = "radial shading, internal tangency: the continuation beyond the larger circle is filled wholly per ISO 32000-1 §8.7.4.5.4";

/// The `pdf.gs_reading` text: identical circles with `/Extend`.
const GS_SAME_CIRCLES: &str = "radial shading: identical circles with /Extend: a disc with the start colour (the standard does not define the result)";

/// The fraction of a Bézier quarter arc (§8.2).
const KAPPA: f64 = 0.552_284_749_830_793_4;

type V = (f64, f64);

/// `hypot` of the gs reference build (§8.2 [2026-11-29], §18.5): sqrt(x·x + y·y), where x·x is
/// fused with the addition and y·y is rounded.
fn hyp(x: f64, y: f64) -> f64 {
    x.mul_add(x, y * y).sqrt()
}

/// A circle and its colour parameter.
#[derive(Clone, Copy, Debug)]
struct Circle {
    c: V,
    r: f64,
    t: f32,
}

struct Ctx<'m> {
    m: &'m [f32; 6],
    rect: [f64; 4],
}

impl Ctx<'_> {
    /// The largest distance from `c` to the corners of `rect_user` (§8.3).
    fn cover_radius(&self, c: V) -> f64 {
        let [x0, y0, x1, y1] = self.rect;
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .iter()
            .map(|&(x, y)| hyp(x - c.0, y - c.1))
            .fold(0.0, f64::max)
    }

    fn fixed(&self, p: V) -> P {
        to_fixed_saturated(self.m, p.0, p.1)
    }
}

/// The circles of the dictionary with the colour parameters of their ends.
fn circles(r: &Radial) -> [Circle; 2] {
    [
        Circle {
            c: (f64::from(r.c0[0]), f64::from(r.c0[1])),
            r: r.r0,
            t: r.domain[0],
        },
        Circle {
            c: (f64::from(r.c1[0]), f64::from(r.c1[1])),
            r: r.r1,
            t: r.domain[1],
        },
    ]
}

/// The threshold of tangency (§19.3 item 5).
const TANGENT: f64 = 0.001;

/// The distance of the centres and the difference of the radii (§19.3 item 5).
fn spans(c0: Circle, c1: Circle) -> (f64, f64) {
    // The centres — the `f32` of the dictionary, converted to `f64`: the difference in `f32`
    // repeats gs exactly.
    let f32_diff = |a: f64, b: f64| f64::from(a as f32 - b as f32);
    let d = hyp(f32_diff(c1.c.0, c0.c.0), f32_diff(c1.c.1, c0.c.1));
    (d, (c1.r - c0.r).abs())
}

/// The circles are not tangent by the test of [`extend_ends`], identical ones
/// among them.
pub(crate) fn apart(r: &Radial) -> bool {
    let [c0, c1] = circles(r);
    let (d, dr) = spans(c0, c1);
    (dr - d).abs() >= TANGENT
}

/// Drawing (§8.3, §8.4).
pub(crate) fn draw(
    f: &mut Filler<'_, '_, '_>,
    r: &Radial,
    m: &[f32; 6],
    rect_user: [f64; 4],
    standard: bool,
) {
    // Both radii 0 — nothing (ISO 32000-1, Table 81, `Coords`; gs does the same, §8.5).
    if r.r0 == 0.0 && r.r1 == 0.0 {
        return;
    }
    let ctx = Ctx { m, rect: rect_user };
    let [c0, c1] = circles(r);
    if cone_exceeds_frame(r, &rect_user) && optimized(f, &ctx, r, c0, c1, standard) {
        return;
    }
    extend_ends(f, &ctx, c0, c1, [r.extend[0], false]);
    ring(f, &ctx, c0, c1);
    extend_ends(f, &ctx, c0, c1, [false, r.extend[1]]);
}

/// 'Large' (§8.4 item 1).
fn cone_exceeds_frame(r: &Radial, rect: &[f64; 4]) -> bool {
    let pi = std::f64::consts::PI;
    let d = hyp(
        f64::from(r.c1[0]) - f64::from(r.c0[0]),
        f64::from(r.c1[1]) - f64::from(r.c0[1]),
    );
    let a = pi * r.r0 * r.r0 / 2.0 + pi * r.r1 * r.r1 / 2.0 + (r.r0 + r.r1) / 2.0 * d;
    let w = rect[2] - rect[0];
    let h = rect[3] - rect[1];
    8.0 * w * w < a || 8.0 * h * h < a
}

/// The findings by the root of §8.4 item 2.
#[derive(Clone, Copy, Debug)]
struct Span {
    found: bool,
    outer: bool,
    lo: f64,
    hi: f64,
}

impl Default for Span {
    fn default() -> Span {
        Span {
            found: false,
            outer: false,
            lo: f64::INFINITY,
            hi: f64::NEG_INFINITY,
        }
    }
}

/// The range type and the root ranges (§8.4 item 2); `None` — optimization declined.
fn range_kind(rect: &[f64; 4], r: &Radial) -> Option<(u8, [Span; 2])> {
    let [xmin, ymin, xmax, ymax] = *rect;
    let p = [(xmin, ymax), (xmax, ymax), (xmax, ymin), (xmin, ymin)];
    let (x0, y0) = (f64::from(r.c0[0]), f64::from(r.c0[1]));
    let (x1, y1) = (f64::from(r.c1[0]), f64::from(r.c1[1]));
    let (r0, r1) = (r.r0, r.r1);
    let has_apex = (r1 - r0).abs() > 1e-7 * (r1 + r0).abs();
    let apex = if has_apex { -r0 / (r1 - r0) } else { 0.0 };
    // The roots 0 and 1 (§8.4 item 2): whether a usable one was found, external tangency, the
    // range.
    let mut acc = [Span::default(); 2];
    let mut kind_first = None;
    for (run, (rho0, rho1)) in [
        (r0 / 1.02, r1 * 1.02),
        (r0 / 1.02, r1 / 1.02),
        (r0 * 1.02, r1 * 1.02),
        (r0 * 1.02, r1 / 1.02),
    ]
    .into_iter()
    .enumerate()
    {
        let mut run_kind = None;
        for (k, &q) in p.iter().enumerate() {
            let (px, py) = (x1 - x0, y1 - y0);
            let (qx, qy) = (q.0 - x0, q.1 - y0);
            // The fused operations of the reference build — §18.5.
            let a = (-(rho0 - rho1)).mul_add(rho0 - rho1, px.mul_add(px, py * py));
            let b = py.mul_add(qy, rho0.mul_add(rho1 - rho0, px * qx));
            let c = (-rho0).mul_add(rho0, qx.mul_add(qx, qy * qy));
            let roots: Vec<f64> = if a.abs() < 1e-8 {
                let kx = x0 - px * rho0 / (rho1 - rho0);
                let ky = y0 - py * rho0 / (rho1 - rho0);
                vec![qx.mul_add(qx, qy * qy) / kx.mul_add(qx, ky * qy) / 2.0]
            } else {
                let disc = b.mul_add(b, -(a * c));
                if disc < 0.0 {
                    return None;
                }
                let sq = disc.sqrt();
                if a > 0.0 {
                    vec![(b - sq) / a, (b + sq) / a]
                } else {
                    vec![(b + sq) / a, (b - sq) / a]
                }
            };
            let kind = if roots.len() == 2 { 15 } else { 11 };
            match run_kind {
                None => run_kind = Some(kind),
                Some(other) if other != kind => return None,
                _ => {}
            }
            for (i, &t) in roots.iter().enumerate() {
                if !t.is_finite() {
                    continue;
                }
                let good = if !has_apex {
                    true
                } else if apex <= 0.0 || rho0 == 0.0 {
                    t >= apex
                } else {
                    t <= apex
                };
                if !good {
                    continue;
                }
                let Some(slot) = acc.get_mut(i) else {
                    continue;
                };
                slot.found = true;
                slot.lo = slot.lo.min(t);
                slot.hi = slot.hi.max(t);
                let ct = (px.mul_add(t, x0), py.mul_add(t, y0));
                let rv = (q.0 - ct.0, q.1 - ct.1);
                let prev = p.get((k + 3) % 4).copied().unwrap_or(q);
                let next = p.get((k + 1) % 4).copied().unwrap_or(q);
                let e1 = (prev.0 - q.0, prev.1 - q.1);
                let e2 = (next.0 - q.0, next.1 - q.1);
                if e1.0.mul_add(rv.0, e1.1 * rv.1) >= 0.0 && e2.0.mul_add(rv.0, e2.1 * rv.1) >= 0.0
                {
                    slot.outer = true;
                }
            }
        }
        if run < 3 {
            match (kind_first, run_kind) {
                (None, k) => kind_first = k,
                (Some(a), Some(b)) if a != b => return None,
                _ => {}
            }
        }
    }
    for slot in &mut acc {
        if slot.found && !slot.outer {
            if r0 < r1 {
                slot.lo = apex;
            } else if r0 > r1 {
                slot.hi = apex;
            }
        }
    }
    let mut kind = 0u8;
    for slot in acc.iter().filter(|s| s.found) {
        if slot.lo < 0.0 {
            kind |= 1;
        }
        if slot.hi > 1.0 {
            kind |= 8;
        }
    }
    let [a0, a1] = acc;
    if a0.found && a0.hi > 0.0 && a0.lo < 1.0 {
        kind |= 2;
    }
    if a1.found && a1.hi > 0.0 && a1.lo < 1.0 {
        kind |= 4;
    }
    Some((kind, acc))
}

/// Optimization by the frame (§8.4 items 2–3); `false` — declined, the ordinary path.
fn optimized(
    f: &mut Filler<'_, '_, '_>,
    ctx: &Ctx<'_>,
    r: &Radial,
    c0: Circle,
    c1: Circle,
    _standard: bool,
) -> bool {
    let Some((kind, acc)) = range_kind(&ctx.rect, r) else {
        return false;
    };
    let [a0, a1] = acc;
    match kind {
        0 => return true,
        1 | 8 => {
            // The whole frame is before circle 0 (1) or beyond circle 1 (8). gs fills `R` with the
            // end colour and without `Extend` (§8.4 item 3, §14 item 12); by the standard (ISO
            // 32000-1 §8.7.4.5.4, `Extend`) without an extension it is empty there — that is what
            // we do.
            let extended = if kind == 1 { r.extend[0] } else { r.extend[1] };
            if !extended {
                f.by_standard = Some(STANDARD_LARGE);
                return true;
            }
            let t = if kind == 1 { c0.t } else { c1.t };
            let col = f.colors.at(t);
            let cv = f.colors.solid(&col);
            if !f.stopped() {
                let r = f.canvas.r;
                for row in r.y0..r.y1 {
                    f.canvas.solid_row(row, r.x0, r.x1, &cv);
                }
            }
            return true;
        }
        _ => {}
    }
    if kind & 1 != 0 {
        extend_ends(f, ctx, c0, c1, [r.extend[0], false]);
    }
    let mut shortened = false;
    let mut joined = false;
    if kind & 2 != 0 {
        let (s0, s1) = if kind & 4 != 0 && a0.hi >= a1.lo {
            joined = true;
            (a0.lo, a1.hi)
        } else {
            (a0.lo, a0.hi)
        };
        shortened = narrow_tube(f, ctx, r, c0, c1, s0, s1);
    }
    if kind & 4 != 0 && !joined && (kind & 2 == 0 || shortened) {
        narrow_tube(f, ctx, r, c0, c1, a1.lo, a1.hi);
    }
    if kind & 8 != 0 {
        extend_ends(f, ctx, c0, c1, [false, r.extend[1]]);
    }
    true
}

/// Narrowing the tube to `[s0, s1]` (§8.4 item 3); `true` — the tube is narrowed.
fn narrow_tube(
    f: &mut Filler<'_, '_, '_>,
    ctx: &Ctx<'_>,
    r: &Radial,
    c0: Circle,
    c1: Circle,
    s0: f64,
    s1: f64,
) -> bool {
    let s0 = s0.clamp(0.0, 1.0);
    let s1 = s1.clamp(0.0, 1.0);
    let w = s1 - s0;
    if w == 0.0 || w > 0.3 {
        ring(f, ctx, c0, c1);
        return false;
    }
    let [x0, y0] = r.c0.map(f64::from);
    let [x1, y1] = r.c1.map(f64::from);
    let [d0, d1] = r.domain.map(f64::from);
    // §18.5: base + Δ·s fused, then x, y, r — in `f32`.
    let at = |s: f64| Circle {
        c: (
            f64::from((x1 - x0).mul_add(s, x0) as f32),
            f64::from((y1 - y0).mul_add(s, y0) as f32),
        ),
        r: f64::from((r.r1 - r.r0).mul_add(s, r.r0) as f32),
        t: (d1 - d0).mul_add(s, d0) as f32,
    };
    ring(f, ctx, at(s0), at(s1));
    true
}

/// Extensions (§8.3) with `Extend` on one side. The thresholds — §19.3 item 5: `d` by the
/// differences of the centres in `f32`, all comparisons strict, the order — tangency, nested,
/// obtuse cone, acute cone or cylinder; the obtuse threshold `d/3` also in the 'by the standard'
/// mode (the standard does not know such a split, the painted region is the same).
fn extend_ends(f: &mut Filler<'_, '_, '_>, ctx: &Ctx<'_>, c0: Circle, c1: Circle, ext: [bool; 2]) {
    if !ext[0] && !ext[1] {
        return;
    }
    let (d, dr) = spans(c0, c1);
    let (r0, r1) = (c0.r, c1.r);
    let solid = |c: Circle, r: f64, t: f32| Circle { c: c.c, r, t };
    if (dr - d).abs() < TANGENT {
        if (r0 > r1 && ext[0]) || (r1 > r0 && ext[1]) {
            tangent(f, ctx, c0, c1);
        } else if r0 > r1 && ext[1] && r1 > 0.0 {
            ring(f, ctx, solid(c1, 0.0, c1.t), solid(c1, r1, c1.t));
        } else if r0 <= r1 && ext[0] && r0 > 0.0 {
            if d == 0.0 && dr == 0.0 {
                // Identical circles (§8.5): the standard does not define the result — the disk
                // `t0`, as gs.
                f.gs_reading = Some(GS_SAME_CIRCLES);
            }
            ring(f, ctx, solid(c0, 0.0, c0.t), solid(c0, r0, c0.t));
        }
        return;
    }
    if dr > (d + dr).mul_add(-0.0001, d) {
        if r0 > r1 {
            if ext[0] {
                let rr = ctx.cover_radius(c0.c);
                if rr > r0 {
                    ring(f, ctx, solid(c0, r0, c0.t), solid(c0, rr, c0.t));
                }
            }
            if ext[1] && r1 > 0.0 {
                ring(f, ctx, solid(c1, 0.0, c1.t), solid(c1, r1, c1.t));
            }
        } else {
            if ext[1] {
                let rr = ctx.cover_radius(c1.c);
                if rr > r1 {
                    ring(f, ctx, solid(c1, r1, c1.t), solid(c1, rr, c1.t));
                }
            }
            if ext[0] && r0 > 0.0 {
                ring(f, ctx, solid(c0, 0.0, c0.t), solid(c0, r0, c0.t));
            }
        }
        return;
    }
    let (dx, dy) = (c1.c.0 - c0.c.0, c1.c.1 - c0.c.1);
    // The points along the axis to the circle around the frame (§8.3) and to the cone apex — fused
    // (§18.5).
    let along = |s: f64, t: f32| Circle {
        c: (dx.mul_add(s, c0.c.0), dy.mul_add(s, c0.c.1)),
        r: (r1 - r0).mul_add(s, r0),
        t,
    };
    if dr > d / 3.0 {
        // An obtuse cone (§19.3 item 5): B — the larger circle, S — the smaller.
        let (big, big_ext, small, small_ext) = if r1 > r0 {
            (c1, ext[1], c0, ext[0])
        } else {
            (c0, ext[0], c1, ext[1])
        };
        let (ddx, ddy) = (small.c.0 - big.c.0, small.c.1 - big.c.1);
        let a = big.r / (big.r - small.r);
        let apex = (ddx.mul_add(a, big.c.0), ddy.mul_add(a, big.c.1));
        if big_ext {
            wide_cone(f, ctx, big, small, apex);
        }
        if small_ext && small.r != 0.0 {
            ring(
                f,
                ctx,
                solid(small, small.r, small.t),
                Circle {
                    c: apex,
                    r: 0.0,
                    t: small.t,
                },
            );
        }
        return;
    }
    // An acute cone or cylinder: circle 3 until it leaves the frame.
    for (side, &on) in ext.iter().enumerate() {
        if !on {
            continue;
        }
        let end = if side == 0 { c0 } else { c1 };
        let s3 = exit_param(ctx, c0, c1, side);
        let c3 = along(s3, end.t);
        let other = if side == 0 { c1 } else { c0 };
        if c3.c != other.c {
            ring(f, ctx, solid(end, end.r, end.t), Circle { t: end.t, ..c3 });
        }
    }
}

/// The extension of an obtuse cone beyond the larger circle `big` (§19.3 item 5): `r` — 1.4143 ×
/// the frame radius at its centre (§8.3) — the length of the tangent from the apex `apex` to the
/// limiting circle of the same family, not its radius; the tube from `big` to the limiting circle
/// with the colour of `big`, then its disk.
fn wide_cone(f: &mut Filler<'_, '_, '_>, ctx: &Ctx<'_>, big: Circle, small: Circle, apex: V) {
    let r = ctx.cover_radius(big.c) * 1.4143;
    let (ddx, ddy) = (small.c.0 - big.c.0, small.c.1 - big.c.1);
    let dr = (small.r - big.r).abs();
    let a = big.r / (big.r - small.r);
    let g0 = a * (-dr).mul_add(dr, ddx.mul_add(ddx, ddy * ddy)).sqrt();
    if g0 < 1e-7 * big.r {
        // A half-plane: unreachable after the 'nested' check (there g0 ≥ 0.01·RB); two solid
        // triangles with the colour of `big`.
        let dd = hyp(ddx, ddy);
        let p0 = (apex.0 - ddy * r / dd, apex.1 + ddx * r / dd);
        let p1 = (apex.0 - ddx * r / dd, apex.1 - ddy * r / dd);
        let p2 = (apex.0 + ddy * r / dd, apex.1 - ddx * r / dd);
        let col = f.colors.at(big.t);
        let cv = f.colors.device(&col);
        if f.stopped() {
            return;
        }
        let v = ctx.fixed(apex);
        for (u, w) in [(p0, p1), (p1, p2)] {
            fill::triangle(
                &mut f.canvas,
                [v, ctx.fixed(u), ctx.fixed(w)],
                [&cv, &cv, &cv],
            );
        }
        return;
    }
    let es = a - (a * r) / g0;
    let limit = Circle {
        c: (ddx.mul_add(es, big.c.0), ddy.mul_add(es, big.c.1)),
        r: (big.r * r) / g0,
        t: big.t,
    };
    ring(f, ctx, big, limit);
    ring(f, ctx, limit, Circle { r: 0.0, ..limit });
}

/// The circle parameter beyond the end `side` that left the frame along the axis with the larger
/// |Δ| (§8.3 item 4); the radius no less than 0.
fn exit_param(ctx: &Ctx<'_>, c0: Circle, c1: Circle, side: usize) -> f64 {
    let [xmin, ymin, xmax, ymax] = ctx.rect;
    let (dx, dy) = (c1.c.0 - c0.c.0, c1.c.1 - c0.c.1);
    let dr = c1.r - c0.r;
    let (p, dp, lo, hi) = if dx.abs() >= dy.abs() {
        (c0.c.0, dx, xmin, xmax)
    } else {
        (c0.c.1, dy, ymin, ymax)
    };
    // Movement by s: toward smaller s at end 0, toward larger at end 1.
    let toward_low = (dp > 0.0) == (side == 0);
    // A circle entirely beyond the frame edge: the edge nearest the frame — on its boundary.
    let s = if toward_low {
        (lo - p - c0.r) / (dp + dr)
    } else {
        (hi - p + c0.r) / (dp - dr)
    };
    let mut s = if s.is_finite() {
        s
    } else if side == 0 {
        -1e6
    } else {
        1e6
    };
    if dr != 0.0 {
        let apex = -c0.r / dr;
        let r_at = dr.mul_add(s, c0.r);
        if r_at < 0.0 {
            s = apex;
        }
    }
    s
}

/// The tube between circles (§8.2): four tensor patches.
fn ring(f: &mut Filler<'_, '_, '_>, ctx: &Ctx<'_>, a: Circle, b: Circle) {
    if f.stopped() {
        return;
    }
    let (dx, dy) = (b.c.0 - a.c.0, b.c.1 - a.c.1);
    let d = hyp(dx, dy);
    let inside = a.r + d <= b.r || b.r + d <= a.r;
    let (mut p0, dirn) = if inside {
        ((0.0, -1.0), 0)
    } else if dx >= 0.0 && dy >= 0.0 {
        ((1.0, 0.0), if dx >= dy { 1 } else { 0 })
    } else if dx >= 0.0 {
        ((0.0, -1.0), if dx >= -dy { 0 } else { 1 })
    } else if dy >= 0.0 {
        ((0.0, 1.0), if -dx >= dy { 1 } else { 0 })
    } else {
        ((-1.0, 0.0), if -dx >= -dy { 0 } else { 1 })
    };
    let ca = f.colors.at(a.t);
    let cb = if a.t.to_bits() == b.t.to_bits() {
        ca.clone()
    } else {
        f.colors.at(b.t)
    };
    let saved = f.colors.mono_shift;
    f.colors.mono_shift = u32::from(inside);
    for step in 0..4 {
        let p1: V = (-p0.1, p0.0);
        // The traversal direction: for the first quarter — by the octant, for the others — 0, 1, 0
        // (§8.2, 'quarter order').
        let dirn = match step {
            0 => dirn,
            2 => 1,
            _ => 0,
        };
        let (from, to) = if dirn == 0 { (p1, p0) } else { (p0, p1) };
        quarter(f, ctx, a, b, from, to, inside, &ca, &cb);
        p0 = match step {
            0 => (p0.1, -p0.0),
            1 => (-p0.0, -p0.1),
            _ => (-p0.1, p0.0),
        };
    }
    f.colors.mono_shift = saved;
}

/// A Bézier quarter from the direction `a` to `b` around the circle (§8.2).
fn arc(c: &Circle, a: V, b: V) -> [V; 4] {
    // §18.5, building a quarter: the start fma(a, r, c); the first control fma(r·b, κ, fma(a, r,
    // c)); the second fma(b, r, fma(r·a, κ, c)); the end fma(b, r, c).
    let (x, y, r) = (c.c.0, c.c.1, c.r);
    [
        (a.0.mul_add(r, x), a.1.mul_add(r, y)),
        (
            (r * b.0).mul_add(KAPPA, a.0.mul_add(r, x)),
            (r * b.1).mul_add(KAPPA, a.1.mul_add(r, y)),
        ),
        (
            b.0.mul_add(r, (r * a.0).mul_add(KAPPA, x)),
            b.1.mul_add(r, (r * a.1).mul_add(KAPPA, y)),
        ),
        (b.0.mul_add(r, x), b.1.mul_add(r, y)),
    ]
}

/// A straight line as a curve (§19.3 item 1, the tube ring): the control points at the thirds —
/// `(2a + b)/3` and `(a + 2b)/3` in `f64`, by x and y separately.
fn line(a: V, b: V) -> [V; 4] {
    [
        a,
        ((2.0 * a.0 + b.0) / 3.0, (2.0 * a.1 + b.1) / 3.0),
        ((a.0 + 2.0 * b.0) / 3.0, (a.1 + 2.0 * b.1) / 3.0),
        b,
    ]
}

/// The edges of the quarter patch: the arc of circle `a` from `from` to `to`, a straight line, the
/// arc `b` back, a straight line. §19.3 item 2: the arc of circle 1 is built from its own start
/// (`to` → `from`), not by reversing the arc `from` → `to`: fused operations give other last bits.
fn quarter_curves(a: &Circle, b: &Circle, from: V, to: V) -> [[V; 4]; 4] {
    let arc0 = arc(a, from, to);
    let arc1 = arc(b, to, from);
    let l1 = line(arc0[3], arc1[0]);
    let l3 = line(arc1[3], arc0[0]);
    [arc0, l1, arc1, l3]
}

/// A quarter patch: the arc of circle `a` from `from` to `to`, a straight line, the arc `b` back.
#[allow(clippy::too_many_arguments)]
fn quarter(
    f: &mut Filler<'_, '_, '_>,
    ctx: &Ctx<'_>,
    a: Circle,
    b: Circle,
    from: V,
    to: V,
    inside: bool,
    ca: &Col,
    cb: &Col,
) {
    // The curves in circular order: 0 — the arc a, 1 — a straight line, 2 — the arc b, 3 — a
    // straight line; the vertex colours 0, 1 — `a`, 2, 3 — `b`. 'Inside' — the curve indices are
    // shifted by 1.
    let mut curves = quarter_curves(&a, &b, from, to);
    let mut cols = [ca.clone(), ca.clone(), cb.clone(), cb.clone()];
    if inside {
        curves.rotate_right(1);
        cols.rotate_right(1);
    }
    boundary(f, ctx, &curves, cols);
}

/// A patch by four curves in circular order (§6.1) — in `fixed`, the interior poles by Coons.
fn boundary(f: &mut Filler<'_, '_, '_>, ctx: &Ctx<'_>, curves: &[[V; 4]; 4], cols: [Col; 4]) {
    let fx = |v: V| ctx.fixed(v);
    let mut p = [[P::default(); 4]; 4];
    let [k0, k1, k2, k3] = curves;
    p[0][0] = fx(k0[0]);
    p[1][0] = fx(k0[1]);
    p[2][0] = fx(k0[2]);
    p[3][0] = fx(k0[3]);
    p[3][1] = fx(k1[1]);
    p[3][2] = fx(k1[2]);
    p[3][3] = fx(k1[3]);
    p[2][3] = fx(k2[1]);
    p[1][3] = fx(k2[2]);
    p[0][3] = fx(k2[3]);
    p[0][2] = fx(k3[1]);
    p[0][1] = fx(k3[2]);
    coons(&mut p);
    let [c0, c1, c2, c3] = cols;
    f.patch(&Patch {
        p,
        c: [[c0, c3], [c1, c2]],
    });
}

/// The tangent tube (§8.6): beyond the larger circle with its colour.
fn tangent(f: &mut Filler<'_, '_, '_>, ctx: &Ctx<'_>, c0: Circle, c1: Circle) {
    let (big, small) = if c0.r > c1.r { (c0, c1) } else { (c1, c0) };
    let r2 = ctx.cover_radius(c0.c);
    let (xb, yb, rb) = (big.c.0, big.c.1, big.r);
    let (xm, ym, rm) = (small.c.0, small.c.1, small.r);
    let col = f.colors.at(big.t);
    let piece = |f: &mut Filler<'_, '_, '_>, v: [V; 4], arc_last: bool| {
        tangent_piece(f, ctx, &col, (xb, yb), v, arc_last);
    };
    let q = |f: &mut Filler<'_, '_, '_>, k: V| {
        let sx = if k.0 >= xb { 1.0 } else { -1.0 };
        let sy = if k.1 >= yb { 1.0 } else { -1.0 };
        tangent_piece(
            f,
            ctx,
            &col,
            (xb, yb),
            [
                (xb + sx * rb, yb),
                (xb + sx * rb, k.1),
                (xb, k.1),
                (xb, yb + sy * rb),
            ],
            true,
        );
        tangent_piece(
            f,
            ctx,
            &col,
            (xb, yb),
            [k, (xb + sx * rb, k.1), (xb + sx * rb, yb), (k.0, yb)],
            false,
        );
    };
    if xm == xb || ym == yb {
        let ks: [V; 4] = if xm == xb && ym > yb {
            [
                (xb + r2, yb - r2),
                (xb - r2, yb - r2),
                (xb + r2, yb + rb),
                (xb - r2, yb + rb),
            ]
        } else if xm == xb {
            [
                (xb + r2, yb + r2),
                (xb - r2, yb + r2),
                (xb + r2, yb - rb),
                (xb - r2, yb - rb),
            ]
        } else if xm > xb {
            [
                (xb - r2, yb - r2),
                (xb - r2, yb + r2),
                (xb + rb, yb + r2),
                (xb + rb, yb - r2),
            ]
        } else {
            [
                (xb + r2, yb - r2),
                (xb + r2, yb + r2),
                (xb - rb, yb + r2),
                (xb - rb, yb - r2),
            ]
        };
        for k in ks {
            q(f, k);
        }
        return;
    }
    let sx = if xm >= xb { 1.0 } else { -1.0 };
    let sy = if ym >= yb { 1.0 } else { -1.0 };
    let quadrant = match (sx > 0.0, sy > 0.0) {
        (true, true) => 0,
        (false, true) => 1,
        (false, false) => 2,
        (true, false) => 3,
    };
    let t = (
        xb + (xm - xb) * rb / (rb - rm),
        yb + (ym - yb) * rb / (rb - rm),
    );
    let alpha = libm::asin(((ym - yb).abs() / (rb - rm)).min(1.0));
    let alpha2 = std::f64::consts::FRAC_PI_2 - alpha;
    let ix = xb + sx * rb / libm::cos(alpha);
    let ey = yb + sy * rb / libm::cos(alpha2);
    let mid = |a: V, b: V| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    // 1.
    piece(f, [t, mid(t, (ix, yb)), (ix, yb), (xb + sx * rb, yb)], true);
    // 2.
    if sx * (ix - xb) < r2 {
        q(f, (ix, yb - sy * r2));
        if quadrant <= 1 {
            let x2 = xb + sx * r2;
            // gs puts the bottom by `ym − r2` and leaves an empty band [yb − r2, ym − r2) (§8.6
            // item 2); by the standard the extension beyond the larger circle covers the whole side
            // of the tangent (ISO 32000-1 §8.7.4.5.4, NOTE 1) — the bottom by `yb`.
            let low = yb - sy * r2;
            if ym - r2 > ctx.rect[1] {
                f.by_standard = Some(STANDARD_TANGENT);
            }
            piece(
                f,
                [
                    (ix, yb),
                    (
                        x2,
                        yb - sy * (libm::cos(alpha) / libm::sin(alpha)) * (x2 - ix).abs(),
                    ),
                    (x2, low),
                    (ix, low),
                ],
                false,
            );
        } else {
            piece(
                f,
                [
                    (ix, yb),
                    (ix + sx * r2 * libm::tan(alpha), yb + r2),
                    (xb + sx * rb, yb + r2),
                    (xb + sx * rb, yb),
                ],
                false,
            );
        }
    } else {
        q(f, (xb + sx * r2, yb - sy * r2));
    }
    // 3.
    let mut y3 = yb - sy * r2;
    if quadrant == 2 && y3 < 0.0 {
        y3 = 0.0;
    }
    q(f, (xb - sx * r2, y3));
    // 4.
    let e = (xb, ey);
    let v1 = if quadrant == 2 {
        (e.0 + (e.0 - t.0) / 2.0, e.1 + (e.1 - t.1) / 2.0)
    } else {
        mid(t, e)
    };
    piece(f, [t, v1, e, (xb, yb + sy * rb)], true);
    // 5.
    if sy * (ey - yb) < r2 {
        q(f, (xb - sx * r2, ey));
        let iy = yb + sy * libm::tan(alpha2) * (r2 + (ix - xb).abs());
        piece(
            f,
            [
                (xb, yb + sy * rb),
                (xb, ey),
                (xb - sx * r2, iy),
                (xb - sx * r2, yb + sy * rb),
            ],
            false,
        );
    } else {
        q(f, (xb - sx * r2, yb + sy * r2));
    }
}

/// A tangent tube piece: four vertices in circular order, straight edges, for `arc_last` the edge
/// V3→V0 is an arc of the larger circle.
fn tangent_piece(
    f: &mut Filler<'_, '_, '_>,
    ctx: &Ctx<'_>,
    col: &Col,
    center: V,
    v: [V; 4],
    arc_last: bool,
) {
    let mut curves = [
        line(v[0], v[1]),
        line(v[1], v[2]),
        line(v[2], v[3]),
        line(v[3], v[0]),
    ];
    if arc_last {
        curves[3] = arc_between(center, v[3], v[0]);
    }
    boundary(
        f,
        ctx,
        &curves,
        [col.clone(), col.clone(), col.clone(), col.clone()],
    );
}

/// The tube arc case number (§19.3 item 3) by the relative position of the start `a`, the end `e`
/// and the centre `c`: 0–3 — quarters 0…3 clockwise, 4–7 — the same quarters counterclockwise.
fn arc_case(c: V, a: V, e: V) -> u8 {
    match (a.0 > e.0, a.1 > e.1) {
        (true, true) => {
            if e.1 >= c.1 {
                5
            } else {
                3
            }
        }
        (true, false) => {
            if e.0 >= c.0 {
                4
            } else {
                2
            }
        }
        (false, true) => {
            if a.0 >= c.0 {
                0
            } else {
                6
            }
        }
        (false, false) => {
            if a.0 >= c.0 {
                7
            } else {
                1
            }
        }
    }
}

/// An arc of a circle with the centre `c` from `a` to `e` (§8.6; the steps of §20.8 literally): ρ —
/// `sqrt(fma(dx, dx, dy·dy))`; case 0–7 ([`arc_case`]); the angles αA, αE, half of the inscribed
/// angle h (the difference × 0.5), the reference angle β and the signs I — by the table of §20.8,
/// with its oddities (for case 4 the guard is by `E.y = c.y`, for case 6 the numerators have
/// different signs); division without a guard, except the one indicated (`atan(±∞) = ±π/2`); D = ρ
/// / cos h; I = fma(±cos(β + h), D, c) (for case 5 — sin in x, cos in y); q = (tg h·ρ)/ρ, F =
/// (4/3)/(1 + √fma(q, q, 1)); the controls fma(−(A − I), F, A) and fma(−(E − I), F, E).
fn arc_between(c: V, a: V, e: V) -> [V; 4] {
    let rho = hyp(a.0 - c.0, a.1 - c.1);
    let half_pi = std::f64::consts::FRAC_PI_2;
    let guard = |zero: bool, num: f64, den: f64| {
        if zero { half_pi } else { libm::atan(num / den) }
    };
    let at = |num: f64, den: f64| libm::atan(num / den);
    // (αA, αE, β — αA or αE, sx, sy, sin/cos swapped)
    let case = arc_case(c, a, e);
    let (alpha_a, alpha_e, swap_h, sx, sy, swapped) = match case {
        0 => (
            guard(a.0 == c.0, a.1 - c.1, a.0 - c.0),
            at(e.1 - c.1, e.0 - c.0),
            true,
            1.0,
            1.0,
            false,
        ),
        1 => (
            at(a.1 - c.1, c.0 - a.0),
            guard(e.0 == c.0, e.1 - c.1, c.0 - e.0),
            false,
            -1.0,
            1.0,
            false,
        ),
        2 => (
            guard(a.0 == c.0, c.1 - a.1, c.0 - a.0),
            at(c.1 - e.1, c.0 - e.0),
            false,
            -1.0,
            -1.0,
            false,
        ),
        3 => (
            at(c.1 - a.1, a.0 - c.0),
            guard(e.0 == c.0, c.1 - e.1, e.0 - c.0),
            false,
            1.0,
            -1.0,
            false,
        ),
        4 => (
            at(a.1 - c.1, a.0 - c.0),
            guard(e.1 == c.1, e.1 - c.1, e.0 - c.0),
            false,
            1.0,
            1.0,
            false,
        ),
        5 => (
            at(c.0 - a.0, a.1 - c.1),
            guard(e.1 == c.1, c.0 - e.0, e.1 - c.1),
            false,
            -1.0,
            1.0,
            true,
        ),
        6 => (
            at(a.1 - c.1, c.0 - a.0),
            guard(e.0 == c.0, c.1 - e.1, c.0 - e.0),
            false,
            -1.0,
            -1.0,
            false,
        ),
        _ => (
            guard(a.0 == c.0, c.1 - a.1, a.0 - c.0),
            at(c.1 - e.1, e.0 - c.0),
            true,
            1.0,
            -1.0,
            false,
        ),
    };
    let (beta, h) = if swap_h {
        (alpha_e, (alpha_a - alpha_e) * 0.5)
    } else {
        (alpha_a, (alpha_e - alpha_a) * 0.5)
    };
    let d = rho / libm::cos(h);
    let (cs, sn) = (libm::cos(beta + h), libm::sin(beta + h));
    let (along_x, along_y) = if swapped { (sn, cs) } else { (cs, sn) };
    let ix = (sx * along_x).mul_add(d, c.0);
    let iy = (sy * along_y).mul_add(d, c.1);
    let q = (libm::tan(h) * rho) / rho;
    let f = (4.0 / 3.0) / (1.0 + q.mul_add(q, 1.0).sqrt());
    let control = |p: V| ((-(p.0 - ix)).mul_add(f, p.0), (-(p.1 - iy)).mul_add(f, p.1));
    [a, control(a), control(e), e]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn radial(c: [f32; 6]) -> Radial {
        Radial {
            c0: [c[0], c[1]],
            r0: f64::from(c[2]),
            c1: [c[3], c[4]],
            r1: f64::from(c[5]),
            domain: [0.0, 1.0],
            extend: [false, false],
        }
    }

    /// §19.3 item 3: the arc case by the table of the description — a quarter circle in each
    /// quarter clockwise (0–3) and counterclockwise (4–7); for a quarter the controls are at the
    /// distance κ·ρ from the ends along the tangents (π/2 at a zero denominator — at the end on the
    /// axis).
    #[test]
    fn arc_cases_by_table() {
        let c = (100.0, 100.0);
        let (top, right, bottom, left) =
            ((100.0, 110.0), (110.0, 100.0), (100.0, 90.0), (90.0, 100.0));
        for (case, a, e) in [
            (0, top, right),
            (1, left, top),
            (2, bottom, left),
            (3, right, bottom),
            (4, right, top),
            (5, top, left),
            (6, left, bottom),
            (7, bottom, right),
        ] {
            assert_eq!(arc_case(c, a, e), case, "{a:?} → {e:?}");
            let q = arc_between(c, a, e);
            // The tangent at A — along (E − c), at E — along (A − c).
            let want1 = (a.0 + (e.0 - c.0) * KAPPA, a.1 + (e.1 - c.1) * KAPPA);
            let want2 = (e.0 + (a.0 - c.0) * KAPPA, e.1 + (a.1 - c.1) * KAPPA);
            for (got, want) in [(q[1], want1), (q[2], want2)] {
                assert!(
                    (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9,
                    "case {case}: {got:?} vs {want:?}"
                );
            }
        }
    }

    /// §20.8: the describer's numbers (the reference order of fusions, macOS system math) — after
    /// the conversion to `fixed` (§1.1, the identity matrix): `atan`, `cos`, `sin`, `tan` of the
    /// `libm` crate may differ in the last bit.
    #[test]
    fn arc_by_numbers() {
        let unit = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let near = |got: f64, want: f64| {
            assert_eq!(
                to_fixed_saturated(&unit, got, 0.0).x,
                to_fixed_saturated(&unit, want, 0.0).x,
                "{got} vs {want}"
            );
        };
        for (c, a, e, want1, want2) in [
            (
                (100.0, 100.0),
                (130.0, 100.0),
                (100.0, 130.0),
                (130.0, 116.568_542_494_923_8),
                (116.568_542_494_923_8, 130.0),
            ),
            (
                (40.0, 50.0),
                (47.5, 53.0),
                (41.0, 58.0),
                (46.408_095_155_168_44, 55.729_762_112_078_89),
                (43.918_525_770_331_65, 57.644_815_485_030_264),
            ),
        ] {
            assert_eq!(arc_case(c, a, e), 4);
            let q = arc_between(c, a, e);
            assert_eq!((q[0], q[3]), (a, e));
            near(q[1].0, want1.0);
            near(q[1].1, want1.1);
            near(q[2].0, want2.0);
            near(q[2].1, want2.1);
        }
    }

    /// §20.8, the oddity of case 4: the guard is by `E.y = c.y`, the denominator — `E.x − c.x`; at
    /// `E.y = c.y` and `E.x ≠ c.x` the angle αE is π/2, not 0.
    #[test]
    fn arc_case_4_guard_by_y() {
        let (c, a, e) = ((0.0, 0.0), (10.0, -5.0), (5.0, 0.0));
        assert_eq!(arc_case(c, a, e), 4);
        let q = arc_between(c, a, e);
        // αA = atan(−0,5), αE = π/2: h = (π/2 − αA)/2, β = αA.
        let alpha_a = libm::atan(-5.0 / 10.0);
        let h = (std::f64::consts::FRAC_PI_2 - alpha_a) * 0.5;
        let rho = hyp(10.0, -5.0);
        let d = rho / libm::cos(h);
        let ix = libm::cos(alpha_a + h).mul_add(d, 0.0);
        let qq = (libm::tan(h) * rho) / rho;
        let f = (4.0 / 3.0) / (1.0 + qq.mul_add(qq, 1.0).sqrt());
        assert_eq!(q[1].0, (-(10.0 - ix)).mul_add(f, 10.0));
    }

    /// §19.3 item 1, the numbers of §20.7 item 3: the thirds of a straight line — `(2a + b)/3` and
    /// `(a + 2b)/3`, not `a + (b − a)/3`: at a = 45, b = 100 they diverge in the last bit.
    #[test]
    fn line_thirds_by_numbers() {
        let l = line((45.0, 0.0), (100.0, 0.0));
        assert_eq!(l[1].0, 63.333_333_333_333_336);
        assert_eq!(l[2].0, 81.666_666_666_666_67);
        assert_ne!(l[1].0, 45.0 + (100.0 - 45.0) / 3.0);
        assert_ne!(l[2].0, 45.0 + 2.0 * ((100.0 - 45.0) / 3.0));
    }

    /// §19.3 item 2, §20.7 item 4: the arc of circle 1 in the edges of a quarter — from its own
    /// start (`to` → `from`), not a reversed arc `from` → `to`; at c = (45, 100), r = 55 and the
    /// directions (0.6; 0.8), (−0.8; 0.6) they diverge in the last bit.
    #[test]
    fn circle_one_arc_from_its_start() {
        let c = |r: f64| Circle {
            c: (45.0, 100.0),
            r,
            t: 0.0,
        };
        let (from, to) = ((0.6, 0.8), (-0.8, 0.6));
        let curves = quarter_curves(&c(20.0), &c(55.0), from, to);
        let own = arc(&c(55.0), to, from);
        let mut reversed = arc(&c(55.0), from, to);
        reversed.reverse();
        assert_eq!(curves[2], own);
        assert_ne!(curves[2], reversed);
    }

    /// §8.2: a quarter arc — the start c + a·r, the controls c + a·r + b·r·κ and c + a·r·κ + b·r,
    /// the end c + b·r; in `fixed` at 72 ppi — §1.1.
    #[test]
    fn quarter_arc_poles() {
        let c = Circle {
            c: (100.0, 100.0),
            r: 10.0,
            t: 0.0,
        };
        let a = arc(&c, (1.0, 0.0), (0.0, 1.0));
        assert_eq!(a[0], (110.0, 100.0));
        // Fused (§18.5): one rounding per sum.
        assert_eq!(a[1], (110.0, 10.0f64.mul_add(KAPPA, 100.0)));
        assert_eq!(a[2], (10.0f64.mul_add(KAPPA, 100.0), 110.0));
        assert_eq!(a[3], (100.0, 110.0));
        let m = [1.0f32, 0.0, 0.0, -1.0, 0.0, 200.0];
        let fixed: Vec<P> = a
            .iter()
            .map(|&(x, y)| to_fixed_saturated(&m, x, y))
            .collect();
        // Y = trunc(y·(−1)·256) + trunc(200·256): each term is truncated separately.
        let y = 10.0f64.mul_add(KAPPA, 100.0);
        assert_eq!(
            fixed[1],
            P::new(110 * 256, (-y * 256.0).trunc() as i64 + 51200)
        );
        assert_eq!(fixed[3], P::new(100 * 256, 90 * 256));
    }

    /// §8.4 item 2: the range type in the cases 152, 154, 156, as §8.4 item 3 parses them.
    ///
    #[test]
    fn range_kinds() {
        let kind = |c: [f32; 6], rect: [f64; 4]| range_kind(&rect, &radial(c)).map(|k| k.0);
        // 152: the frame inside circle 0 — type 1.
        assert_eq!(
            kind(
                [100.0, 100.0, 50.0, 100.0, 100.0, 1000.0],
                [95.0, 95.0, 105.0, 105.0]
            ),
            Some(1)
        );
        // 154: the frame beyond circle 1 diagonally — type 8.
        assert_eq!(
            kind(
                [100.0, 100.0, 10.0, 100.0, 100.0, 50.0],
                [140.0, 140.0, 150.0, 150.0]
            ),
            Some(8)
        );
        // 156: the frame at the side beyond circle 1 — tangency not at a corner, type 1|4|8.
        assert_eq!(
            kind(
                [100.0, 100.0, 10.0, 100.0, 100.0, 50.0],
                [160.0, 95.0, 170.0, 105.0]
            ),
            Some(1 | 4 | 8)
        );
        // 158: the frame on the tube, the roots inside [0, 1] — a narrowed tube: bit 2 or 4,
        // without 1 and 8 (no extensions).
        let k = kind(
            [100.0, 100.0, 0.0, 100.0, 100.0, 400.0],
            [150.0, 95.0, 160.0, 105.0],
        );
        assert!(k.is_some_and(|k| k & 6 != 0 && k & 9 == 0), "{k:?}");
    }
}
