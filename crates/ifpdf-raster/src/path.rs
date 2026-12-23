//! A path on the device (§2): path operators in user space are converted by the matrix of the
//! drawing moment; points are stored in device pixels `f64` (§1.5 item 1), in `fixed` — at
//! flattening ([`crate::outline`]).

use crate::fixed::device_point;
use crate::guard::inside;

/// A device point in pixels.
pub(crate) type DPoint = (f64, f64);

/// A subpath element after the start point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Item {
    Line(DPoint),
    Curve(DPoint, DPoint, DPoint),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Subpath {
    pub(crate) start: DPoint,
    pub(crate) items: Vec<Item>,
    /// Closed by `h` or `re`: a closing segment to the start is added to the elements.
    pub(crate) closed: bool,
}

/// The state of the current point (§2).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Current {
    None,
    /// After `m`: the subpath will be created by the first drawing operator.
    Moved(DPoint, (f64, f64)),
    /// Inside an open subpath.
    Open,
    /// After `h` or `re`: the next `l` or `c` opens a new subpath from the start.
    Closed(DPoint),
}

/// A device path. Operators are given as user-space numbers (as gs reads them) and a matrix `[xx
/// xy yx yy tx ty]` in `f32` at the moment of drawing.
#[derive(Clone, Debug)]
pub struct Path {
    matrix: [f32; 6],
    pub(crate) subpaths: Vec<Subpath>,
    current: Current,
    pub(crate) curves: bool,
    /// Elements in total: an estimate of memory and of edges before flattening.
    pub(crate) items: usize,
    /// A subpath point is beyond ±2²³ pixels or not finite: the path goes through the guard
    /// box.
    far: bool,
    /// The pen was changed ([`Path::with_pen`]): the matrix no longer converts points, the path is
    /// not extended.
    pen: bool,
    /// A whole shift in pixels after the point conversion ([`Path::with_offset`]).
    offset: (i32, i32),
}

impl Path {
    pub fn new(matrix: [f32; 6]) -> Path {
        Path {
            matrix,
            subpaths: Vec::new(),
            current: Current::None,
            curves: false,
            items: 0,
            far: false,
            pen: false,
            offset: (0, 0),
        }
    }

    /// The same path shifted by a whole number of pixels `(dx, dy)` (a pattern tile — the geometry
    /// of the tile frame with a shift): the shift is added in `f64` to the point after conversion
    /// by the matrix in `f32` (`device_point`), before `fixed`; so `to_fixed(X + d) = to_fixed(X) +
    /// 256·d` exactly, while a new matrix with `tx + d` would give a different rounding in `f32`.
    /// Set before the first point.
    pub fn with_offset(mut self, dx: i32, dy: i32) -> Path {
        debug_assert!(
            self.subpaths.is_empty() && matches!(self.current, Current::None),
            "offset is set before the first point of the path"
        );
        self.offset = (dx, dy);
        self
    }

    fn point(&self, x: f64, y: f64) -> DPoint {
        debug_assert!(!self.pen, "path is not extended after a pen change");
        let (px, py) = device_point(&self.matrix, x, y);
        (px + f64::from(self.offset.0), py + f64::from(self.offset.1))
    }

    /// `m`: a new current point; two `m` in a row — the first is lost (D18).
    pub fn move_to(&mut self, x: f64, y: f64) {
        self.current = Current::Moved(self.point(x, y), (x, y));
    }

    /// The start of a subpath before a painting operator: after `m` or `h` — a new subpath.
    fn open(&mut self) -> bool {
        let start = match self.current {
            Current::None => return false,
            Current::Open => return true,
            Current::Moved(point, _) | Current::Closed(point) => point,
        };
        self.far |= !inside(start);
        self.subpaths.push(Subpath {
            start,
            items: Vec::new(),
            closed: false,
        });
        self.current = Current::Open;
        true
    }

    fn push(&mut self, item: Item) {
        if let Some(sub) = self.subpaths.last_mut() {
            self.far |= match item {
                Item::Line(p) => !inside(p),
                Item::Curve(a, b, c) => !(inside(a) && inside(b) && inside(c)),
            };
            sub.items.push(item);
            self.items += 1;
        }
    }

    /// `l`. Without a current point — nothing: the interpreter drops such a path (D13).
    pub fn line_to(&mut self, x: f64, y: f64) {
        if self.open() {
            let p = self.point(x, y);
            self.push(Item::Line(p));
        }
    }

    /// `c`; `v` and `y` — with a repeat of the numbers of the current or the end point (§2).
    pub fn curve_to(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) {
        if self.open() {
            let item = Item::Curve(self.point(x1, y1), self.point(x2, y2), self.point(x3, y3));
            self.curves = true;
            self.push(item);
        }
    }

    /// `h`: closing to the start; right after `m` — a subpath of one point (D02); a second `h` in a
    /// row does nothing.
    pub fn close(&mut self) {
        debug_assert!(!self.pen, "path is not extended after a pen change");
        match self.current {
            Current::Moved(..) => {
                self.open();
            }
            Current::Open => {}
            Current::None | Current::Closed(_) => return,
        }
        if let Some(sub) = self.subpaths.last_mut() {
            sub.closed = true;
            self.current = Current::Closed(sub.start);
        }
    }

    /// `re x y w h` (§1.5): the start is the point by item 1 without rounding to `fixed`, the other
    /// three vertices — by accumulation in `f64` from the unrounded start; a term with a zero
    /// coefficient is not added. A separate closed subpath, the current point is its start.
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let [xx, xy, yx, yy, ..] = self.matrix.map(f64::from);
        let start = self.point(x, y);
        let add = |p: DPoint, d: f64, cx: f64, cy: f64| -> DPoint {
            let mut q = p;
            if cx != 0.0 {
                q.0 += d * cx;
            }
            if cy != 0.0 {
                q.1 += d * cy;
            }
            q
        };
        let p1 = add(start, w, xx, xy);
        let p2 = add(p1, h, yx, yy);
        // Beyond ±2²³ px (the guard box, its own rule) the last corner is `x y+h` of ISO 32000-2
        // 8.5.2.1, Table 58, taken from the start: `p2 - w` loses the start when `x + w` rounds
        // it away (a width of 1e17 or more).
        let far = [start, p1, p2].iter().any(|p| !inside(*p));
        let p3 = if far {
            add(start, h, yx, yy)
        } else {
            add(p2, -w, xx, xy)
        };
        self.far |= far || !inside(p3);
        self.subpaths.push(Subpath {
            start,
            items: vec![Item::Line(p1), Item::Line(p2), Item::Line(p3)],
            closed: true,
        });
        self.items += 3;
        self.current = Current::Closed(start);
    }

    /// No subpaths.
    pub fn is_empty(&self) -> bool {
        self.subpaths.is_empty()
    }

    /// The current device point, if the path is only `m` (clip G09).
    pub fn lone_point(&self) -> Option<(f64, f64)> {
        match self.current {
            Current::Moved(point, _) if self.subpaths.is_empty() => Some(point),
            _ => None,
        }
    }

    /// The number of subpaths: with more than 50 in a fill, curves are bisected (§3.3).
    pub fn subpaths_len(&self) -> usize {
        self.subpaths.len()
    }

    /// Has curves.
    pub fn is_curved(&self) -> bool {
        self.curves
    }

    /// A subpath point is beyond ±2²³ pixels or not finite: the path goes through the guard box —
    /// its own rule outside the gs reference.
    pub fn beyond_fixed(&self) -> bool {
        self.far
    }

    /// The matrix `[xx xy yx yy tx ty]` in `f32` at the moment of drawing: the stroke computes
    /// the device width by it.
    pub fn matrix(&self) -> [f32; 6] {
        self.matrix
    }

    /// The same path with the pen matrix `matrix`: points stay in device pixels, the matrix changes
    /// only the stroke width and dash. A glyph path is built directly in the device (charpath), and
    /// the pen of its stroke is from Trm × CTM or from the CTM of user space (ISO 32000-1 §9.3.6).
    ///
    ///
    /// Do not extend a path after a pen change: the new matrix would convert the points of `m`,
    /// `l`, `c`, `re` by the wrong transform (in a debug build — `debug_assert`).
    pub fn with_pen(mut self, matrix: [f32; 6]) -> Path {
        self.matrix = matrix;
        self.pen = true;
        self
    }

    /// A path from ready device subpaths (a stroke piece). Points are in pixels; for a point
    /// `v/256` from `fixed`, the conversion `to_fixed` returns the same `v`.
    pub(crate) fn device(subpaths: Vec<Subpath>) -> Path {
        let curves = subpaths
            .iter()
            .any(|sub| sub.items.iter().any(|item| matches!(item, Item::Curve(..))));
        let items = subpaths.iter().map(|sub| sub.items.len()).sum();
        Path {
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            subpaths,
            current: Current::None,
            curves,
            items,
            // The flag is for the device report (`beyond_fixed`); the device does not see a stroke
            // piece, the stroker itself reports gs's going out of range (`StrokeWork::beyond_gs`).
            //
            far: false,
            pen: false,
            offset: (0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

    #[test]
    fn subpaths_follow_section_2() {
        // D18: `m m` — the first one is lost; D14: `l` after `h` — a new subpath from the start.
        let mut p = Path::new(ID);
        p.move_to(90.0, 90.0);
        p.move_to(10.0, 10.0);
        p.line_to(30.0, 10.0);
        p.line_to(30.0, 30.0);
        p.close();
        p.close();
        p.line_to(10.0, 30.0);
        assert_eq!(p.subpaths_len(), 2);
        assert_eq!(p.subpaths[0].start, (10.0, 10.0));
        assert!(p.subpaths[0].closed);
        assert_eq!(p.subpaths[1].start, (10.0, 10.0));
        assert_eq!(p.subpaths[1].items, vec![Item::Line((10.0, 30.0))]);
        // D02: `m h` — a subpath of one point; `m` without drawing — not a subpath.
        let mut p = Path::new(ID);
        p.move_to(10.5, 50.5);
        p.close();
        p.move_to(1.0, 1.0);
        assert_eq!(p.subpaths_len(), 1);
        assert!(p.subpaths[0].items.is_empty() && p.subpaths[0].closed);
        assert_eq!(p.lone_point(), None);
        let mut p = Path::new(ID);
        p.move_to(10.0, 50.0);
        assert_eq!(p.lone_point(), Some((10.0, 50.0)));
        assert!(!p.beyond_fixed());
        p.line_to(9_000_000.0, 50.0);
        assert!(p.beyond_fixed());
    }

    /// `re` — accumulation from the unrounded start; negative sides — a walk in the other direction
    /// (D01).
    #[test]
    fn rect_accumulates_in_f64() {
        let m = [0.866f32, 0.5, -0.5, 0.866, 50.0, 10.0];
        let mut p = Path::new(m);
        p.rect(0.0, 0.0, 30.0, 10.0);
        let [xx, xy, yx, yy, ..] = m.map(f64::from);
        let s = device_point(&m, 0.0, 0.0);
        let p1 = (s.0 + 30.0 * xx, s.1 + 30.0 * xy);
        let p2 = (p1.0 + 10.0 * yx, p1.1 + 10.0 * yy);
        let p3 = (p2.0 - 30.0 * xx, p2.1 - 30.0 * xy);
        assert_eq!(
            p.subpaths[0].items,
            vec![Item::Line(p1), Item::Line(p2), Item::Line(p3)]
        );
        // Without conversion to `fixed` between steps: not the same as four points by §1.5.
        assert_ne!(p2, device_point(&m, 30.0, 10.0));
    }
    /// The last corner of a far `re` is `x y+h` (ISO 32000-2 8.5.2.1, Table 58), also when `x +
    /// w` rounds `x` away in `f64` (a width of 1e17 or more).
    #[test]
    fn far_rect_keeps_its_last_corner() {
        let m = [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
        for w in [1e17, 1e38] {
            let mut p = Path::new(m);
            p.rect(20.0, 20.0, w, 60.0);
            let last = p.subpaths[0].items[2];
            assert_eq!(last, Item::Line(device_point(&m, 20.0, 80.0)), "width {w}");
        }
    }
    /// Shift by an integer number of pixels: a path fill with a shift is the same fill without the
    /// shift, offset by (dx, dy), also far from the origin (|X| ≥ 2¹⁶, where the `f32` step is
    /// coarser than `fixed`).
    #[test]
    fn offset_shifts_fill_exactly() {
        use crate::fill::{Coverage, Fill, Rule, Variant, fill};
        use crate::guard::Frame;
        use crate::limits::Limits;
        use crate::region::{Area, PixelRect};
        let side = 200_000u32;
        let frame = Frame::new(side, side).unwrap();
        let area = Area::Rect(PixelRect {
            x0: 0,
            y0: 0,
            x1: side as i32,
            y1: side as i32,
        });
        let limits = Limits::default();
        let m = [4.166_666_5f32, 0.0, 0.0, -4.166_666_5, 0.37, 21.61];
        let rows = |dx: i32, dy: i32| -> Vec<(i32, Vec<[i32; 2]>)> {
            let mut path = Path::new(m).with_offset(dx, dy);
            path.move_to(0.123_456_7, 0.2);
            path.line_to(3.3, 0.21);
            path.curve_to(4.1, 1.3, 2.7, 3.9, 0.6, 2.2);
            path.close();
            path.rect(1.01, 1.7, 2.39, 0.83);
            // Left edge x = 1.8307: in the tile box X = 7.996 (`fixed` 2047, pixel 7 touched), with
            // the new matrix with tx + 40,000 — exactly 40,008 (pixel 40,007 not touched).
            path.move_to(1.8307, 2.5);
            path.line_to(3.3, 2.5);
            path.line_to(3.3, 3.5);
            path.line_to(1.8307, 3.5);
            path.close();
            let params = Fill {
                rule: Rule::EvenOdd,
                coverage: Coverage::AnyPart,
                variant: Variant::Opaque,
                flatness: 0.2,
                clip: &area,
                frame: &frame,
                limits: &limits,
            };
            let (runs, _) = fill(&path, &params).unwrap();
            runs.rows()
                .map(|(row, spans)| {
                    let spans = spans.iter().map(|[a, b]| [a - dx, b - dx]).collect();
                    (row - dy, spans)
                })
                .collect()
        };
        let base = rows(0, 0);
        assert!(!base.is_empty());
        for (dx, dy) in [(1, 2), (1_000, 77), (40_000, 33_000), (83_333, 170_001)] {
            assert_eq!(rows(dx, dy), base, "shift ({dx}, {dy})");
        }
    }

    /// A pen change changes only the matrix: the points are the same, extending the path after it
    /// is an error (in a debug build).
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "path is not extended after a pen change")]
    fn pen_change_freezes_path() {
        let mut p = Path::new(ID);
        p.move_to(10.0, 10.0);
        p.line_to(30.0, 10.0);
        let before = p.subpaths.clone();
        let mut p = p.with_pen([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        assert_eq!(p.subpaths, before);
        assert_eq!(p.matrix(), [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
        p.line_to(30.0, 30.0);
    }
}
