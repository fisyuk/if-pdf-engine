//! The pixels a sample meets: the geometry of an image reduced by its greatest tint, beside the
//! centre rule and on its grid of 1/256 pixel. Along an axis where a sample is a pixel or more the
//! centre rule stays, since each sample holds a centre there; along a finer one a sample takes
//! every pixel it shares a point with. No sample is without a pixel.

use super::{Orientation, Placement, Side, ceil_div, clamp64, clip_range, floor_div};
use crate::image::{Context, Rules};
use crate::limits::{Error, check};
use crate::region::PixelRect;

/// The cells that share a point with [lo, hi) in `fixed`; an empty interval has the cell of `lo`.
fn touched(lo: i64, hi: i64) -> (i64, i64) {
    let first = floor_div(i128::from(lo), 256);
    let end = ceil_div(i128::from(hi), 256).max(first + 1);
    (clamp64(first), clamp64(end))
}

/// Of `0..n`, the number of leading ones for which `holds` does.
fn leading(n: u32, holds: impl Fn(u32) -> bool) -> u32 {
    let (mut from, mut to) = (0, n);
    while from < to {
        let k = from + (to - from) / 2;
        match holds(k) {
            true => from = k + 1,
            false => to = k,
        }
    }
    from
}

/// The steps of `0..n` whose range meets `[lo, hi)`; both ends of the ranges `cells` rise with the
/// step, or fall with it (`falls`).
fn meeting(
    n: u32,
    falls: bool,
    (lo, hi): (i64, i64),
    cells: impl Fn(u32) -> (i64, i64),
) -> (u32, u32) {
    let (a, b) = match falls {
        true => (
            leading(n, |k| cells(k).0 >= hi),
            leading(n, |k| cells(k).1 > lo),
        ),
        false => (
            leading(n, |k| cells(k).1 <= lo),
            leading(n, |k| cells(k).0 < hi),
        ),
    };
    (a, b.max(a))
}

/// A device axis of an upright placement by the samples (or the rows) that meet its pixels.
#[derive(Clone, Copy, Debug)]
struct Reach {
    side: Side,
    /// A sample is smaller than a pixel.
    fine: bool,
}

impl Reach {
    fn new(side: Side) -> Reach {
        let fine = i128::from(side.dda.d).abs() < 256 * i128::from(side.dda.n);
        Reach { side, fine }
    }

    fn count(&self) -> u32 {
        u32::try_from(self.side.dda.n).unwrap_or(0)
    }

    /// The cells of step `k`, never empty. The overhang of a tile's joint is a coarse axis's alone.
    fn cells(&self, k: u32) -> (i64, i64) {
        let k = i64::from(k);
        if !self.fine {
            return self.side.cells(k);
        }
        let (a, b) = (self.side.dda.at(k), self.side.dda.at(k + 1));
        touched(a.min(b), a.max(b))
    }

    /// The cells of all steps: those of the two end ones and all between.
    fn all(&self) -> (i64, i64) {
        let (a, b) = (self.cells(0), self.cells(self.count().saturating_sub(1)));
        (a.0.min(b.0), a.1.max(b.1))
    }

    /// The cells the axis covers whole: along a coarse one all it paints.
    fn whole(&self) -> (i64, i64) {
        if !self.fine {
            return self.all();
        }
        let (a, b) = (self.side.dda.at(0), self.side.dda.at(self.side.dda.n));
        (
            clamp64(ceil_div(i128::from(a.min(b)), 256)),
            clamp64(floor_div(i128::from(a.max(b)), 256)),
        )
    }

    /// The steps that meet the cells `[lo, hi)`.
    fn steps(&self, cells: (i64, i64)) -> (u32, u32) {
        let falls = self.side.dda.d < 0;
        meeting(self.count(), falls, cells, |k| self.cells(k))
    }

    fn met(&self, lo: i32, hi: i32) -> Met {
        let (a, b) = clip_range(self.all(), lo, hi);
        if a >= b {
            return Met::default();
        }
        let (from, to) = clip_range(self.whole(), a as i32, b as i32);
        Met {
            from: a as i32,
            steps: (a..b).map(|x| self.steps((x, x + 1))).collect(),
            whole: (from as i32, to.max(from) as i32),
        }
    }
}

/// The pixels of one device axis of an upright placement inside a visible rectangle, each with the
/// samples along the row, or the image rows, that meet it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Met {
    /// The first pixel.
    pub from: i32,
    /// The samples or rows `[k0, k1)` that meet pixel `from + n`: at least one.
    pub steps: Vec<(u32, u32)>,
    /// The pixels `[a, b)` that the image covers whole along this axis.
    pub whole: (i32, i32),
}

impl Placement {
    /// One sample a pixel over `rect`: sample i of row j is the pixel (x0 + i, y0 + j), or, `turned`,
    /// the pixel (x0 + j, y0 + i).
    pub fn of_pixels(rect: &PixelRect, turned: bool) -> Placement {
        let (w, h) = (
            rect.x1.saturating_sub(rect.x0).max(0),
            rect.y1.saturating_sub(rect.y0).max(0),
        );
        let (e, f) = (f64::from(rect.x0), f64::from(rect.y0));
        let (wide, high) = (256 * i64::from(w), 256 * i64::from(h));
        let (m, row, column, orientation, width, height) = match turned {
            true => (
                [0.0, 1.0, 1.0, 0.0, e, f],
                (0, high),
                (wide, 0),
                Orientation::Landscape,
                h,
                w,
            ),
            false => (
                [1.0, 0.0, 0.0, 1.0, e, f],
                (wide, 0),
                (0, high),
                Orientation::Portrait,
                w,
                h,
            ),
        };
        Placement {
            m,
            origin: (256 * i64::from(rect.x0), 256 * i64::from(rect.y0)),
            row,
            column,
            orientation,
            width: width as u32,
            height: height as u32,
            along: super::Edge::Low,
            over: (false, false),
            far: false,
            rules: Rules::default(),
            context: Context::Centres,
        }
    }

    /// The device axes of the samples along a row and of the rows, by the samples that meet a pixel.
    fn reaches(&self) -> (Reach, Reach) {
        let (along, across) = self.sides();
        (Reach::new(along), Reach::new(across))
    }

    /// The pixels along a row of an upright placement in `visible` with the samples that meet each
    /// (the columns of a `Portrait` one, the device rows of a `Landscape` one), and those across the
    /// rows with the image rows. `None` for a `Skew` placement.
    pub fn met(&self, visible: &PixelRect) -> Option<(Met, Met)> {
        if self.orientation == Orientation::Skew {
            return None;
        }
        if self.empty() || visible.is_empty() {
            return Some(<(Met, Met)>::default());
        }
        let (along, across) = self.reaches();
        let (x, y) = ((visible.x0, visible.x1), (visible.y0, visible.y1));
        let (a, b) = match self.orientation {
            Orientation::Landscape => (y, x),
            _ => (x, y),
        };
        Some((along.met(a.0, a.1), across.met(b.0, b.1)))
    }

    /// The pixels across the rows that image row `j` of an upright placement meets, not cut.
    pub fn met_lines(&self, j: u32) -> (i64, i64) {
        self.reaches().1.cells(j)
    }

    /// The pixels that a sample of the image meets (before cropping).
    pub fn met_bounds(&self) -> PixelRect {
        let rect = |x: (i64, i64), y: (i64, i64)| {
            let cut = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            PixelRect {
                x0: cut(x.0),
                y0: cut(y.0),
                x1: cut(x.1),
                y1: cut(y.1),
            }
        };
        if self.empty() {
            return rect((0, 0), (0, 0));
        }
        if self.orientation == Orientation::Skew {
            if self.skew_by_centres() {
                return self.bounds();
            }
            let (x, y) = self.met_box((0, self.height));
            return rect(x, y);
        }
        let (along, across) = self.reaches();
        match self.orientation {
            Orientation::Landscape => rect(across.all(), along.all()),
            _ => rect(along.all(), across.all()),
        }
    }

    /// The image rows `[j0, j1)` outside which no sample meets a pixel of `visible`.
    pub fn met_rows(&self, visible: &PixelRect) -> (u32, u32) {
        if self.empty() || visible.is_empty() {
            return (0, 0);
        }
        let x = (i64::from(visible.x0), i64::from(visible.x1));
        let y = (i64::from(visible.y0), i64::from(visible.y1));
        match self.orientation {
            Orientation::Portrait => self.reaches().1.steps(y),
            Orientation::Landscape => self.reaches().1.steps(x),
            Orientation::Skew if self.skew_by_centres() => self.rows_meeting(visible),
            // Each end of a row's box moves one way with j, by the sign of the column vector.
            Orientation::Skew => {
                let row = |j: u32| self.met_box((j, j + 1));
                let by_x = meeting(self.height, self.column.0 < 0, x, |j| row(j).0);
                let by_y = meeting(self.height, self.column.1 < 0, y, |j| row(j).1);
                let from = by_x.0.max(by_y.0);
                (from, by_x.1.min(by_y.1).max(from))
            }
        }
    }

    /// The samples `[i0, i1)` of a row of a `Skew` placement outside which none meets a pixel of
    /// `visible`.
    pub fn met_samples(&self, visible: &PixelRect) -> (u32, u32) {
        if self.empty() || visible.is_empty() {
            return (0, 0);
        }
        let x = (i64::from(visible.x0), i64::from(visible.x1));
        let y = (i64::from(visible.y0), i64::from(visible.y1));
        let column = |i: u32| {
            box_of(&[
                self.corner(i, 0),
                self.corner(i + 1, 0),
                self.corner(i, self.height),
                self.corner(i + 1, self.height),
            ])
        };
        let by_x = meeting(self.width, self.row.0 < 0, x, |i| column(i).0);
        let by_y = meeting(self.width, self.row.1 < 0, y, |i| column(i).1);
        let from = by_x.0.max(by_y.0);
        (from, by_x.1.min(by_y.1).max(from))
    }

    /// The device axes x and y of an upright placement along which a sample is smaller than a pixel.
    pub fn fine_sides(&self) -> [bool; 2] {
        self.device_sides().map(|side| Reach::new(side).fine)
    }

    /// The columns and the device rows of the box round the image rows `[j0, j1)`.
    fn met_box(&self, (j0, j1): (u32, u32)) -> ((i64, i64), (i64, i64)) {
        let corners = [
            self.corner(0, j0),
            self.corner(self.width, j0),
            self.corner(0, j1),
            self.corner(self.width, j1),
        ];
        box_of(&corners)
    }

    /// A `Skew` placement whose samples hold a pixel centre each, wherever they lie: the least
    /// height of a sample is the diagonal of a pixel or more, so a circle round one fits in. The 4
    /// units over it are for the corners, each rounded by less than 2.
    pub fn skew_by_centres(&self) -> bool {
        let (w, h) = (f64::from(self.width.max(1)), f64::from(self.height.max(1)));
        let (rx, ry) = (self.row.0 as f64 / w, self.row.1 as f64 / w);
        let (cx, cy) = (self.column.0 as f64 / h, self.column.1 as f64 / h);
        let longest = rx.hypot(ry).max(cx.hypot(cy));
        (rx * cy - ry * cx).abs() >= (256.0 * std::f64::consts::SQRT_2 + 4.0) * longest
    }

    /// The pixels `[x0, x1)` of each device row in `visible` that the samples of image row `j` of a
    /// `Skew` placement meet, `paint(y, x0, x1, i)`, by samples: those of the centre rule where every
    /// sample holds a centre, else the pixels the area of the sample has in the row, from the least
    /// to the greatest x. The result is the work: a quarter of the samples and rows looked at, all of
    /// which paint, rounded up for the row; over `left` it is `Limit work`.
    pub fn met_row(
        &self,
        j: u32,
        visible: &PixelRect,
        left: u64,
        mut paint: impl FnMut(i32, i32, i32, u32),
    ) -> Result<u64, Error> {
        if self.skew_by_centres() {
            return self.row_spans(j, visible, left, paint);
        }
        if self.empty() || j >= self.height || visible.is_empty() {
            return Ok(0);
        }
        let (top, bottom) = (self.row_corners(j), self.row_corners(j + 1));
        let quad = |i: u32| [top.at(i), top.at(i + 1), bottom.at(i + 1), bottom.at(i)];
        let x = (i64::from(visible.x0), i64::from(visible.x1));
        let y = (i64::from(visible.y0), i64::from(visible.y1));
        let by_x = meeting(self.width, self.row.0 < 0, x, |i| box_of(&quad(i)).0);
        let by_y = meeting(self.width, self.row.1 < 0, y, |i| box_of(&quad(i)).1);
        let mut looked = 0u64;
        for i in by_x.0.max(by_y.0)..by_x.1.min(by_y.1) {
            let quad = quad(i);
            let (_, rows) = box_of(&quad);
            let (ya, yb) = clip_range(rows, visible.y0, visible.y1);
            looked = looked.saturating_add(1 + yb.saturating_sub(ya).max(0) as u64);
            check("work", looked.div_ceil(4), left)?;
            for y in ya..yb {
                let Some(cells) = strip_cells(&quad, y) else {
                    continue;
                };
                let (x0, x1) = clip_range(cells, visible.x0, visible.x1);
                if x0 < x1 {
                    paint(y as i32, x0 as i32, x1 as i32, i);
                }
            }
        }
        Ok(looked.div_ceil(4))
    }

    /// Whether the image covers the pixel (x, y) whole: by the centre rule every pixel it paints.
    /// Of a finer `Skew` one the pixels a hair from its edge count as not covered, since the
    /// corners between its own are rounded each by itself.
    pub fn covers(&self, x: i32, y: i32) -> bool {
        let (x, y) = (i64::from(x), i64::from(y));
        let within = |(a, b): (i64, i64), v: i64| a <= v && v < b;
        let (along, across) = self.reaches();
        match self.orientation {
            _ if self.empty() => false,
            Orientation::Portrait => within(along.whole(), x) && within(across.whole(), y),
            Orientation::Landscape => within(across.whole(), x) && within(along.whole(), y),
            Orientation::Skew if self.skew_by_centres() => true,
            Orientation::Skew => {
                let quad = [
                    self.corner(0, 0),
                    self.corner(self.width, 0),
                    self.corner(self.width, self.height),
                    self.corner(0, self.height),
                ];
                let (x, y) = (256 * i128::from(x), 256 * i128::from(y));
                let square = [(x, y), (x + 256, y), (x + 256, y + 256), (x, y + 256)];
                holds_all(&quad, &square)
            }
        }
    }
}

/// The columns and the device rows that share a point with the box round `corners`.
fn box_of(corners: &[(i64, i64); 4]) -> ((i64, i64), (i64, i64)) {
    let of = |at: fn(&(i64, i64)) -> i64| {
        let (lo, hi) = (corners.iter().map(at))
            .fold((i64::MAX, i64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        touched(lo, hi)
    };
    (of(|p| p.0), of(|p| p.1))
}

/// The cells [x0, x1) that `quad` meets in the device row `y`, the strip [256y, 256y + 256): the
/// part of a convex figure in a strip is convex, so it meets every cell from its least to its
/// greatest x. `None`: nothing of it is in the strip.
fn strip_cells(quad: &[(i64, i64); 4], y: i64) -> Option<(i64, i64)> {
    let strip = (256 * i128::from(y), 256 * i128::from(y) + 256);
    // The least cell and the end, with the least x to come upon an empty interval.
    let mut cells: Option<(i128, i128)> = None;
    let mut add = |num: i128, den: i128| {
        let (first, end) = (floor_div(num, 256 * den), ceil_div(num, 256 * den));
        cells = Some(cells.map_or((first, end), |(a, b)| (a.min(first), b.max(end))));
    };
    for (k, &p) in quad.iter().enumerate() {
        let q = quad.get((k + 1) % 4).copied().unwrap_or(p);
        let (px, py) = (i128::from(p.0), i128::from(p.1));
        let (qx, qy) = (i128::from(q.0), i128::from(q.1));
        if (strip.0..=strip.1).contains(&py) {
            add(px, 1);
        }
        for line in [strip.0, strip.1] {
            if py.min(qy) < line && line < py.max(qy) {
                let (num, den) = (px * (qy - py) + (line - py) * (qx - px), qy - py);
                match den > 0 {
                    true => add(num, den),
                    false => add(-num, -den),
                }
            }
        }
    }
    let (first, end) = cells?;
    Some((clamp64(first), clamp64(end.max(first + 1))))
}

/// Whether the convex `quad` holds the points `square`, 2 units or more from each of its edges.
fn holds_all(quad: &[(i64, i64); 4], square: &[(i128, i128); 4]) -> bool {
    let point = |k: usize| {
        let p = quad.get(k % 4).copied().unwrap_or_default();
        (i128::from(p.0), i128::from(p.1))
    };
    let (o, a, b) = (point(0), point(1), point(3));
    let turn = (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    turn != 0
        && (0..4).all(|k| {
            let (p, q) = (point(k), point(k + 1));
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            // |dx| + |dy| is the length of the edge or more.
            let least = 2 * (dx.abs() + dy.abs());
            square.iter().all(|&(x, y)| {
                let side = dx * (y - p.1) - dy * (x - p.0);
                (if turn > 0 { side } else { -side }) >= least
            })
        })
}
