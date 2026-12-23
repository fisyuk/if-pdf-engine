//! Matrices (§8.3.4): exact in `f64` and by the Ghostscript rule, where each element is written as
//! `f32` (measurement O1, 'Matrix').
//!
//! Concatenations go through [`Matrix::then`]: `cm`, `/Matrix` of a form, pattern and annotation
//! appearance, `FontMatrix`, `Tm`, `Trm`. The gs chain: operands in `f32`, the product in `f64`,
//! each element of the result is `f32`, the operands of a diagonal matrix have their own order. The
//! transfer of an annotation appearance to `/Rect` is by the shifts [`translate32`] and the scale
//! [`scale32`].
//!

use ifpdf_model::Rect;

use crate::TargetMedia;

/// A pair of matrices `[a b c d e f]`. `exact` is in the user coordinates of the page; `gs` is the
/// same chain in `f32`, started from the device matrix `Options::device`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub exact: [f64; 6],
    pub gs: [f32; 6],
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix {
        exact: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        gs: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    /// A matrix from the numbers of the file: the exact one as is, the gs one with the operands as
    /// `f32`.
    pub fn new(values: [f64; 6]) -> Matrix {
        Matrix {
            exact: values,
            gs: values.map(|value| value as f32),
        }
    }

    /// A matrix from the numbers of the file: the exact values and the values as gs reads
    /// them, which the gs chain takes as `f32`.
    pub fn read(exact: [f64; 6], gs: [f64; 6]) -> Matrix {
        Matrix {
            exact,
            gs: gs.map(|value| value as f32),
        }
    }

    /// The start of the page chain: the exact one is the identity, the gs one is the device matrix.
    pub fn start(device: [f64; 6]) -> Matrix {
        Matrix {
            exact: Matrix::IDENTITY.exact,
            gs: device.map(|value| value as f32),
        }
    }

    /// `self × next`: `self` first, then `next` (this is how `cm` sets `M × CTM`).
    pub fn then(&self, next: &Matrix) -> Matrix {
        Matrix {
            exact: product64(&self.exact, &next.exact),
            gs: product32(&self.gs, &next.gs),
        }
    }

    /// Whether the exact matrix is degenerate: the determinant is 0 or not finite.
    pub fn singular(&self) -> bool {
        let [a, b, c, d, ..] = self.exact;
        let det = a * d - b * c;
        det == 0.0 || !det.is_finite()
    }

    /// The exact matrix is finite.
    pub fn finite(&self) -> bool {
        self.exact.iter().all(|value| value.is_finite())
    }

    /// The inverse of the exact matrix; `None` for a degenerate one.
    pub fn inverse(&self) -> Option<[f64; 6]> {
        let [a, b, c, d, e, f] = self.exact;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ])
    }
}

fn product64(m: &[f64; 6], n: &[f64; 6]) -> [f64; 6] {
    let [ma, mb, mc, md, me, mf] = *m;
    let [na, nb, nc, nd, ne, nf] = *n;
    [
        ma * na + mb * nc,
        ma * nb + mb * nd,
        mc * na + md * nc,
        mc * nb + md * nd,
        me * na + mf * nc + ne,
        me * nb + mf * nd + nf,
    ]
}

/// `m × ctm` by the gs rule: the product in `f64`, each element is written as `f32`. For an `m`
/// with b = c = 0 the shift is computed earlier, and the terms with zero xy, yx of the old matrix
/// are not added; xy and yx enter by the second rounding.
fn product32(m: &[f32; 6], ctm: &[f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = m.map(f64::from);
    let [xx, xy, yx, yy, tx, ty] = ctm.map(f64::from);
    if b == 0.0 && c == 0.0 {
        let mut ntx = (e * xx + tx) as f32;
        let mut nty = (f * yy + ty) as f32;
        let mut nxy = 0.0;
        if xy != 0.0 {
            nxy = (a * xy) as f32;
            nty = (f64::from(nty) + e * xy) as f32;
        }
        let nxx = (a * xx) as f32;
        let mut nyx = 0.0;
        if yx != 0.0 {
            nyx = (d * yx) as f32;
            ntx = (f64::from(ntx) + f * yx) as f32;
        }
        let nyy = (d * yy) as f32;
        [nxx, nxy, nyx, nyy, ntx, nty]
    } else {
        [
            (a * xx + b * yx) as f32,
            (a * xy + b * yy) as f32,
            (c * xx + d * yx) as f32,
            (c * xy + d * yy) as f32,
            (e * xx + f * yx + tx) as f32,
            (e * xy + f * yy + ty) as f32,
        ]
    }
}

/// The shift of a gs chain by (dx, dy): dx·xx + dy·yx and dx·xy + dy·yy in `f64` without the
/// terms with a zero coefficient; tx = f32(f32(…) + tx), likewise ty.
pub(crate) fn translate32(m: [f32; 6], dx: f64, dy: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m.map(f64::from);
    let term = |d: f64, k: f64| if k == 0.0 { 0.0 } else { d * k };
    let first = term(dx, xx) + term(dy, yx);
    let second = term(dx, xy) + term(dy, yy);
    let mut out = m;
    out[4] = (f64::from(first as f32) + tx) as f32;
    out[5] = (f64::from(second as f32) + ty) as f32;
    out
}

/// The scale of a gs chain by (sx, sy): xx, xy by sx, yx, yy by sy, the products in `f64` with
/// `sx`, `sy` in `f64`, written to `f32`; the shift does not change. So, 5 cases of 5, by the `cm`
/// rule (`f32(sx)` first), 0.
///
pub(crate) fn scale32(m: [f32; 6], sx: f64, sy: f64) -> [f32; 6] {
    let [xx, xy, yx, yy, tx, ty] = m;
    let scale = |value: f32, k: f64| (f64::from(value) * k) as f32;
    [
        scale(xx, sx),
        scale(xy, sx),
        scale(yx, sy),
        scale(yy, sy),
        tx,
        ty,
    ]
}

/// The point `(x, y)` through the matrix `[a b c d e f]`.
pub fn apply(m: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    let [a, b, c, d, e, f] = *m;
    (a * x + c * y + e, b * x + d * y + f)
}

/// A valid `/FixedPrint` dictionary of a `Watermark` (ISO 32000-2 §12.5.6.22, Table 194): the
/// `/Matrix` F and the offsets `/H`, `/V` as fractions of the target media sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FixedPrint {
    pub(crate) matrix: [f64; 6],
    pub(crate) h: f64,
    pub(crate) v: f64,
}

/// The appearance matrix pair of a `Watermark` with a valid `/FixedPrint` on the target media
/// (ISO 32000-2 §12.5.6.22, its two bullets and the B paragraph; §12.5.5, steps 2 and 3). `rect`
/// is `/Rect` R, exact and as gs reads it; `framed` the transformed appearance box B′, exact and
/// by the gs numbers, none without `/BBox`; `device` the page device matrix D_u.
///
///
/// R moved to the origin, its four corners × F give R′, the smallest upright rectangle around
/// them. The appearance is mapped onto R′ as onto `/Rect` without the key (scaled, not turned by
/// F), then translated by P = (H·mw, V·mh) on the media. The gs chain starts from the media matrix
/// D_m translated by P, then takes the shifts and the scale of the appearance; the exact chain is
/// A × P × D_m × D_u⁻¹: from the media back to the user space of the page.
///
/// `None`: R′ has no area (a zero or non-finite width or height), so the appearance is scaled onto
/// nothing and is not drawn; also for a singular D_u, which the caller rules out.
pub(crate) fn fixed_print(
    rect: [&Rect; 2],
    framed: Option<[&Rect; 2]>,
    print: &FixedPrint,
    media: &TargetMedia,
    device: [f64; 6],
) -> Option<Matrix> {
    let turned = |rect: &Rect| {
        let (w, h) = (rect.right - rect.left, rect.top - rect.bottom);
        let corners =
            [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| apply(&print.matrix, x, y));
        let xs = corners.map(|p| p.0);
        let ys = corners.map(|p| p.1);
        let out = Rect {
            left: xs.iter().copied().fold(f64::INFINITY, f64::min),
            bottom: ys.iter().copied().fold(f64::INFINITY, f64::min),
            right: xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            top: ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        };
        let (w, h) = (out.right - out.left, out.top - out.bottom);
        (w != 0.0 && h != 0.0 && w.is_finite() && h.is_finite()).then_some(out)
    };
    let rect_exact = turned(rect[0])?;
    let rect_gs = turned(rect[1])?;
    let back = Matrix::new(device).inverse()?;
    let [mw, mh] = media.size;
    let (dx, dy) = (print.h * mw, print.v * mh);
    let mut gs = translate32(media.device.map(|value| value as f32), dx, dy);
    gs = translate32(gs, rect_gs.left, rect_gs.bottom);
    let mut exact = [1.0, 0.0, 0.0, 1.0, rect_exact.left, rect_exact.bottom];
    if let Some([b_exact, b_gs]) = framed {
        let sx = (rect_gs.right - rect_gs.left) / (b_gs.right - b_gs.left);
        let sy = (rect_gs.top - rect_gs.bottom) / (b_gs.top - b_gs.bottom);
        gs = scale32(gs, sx, sy);
        gs = translate32(gs, -b_gs.left, -b_gs.bottom);
        let ex = (rect_exact.right - rect_exact.left) / (b_exact.right - b_exact.left);
        let ey = (rect_exact.top - rect_exact.bottom) / (b_exact.top - b_exact.bottom);
        exact = [
            ex,
            0.0,
            0.0,
            ey,
            rect_exact.left - b_exact.left * ex,
            rect_exact.bottom - b_exact.bottom * ey,
        ];
    }
    let moved = product64(&exact, &[1.0, 0.0, 0.0, 1.0, dx, dy]);
    let exact = product64(&product64(&moved, &media.device), &back);
    Some(Matrix { exact, gs })
}

#[cfg(test)]
mod tests {
    use core::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

    use super::*;

    const B: Rect = Rect {
        left: 0.0,
        bottom: 0.0,
        right: 40.0,
        top: 40.0,
    };
    const R: Rect = Rect {
        left: 40.0,
        bottom: 40.0,
        right: 80.0,
        top: 80.0,
    };

    /// Media 100 × 200 pt at 144 ppi, D_m [2 0 0 −2 0 400]; D_u [0 2 2 0 0 0] is `/Rotate 90` of
    /// MediaBox [0 0 200 100]. At 144 ppi D_u is not its own inverse, so a chain × D_u instead of
    /// × D_u⁻¹ fails row 1.
    fn place(matrix: [f64; 6]) -> Option<Matrix> {
        let print = FixedPrint {
            matrix,
            h: 0.5,
            v: 0.25,
        };
        let media = TargetMedia {
            size: [100.0, 200.0],
            device: [2.0, 0.0, 0.0, -2.0, 0.0, 400.0],
        };
        fixed_print(
            [&R, &R],
            Some([&B, &B]),
            &print,
            &media,
            [0.0, 2.0, 2.0, 0.0, 0.0, 0.0],
        )
    }

    /// T1 row 1: F turns by 45°, so R′ = [−20√2 0 20√2 40√2] and A = [√2 0 0 √2 −20√2 0]; P =
    /// (0.5·100, 0.25·200) = (50, 50), so A·P on the media is [√2 0 0 √2 50−20√2 50]; the gs chain
    /// is A·P × D_m = [2√2 0 0 −2√2 100−40√2 300]; the media to user space is D_m × D_u⁻¹ = [0 1
    /// −1 0 200 0].
    #[test]
    fn fixed_print_places_on_the_media() {
        let c = FRAC_1_SQRT_2;
        let placed = place([c, c, -c, c, 0.0, 0.0]).expect("R′ has area");
        let shift = 50.0 - 20.0 * SQRT_2;
        let gs = [2.0 * SQRT_2, 0.0, 0.0, -2.0 * SQRT_2, 2.0 * shift, 300.0];
        let exact = [0.0, SQRT_2, -SQRT_2, 0.0, 150.0, shift];
        for i in 0..6 {
            assert!(
                (f64::from(placed.gs[i]) - gs[i]).abs() < 1e-4,
                "gs {:?} against {gs:?}",
                placed.gs
            );
            assert!(
                (placed.exact[i] - exact[i]).abs() < 1e-4,
                "exact {:?} against {exact:?}",
                placed.exact
            );
        }
    }

    /// T1 row 2: a singular F turns R into a point, R′ has no area.
    #[test]
    fn fixed_print_singular_matrix_places_nothing() {
        assert_eq!(place([0.0; 6]), None);
    }
}
