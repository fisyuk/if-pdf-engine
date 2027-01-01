//! `/Interpolate`: when it turns on (§4.1), the rectangle on the device (§4.2), the reduction flag
//! and turning on smoothing enlargement for `ImageMask` (§4.3).

use std::ops::Range;

use super::place::{Context, Orientation, Placement};
use crate::region::PixelRect;

/// Rounding of `fixed` to a pixel with the ½ rule for negatives (§4.2, `round_to_pixel`):
/// (v + 127) >> 8, except a negative v with a fraction of exactly ½ — then ⌊v/256⌋ + 1.
pub(crate) fn round_to_pixel(v: i64) -> i64 {
    if v < 0 && v & 255 == 128 {
        (v >> 8) + 1
    } else {
        (v + 127) >> 8
    }
}

/// The interpolation rectangle (§4.2) and the filter axes (§4.4 item 1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Interpolation {
    /// Painted pixels — before cropping by the page.
    pub rect: PixelRect,
    /// The output size along the image row (filter axis x; for portrait along device x, for
    /// landscape along device y) and across (filter axis y).
    pub wout: u32,
    pub hout: u32,
    /// Samples along a row and rows: n of the filter axes.
    pub width: u32,
    pub height: u32,
    /// The image row goes against the device axis — flipped before the filter (portrait: M.xx < 0,
    /// landscape: M.xy < 0).
    pub reverse_row: bool,
    /// The filter output rows go bottom to top (portrait, M.yy < 0) or right to left (landscape,
    /// M.yx < 0).
    pub reverse_rows: bool,
    pub landscape: bool,
}

impl Interpolation {
    pub fn is_empty(&self) -> bool {
        self.wout == 0 || self.hout == 0
    }

    /// Reduction along at least one axis: the output is smaller than the number of samples (Wout <
    /// w or Hout < h). The boundary Wout = w is not a reduction.
    pub fn shrinks(&self) -> bool {
        self.wout < self.width || self.hout < self.height
    }

    /// The device pixel for column `col` and row `row` of the filter output.
    pub fn device(&self, col: u32, row: u32) -> (i32, i32) {
        let (col, row) = (i64::from(col), i64::from(row));
        let r = &self.rect;
        let (a0, c0, c1) = if self.landscape {
            (r.y0, r.x0, r.x1)
        } else {
            (r.x0, r.y0, r.y1)
        };
        let along = i64::from(a0) + col;
        let across = if self.reverse_rows {
            i64::from(c1) - 1 - row
        } else {
            i64::from(c0) + row
        };
        let (x, y) = if self.landscape {
            (across, along)
        } else {
            (along, across)
        };
        (x as i32, y as i32)
    }

    /// Columns and rows of the filter output whose pixels lie in `visible`.
    pub fn ranges(&self, visible: &PixelRect) -> (Range<u32>, Range<u32>) {
        let cut = visible.intersect(&self.rect);
        if cut.is_empty() || self.is_empty() {
            return (0..0, 0..0);
        }
        let r = &self.rect;
        let (along, across, a0, c0, c1) = if self.landscape {
            ((cut.y0, cut.y1), (cut.x0, cut.x1), r.y0, r.x0, r.x1)
        } else {
            ((cut.x0, cut.x1), (cut.y0, cut.y1), r.x0, r.y0, r.y1)
        };
        let cols = (along.0 - a0) as u32..(along.1 - a0) as u32;
        let rows = if self.reverse_rows {
            (c1 - across.1) as u32..(c1 - across.0) as u32
        } else {
            (across.0 - c0) as u32..(across.1 - c0) as u32
        };
        (cols, rows)
    }
}

impl Placement {
    /// The interpolation rectangle (§4.2); for a skew there is none, nor for an image whose sides or
    /// origin pass 8.4 million px: gs cuts them there, so the size is not the image's.
    ///
    pub fn interpolation(&self) -> Option<Interpolation> {
        if self.far {
            return None;
        }
        let width = |v: i64| ((v.abs() + 127) >> 8).clamp(0, i64::from(u32::MAX)) as u32;
        let (ox, oy) = self.origin;
        let (rx, ry) = self.row;
        let (cx, cy) = self.column;
        let to_i32 = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let by_extent = self.rules.interp_by_extent;
        match self.orientation {
            Orientation::Skew => None,
            Orientation::Portrait => {
                let left = if rx < 0 { ox + rx } else { ox };
                let x0 = (left + 127) >> 8;
                let wout = if by_extent {
                    width(rx)
                } else {
                    // Rollback: the right edge by the centre rule from the edge, not from the
                    // width.
                    (((left + rx.abs() + 127) >> 8) - x0).max(0) as u32
                };
                let hout = width(cy);
                let y = round_to_pixel(oy);
                let reverse_rows = self.m[3] < 0.0;
                let (y0, y1) = if reverse_rows {
                    (y - i64::from(hout), y)
                } else {
                    (y, y + i64::from(hout))
                };
                Some(Interpolation {
                    rect: PixelRect {
                        x0: to_i32(x0),
                        y0: to_i32(y0),
                        x1: to_i32(x0 + i64::from(wout)),
                        y1: to_i32(y1),
                    },
                    wout,
                    hout,
                    width: self.width,
                    height: self.height,
                    reverse_row: self.m[0] < 0.0,
                    reverse_rows,
                    landscape: false,
                })
            }
            Orientation::Landscape => {
                let hout = width(cx);
                let wout = width(ry);
                let x = (ox + 127) >> 8;
                let reverse_rows = self.m[2] < 0.0;
                let (x0, x1) = if reverse_rows {
                    (x - i64::from(hout), x)
                } else {
                    (x, x + i64::from(hout))
                };
                let mut y0 = round_to_pixel(oy);
                if self.m[1] < 0.0 {
                    y0 += round_to_pixel(ry);
                }
                Some(Interpolation {
                    rect: PixelRect {
                        x0: to_i32(x0),
                        y0: to_i32(y0),
                        x1: to_i32(x1),
                        y1: to_i32(y0 + i64::from(wout)),
                    },
                    wout,
                    hout,
                    width: self.width,
                    height: self.height,
                    reverse_row: self.m[1] < 0.0,
                    reverse_rows,
                    landscape: true,
                })
            }
        }
    }

    /// Interpolation by §4.1 with `/Interpolate` = `requested` (the colour key and `ImageMask` at s
    /// above 2 are decided by the caller): portrait or landscape, not 1×1, the output size differs
    /// from the image size in both axes at once and is not zero in either
    /// ([`super::Rules::interp_zero_samples`], measurement M11). In a pattern ([`Context`]) it is
    /// switched on even without `/Interpolate` — on reduction along an axis below 1 − 1/256 (§2.7;
    /// the axis scale is |M| along it, the rule is measured by R9).
    pub fn interpolates(&self, requested: bool) -> Option<Interpolation> {
        if self.width == 0 || self.height == 0 || (self.width == 1 && self.height == 1) {
            return None;
        }
        let interp = self.interpolation()?;
        let forced = self.context == Context::Pattern && {
            let (sx, sy) = if interp.landscape {
                (self.m[1].abs(), self.m[2].abs())
            } else {
                (self.m[0].abs(), self.m[3].abs())
            };
            let limit = 1.0 - 1.0 / 256.0;
            sx < limit || sy < limit
        };
        if !(requested || forced) || (interp.wout == self.width && interp.hout == self.height) {
            return None;
        }
        if self.rules.interp_zero_samples && (interp.wout == 0 || interp.hout == 0) {
            return None;
        }
        Some(interp)
    }
}

/// Whether smoothing enlargement is switched on for an `ImageMask` with `/Interpolate` (§4.3): s₂ =
/// |CTM·(1/w, 0)|, s₁ = |CTM·(0, −1/h)| — the inverse ImageMatrix in float32, the products in
/// double, the lengths in float32; the filter applies if s₁ > 2 or s₂ > 2.
pub fn mask_upscale_on(ctm: &[f32; 6], width: u32, height: u32) -> bool {
    let [xx, xy, yx, yy, _, _] = ctm.map(f64::from);
    let ixx = f64::from((1.0 / f64::from(width.max(1))) as f32);
    let iyy = f64::from((-1.0 / f64::from(height.max(1))) as f32);
    let length = |dx: f64, dy: f64| (dx * dx + dy * dy).sqrt() as f32;
    let s2 = length(ixx * xx, ixx * xy);
    let s1 = length(iyy * yx, iyy * yy);
    s1 > 2.0 || s2 > 2.0
}
