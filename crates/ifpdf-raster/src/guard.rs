//! Guard box: our own rule for edges with a point beyond ±2²³ pixels or not finite. gs has an
//! internal limit there: the point is silently clamped to 8,387,608.996 and the edge changes its
//! slope.
//!
//! The box is the page rectangle extended by 2^k pixels ([`FRAME_MARGIN`]) and lying inside ±2²³.
//! An edge inside the range goes into `fixed` without the box, as in gs. An edge with an end beyond
//! ±2²³ is split in `f64` at the box boundaries; each piece lies in one of nine regions and is
//! pressed to the box: inside — as is, left and right — to the vertical edge (the winding number of
//! the rows inside the box is preserved), above and below — to the horizontal edge (outside the
//! page rows — the same as dropping it, but the subpath stays connected). The intersection points
//! lie on the same line.

use crate::fixed::in_range;
use crate::path::DPoint;

/// The margin of the box past the page edge: 2^16 pixels.
pub const FRAME_MARGIN: f64 = 65_536.0;

/// The largest page side in pixels: the box fits within ±2²³ (R4, R11 — the `size` limit).
pub const MAX_SIDE: u32 = (1 << 23) - (1 << 16);

/// An infinite coordinate goes here: ±2¹⁰⁰; NaN — 0 (our own rule).
///
const HUGE: f64 = 1_267_650_600_228_229_401_496_703_205_376.0;

/// The box in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Frame {
    /// The box of a page `width` × `height` pixels; a side greater than [`MAX_SIDE`] gives `None`.
    pub fn new(width: u32, height: u32) -> Option<Frame> {
        if width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        Some(Frame {
            x0: -FRAME_MARGIN,
            y0: -FRAME_MARGIN,
            x1: f64::from(width) + FRAME_MARGIN,
            y1: f64::from(height) + FRAME_MARGIN,
        })
    }

    /// A point clamped to the box.
    pub(crate) fn clamp(&self, p: DPoint) -> DPoint {
        let (x, y) = sanitize(p);
        (x.clamp(self.x0, self.x1), y.clamp(self.y0, self.y1))
    }

    /// An edge `p → q` with an end outside the range: the points of the polyline after `clamp(p)`
    /// are the points where it crosses the box boundaries and `clamp(q)`, already clamped.
    ///
    /// The second coordinate of a crossing point is by the line equation ([`on_line`]) with a
    /// lossless numerator: with ends up to 2¹⁰⁰ pixels away, the share of the path up to the box
    /// line is indistinguishable from 1 or from ½, and a point computed as a share from the end
    /// would leave the line of the edge. The order of the points is by the coordinate that changes
    /// more along the edge: along the edge it is monotonic.
    pub(crate) fn clip(&self, p: DPoint, q: DPoint, out: &mut impl FnMut(DPoint)) {
        let (p, q) = (sanitize(p), sanitize(q));
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let along = |c: DPoint| {
            if dx.abs() >= dy.abs() {
                c.0 * dx.signum()
            } else {
                c.1 * dy.signum()
            }
        };
        // Intersections with the four lines of the box: the place along the edge and the point.
        let mut cuts: [(f64, DPoint); 4] = [(0.0, (0.0, 0.0)); 4];
        let mut count = 0;
        let lines = [
            (true, self.x0),
            (true, self.x1),
            (false, self.y0),
            (false, self.y1),
        ];
        for (vertical, v) in lines {
            let axis = |c: DPoint| if vertical { c.0 } else { c.1 };
            let (a, b) = (axis(p), axis(q));
            if (a - v) * (b - v) < 0.0 {
                let other = |c: DPoint| if vertical { c.1 } else { c.0 };
                let w = on_line(a, other(p), b, other(q), v);
                let point = if vertical { (v, w) } else { (w, v) };
                if let Some(slot) = cuts.get_mut(count) {
                    *slot = (along(point), point);
                    count += 1;
                }
            }
        }
        let cuts = cuts.get_mut(..count).unwrap_or_default();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, point) in cuts.iter() {
            out(self.clamp(*point));
        }
        out(self.clamp(q));
    }
}

/// The second coordinate of the point of a line through (a₁, o₁) and (a₂, o₂) when the first equals
/// v: (o₁·(a₂ − v) + o₂·(v − a₁)) / (a₂ − a₁), a₁ ≠ a₂. The numerator is lossless: differences — as
/// a sum of two `f64` ([`two_sum`]), products — as an exact pair through `mul_add`
/// ([`two_product`]), eight terms — by an exact expansion ([`exact_sum`]); one rounding of the
/// numerator, one of the denominator and one of the quotient. The error is a few ε of the value
/// itself, not of the end coordinates.
fn on_line(a1: f64, o1: f64, a2: f64, o2: f64, v: f64) -> f64 {
    let (d2, e2) = two_sum(a2, -v);
    let (d1, e1) = two_sum(v, -a1);
    let [p1, p2, p3, p4] = [(o1, d2), (o1, e2), (o2, d1), (o2, e1)].map(|(x, y)| two_product(x, y));
    let mut terms = [p1.0, p1.1, p2.0, p2.1, p3.0, p3.1, p4.0, p4.1];
    exact_sum(&mut terms) / (a2 - a1)
}

/// s + e = a + b exactly (Knuth, TwoSum).
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bv = s - a;
    let av = s - bv;
    (s, (a - av) + (b - bv))
}

/// p + e = a·b exactly, while there is no overflow or underflow: e = fma(a, b, −p).
fn two_product(a: f64, b: f64) -> (f64, f64) {
    let p = a * b;
    (p, a.mul_add(b, -p))
}

/// A sum of terms with one rounding at the end: TwoSum passes from left to right until the
/// expansion stops changing (distillation), then addition from the least significant to the most.
/// The passes number no more than the terms plus a reserve: each pass leaves the most significant
/// part of the sum in the last term.
fn exact_sum(terms: &mut [f64]) -> f64 {
    for _ in 0..64 {
        let mut changed = false;
        for i in 1..terms.len() {
            if let (Some(&a), Some(&b)) = (terms.get(i - 1), terms.get(i)) {
                let (s, e) = two_sum(a, b);
                if s != b || e != a {
                    changed = true;
                }
                if let Some(slot) = terms.get_mut(i - 1) {
                    *slot = e;
                }
                if let Some(slot) = terms.get_mut(i) {
                    *slot = s;
                }
            }
        }
        if !changed {
            break;
        }
    }
    terms.iter().fold(0.0, |sum, &t| sum + t)
}

/// The coordinates the box computes with: ±∞ — ±2¹⁰⁰, NaN — 0; finite ones as is, so that the edge
/// does not change its line.
fn sanitize(p: DPoint) -> DPoint {
    let fix = |v: f64| {
        if v.is_nan() {
            0.0
        } else if v.is_infinite() {
            v.signum() * HUGE
        } else {
            v
        }
    };
    (fix(p.0), fix(p.1))
}

/// The point is in the `fixed` working range and finite.
pub(crate) fn inside(p: DPoint) -> bool {
    in_range(p.0) && in_range(p.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixed::FIXED_LIMIT;

    fn clip(frame: &Frame, p: DPoint, q: DPoint) -> Vec<DPoint> {
        let mut out = vec![frame.clamp(p)];
        frame.clip(p, q, &mut |point| out.push(point));
        out
    }

    #[test]
    fn frame_fits_fixed_range() {
        let frame = Frame::new(MAX_SIDE, MAX_SIDE).unwrap();
        assert!(inside((frame.x1 - 1e-9, frame.y1 - 1e-9)));
        // The box edge of the largest page is exactly 2²³: in `fixed` it is 2³¹ − 1, closer by
        // 1/256 pixel, 2¹⁶ pixels from the page.
        assert_eq!(frame.x1, FIXED_LIMIT);
        assert_eq!(crate::fixed::to_fixed(frame.x1), i32::MAX);
        assert_eq!(Frame::new(MAX_SIDE + 1, 1), None);
    }

    /// An edge to the right beyond ±2²³: the part inside is on the same line, the part further
    /// right — on the vertical edge, at the same height.
    #[test]
    fn right_part_goes_to_vertical_edge() {
        let frame = Frame::new(100, 100).unwrap();
        let p = (50.0, 10.0);
        let q = (1.6e7, 60_010.0);
        let out = clip(&frame, p, q);
        let edge = frame.x1;
        let t = (edge - p.0) / (q.0 - p.0);
        assert_eq!(out, vec![p, (edge, p.1 + (q.1 - p.1) * t), (edge, q.1)]);
        // The edge goes past a corner: first the right edge, then the bottom one — already pressed
        // to the corner.
        let out = clip(&frame, p, (1.6e7, 8e6));
        assert_eq!(out[1].0, frame.x1);
        assert!(out[1].1 < frame.y1);
        assert_eq!(out[2], (frame.x1, frame.y1));
        assert_eq!(*out.last().unwrap(), (frame.x1, frame.y1));
    }

    /// Non-finite ends — no panic, ±∞ behaves as a very distant point.
    #[test]
    fn non_finite_points() {
        let frame = Frame::new(100, 100).unwrap();
        let out = clip(&frame, (50.0, 50.0), (f64::INFINITY, 50.0));
        assert_eq!(out, vec![(50.0, 50.0), (frame.x1, 50.0), (frame.x1, 50.0)]);
        let out = clip(&frame, (f64::NAN, f64::NEG_INFINITY), (50.0, 50.0));
        assert_eq!(out[0], (0.0, frame.y0));
        assert_eq!(*out.last().unwrap(), (50.0, 50.0));
    }
}
