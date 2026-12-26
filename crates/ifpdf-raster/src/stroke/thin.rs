//! A thin segment (§4.2) and a thin line point (§4.3): exactly one pixel per row or column by the
//! centre rule, in integers; the exact abscissa — in `i128`. For a raster that is averaged
//! afterwards — `side` pixels, one pixel of the finished picture: those with the centre in [X −
//! side/2, X + side/2), X the abscissa plus 1/256.

use super::geom::P;
use crate::region::{Builder, PixelRect, Runs};

/// ⌈a/b⌉ for b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -((-a).div_euclid(b))
}

/// Pixels of one row: `(row, first column, the column after the last)`.
pub(crate) type Span = (i64, i64, i64);

/// The spans of a thin segment on their way to the list: pixels along the main axis with one last
/// transverse coordinate are one piece, `more` + 1 across.
struct Pen<'a> {
    vertical: bool,
    /// The transverse coordinate falls along the main axis.
    falls: bool,
    more: i64,
    bounds: &'a PixelRect,
    out: &'a mut Vec<Span>,
    /// The last transverse coordinate, the main ones [from, to).
    open: Option<(i64, i64, i64)>,
}

impl Pen<'_> {
    fn put(&mut self, t: i64, from: i64, to: i64) {
        if let Some((at, _, end)) = &mut self.open
            && (*at, *end) == (t, from)
        {
            *end = to;
            return;
        }
        self.flush();
        self.open = Some((t, from, to));
    }

    fn flush(&mut self) {
        if let Some((t, from, to)) = self.open.take() {
            let across = (t.saturating_sub(self.more), t.saturating_add(1));
            if self.vertical {
                self.block((from, to), across);
            } else {
                self.beside(across, (from, to));
            }
        }
    }

    /// The next columns `cols` of a segment along the rows: each of `rows` goes on where the piece
    /// before left it, a new one follows in the segment's direction. So the list is one span to a
    /// row, ascending or descending, and there is nothing to sort.
    fn beside(&mut self, rows: (i64, i64), cols: (i64, i64)) {
        let b = self.bounds;
        let (r0, r1) = (rows.0.max(b.y0.into()), rows.1.min(b.y1.into()));
        let (c0, c1) = (cols.0.max(b.x0.into()), cols.1.min(b.x1.into()));
        if c0 >= c1 {
            return;
        }
        for at in 0..(r1 - r0).max(0) {
            let r = if self.falls { r1 - 1 - at } else { r0 + at };
            let same = |s: &&mut Span| s.0 == r && s.2 == c0;
            let near = self.out.iter_mut().rev().take(self.more as usize + 1);
            match near.into_iter().find(same) {
                Some(span) => span.2 = c1,
                None => self.out.push((r, c0, c1)),
            }
        }
    }

    fn block(&mut self, rows: (i64, i64), cols: (i64, i64)) {
        let b = self.bounds;
        let (r0, r1) = (rows.0.max(b.y0.into()), rows.1.min(b.y1.into()));
        let (c0, c1) = (cols.0.max(b.x0.into()), cols.1.min(b.x1.into()));
        if c0 < c1 {
            self.out.extend((r0..r1).map(|r| (r, c0, c1)));
        }
    }
}

/// The pixels [first, after the last) of a point along one axis: `more` + 1 of them, by the centre
/// rule.
fn around(v: i64, more: i64) -> (i64, i64) {
    let last = v.saturating_add(128 * more) >> 8;
    (last - more, last + 1)
}

/// The pixels of a thin segment `a → b` (`fixed`), `side` across, inside the box `bounds`. The body
/// is enumerated only over the rows or columns of the box, so the work is no more than `side` times
/// its side.
pub(crate) fn pixels(a: P, b: P, side: u8, bounds: &PixelRect, out: &mut Vec<Span>) {
    // The axes are swapped so that the 'main' one is that along which the segment is longer (or
    // equal): almost vertical — the main one is y.
    let vertical = (b.0 - a.0).abs() <= (b.1 - a.1).abs();
    let more = i64::from(side.max(1)) - 1;
    let mut pen = Pen {
        vertical,
        falls: false,
        more,
        bounds,
        out,
        open: None,
    };
    if a == b && more > 0 {
        // A point: by the same rule along both axes.
        pen.block(around(a.1, more), around(a.0, more));
        return;
    }
    let swap = |p: P| if vertical { p } else { (p.1, p.0) };
    // The segment moved across by (side − 1)/2 pixel: its pixel is the last one, `more` before it.
    let moved = |p: P| (p.0.saturating_add(128 * more), p.1);
    let (mut p0, mut p1) = (moved(swap(a)), moved(swap(b)));
    if p0.1 > p1.1 {
        std::mem::swap(&mut p0, &mut p1);
    }
    let ((x0, y0), (x1, y1)) = (p0, p1);
    let (dx, dy) = (x1 - x0, y1 - y0);
    pen.falls = dx < 0;
    // An additional pixel at the start P0: the centre before the start by no more than 0.5 in the
    // L1 norm.
    let f0 = y0 & 255;
    if f0 > 128 && (dx == 0 || (f0 - 128) + ((x0 & !255) + 128 - x0).abs() <= 128) {
        pen.put(x0 >> 8, y0 >> 8, (y0 >> 8) + 1);
    }
    // The body: the rows with the centre in [y0, y1) — inside the box.
    let (lo, hi) = if vertical {
        (bounds.y0, bounds.y1)
    } else {
        (bounds.x0, bounds.x1)
    };
    let r0 = ceil_div(i128::from(y0) - 128, 256).max(i128::from(lo)) as i64;
    let r1 = ceil_div(i128::from(y1) - 128, 256).min(i128::from(hi)) as i64;
    if x0 >> 8 == x1 >> 8 {
        if r0 < r1 {
            pen.put(x0 >> 8, r0, r1);
        }
    } else {
        let (x0, y0, dx, dy) = (
            i128::from(x0),
            i128::from(y0),
            i128::from(dx),
            i128::from(dy),
        );
        for r in r0..r1 {
            // The pixel ⌈X + 1/256⌉ − 1, X — the exact abscissa at height r + ½.
            let yc = 256 * i128::from(r) + 128;
            let num = x0 * dy + dx * (yc - y0) + dy;
            let t = ceil_div(num, 256 * dy) - 1;
            pen.put(
                t.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
                r,
                r + 1,
            );
        }
    }
    // At the end P1.
    let f1 = y1 & 255;
    if f1 < 128 && (dx == 0 || (128 - f1) + ((x1 & !255) + 128 - x1).abs() <= 128) {
        pen.put(x1 >> 8, y1 >> 8, (y1 >> 8) + 1);
    }
    pen.flush();
}

/// The number of body pixels of the segment inside the box and two additional ones — before drawing
/// (R14). One per row or column whatever the number of pixels across
/// ([`super::StrokeLimits::thin_pixels`]); a point has `side` rows.
pub(crate) fn estimate(a: P, b: P, side: u8, bounds: &PixelRect) -> u64 {
    let vertical = (b.0 - a.0).abs() <= (b.1 - a.1).abs();
    let (m0, m1, lo, hi) = if vertical {
        (a.1.min(b.1), a.1.max(b.1), bounds.y0, bounds.y1)
    } else {
        (a.0.min(b.0), a.0.max(b.0), bounds.x0, bounds.x1)
    };
    let (r0, r1) = if a == b {
        around(a.1, i64::from(side.max(1)) - 1)
    } else {
        (m0 >> 8, (m1 >> 8) + 1)
    };
    let (r0, r1) = (r0.max(i64::from(lo)), r1.min(i64::from(hi)));
    (r1 - r0).max(0) as u64 + 2
}

/// The set of the spans' pixels; `spans` is sorted, at no cost when it is ascending or descending.
pub(crate) fn runs(spans: &mut [Span]) -> Runs {
    spans.sort_unstable();
    let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
        return Runs::default();
    };
    let rows = (last.0 - first.0 + 1) as usize;
    let mut b = Builder::sized(first.0 as i32, (rows, spans.len()));
    let mut buf: Vec<(i64, i64)> = Vec::new();
    for row in spans.chunk_by(|a, b| a.0 == b.0) {
        buf.extend(row.iter().map(|&(_, from, to)| (from, to)));
        if let Some(&(r, ..)) = row.first() {
            b.row(r as i32, &mut buf);
        }
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PixelRect = PixelRect {
        x0: 0,
        y0: 0,
        x1: 100,
        y1: 100,
    };

    fn line(a: (f64, f64), b: (f64, f64)) -> Runs {
        let f = |v: f64| (v * 256.0) as i64;
        let mut px = Vec::new();
        pixels((f(a.0), f(a.1)), (f(b.0), f(b.1)), 1, &PAGE, &mut px);
        runs(&mut px)
    }

    fn cols(r: &Runs, row: i32) -> Vec<[i32; 2]> {
        r.row(row).to_vec()
    }

    /// Examples of §4.2 at 72 ppi (device y = 100 − y): `10 10 m 20 10 l` — row 90, columns 10–20;
    /// `10.5 → 20.5` — 10–19; `10.75 → 20.75` — 10–20.
    #[test]
    fn horizontal_ends() {
        assert_eq!(cols(&line((10.0, 90.0), (20.0, 90.0)), 90), vec![[10, 21]]);
        assert_eq!(cols(&line((10.5, 90.0), (20.5, 90.0)), 90), vec![[10, 20]]);
        assert_eq!(
            cols(&line((10.75, 90.0), (20.75, 90.0)), 90),
            vec![[10, 21]]
        );
    }

    /// A 45° diagonal `2 2 m 12 12 l` — one pixel each in rows 88–97 (8–17 from the bottom).
    #[test]
    fn diagonal_one_per_row() {
        let r = line((2.0, 98.0), (12.0, 88.0));
        assert_eq!(r.count(), 10);
        assert_eq!(r.bounds().map(|b| (b.y0, b.y1)), Some((88, 98)));
        for (_, spans) in r.rows() {
            assert_eq!(spans.len(), 1);
            assert_eq!(spans[0][1] - spans[0][0], 1);
        }
    }

    /// §4.3: a point paints its pixel, except `frac(y) = 0.5`.
    #[test]
    fn dot_rule() {
        assert_eq!(line((20.0, 79.5), (20.0, 79.5)).count(), 0);
        assert_eq!(line((20.0, 80.0), (20.0, 80.0)).count(), 1);
        assert_eq!(line((20.5, 79.75), (20.5, 79.75)).count(), 1);
    }

    /// The body is enumerated only inside the box; the result is the same as clipping the whole
    /// segment.
    #[test]
    fn bounds_limit_the_body() {
        let f = |v: f64| (v * 256.0) as i64;
        let (a, b) = ((f(5.3), f(-1e6)), (f(40.7), f(1e6)));
        let mut px = Vec::new();
        pixels(a, b, 1, &PAGE, &mut px);
        assert!(px.len() <= 102);
        assert!(estimate(a, b, 1, &PAGE) <= 102);
        let r = runs(&mut px);
        assert_eq!(r.bounds().map(|b| (b.y0, b.y1)), Some((0, 100)));
    }

    /// At `side` 2 and 4 the pixels of a segment are, in each row or column, those with the centre
    /// in [X − side/2, X + side/2), X the exact transverse coordinate plus 1/256; past an end, those
    /// of the moved segment's end pixel. A point follows the rule on both axes.
    #[test]
    fn output_pixel_across_is_centred() {
        type D = (i64, i64);
        // Every pixel of the page by the rule itself, in 1/256 pixel; `k` across.
        let rule = |a: D, b: D, k: i64| {
            let upright = (b.0 - a.0).abs() <= (b.1 - a.1).abs();
            let turn = |p: D| if upright { p } else { (p.1, p.0) };
            let mut ends = [turn(a), turn(b)];
            ends.sort_by_key(|p| p.1);
            let [(x0, y0), (x1, y1)] = ends;
            let (dx, dy) = (x1 - x0, y1 - y0);
            // An end pixel: the cell of the moved end, its centre on the far side of the end and no
            // more than half a pixel away.
            let past = |(x, y): D, far: i64| {
                let x = x + 128 * (k - 1);
                let (cx, cy) = (x.div_euclid(256) * 256 + 128, y.div_euclid(256) * 256 + 128);
                let aside = if dx == 0 { 0 } else { (cx - x).abs() };
                ((cy - y) * far > 0 && (cy - y).abs() + aside <= 128)
                    .then_some((x.div_euclid(256), y.div_euclid(256)))
            };
            let ends = [past((x1, y1), 1), past((x0, y0), -1)];
            let mut want = Vec::new();
            for main in 0..100 {
                for across in 0..100 {
                    let (cm, ca) = (256 * main + 128, 256 * across + 128);
                    let off = (ca - x0 - 1) * dy - dx * (cm - y0);
                    let body = cm >= y0 && cm < y1 && off >= -128 * k * dy && off < 128 * k * dy;
                    let end = ends
                        .iter()
                        .flatten()
                        .any(|&(t, m)| m == main && across <= t && across > t - k);
                    if body || end {
                        want.push(if upright {
                            (main, across)
                        } else {
                            (across, main)
                        });
                    }
                }
            }
            want.sort_unstable();
            want
        };
        let dot = |a: D, k: i64| {
            let near = |c: i64, v: i64| (-128 * k..128 * k).contains(&(256 * c + 128 - v - 1));
            let mut want = Vec::new();
            for r in 0..100 {
                want.extend(
                    (0..100)
                        .filter(|&c| near(r, a.1) && near(c, a.0))
                        .map(|c| (r, c)),
                );
            }
            want
        };
        // The pixels (row, column) of a set.
        let single = |set: &Runs| -> Vec<(i64, i64)> {
            set.rows()
                .flat_map(|(r, spans)| {
                    spans
                        .iter()
                        .flat_map(move |s| (s[0]..s[1]).map(move |c| (r, c)))
                })
                .map(|(r, c)| (i64::from(r), i64::from(c)))
                .collect()
        };
        let f = |p: (f64, f64)| ((p.0 * 256.0) as i64, (p.1 * 256.0) as i64);
        for k in [2u8, 4] {
            for (a, b) in [
                ((10.0, 40.0), (60.0, 40.0)),
                ((10.25, 40.375), (60.75, 40.375)),
                ((40.0, 10.0), (40.0, 60.0)),
                ((40.625, 10.25), (40.625, 60.75)),
                ((10.0, 10.0), (50.0, 50.0)),
                ((10.25, 10.5), (50.25, 50.5)),
                ((10.0, 20.0), (70.0, 33.0)),
                ((10.3, 20.6), (70.8, 33.1)),
                ((20.0, 10.0), (33.0, 70.0)),
                ((33.1, 70.8), (20.6, 10.3)),
            ] {
                let mut got = Vec::new();
                pixels(f(a), f(b), k, &PAGE, &mut got);
                let got = single(&runs(&mut got));
                assert_eq!(got, rule(f(a), f(b), i64::from(k)), "{k}: {a:?} {b:?}");
            }
            for a in [(20.0, 30.0), (20.5, 30.5)] {
                let mut got = Vec::new();
                pixels(f(a), f(a), k, &PAGE, &mut got);
                let got = single(&runs(&mut got));
                assert_eq!(got.len(), usize::from(k) * usize::from(k));
                assert_eq!(got, dot(f(a), i64::from(k)), "{k}: {a:?}");
                // What `StrokeLimits::thin_pixels` promises: at most `k` pixels to a counted step.
                let steps = estimate(f(a), f(a), k, &PAGE);
                assert!(got.len() as u64 <= steps * u64::from(k), "{k}: {steps}");
            }
        }
    }
}
