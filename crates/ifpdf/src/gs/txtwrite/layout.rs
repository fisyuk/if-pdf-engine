//! Formats 1, 2 and 3 of `txtwrite`: lines, merging, the character cell and the
//! text.
//!
//! Each step is bounded on broken input (principle 7): the work of a step on a page is counted
//! against [`LIMIT`], and a step that passes it gives `None`, which the run reports as
//! `pdf.limit`.
use std::collections::VecDeque;

use super::collect::{LIMIT, Piece, Unit};

/// A line: the pieces whose starts have the same device y, in 24.8 (§3.1).
pub struct Line {
    pub y: i64,
    pub ymin: f64,
    pub ymax: f64,
    pub pieces: Vec<Piece>,
}

impl Line {
    fn top(&self) -> f64 {
        self.y as f64 / 256.0
    }
}

/// Adds `n` to the work of a step; `None` past [`LIMIT`].
fn spend(work: &mut u64, n: usize) -> Option<()> {
    *work = work.saturating_add(n as u64);
    (*work <= LIMIT).then_some(())
}

/// §3.1–§3.3: the pieces in lines, adjacent lines and pieces merged. `None` when the merging of
/// lines passes [`LIMIT`].
pub fn lines(pieces: &[Piece]) -> Option<Vec<Line>> {
    // §3.1: a line per start y; its pieces by start x, equal starts in drawing order.
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    order.sort_by_key(|&i| (pieces[i].start[1], pieces[i].start[0]));
    let mut found: Vec<Line> = Vec::new();
    let mut at = 0;
    while at < order.len() {
        let y = pieces[order[at]].start[1];
        let end = at + order[at..].partition_point(|&i| pieces[i].start[1] == y);
        let group = &order[at..end];
        // The piece that opens the line is the first drawn; the line of the first piece of the
        // page keeps the extent 0 … 0 (§3.1), the others widen it.
        let opener = group.iter().copied().min().unwrap_or(0);
        let (mut ymin, mut ymax) = if opener == 0 {
            (0.0, 0.0)
        } else {
            (pieces[opener].ymin, pieces[opener].ymax)
        };
        for &i in group.iter().filter(|&&i| i != opener) {
            let p = &pieces[i];
            ymin = ymin.min(p.ymin).min(p.ymax);
            ymax = ymax.max(p.ymin).max(p.ymax);
        }
        found.push(Line {
            y,
            ymin,
            ymax,
            pieces: group.iter().map(|&i| pieces[i].clone()).collect(),
        });
        at = end;
    }
    // §3.2: adjacent lines; a merged line is compared again with the next one.
    let mut work = 0u64;
    let mut lines: Vec<Line> = Vec::with_capacity(found.len());
    for l in found {
        if let Some(u) = lines.last_mut() {
            let overlap = (u.top() + u.ymax) - (l.top() + l.ymin);
            if overlap >= (u.ymax - u.ymin) / 4.0 {
                spend(&mut work, u.pieces.len() + l.pieces.len())?;
                if !collide(u, &l) {
                    u.pieces = merge(std::mem::take(&mut u.pieces), l.pieces);
                    continue;
                }
            }
        }
        lines.push(l);
    }
    // §3.3: pieces of a line.
    for line in &mut lines {
        let mut merged: Vec<Piece> = Vec::with_capacity(line.pieces.len());
        for q in std::mem::take(&mut line.pieces) {
            if let Some(p) = merged.last_mut() {
                let w = width(p);
                let gap = q.x0() - p.end[0];
                if gap < 2.0 * w {
                    if gap >= w / 2.0 {
                        p.units.push(Unit {
                            c: ' ',
                            dx: gap,
                            step: 0.0,
                            adv: 0.0,
                        });
                    }
                    p.units.extend(q.units);
                    p.end = q.end;
                    continue;
                }
            }
            merged.push(q);
        }
        line.pieces = merged;
    }
    Some(lines)
}

/// The pieces of two lines by start x; on equal starts the upper line's first, each line in its
/// own order (§3.2).
fn merge(upper: Vec<Piece>, lower: Vec<Piece>) -> Vec<Piece> {
    let mut out = Vec::with_capacity(upper.len() + lower.len());
    let mut lower = lower.into_iter().peekable();
    for p in upper {
        while let Some(q) = lower.next_if(|q| q.start[0] < p.start[0]) {
            out.push(q);
        }
        out.push(p);
    }
    out.extend(lower);
    out
}

/// The average character width of a piece in device pixels (§3.3).
fn width(p: &Piece) -> f64 {
    (p.end[0] - p.x0()) / p.units.len().max(1) as f64
}

/// §3.2: a piece `a` of the upper line collides with a piece `b` of the lower line when `a`
/// starts within `b`, or starts left of `b` and ends right of `b`'s start. The upper pieces are
/// in start order, so per `b` one search and one running maximum of the ends decide.
fn collide(u: &Line, l: &Line) -> bool {
    let mut reach = Vec::with_capacity(u.pieces.len());
    let mut most = f64::NAN;
    for a in &u.pieces {
        most = most.max(a.end[0]);
        reach.push(most);
    }
    l.pieces.iter().any(|b| {
        let at = u.pieces.partition_point(|a| a.x0() < b.x0());
        let within = u.pieces.get(at).is_some_and(|a| a.x0() <= b.end[0]);
        within || (at > 0 && reach[at - 1] > b.x0())
    })
}

/// §3.4–§3.5: the text of the page (formats 2 and 3); `width` is the page width in whole device
/// pixels. `None` when the spaces of the page pass [`LIMIT`].
pub fn text(lines: &[Line], width: u32) -> Option<String> {
    let page = width as f32;
    let mut m0 = page;
    for p in lines.iter().flat_map(|l| &l.pieces) {
        m0 = m0.min(p.size as f32);
    }
    let mut m = m0;
    for line in lines {
        for (j, p) in line.pieces.iter().enumerate() {
            let n = p.units.len() as f32;
            let w = ((p.end[0] - p.x0()) / p.units.len().max(1) as f64) as f32;
            match line.pieces.get(j + 1) {
                Some(next) => {
                    if p.x0() as f32 + (n + 1.0) * m > next.x0() as f32 && w > 0.001 {
                        m = w;
                    }
                }
                None => {
                    if w < m && w >= 0.75 * m0 {
                        m = w;
                    }
                }
            }
        }
    }
    let cell = page / (page / m).ceil();
    //
    //
    let grid = cell > 0.0 && cell.is_finite();
    let mut spaces = 0u64;
    let mut out = String::new();
    for line in lines {
        let mut pos = 0f32;
        for p in &line.pieces {
            // A start right of the page pads past its edge, as gs.
            let x = p.x0() as f32;
            if grid {
                // §3.5 in single precision; counted, so a sum that stops growing ends at the limit.
                let mut n = 0usize;
                while pos < x {
                    n += 1;
                    pos += cell;
                    if spaces + n as u64 > LIMIT {
                        return None;
                    }
                }
                spaces += n as u64;
                out.extend(std::iter::repeat_n(' ', n));
            }
            out.extend(p.units.iter().map(|u| u.c));
            pos += p.units.len() as f32 * cell;
        }
        out.push_str("\r\n");
    }
    Some(out)
}

/// §4: the blocks of format 1, each a list of block lines, each a list of pieces. `None` when the
/// pieces examined and repeated for the page pass [`LIMIT`]: gs's duplicates (§4) can make the
/// output quadratic in the pieces of a line.
pub fn blocks(lines: &[Line]) -> Option<Vec<Vec<Vec<&Piece>>>> {
    // The remaining lines with their tops; a line's pieces start at or below its top.
    let mut rest: VecDeque<(f64, VecDeque<&Piece>)> = lines
        .iter()
        .filter(|l| !l.pieces.is_empty())
        .map(|l| (l.top(), l.pieces.iter().collect()))
        .collect();
    let mut work = 0u64;
    let mut out = Vec::new();
    loop {
        let mut block: Vec<Vec<&Piece>> = Vec::new();
        let Some((_, line0)) = rest.front_mut() else {
            if out.is_empty() {
                out.push(block);
            }
            return Some(out);
        };
        let first = line0.pop_front()?;
        let mut b = [0.0f64; 4];
        let mut from = 0;
        if line0.is_empty() {
            rest.pop_front();
        } else {
            b = [
                first.x0(),
                first.y0(),
                first.end[0],
                first.end[1] + first.ymax,
            ];
            from = 1;
        }
        block.push(vec![first]);
        let mut li = from;
        while li < rest.len() {
            // Lines are in the order of their tops and b[3] only falls: past it no line joins.
            if rest[li].0 > b[3] {
                break;
            }
            let mut pi = 0;
            while pi < rest[li].1.len() {
                spend(&mut work, 1)?;
                let p = rest[li].1[pi];
                // Pieces are in start order and b[2] only falls: past it no piece joins.
                if p.x0() > b[2] {
                    break;
                }
                if p.end[0] < b[0] || p.y0() > b[3] {
                    pi += 1;
                    continue;
                }
                if rest[li].1.len() == 1 {
                    spend(&mut work, li)?;
                    block.push(vec![p]);
                    rest.remove(li);
                    break;
                }
                let tail = rest[li].1.range(pi..);
                spend(&mut work, tail.clone().map(|q| 1 + q.units.len()).sum())?;
                block.push(tail.copied().collect());
                b[0] = b[0].min(p.x0());
                b[1] = b[1].min(p.y0());
                b[2] = b[2].min(p.end[0]);
                b[3] = b[3].min(p.end[1] + p.ymax);
                pi += 1;
            }
            // After a lone piece its line is gone, and the line that took its index is skipped
            // in this pass.
            li += 1;
        }
        out.push(block);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A piece of `n` scalars starting at (x, y) pixels, `w` pixels wide, extent −10 … 2.
    fn piece(x: f64, y: f64, w: f64, n: usize, size: f64) -> Piece {
        let unit = Unit {
            c: 'a',
            dx: w / n as f64,
            step: 0.0,
            adv: 0.0,
        };
        Piece {
            start: [(x * 256.0) as i64, (y * 256.0) as i64],
            end: [x + w, y],
            size,
            font: Vec::new(),
            ymin: -10.0,
            ymax: 2.0,
            ctm: [1.0, 0.0, 0.0, 1.0],
            type3_end: None,
            units: vec![unit; n],
        }
    }

    fn page(pieces: &[Piece], width: u32) -> Option<String> {
        text(&lines(pieces)?, width)
    }

    /// Ruling item 7a: a start far right of the page, whose padding outgrows [`LIMIT`], ends
    /// with `None`, and a cell of zero, a negative or a NaN width ends without padding.
    #[test]
    fn text_padding_is_bounded() {
        assert!(page(&[piece(1e12, 100.0, 6.0, 1, 12.0)], 612).is_none());
        // Size 0 gives m = 0 and a zero cell; size −1 a negative cell; page width 0 a NaN cell.
        for (size, w) in [(0.0, 612), (-1.0, 612), (12.0, 0)] {
            let got = page(&[piece(300.0, 100.0, 6.0, 1, size)], w).expect("bounded");
            assert_eq!(got, "a\r\n", "size {size}, width {w}");
        }
    }

    /// Ruling item 7b: 100 000 pieces on one line, drawn right to left, give one block each; the
    /// same count of pieces joining a block, each repeating the rest of its line (§4), passes the
    /// limit instead of writing a quadratic output.
    #[test]
    fn blocks_stay_linear() {
        let n = 100_000;
        let row: Vec<Piece> = (0..n)
            .rev()
            .map(|i| piece(10.0 * i as f64, 100.0, 3.0, 1, 12.0))
            .collect();
        let one = lines(&row).expect("lines");
        assert_eq!(one.len(), 1);
        let got = blocks(&one).expect("blocks");
        assert_eq!(got.len(), n);
        assert_eq!(got.iter().flatten().flatten().count(), n);
        assert!(got[1][0][0].x0() == 10.0, "left to right");
        // A wide first piece with a neighbour, and below it, within its band, pieces of zero
        // width at one point: each joins and repeats all after it.
        let mut joined = vec![
            piece(0.0, 100.0, 1000.0, 4, 12.0),
            piece(2000.0, 100.0, 6.0, 1, 12.0),
        ];
        joined.extend((0..n).map(|_| piece(10.0, 101.0, 0.0, 1, 12.0)));
        let two = lines(&joined).expect("lines");
        assert_eq!(two.len(), 2, "colliding lines stay apart");
        assert!(blocks(&two).is_none());
    }
}
