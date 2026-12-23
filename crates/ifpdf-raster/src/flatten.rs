//! Curve flattening (§3): the tolerance, the segment count 2^k, exact sampling with an end
//! correction along the tangent, and halving.

/// A point in `fixed` for counting: 32-bit values in 64 bits; in memory — 32 bits
/// (`outline::Stored`).
pub(crate) type FPoint = (i64, i64);

/// The tolerance in `fixed` by §3.1: flatness in `f32`, clamp 0.2…100, F = trunc₀(flatness·256) in
/// `f32`. An `i` above 1 has already been brought to 1 by the interpreter.
pub(crate) fn tolerance(flatness: f64) -> i64 {
    let mut v = flatness as f32;
    if v.is_nan() || v <= 0.2 {
        v = 0.2;
    }
    if v > 100.0 {
        v = 100.0;
    }
    (v * 256.0).trunc() as i64
}

/// flatness after the §3.1 clamp — for choosing the painting variant (§4.1).
pub(crate) fn clamped(flatness: f64) -> f32 {
    let v = flatness as f32;
    if v.is_nan() || v <= 0.2 {
        0.2
    } else if v > 100.0 {
        100.0
    } else {
        v
    }
}

/// |a − 2b + c| in the 32-bit arithmetic of `fixed`.
fn second(a: i64, b: i64, c: i64) -> u32 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    a.wrapping_sub(b.wrapping_mul(2))
        .wrapping_add(c)
        .unsigned_abs()
}

/// k by §3.2: 2^k segments are enough for the curve P₀…P₃ in `fixed`.
pub(crate) fn split_depth(p: &[FPoint; 4], f: i64) -> u32 {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *p;
    let mut f = f.clamp(0, i64::from(u32::MAX)) as u32;
    if (x3 - x0).abs() < 4096 && (y3 - y0).abs() < 4096 {
        f /= 2;
    }
    if f == 0 {
        let mut m = (x3 - x0).unsigned_abs().max((y3 - y0).unsigned_abs());
        let mut k = 1;
        while m > 256 {
            k += 1;
            m >>= 1;
        }
        return k;
    }
    let dx = second(x0, x1, x2).max(second(x1, x2, x3));
    let dy = second(y0, y1, y2).max(second(y1, y2, y3));
    let d = dx.wrapping_add(dy);
    let mut q = d.wrapping_sub(d / 4).wrapping_add(f).wrapping_sub(1) / f;
    let mut k = 0;
    while q > 1 {
        k += 1;
        q = q.wrapping_add(3) / 4;
    }
    k
}

/// The threshold of the exact-sampling coefficients: ⌊(2³¹ − 1)/6⌋ (§3.4 item 1).
const BIG: i64 = 357_913_941;

/// The midpoint of two integers for exact sampling: ⌈(u + v)/2⌉ (§3.4 item 1).
fn mid_ceil(u: FPoint, v: FPoint) -> FPoint {
    ((u.0 + v.0 + 1) >> 1, (u.1 + v.1 + 1) >> 1)
}

/// The midpoint for halving: ⌊(u + v)/2⌋ (§3.5).
fn mid_floor(u: FPoint, v: FPoint) -> FPoint {
    ((u.0 + v.0) >> 1, (u.1 + v.1) >> 1)
}

/// De Casteljau subdivision at the middle of the parameter with the midpoint `mid`.
fn halves(p: &[FPoint; 4], mid: fn(FPoint, FPoint) -> FPoint) -> ([FPoint; 4], [FPoint; 4]) {
    let [p0, p1, p2, p3] = *p;
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let m = mid(p012, p123);
    ([p0, p01, p012, m], [m, p123, p23, p3])
}

/// Coefficients per axis: c = 3(x₁ − x₀), b = 3(x₂ − x₁) − c, a = x₃ − x₀ − b − c.
fn coefficients(v0: i64, v1: i64, v2: i64, v3: i64) -> (i64, i64, i64) {
    let c = 3 * (v1 - v0);
    let b = 3 * (v2 - v1) - c;
    let a = v3 - v0 - b - c;
    (a, b, c)
}

/// Exact sampling (§3.4) of the curve `p` with 2^k segments: the polyline points after P₀ go to
/// `out`. Long curves are halved (item 1); a piece whose k became less than 0 is a segment to its
/// end (our own rule: in gs it stays a curve).
pub(crate) fn exact(p: &[FPoint; 4], k: i32, out: &mut impl FnMut(FPoint)) {
    if k < 0 {
        out(p[3]);
        return;
    }
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *p;
    let (ax, bx, cx) = coefficients(x0, x1, x2, x3);
    let (ay, by, cy) = coefficients(y0, y1, y2, y3);
    let big = [ax, bx, cx, ay, by, cy].iter().any(|v| v.abs() >= BIG);
    if k > 10 || big {
        let (left, right) = halves(p, mid_ceil);
        exact(&left, k - 1, out);
        exact(&right, k - 1, out);
        return;
    }
    let n: i64 = 1 << k;
    let shift = 3 * k as u32;
    let sample = |i: i64| -> FPoint {
        let at = |a: i64, b: i64, c: i64, v0: i64| {
            v0 + ((a * i * i * i + b * i * i * n + c * i * n * n) >> shift)
        };
        (at(ax, bx, cx, x0), at(ay, by, cy, y0))
    };
    let (p0, p1, p2, p3) = (p[0], p[1], p[2], p[3]);
    // F₁ and F_{n−1}; at k = 0 the polyline P₀ → A → B → P₃.
    let first = if n == 1 { p3 } else { sample(1) };
    let last = if n == 1 { p0 } else { sample(n - 1) };
    let toward = if first != p1 {
        p1
    } else if first != p2 {
        p2
    } else {
        last
    };
    let a = tangent(p0, toward, first);
    let (last, back) = if n == 1 { (a, a) } else { (last, a) };
    let toward = if last != p2 {
        p2
    } else if last != p1 {
        p1
    } else {
        back
    };
    let b = tangent(p3, toward, last);
    out(a);
    for i in 1..n {
        out(sample(i));
    }
    out(b);
    out(p3);
}

/// The end of `p`, shifted along the tangent towards `toward` (§3.4 item 3); `next` — the
/// neighbouring polyline point.
fn tangent(p: FPoint, toward: FPoint, next: FPoint) -> FPoint {
    let (c, d) = (toward.0 - p.0, toward.1 - p.1);
    let (u, v) = (next.0 - p.0, next.1 - p.1);
    if c == 0 && d == 0 {
        return p;
    }
    let along = |s: i64, dir: i64| s != 0 && s != dir && s.signum() == dir.signum();
    if c == 0 {
        let s = v.div_euclid(4);
        return if along(s, d) { (p.0, p.1 + s) } else { p };
    }
    if d == 0 {
        let s = u.div_euclid(4);
        return if along(s, c) { (p.0 + s, p.1) } else { p };
    }
    let (cf, df) = (c as f64, d as f64);
    let tau = (cf * u as f64 + df * v as f64) / (cf * cf + df * df);
    if tau > 0.0 {
        let tau = tau.min(1.0);
        let step = |w: f64| ((w * tau).trunc() as i64).div_euclid(4);
        (p.0 + step(cf), p.1 + step(df))
    } else {
        p
    }
}

/// The number of exact-sampling points after P₀ — the same subdivision decisions as in [`exact`],
/// in closed form: 2^k + 2 per piece, 1 per piece with k < 0. For counting before allocation (R11).
pub(crate) fn exact_count(p: &[FPoint; 4], k: i32) -> u64 {
    if k < 0 {
        return 1;
    }
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *p;
    let (ax, bx, cx) = coefficients(x0, x1, x2, x3);
    let (ay, by, cy) = coefficients(y0, y1, y2, y3);
    let big = [ax, bx, cx, ay, by, cy].iter().any(|v| v.abs() >= BIG);
    if k > 10 || big {
        let (left, right) = halves(p, mid_ceil);
        return exact_count(&left, k - 1).saturating_add(exact_count(&right, k - 1));
    }
    (1u64 << k) + 2
}

/// Halving with a floor (§3.5): 2^k segments, the points after P₀ go to `out`.
pub(crate) fn bisect(p: &[FPoint; 4], k: u32, out: &mut impl FnMut(FPoint)) {
    if k == 0 {
        out(p[3]);
        return;
    }
    let (left, right) = halves(p, mid_floor);
    bisect(&left, k - 1, out);
    bisect(&right, k - 1, out);
}

/// The largest k of a curve outside the `fixed` range that `f64` flattens (our own rule R4).
pub(crate) const FAR_K: u32 = 12;

/// k of a curve outside the range: the §3.2 formula in `f64` by pixels × 256, at most [`FAR_K`].
pub(crate) fn far_samples(p: &[(f64, f64); 4], f: i64) -> u32 {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *p;
    let second = |a: f64, b: f64, c: f64| ((a - 2.0 * b + c) * 256.0).abs();
    let d = second(x0, x1, x2).max(second(x1, x2, x3)) + second(y0, y1, y2).max(second(y1, y2, y3));
    let f = f.max(1) as f64;
    let mut q = ((d - (d / 4.0).floor() + f - 1.0) / f).floor();
    let mut k = 0;
    while q > 1.0 && k < FAR_K {
        k += 1;
        q = ((q + 3.0) / 4.0).floor();
    }
    k
}

/// A point of the curve in `f64` at parameter t.
pub(crate) fn far_point(p: &[(f64, f64); 4], t: f64) -> (f64, f64) {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = *p;
    let s = 1.0 - t;
    let (a, b, c, d) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
    (
        a * x0 + b * x1 + c * x2 + d * x3,
        a * y0 + b * y1 + c * y2 + d * y3,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(points: &[(f64, f64); 4]) -> [FPoint; 4] {
        points
            .map(|(x, y)| (crate::to_fixed(x), crate::to_fixed(y)))
            .map(|(x, y)| (i64::from(x), i64::from(y)))
    }

    /// The curve E15–E22 at 72 ppi: device y = 100 − y.
    fn e(x1: f64, h1: f64, x2: f64, h2: f64, x3: f64) -> [FPoint; 4] {
        fixed(&[(10.0, 70.0), (x1, 100.0 - h1), (x2, 100.0 - h2), (x3, 70.0)])
    }

    /// §3.2: moving a control point by 1/256 changes k (E15/E16 — 0 and 1, E17/E18 — 1 and 2,
    /// E19/E20 — 2 and 3); a chord of 16 pixels against 15.996 — the tolerance is half as large
    /// (E21 — k = 2, E22 — k = 1).
    #[test]
    fn k_follows_thresholds() {
        let f = tolerance(1.0);
        assert_eq!(f, 256);
        let pairs = [
            (31.33203125, 31.3359375, 0),
            (35.33203125, 35.3359375, 1),
            (51.33203125, 51.3359375, 2),
        ];
        for (low, high, k) in pairs {
            assert_eq!(split_depth(&e(30.0, low, 50.0, low, 70.0), f), k);
            assert_eq!(split_depth(&e(30.0, high, 50.0, high, 70.0), f), k + 1);
        }
        let e21 = fixed(&[
            (10.0, 50.0),
            (15.33203125, 45.0),
            (20.6640625, 45.0),
            (25.99609375, 50.0),
        ]);
        let e22 = fixed(&[
            (10.0, 50.0),
            (15.33333333, 45.0),
            (20.66666667, 45.0),
            (26.0, 50.0),
        ]);
        assert_eq!(split_depth(&e21, f), 2);
        assert_eq!(split_depth(&e22, f), 1);
    }

    /// §3.1: `0 i` and `0.2 i` — 0.2; `/FL 5` is not clamped to one; above 100 — 100.
    #[test]
    fn tolerance_clamps() {
        assert_eq!(tolerance(0.0), tolerance(0.2));
        assert_eq!(tolerance(0.2), 51);
        assert_eq!(tolerance(5.0), 1280);
        assert_eq!(tolerance(1000.0), 25600);
        assert_eq!(clamped(0.0), 0.2);
    }

    /// §3.4 item 2: the sample points are x₀ + ⌊(a·i³ + b·i²·n + c·i·n²)/n³⌋, the last one is P₃;
    /// on a straight line with equal steps the sampling is exact.
    #[test]
    fn exact_samples_straight_curve() {
        let p = [(0, 0), (256, 256), (512, 512), (768, 768)];
        let mut points = Vec::new();
        exact(&p, 2, &mut |q| points.push(q));
        // A, F1, F2, F3, B, P3.
        assert_eq!(points.len(), 6);
        assert_eq!(&points[1..4], &[(192, 192), (384, 384), (576, 576)]);
        assert_eq!(points[5], (768, 768));
        // A and B are on the tangent, ¼ of the projection of the neighbouring point.
        assert_eq!(points[0], (48, 48));
        assert_eq!(points[4], (768 - 48, 768 - 48));
        assert_eq!(exact_count(&p, 2), points.len() as u64);
    }

    /// §3.4 item 3 at C = 0: s = D — no shift (as in gs); otherwise a shift by ⌊V/4⌋.
    #[test]
    fn tangent_vertical() {
        assert_eq!(tangent((0, 0), (0, 400), (10, 400)), (0, 100));
        assert_eq!(tangent((0, 0), (0, 100), (5, 400)), (0, 0));
        assert_eq!(tangent((0, 0), (0, -400), (3, 400)), (0, 0));
        assert_eq!(tangent((0, 0), (0, 0), (3, 400)), (0, 0));
        // The general case: τ = (C·U + D·V)/(C² + D²), at most 1.
        assert_eq!(tangent((0, 0), (100, 100), (400, 400)), (25, 25));
        assert_eq!(tangent((0, 0), (100, 100), (-4, -4)), (0, 0));
    }

    /// §3.5: 2^k segments, midpoints with a floor.
    #[test]
    fn bisect_floors() {
        let p = [(0, 0), (1, 1), (2, 3), (5, 5)];
        let mut points = Vec::new();
        bisect(&p, 1, &mut |q| points.push(q));
        // P01 = (0,0), P12 = (1,2), P23 = (3,4); P012 = (0,1), P123 = (2,3); M = (1,2).
        assert_eq!(points, vec![(1, 2), (5, 5)]);
    }

    /// §3.4 item 1: k > 10 — halving, the segment count is preserved over the pieces.
    #[test]
    fn long_curve_splits() {
        let p = [(0, 0), (0, 1 << 20), (1 << 20, 1 << 20), (1 << 20, 0)];
        let mut count = 0u64;
        exact(&p, 12, &mut |_| count += 1);
        assert_eq!(count, exact_count(&p, 12));
        assert_eq!(count, 4 * ((1 << 10) + 2));
    }
}
