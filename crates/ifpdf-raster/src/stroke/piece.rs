//! A segment piece: a polygon with a start and an end (§7.1), line caps (§6), joins and the miter
//! limit (§7.2, §7.4), the contour 'under the join' (§7.3). The points are `fixed` in `i64`, the
//! products — exactly in `i128` or in `f64`, as in the text.

use super::geom::{Matrix, P, add, fma, neg, sub, trunc};
use super::{Cap, Join, STROKE_WIDTH};
use crate::fixed::FIXED_LIMIT;
use crate::limits::Error;
use crate::path::{Item, Subpath};

/// κ of a quarter arc (§6).
const KAPPA: f64 = 0.552_284_749_830_793_3;

/// A stroke segment after adjustment (§3, §5): the ends, the width vectors, the vector (for a 'dash
/// segment' — the tangent), the marks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub(crate) o: P,
    pub(crate) e: P,
    pub(crate) c: P,
    pub(crate) p: P,
    pub(crate) u: P,
    pub(crate) thin: bool,
    /// 'Not first' (§7.3, §9.2).
    pub(crate) nf: bool,
    /// 'From a curve' (§11.1 item 2).
    pub(crate) some: bool,
    /// The axis across it where it is placed by itself ([`super::grid::Placer`]).
    pub(crate) across: Option<usize>,
}

/// The start of a piece (§2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Start {
    Cap,
    Butt,
}

/// The end of a piece — a vertex (§2, §7.3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum End {
    /// There is no next segment: the end of the line.
    Cap,
    /// The vertex `3 j`: the end of the line.
    NoJoin,
    /// The next one is thin: a flat butt end.
    Butt,
    /// A join of the given type (for a 'not first' next one — a 'curve join').
    Join(Join),
    /// Both 'not first': the round join arc (§7.3 item 5).
    Arc,
}

/// A piece contour element.
#[derive(Clone, Copy, Debug)]
enum Elem {
    Line(P),
    Curve(P, P, P),
}

/// Piece contours: at most two closed subpaths.
#[derive(Default)]
pub(crate) struct Outline {
    subs: Vec<(P, Vec<Elem>)>,
}

impl Outline {
    fn move_to(&mut self, p: P) {
        self.subs.push((p, Vec::with_capacity(8)));
    }

    fn line_to(&mut self, p: P) {
        if let Some((_, items)) = self.subs.last_mut() {
            items.push(Elem::Line(p));
        }
    }

    fn curve_to(&mut self, a: P, b: P, c: P) {
        if let Some((_, items)) = self.subs.last_mut() {
            items.push(Elem::Curve(a, b, c));
        }
    }

    /// The rectangle `[x0, y0, x1, y1]`, wound as the pieces are (`r0`: [`Shape::r0`]).
    pub(crate) fn block([x0, y0, x1, y1]: [i64; 4], r0: bool) -> Outline {
        let (first, second) = if r0 {
            ((x0, y1), (x1, y0))
        } else {
            ((x1, y0), (x0, y1))
        };
        let mut out = Outline::default();
        out.move_to((x0, y0));
        for q in [first, (x1, y1), second] {
            out.line_to(q);
        }
        out
    }

    /// Contour points.
    fn points(&self) -> impl Iterator<Item = P> + '_ {
        self.subs.iter().flat_map(|(start, items)| {
            std::iter::once(*start).chain(items.iter().flat_map(|item| {
                match *item {
                    Elem::Line(p) => [Some(p), None, None],
                    Elem::Curve(a, b, c) => [Some(a), Some(b), Some(c)],
                }
                .into_iter()
                .flatten()
            }))
        })
    }

    /// The number of subpaths.
    pub(crate) fn subpaths_len(&self) -> usize {
        self.subs.len()
    }

    /// The box of the contour points (with the control points of curves) in `fixed`: `[x0, y0, x1,
    /// y1]`; an empty contour — `None`.
    pub(crate) fn bounds(&self) -> Option<[i64; 4]> {
        self.points().fold(None, |f, (x, y)| {
            Some(match f {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            })
        })
    }

    /// A piece corner beyond the gs working range ±2²³ px.
    pub(crate) fn beyond(&self) -> bool {
        let limit = (FIXED_LIMIT * 256.0) as i64;
        self.points()
            .any(|(x, y)| !(-limit..limit).contains(&x) || !(-limit..limit).contains(&y))
    }

    //
    //
    pub(crate) fn edges(&self, tolerance: i64) -> u64 {
        let limit = (FIXED_LIMIT * 256.0) as i64;
        let mut total: u64 = 0;
        for (start, items) in &self.subs {
            let mut at = *start;
            total = total.saturating_add(2);
            for item in items {
                match *item {
                    Elem::Line(p) => {
                        total = total.saturating_add(1);
                        at = p;
                    }
                    Elem::Curve(a, b, c) => {
                        let q = [at, a, b, c];
                        let near = q.iter().all(|p| {
                            (-limit..limit).contains(&p.0) && (-limit..limit).contains(&p.1)
                        });
                        let n = if near {
                            let k = crate::flatten::split_depth(&q, tolerance);
                            crate::flatten::exact_count(&q, k as i32)
                        } else {
                            (1 << crate::flatten::FAR_K) + 2
                        };
                        total = total.saturating_add(n);
                        at = c;
                    }
                }
            }
        }
        total
    }

    /// The contour for recording ([`super::record`]): points in `fixed` (1/256 pixel), as is.
    pub(crate) fn snapshot(&self) -> Vec<super::record::Contour> {
        use super::record::{Contour, Element};
        self.subs
            .iter()
            .map(|(start, items)| Contour {
                start: *start,
                items: items
                    .iter()
                    .map(|item| match *item {
                        Elem::Line(p) => Element::Line(p),
                        Elem::Curve(a, b, c) => Element::Curve(a, b, c),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Device subpaths: the point `v/256` of a pixel, all closed.
    pub(crate) fn subpaths(self) -> Vec<Subpath> {
        let px = |p: P| (p.0 as f64 / 256.0, p.1 as f64 / 256.0);
        self.subs
            .into_iter()
            .map(|(start, items)| Subpath {
                start: px(start),
                items: items
                    .into_iter()
                    .map(|item| match item {
                        Elem::Line(p) => Item::Line(px(p)),
                        Elem::Curve(a, b, c) => Item::Curve(px(a), px(b), px(c)),
                    })
                    .collect(),
                closed: true,
            })
            .collect()
    }
}

/// The constants of a piece of one stroke.
pub(crate) struct Shape<'m> {
    pub(crate) matrix: &'m Matrix,
    pub(crate) cap: Cap,
    pub(crate) check: f32,
    pub(crate) r0: bool,
}

/// A tangent rotation by 90° (§7.2 item 1).
fn rot90(t: P, r0: bool) -> P {
    if r0 { (t.1, -t.0) } else { (-t.1, t.0) }
}

fn dot(a: P, b: P) -> i128 {
    i128::from(a.0) * i128::from(b.0) + i128::from(a.1) * i128::from(b.1)
}

/// The intersection of the lines `(x, d1)` and `(n, d2)` (§7.4): the shift from `x` along `d1` in
/// `f64` before truncation; no intersection — `None`. The `fixed` products — exactly in `i128`,
/// then one rounding in `f64`: the same as the fused product in gs while the factors are exact
/// (§0.1).
fn intersect(x: P, d1: P, n: P, d2: P) -> Option<(f64, f64)> {
    let w = i128::from;
    let den = w(d1.0) * w(d2.1) - w(d2.0) * w(d1.1);
    let (dx, dy) = (w(n.0) - w(x.0), w(n.1) - w(x.1));
    let lim = den.abs().saturating_mul(2_147_483_647);
    if dx.abs() >= lim || dy.abs() >= lim {
        return None;
    }
    let f = (w(d2.1) * dx - w(d2.0) * dy) as f64 / den as f64;
    // NaN is also 'no intersection'.
    if f.is_nan() || f < 0.0 {
        return None;
    }
    let ok = if w(d1.1) * dx >= w(d1.0) * dy {
        den >= 0
    } else {
        den < 0
    };
    ok.then_some((f * d1.0 as f64, f * d1.1 as f64))
}

fn shifted(x: P, off: (f64, f64)) -> P {
    add(x, (trunc(off.0), trunc(off.1)))
}

/// R13 item 3: a shift of the intersection point (the miter extension, an arc midpoint, a contour
/// corner 'under the join') over 2⁴⁰ px — the `stroke_width` limit before the fill; so the piece
/// points stay within ±2⁴⁹ `fixed` and the differences do not overflow.
fn reach(off: (f64, f64)) -> Result<(), Error> {
    let reach = off.0.abs().max(off.1.abs()) / 256.0;
    if reach.is_nan() || reach > STROKE_WIDTH {
        return Err(Error::Limit {
            what: "stroke_width",
            need: reach.min(u64::MAX as f64) as u64,
            limit: STROKE_WIDTH as u64,
        });
    }
    Ok(())
}

/// The difference `a − b` in `f64` without overflow.
fn diff(a: i64, b: i64) -> f64 {
    (i128::from(a) - i128::from(b)) as f64
}

/// A quarter arc from the current point `a` to `b` with the angle `k` (§6).
fn quarter(o: &mut Outline, a: P, b: P, k: P) {
    let step = |from: P| {
        add(
            from,
            (
                trunc(diff(k.0, from.0) * KAPPA),
                trunc(diff(k.1, from.1) * KAPPA),
            ),
        )
    };
    o.curve_to(step(a), step(b), b);
}

/// A join arc point with the tangent.
type Tangent = (P, P);

/// A join arc with the centre `e` from `a` (tangent `ta`) to `b` (tangent `tb`), the radius vector
/// `p` (§7.2). The current point is `a`.
fn pie(
    o: &mut Outline,
    (mut a, mut ta): Tangent,
    (b, tb): Tangent,
    e: P,
    p: P,
    r0: bool,
) -> Result<(), Error> {
    if dot(ta, tb) > 0 {
        let a2 = add(e, ta);
        quarter(o, a, a2, add(a, ta));
        a = a2;
        ta = rot90(ta, r0);
    }
    let Some(off) = intersect(a, ta, b, tb) else {
        o.line_to(b);
        return Ok(());
    };
    reach(off)?;
    let m = shifted(a, off);
    let am = (
        i128::from(a.0) - i128::from(m.0),
        i128::from(a.1) - i128::from(m.1),
    );
    let d2 = (am.0 * am.0 + am.1 * am.1) as f64 / (dot(p, p) as f64);
    let f = (4.0 / 3.0) / (1.0 + (1.0 + d2).sqrt());
    let step = |from: P| {
        add(
            from,
            (trunc(diff(m.0, from.0) * f), trunc(diff(m.1, from.1) * f)),
        )
    };
    o.curve_to(step(a), step(b), b);
    Ok(())
}

/// The start of a piece as a line end at `o` (extension `−c`) (§6).
fn cap_start(out: &mut Outline, o: P, p: P, c: P, cap: Cap) {
    let (oco, oce) = (add(o, p), sub(o, p));
    match cap {
        Cap::Butt => {
            out.move_to(oco);
            out.line_to(oce);
        }
        Cap::Square => {
            out.move_to(sub(oco, c));
            out.line_to(sub(oce, c));
        }
        Cap::Triangle => {
            out.move_to(oco);
            out.line_to(sub(o, c));
            out.line_to(oce);
        }
        Cap::Round => {
            out.move_to(oco);
            let t = sub(o, c);
            quarter(out, oco, t, sub(oco, c));
            quarter(out, t, oce, sub(oce, c));
        }
    }
}

/// A line end at `e` (extension `+c`) (§6).
fn cap_end(out: &mut Outline, e: P, p: P, c: P, cap: Cap) {
    let (eco, ece) = (sub(e, p), add(e, p));
    match cap {
        Cap::Butt => {
            out.line_to(eco);
            out.line_to(ece);
        }
        Cap::Square => {
            out.line_to(add(eco, c));
            out.line_to(add(ece, c));
        }
        Cap::Triangle => {
            out.line_to(eco);
            out.line_to(add(e, c));
            out.line_to(ece);
        }
        Cap::Round => {
            out.line_to(eco);
            let t = add(e, c);
            quarter(out, eco, t, add(eco, c));
            quarter(out, t, ece, add(ece, c));
        }
    }
}

/// The sharp join check (§7.4 items 1–5): `x` and `n` — the outer corners of this and the next one.
fn miter_ok(s: &Seg, next: &Seg, shape: &Shape<'_>, x: P, n: P) -> bool {
    if x.0 >> 7 == n.0 >> 7 && x.1 >> 7 == n.1 >> 7 {
        return false;
    }
    let m = shape.matrix;
    let (u1, u2, ccw) = if m.uniform {
        let (u1, u2) = (
            (s.u.0 as f64, s.u.1 as f64),
            (next.u.0 as f64, next.u.1 as f64),
        );
        let (p, p2) = (s.p, next.p);
        (u1, u2, p.0 as f64 * p2.1 as f64 > p2.0 as f64 * p.1 as f64)
    } else {
        let u1 = m.inverse(s.u.0 as f64, s.u.1 as f64);
        let u2 = m.inverse(next.u.0 as f64, next.u.1 as f64);
        (u1, u2, u1.0 * u2.1 > u2.0 * u1.1)
    };
    let mut num = fma(-u1.1, u2.0, u1.0 * u2.1);
    let mut den = -fma(u1.1, u2.1, u1.0 * u2.0);
    if !ccw {
        num = -num;
    }
    if num == 0.0 && den == 0.0 {
        return false;
    }
    if den < 0.0 {
        num = -num;
        den = -den;
    }
    let dc = den * f64::from(shape.check);
    if shape.check > 0.0 {
        num < 0.0 || num >= dc
    } else {
        num < 0.0 && num >= dc
    }
}

/// Whether the join of `s` with `next` keeps its sharp corner ([`miter_ok`]).
pub(crate) fn mitred(s: &Seg, next: &Seg, shape: &Shape<'_>) -> bool {
    let left = s.p.0 as f64 * next.p.1 as f64 > next.p.0 as f64 * s.p.1 as f64;
    let (x, n) = if left != shape.r0 {
        (sub(s.e, s.p), sub(next.o, next.p))
    } else {
        (add(s.e, s.p), add(next.o, next.p))
    };
    miter_ok(s, next, shape, x, n)
}

/// The edge direction for the bevel point (§7.4): a short one (`|d.x| + |d.y| < 16`) — the segment
/// vector multiplied in `f32` by `65536 / max(|u.x|, |u.y|)`.
fn direction(d: P, u: P, negate: bool) -> P {
    if d.0.unsigned_abs().saturating_add(d.1.unsigned_abs()) < 16 && u != (0, 0) {
        let k = 65_536.0f32 / (u.0.unsigned_abs().max(u.1.unsigned_abs()) as f32);
        let v = (
            trunc(f64::from(u.0 as f32 * k)),
            trunc(f64::from(u.1 as f32 * k)),
        );
        return if negate { neg(v) } else { v };
    }
    d
}

/// The polygon of the piece `s` with the next segment `next` (§7.1, §7.2).
pub(crate) fn build(
    out: &mut Outline,
    s: &Seg,
    next: Option<&Seg>,
    start: Start,
    end: End,
    shape: &Shape<'_>,
) -> Result<(), Error> {
    let (o, e, c, p) = (s.o, s.e, s.c, s.p);
    match start {
        Start::Cap => cap_start(out, o, p, c, shape.cap),
        Start::Butt => {
            out.move_to(add(o, p));
            out.line_to(sub(o, p));
        }
    }
    let (eco, ece) = (sub(e, p), add(e, p));
    let (jt, next) = match (end, next) {
        (End::Join(jt), Some(next)) => (Some(jt), next),
        (End::Arc, Some(next)) => (None, next),
        (End::Butt, _) => {
            out.line_to(eco);
            out.line_to(ece);
            return Ok(());
        }
        _ => {
            cap_end(out, e, p, c, shape.cap);
            return Ok(());
        }
    };
    let (no, p2, c2) = (next.o, next.p, next.c);
    let (noco, noce) = (add(no, p2), sub(no, p2));
    let l = p.0 as f64 * p2.1 as f64;
    let r = p2.0 as f64 * p.1 as f64;
    let ccw = (l > r) != shape.r0;
    if matches!(jt, None | Some(Join::Round)) {
        out.line_to(eco);
        if l == r {
            if jt.is_some() && dot(p, p2) < 0 {
                let t = add(e, c);
                quarter(out, eco, t, add(eco, c));
                quarter(out, t, ece, add(ece, c));
            } else {
                out.line_to(ece);
            }
        } else if ccw {
            if eco == noce {
                out.line_to(ece);
            } else {
                pie(out, (eco, c), (noce, neg(c2)), e, p, shape.r0)?;
                out.line_to(e);
                out.line_to(ece);
            }
        } else {
            out.line_to(e);
            out.line_to(noco);
            if noco != ece {
                pie(out, (noco, neg(c2)), (ece, c), e, p, shape.r0)?;
            }
        }
        return Ok(());
    }
    let (x, n) = if ccw { (eco, noce) } else { (ece, noco) };
    if jt == Some(Join::Triangle) {
        let t = add(sub(x, no), n);
        let points = if ccw {
            [eco, t, noce, no, ece]
        } else {
            [eco, no, noco, t, ece]
        };
        for q in points {
            out.line_to(q);
        }
        return Ok(());
    }
    let mut corner = x;
    if jt == Some(Join::Miter) && miter_ok(s, next, shape, x, n) {
        let d1 = direction(c, s.u, false);
        let d2 = direction(neg(c2), next.u, true);
        if let Some(off) = intersect(x, d1, n, d2) {
            // R13 item 3: the miter extension over 2⁴⁰ px — the limit before the fill.
            reach(off)?;
            corner = shifted(x, off);
        }
    }
    let points = if ccw {
        [corner, noce, no, ece]
    } else {
        [eco, no, noco, corner]
    };
    for q in points {
        out.line_to(q);
    }
    Ok(())
}

/// The contour 'under the join' (§7.3): the second closed subpath of the piece.
pub(crate) fn under(out: &mut Outline, s: &Seg, next: &Seg, r0: bool) -> Result<(), Error> {
    let (o, e, c, p) = (s.o, s.e, s.c, s.p);
    let (ne, p2, c2) = (next.e, next.p, next.c);
    let l = p.0 as f64 * p2.1 as f64;
    let r = p2.0 as f64 * p.1 as f64;
    if l == r {
        return Ok(());
    }
    if (l > r) != r0 {
        let (oco, nece) = (add(o, p), add(ne, p2));
        let Some(off) = intersect(oco, neg(p), nece, neg(p2)) else {
            return Ok(());
        };
        reach(off)?;
        out.move_to(shifted(oco, off));
        out.line_to(oco);
        pie(out, (oco, neg(c)), (nece, c2), e, p, r0)
    } else {
        let (oce, neco) = (sub(o, p), sub(ne, p2));
        let Some(off) = intersect(oce, p, neco, p2) else {
            return Ok(());
        };
        reach(off)?;
        out.move_to(shifted(oce, off));
        out.line_to(neco);
        pie(out, (neco, c2), (oce, neg(c)), e, p, r0)
    }
}

/// What the pen sweeps between two chords of one curve on the inside of the turn: where its inner
/// corner goes back by more than the piece is long, the two pieces leave a triangle between them
/// open, from the vertex to both inner corners. One more subpath, wound as the piece.
pub(crate) fn swept(out: &mut Outline, s: &Seg, next: &Seg) {
    let cross = |a: P, b: P| i128::from(a.0) * i128::from(b.1) - i128::from(b.0) * i128::from(a.1);
    let (e, p, p2) = (s.e, s.p, next.p);
    let (back, along) = (sub(p2, p), sub(e, s.o));
    let turn = cross(p, p2);
    if turn == 0 || dot(back, back) <= dot(along, along) {
        return;
    }
    // Whether the piece, `o + p`, `o - p`, then along, is wound as the curve turns: then `+p` is the
    // side it turns to.
    let same = (turn > 0) == (cross(along, p) > 0);
    out.move_to(e);
    if same {
        out.line_to(add(e, p));
        out.line_to(add(next.o, p2));
    } else {
        out.line_to(sub(next.o, p2));
        out.line_to(sub(e, p));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §7.4: at `2 M` `check` = 1.7320508; `tg φ` = 44340/25600 — a bevel, 44341/25600 — sharp.
    #[test]
    fn miter_threshold_at_2m() {
        let check = super::super::geom::miter_bound(2.0);
        assert_eq!(check, 1.732_050_8);
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let shape = Shape {
            matrix: &m,
            cap: Cap::Butt,
            check,
            r0: true,
        };
        // u1 along x, u2 at an angle φ to −u1: tg φ = y/x.
        let seg = |u: P| {
            let (c, p, _) = m.vectors(1.0, u, true);
            Seg {
                o: (0, 0),
                e: u,
                c,
                p,
                u,
                thin: false,
                nf: false,
                some: false,
                across: None,
            }
        };
        let s = seg((25_600, 0));
        for (y, sharp) in [(44_340, false), (44_341, true)] {
            let n = seg((-25_600, y));
            assert_eq!(miter_ok(&s, &n, &shape, (0, 0), (10_000, 10_000)), sharp);
        }
    }

    /// Extreme points and widths (up to ±2⁶³), almost parallel edges — no panic, also in debug;
    /// the result is a piece or the `stroke_width` limit.
    #[test]
    fn extreme_points_do_not_overflow() {
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut limits = 0;
        for i in 0..24_000u64 {
            let bits = 40 + (i % 24) as u32;
            let mut v = |bits: u32| {
                let r = next();
                let mag = (r >> (64 - bits)) as i64;
                if r >> 63 == 1 { -mag } else { mag }
            };
            let (e, c, o, ne) = (
                (v(bits), v(bits)),
                (v(bits), v(bits)),
                (v(bits), v(bits)),
                (v(bits), v(bits)),
            );
            let c2 = (
                c.0.saturating_add(v(bits - 20)),
                c.1.saturating_add(v(bits - 20)),
            );
            let no = (
                e.0.saturating_add(v(bits - 10)),
                e.1.saturating_add(v(bits - 10)),
            );
            let s = Seg {
                o,
                e,
                c,
                p: (c.1, c.0.saturating_neg()),
                u: c,
                thin: false,
                nf: true,
                some: true,
                across: None,
            };
            let n = Seg {
                o: no,
                e: ne,
                c: c2,
                p: (c2.1, c2.0.saturating_neg()),
                u: c2,
                thin: false,
                nf: true,
                some: true,
                across: None,
            };
            for (start, end, cap) in [
                (Start::Butt, End::Arc, Cap::Round),
                (Start::Cap, End::Join(Join::Round), Cap::Round),
                (Start::Butt, End::Join(Join::Miter), Cap::Square),
                (Start::Cap, End::Join(Join::Triangle), Cap::Triangle),
                (Start::Cap, End::Cap, Cap::Round),
            ] {
                let shape = Shape {
                    matrix: &m,
                    cap,
                    check: 1e6,
                    r0: true,
                };
                let mut out = Outline::default();
                let got = build(&mut out, &s, Some(&n), start, end, &shape)
                    .and_then(|()| under(&mut out, &s, &n, true));
                if let Err(Error::Limit { what, .. }) = got {
                    assert_eq!(what, "stroke_width");
                    limits += 1;
                }
                let _ = (out.beyond(), out.edges(256));
            }
        }
        assert!(limits > 0);
    }

    /// Intersection: perpendicular edges meet at a corner.
    #[test]
    fn intersect_meets_at_corner() {
        let off = intersect((0, 256), (256, 0), (1280, 1280), (0, -256)).unwrap();
        assert_eq!(shifted((0, 256), off), (1280, 256));
        assert_eq!(intersect((0, 0), (256, 0), (0, 256), (256, 0)), None);
    }
}
