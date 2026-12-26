//! The matrix kind and the width on the device, the thin line threshold (§4.1), the reference
//! arithmetic (§0.1): points — `fixed` in `i64`.

/// A point or vector in `fixed` (1/256 pixel). Inside the gs working range the values are 32-bit,
/// as in gs; beyond it — our own rule R13 (up to ~2⁴⁹).
pub(crate) type P = (i64, i64);

/// `fma32(a, b, c)` §0.1: `a·b + c` with one rounding to f32.
pub(crate) fn fma32(a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

/// `fma(a, b, c)` §0.1: `a·b + c` with one rounding in `double`.
pub(crate) fn fma(a: f64, b: f64, c: f64) -> f64 {
    a.mul_add(b, c)
}

/// Vector length §0.1: `sqrt(fma(x, x, y·y))` — `y·y` is rounded, `x·x` is not.
pub(crate) fn len(x: f64, y: f64) -> f64 {
    fma(x, x, y * y).sqrt()
}

/// trunc: `double` → integer with truncation towards zero; NaN — 0, beyond the limit — saturation
/// (`as` in Rust).
pub(crate) fn trunc(v: f64) -> i64 {
    v as i64
}

/// round½↑ in `fixed`: `(v + 128) & ~255`.
pub(crate) fn rhu(v: i64) -> i64 {
    v.saturating_add(128) & !255
}

pub(crate) fn add(a: P, b: P) -> P {
    (a.0.saturating_add(b.0), a.1.saturating_add(b.1))
}

pub(crate) fn sub(a: P, b: P) -> P {
    (a.0.saturating_sub(b.0), a.1.saturating_sub(b.1))
}

pub(crate) fn neg(a: P) -> P {
    (a.0.saturating_neg(), a.1.saturating_neg())
}

/// The matrix kind §3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// `xy = yx = 0`.
    Portrait,
    /// `xx = yy = 0`.
    Landscape,
    Other,
}

/// The stroke CTM in f32 with the kind, the reflection flag and the determinant §0.1.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Matrix {
    pub(crate) xx: f32,
    pub(crate) xy: f32,
    pub(crate) yx: f32,
    pub(crate) yy: f32,
    pub(crate) kind: Kind,
    pub(crate) uniform: bool,
    /// The CTM reflection flag (§3).
    pub(crate) reflected: bool,
    /// `det = fma32(xx, yy, −f32(xy·yx))` (§0.1, §3 item 1, §10.2).
    pub(crate) det: f32,
}

impl Matrix {
    pub(crate) fn new(m: &[f32; 6]) -> Matrix {
        let [xx, xy, yx, yy, ..] = *m;
        let (kind, uniform, sign) = if xy == 0.0 && yx == 0.0 {
            if xx == yy {
                (Kind::Portrait, true, 1)
            } else if xx == -yy {
                (Kind::Portrait, true, -1)
            } else {
                (Kind::Portrait, false, 0)
            }
        } else if xx == 0.0 && yy == 0.0 {
            if xy == yx {
                (Kind::Landscape, true, -1)
            } else if xy == -yx {
                (Kind::Landscape, true, 1)
            } else {
                (Kind::Landscape, false, 0)
            }
        } else {
            (Kind::Other, false, 0)
        };
        let reflected = if uniform {
            sign < 0
        } else {
            match kind {
                Kind::Portrait => (xx < 0.0) != (yy < 0.0),
                Kind::Landscape => (xy < 0.0) == (yx < 0.0),
                // f32 products: the exact product of two f32, rounded once.
                Kind::Other => xy * yx > xx * yy,
            }
        };
        Matrix {
            xx,
            xy,
            yx,
            yy,
            kind,
            uniform,
            reflected,
            det: fma32(xx, yy, -(xy * yx)),
        }
    }

    /// Inverse transfer of a vector without shift (§3 item 1, §10.3 item 2): portrait — `(x/xx,
    /// y/yy)`, landscape — `(y/xy, x/yx)`, other — numerators with fusing and the §0.1 `det`. A
    /// zero divisor — `(0, 0)`.
    pub(crate) fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        match self.kind {
            Kind::Portrait => {
                if xx == 0.0 || yy == 0.0 {
                    (0.0, 0.0)
                } else {
                    (x / xx, y / yy)
                }
            }
            Kind::Landscape => {
                if xy == 0.0 || yx == 0.0 {
                    (0.0, 0.0)
                } else {
                    (y / xy, x / yx)
                }
            }
            Kind::Other => {
                if self.det == 0.0 {
                    return (0.0, 0.0);
                }
                let det = f64::from(self.det);
                (fma(x, yy, -(y * yx)) / det, fma(y, xx, -(x * xy)) / det)
            }
        }
    }

    /// The whole stroke is thin (§4.1): under `side` pixels across in every direction; gs — 1.
    pub(crate) fn thin_everywhere(&self, hw: f32, side: u8) -> bool {
        if hw == 0.0 {
            return true;
        }
        let (xx, xy, yx, yy) = (self.xx, self.xy, self.yx, self.yy);
        match self.kind {
            Kind::Portrait => xx.abs().max(yy.abs()) * hw < 0.5 * f32::from(side),
            Kind::Landscape => xy.abs().max(yx.abs()) * hw < 0.5 * f32::from(side),
            Kind::Other => {
                let s = fma32(yy, yy, fma32(yx, yx, fma32(xx, xx, xy * xy)));
                let (s1, d1) = (xy + yx, xx - yy);
                let a = fma32(s1, s1, d1 * d1);
                let (s2, d2) = (xy - yx, xx + yy);
                let b = fma32(s2, s2, d2 * d2);
                let q = (f64::from(s) + (f64::from(a) * f64::from(b)).sqrt()) / 2.0;
                let side = f64::from(side);
                q * f64::from(hw) * f64::from(hw) < 0.25 * side * side
            }
        }
    }

    /// A segment with the vector `u` and the transverse vector `p` is under `side` pixels
    /// across, measured along the axis across its main one. For a matrix that is not uniform:
    /// with a uniform one all segments are alike ([`Matrix::thin_everywhere`]).
    pub(crate) fn thin_across(&self, p: P, u: P, side: u8) -> bool {
        let [px, py, ux, uy] = [p.0, p.1, u.0, u.1].map(i128::from);
        !self.uniform && (px * uy - py * ux).abs() < 128 * i128::from(side) * ux.abs().max(uy.abs())
    }

    /// The largest stretch of the matrix (the root of the §4.1 `Q` in `double`, without the
    /// reference rules) — only for the estimate of R.
    pub(crate) fn stretch(&self) -> f64 {
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        let s = xx * xx + xy * xy + yx * yx + yy * yy;
        let a = (xy + yx) * (xy + yx) + (xx - yy) * (xx - yy);
        let b = (xy - yx) * (xy - yx) + (xx + yy) * (xx + yy);
        ((s + (a * b).sqrt()) / 2.0).sqrt()
    }

    /// The width vectors of a segment with the vector `u` (§3): `c` — along, `p` — across, and
    /// 'thin' by the axial rule of a non-uniform matrix (§3 item 6).
    pub(crate) fn vectors(&self, hw: f32, u: P, r0: bool) -> (P, P, bool) {
        let (ux, uy) = (u.0 as f64, u.1 as f64);
        if self.uniform {
            let a = match self.kind {
                Kind::Landscape => self.xy.abs(),
                _ => self.xx.abs(),
            };
            let big = f64::from(hw) * 256.0 * f64::from(a);
            let h = len(uy, ux);
            let c = if h == 0.0 {
                (0, 0)
            } else {
                let s = big / h;
                (trunc(ux * s), trunc(uy * s))
            };
            let p = if r0 { (c.1, -c.0) } else { (-c.1, c.0) };
            return (c, p, false);
        }
        let (xx, xy, yx, yy) = (
            f64::from(self.xx),
            f64::from(self.xy),
            f64::from(self.yx),
            f64::from(self.yy),
        );
        let v = self.inverse(f64::from(u.0 as f32), f64::from(u.1 as f32));
        let hv = len(v.0, v.1);
        let l = if hv == 0.0 {
            f32::INFINITY
        } else {
            (f64::from(hw) * 256.0 / hv) as f32
        };
        let (mut qx, mut qy) = (v.0 * f64::from(l), v.1 * f64::from(l));
        let portrait = self.kind == Kind::Portrait;
        let second = |a: f64, b: f64| if portrait { 0 } else { trunc(a * b) };
        let c = (
            trunc(qx * xx).saturating_add(second(qy, yx)),
            trunc(qy * yy).saturating_add(second(qx, xy)),
        );
        if !self.reflected != r0 {
            qx = -qx;
            qy = -qy;
        }
        let p = (
            trunc(qy * xx).saturating_sub(second(qx, yx)),
            trunc(qx * yy)
                .saturating_neg()
                .saturating_add(second(qy, xy)),
        );
        let thin = (u.1 == 0 && p.1.abs() < 128) || (u.0 == 0 && p.0.abs() < 128);
        (c, p, thin)
    }
}

/// The `check` of the bevel limit (§7.4), f32: `M`² in (1.9999; 2.0001) — 10⁶, otherwise `2·sqrt(M²
/// − 1)/(M² − 2)`. The accuracy is by the measurement Z5: `M` — f32, the square, the differences,
/// the root and the quotient — in `double`, the result rounded to f32 once; gs refuted the model's
/// reading (`M²` in f32). `M` below 1 — 1 (§1).
///
/// The band near √2 — as in gs: ISO 32000-1 does not set the accuracy of comparison with the miter
/// limit (Annex C, Table C.1 — about five digits), the standard is silent here.
///
pub(crate) fn miter_bound(miter: f32) -> f32 {
    let m = f64::from(if miter >= 1.0 { miter } else { 1.0 });
    let m2 = m * m;
    if 1.9999 < m2 && m2 < 2.0001 {
        return 1e6;
    }
    (2.0 * (m2 - 1.0).sqrt() / (m2 - 2.0)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(ppi: f64) -> [f32; 6] {
        let r = (ppi / 72.0) as f32;
        [r, 0.0, 0.0, -r, 0.0, 100.0]
    }

    /// The §4.1 thresholds: at 300 ppi `0.24 w` is thin (0.12 · 4.1666665 in f32 = 0.49999997),
    /// `0.2400001 w` is not; at 72 ppi `1 w` is thick, `0.999 w` is thin.
    #[test]
    fn thin_thresholds_in_f32() {
        let m = Matrix::new(&device(300.0));
        let hw = |w: f64| (w.abs() / 2.0) as f32;
        assert_eq!(0.12f32 * (300.0f64 / 72.0) as f32, 0.499_999_97);
        assert!(m.thin_everywhere(hw(0.24), 1));
        assert!(!m.thin_everywhere(hw(0.240_000_1), 1));
        let m = Matrix::new(&device(72.0));
        assert!(m.thin_everywhere(hw(0.999), 1));
        assert!(!m.thin_everywhere(hw(1.0), 1));
    }

    /// §4.1: for `0.96 0.28 -0.28 0.96 cm` at 72 ppi `Q` = 0.99999994 with fusing — `1 w` is thin
    /// (I16); with separate rounding of the squares `Q` = 1 — thick.
    #[test]
    fn thin_threshold_rotation_uses_fma() {
        let (a, b) = (0.96f32, 0.28f32);
        // CTM = cm · [1 0 0 −1 0 H] in f32.
        let m = Matrix::new(&[a, -b, -b, -a, 0.0, 40.0]);
        assert_eq!(m.kind, Kind::Other);
        assert!(m.thin_everywhere(0.5, 1));
        let s = a * a + b * b + b * b + a * a;
        let (s1, d1) = (-b - b, a + a);
        let (s2, d2) = (-b + b, a - a);
        let sep = (f64::from(s)
            + (f64::from(s1 * s1 + d1 * d1) * f64::from(s2 * s2 + d2 * d2)).sqrt())
            / 2.0;
        assert!(sep * 0.25 >= 0.25, "separate rounding: thick");
    }

    /// The §0.1 `det` with fusing: for `0.96 0.28 -0.28 0.96` — 0.99999994 (Zh49), for `0.936 0.352
    /// -0.352 0.936` — 1 (Zh50); separately — the reverse.
    #[test]
    fn det_uses_fma() {
        let m = Matrix::new(&[0.96, 0.28, -0.28, 0.96, 0.0, 0.0]);
        assert_eq!(m.det, 0.999_999_94);
        assert_eq!(0.96f32 * 0.96 - (0.28f32 * -0.28), 1.0);
        let m = Matrix::new(&[0.936, 0.352, -0.352, 0.936, 0.0, 0.0]);
        assert_eq!(m.det, 1.0);
        assert_ne!(0.936f32 * 0.936 - (0.352f32 * -0.352), 1.0);
    }

    /// §3: a uniform matrix — `c` along the segment of length `hw·256·a`, `p` — a rotation of `c`.
    #[test]
    fn uniform_vectors() {
        let m = Matrix::new(&device(72.0));
        assert!(m.uniform && m.reflected);
        let (c, p, thin) = m.vectors(1.0, (2560, 0), true);
        assert_eq!((c, p, thin), ((256, 0), (0, -256), false));
        // Non-uniform `[2 0 0 1]`: vertical 2 px, horizontal 1 px (§3, consequences).
        let m = Matrix::new(&[2.0, 0.0, 0.0, -1.0, 0.0, 40.0]);
        assert!(!m.uniform);
        let (_, p, _) = m.vectors(0.5, (0, 2560), true);
        assert_eq!(p.0.abs(), 256);
        let (_, p, thin) = m.vectors(0.5, (2560, 0), true);
        assert_eq!((p.1.abs(), thin), (128, false));
    }
}
