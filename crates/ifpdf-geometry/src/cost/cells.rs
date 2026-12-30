//! The crossing count over many edges by the cells of a grid: the pairs of one tree over all
//! edges ([`super::Tree`]) from places next to each other in memory.
use super::{Edge, FEW, Item, Tree, bounds, finite, pairs};

/// An edge over more cells than this is long.
const LONG: usize = 8;
/// The lists of the cells hold at most this many entries per edge.
const ENTRIES: u64 = 3;

/// The buffers of a count by cells.
#[derive(Default)]
pub(super) struct Cells {
    /// Where the list of each cell starts in `list`, and the end of the last one.
    start: Vec<u32>,
    /// The lists of the cells: the edges whose box meets the cell, by index.
    list: Vec<u32>,
    /// The entries of one cell.
    cell: Vec<Entry>,
}

/// An entry of a cell: the edge's box, its index and whether it is long.
type Entry = ([f64; 4], u32, bool);

/// A grid over the box of the edges, both sides closed.
struct Grid {
    low: [f64; 2],
    /// Cells per unit.
    scale: [f64; 2],
    cells: [usize; 2],
}

impl Grid {
    /// The column and the row of a point within the box. Both grow with the coordinate, so the
    /// cells of a box are those from its lower corner's to its upper corner's.
    fn at(&self, x: f64, y: f64) -> [usize; 2] {
        let place = |v: f64, low: f64, scale: f64, cells: usize| {
            (((v - low) * scale) as usize).min(cells - 1)
        };
        [
            place(x, self.low[0], self.scale[0], self.cells[0]),
            place(y, self.low[1], self.scale[1], self.cells[1]),
        ]
    }

    /// The number of cells a box meets.
    fn met(&self, b: &[f64; 4]) -> usize {
        let ([x0, y0], [x1, y1]) = (self.at(b[0], b[1]), self.at(b[2], b[3]));
        (x1 - x0 + 1).saturating_mul(y1 - y0 + 1)
    }

    /// Calls `each` with the index of every cell a box meets.
    fn meeting(&self, b: &[f64; 4], mut each: impl FnMut(usize)) {
        let ([x0, y0], [x1, y1]) = (self.at(b[0], b[1]), self.at(b[2], b[3]));
        for y in y0..=y1 {
            for x in x0..=x1 {
                each(y * self.cells[0] + x);
            }
        }
    }

    /// The one cell a pair of meeting boxes belongs to: that of the lower corner of their common
    /// box, which both boxes meet.
    fn owner(&self, a: &[f64; 4], b: &[f64; 4]) -> usize {
        let [x, y] = self.at(a[0].max(b[0]), a[1].max(b[1]));
        y * self.cells[0] + x
    }

    /// The grid of the edges: cells of about their mean box, at most one per four edges, halved
    /// both ways until the lists hold at most [`ENTRIES`] entries per edge. `None`: under four
    /// cells, or more entries than an index holds.
    fn of(edges: &[Edge]) -> Option<Grid> {
        if (edges.len() as u64).saturating_mul(ENTRIES) > u64::from(u32::MAX) {
            return None;
        }
        let boxes = || edges.iter().filter(|e| finite(e)).map(|&e| bounds(e));
        let (mut n, mut mean) = (0u64, [0.0f64; 2]);
        let mut b = [f64::INFINITY; 2].map(|v| [v, -v]);
        for c in boxes() {
            n += 1;
            mean = [mean[0] + (c[2] - c[0]), mean[1] + (c[3] - c[1])];
            b = [
                [b[0][0].min(c[0]), b[0][1].max(c[2])],
                [b[1][0].min(c[1]), b[1][1].max(c[3])],
            ];
        }
        let side = [b[0][1] - b[0][0], b[1][1] - b[1][0]];
        let most = n as f64 / 4.0;
        // How many mean boxes a side holds; a side of no length (0 / 0) holds one.
        let hold = |side: f64, sum: f64| (side / (sum / n as f64)).min(most).max(1.0);
        let (mut nx, mut ny) = (hold(side[0], mean[0]), hold(side[1], mean[1]));
        if nx * ny > most {
            nx = (nx / (nx * ny / most).sqrt()).min(most).max(1.0);
            ny = (most / nx).min(ny).max(1.0);
        }
        let mut cells = [nx as usize, ny as usize];
        loop {
            if cells[0].saturating_mul(cells[1]) < 4 {
                return None;
            }
            let scale = |side: f64, cells: usize| {
                let scale = cells as f64 / side;
                if scale.is_finite() { scale } else { 0.0 }
            };
            let grid = Grid {
                low: [b[0][0], b[1][0]],
                scale: [scale(side[0], cells[0]), scale(side[1], cells[1])],
                cells,
            };
            let mut left = n * ENTRIES;
            let fits = boxes().all(|c| {
                let met = grid.met(&c) as u64;
                let fits = met <= left;
                left = left.saturating_sub(met);
                fits
            });
            if fits {
                return Some(grid);
            }
            cells = cells.map(|n| (n / 2).max(1));
        }
    }
}

impl Cells {
    /// Finds each pair of `edges` whose boxes meet once and gives it to `pair`, whose `false`
    /// stops the count. `false`: no grid fits the edges ([`Grid::of`]) and nothing was given.
    ///
    /// An edge is listed in every cell its box meets, and a pair is given only in the cell it
    /// belongs to ([`Grid::owner`]). Two long edges (over more than [`LONG`] cells) share many
    /// cells, so they are paired by a tree of their own and not in the cells. A cell of more than
    /// [`FEW`] entries is paired by a tree too, its long edges as the set that is not paired within
    /// itself; in the others the short ones are paired in the order of `x0`, and each with the long
    /// ones. So a pair is met at most [`LONG`] times and the box tests stay within a constant of
    /// `(n + pairs) · log n`, wherever the edges lie.
    pub(super) fn pairs(
        &mut self,
        edges: &[Edge],
        items: &mut Vec<Item>,
        tree: &mut Tree,
        pair: &mut impl FnMut(&Edge, &Edge) -> bool,
    ) -> bool {
        let Some(grid) = Grid::of(edges) else {
            return false;
        };
        let Cells { start, list, cell } = self;
        start.clear();
        start.resize(grid.cells[0] * grid.cells[1] + 1, 0);
        items.clear();
        let boxes = || {
            let boxes = edges.iter().enumerate();
            let boxes = boxes.map(|(i, &e)| (bounds(e), e, i as u32));
            boxes.filter(|(_, e, _)| finite(e))
        };
        for (b, e, _) in boxes() {
            grid.meeting(&b, |c| {
                if let Some(n) = start.get_mut(c) {
                    *n += 1;
                }
            });
            if grid.met(&b) > LONG {
                items.push((b, e));
            }
        }
        let long = items.len();
        if !pairs(items, long, tree, &mut |a, b| pair(&a.1, &b.1)) {
            return true;
        }
        // The end of each list, then, filled from its end, its start.
        let mut end = 0;
        for n in start.iter_mut() {
            end += *n;
            *n = end;
        }
        list.clear();
        list.resize(end as usize, 0);
        for (b, _, i) in boxes().rev() {
            grid.meeting(&b, |c| {
                if let Some(n) = start.get_mut(c) {
                    *n -= 1;
                    if let Some(slot) = list.get_mut(*n as usize) {
                        *slot = i;
                    }
                }
            });
        }
        let edge = |i: u32| edges.get(i as usize);
        for (c, ends) in start.windows(2).enumerate() {
            let &[from, to] = ends else { continue };
            let listed = list.get(from as usize..to as usize).unwrap_or_default();
            if listed.len() < 2 {
                continue;
            }
            cell.clear();
            cell.extend(listed.iter().filter_map(|&i| {
                let b = bounds(*edge(i)?);
                Some((b, i, grid.met(&b) > LONG))
            }));
            if cell.len() > FEW {
                items.clear();
                let of = |long: bool| {
                    let entries = cell.iter().filter(move |(_, _, l)| *l == long);
                    entries.filter_map(|&(b, i, _)| edge(i).map(|&e| (b, e)))
                };
                items.extend(of(false));
                let short = items.len();
                items.extend(of(true));
                let mut own = |a: &Item, b: &Item| grid.owner(&a.0, &b.0) != c || pair(&a.1, &b.1);
                if !pairs(items, short, tree, &mut own) {
                    return true;
                }
                continue;
            }
            // The short ones in the order of `x0`, then the long ones in theirs.
            cell.sort_unstable_by(|(a, i, long), (b, j, other)| {
                let by_x = a[0].total_cmp(&b[0]);
                long.cmp(other).then(by_x).then(i.cmp(j))
            });
            let short = cell.partition_point(|(_, _, long)| !long);
            let long = cell.get(short..).unwrap_or_default();
            for (at, (a, i, _)) in cell.iter().enumerate().take(short) {
                let next = cell.get(at + 1..short).unwrap_or_default();
                let near = |(b, _, _): &&Entry| b[0] <= a[2];
                let others = next.iter().take_while(near);
                for (b, j, _) in others.chain(long.iter().take_while(near)) {
                    #[cfg(test)]
                    super::seen::boxes(1);
                    let apart = b[1] > a[3] || a[1] > b[3] || a[0] > b[2];
                    if apart || grid.owner(a, b) != c {
                        continue;
                    }
                    if let (Some(e), Some(f)) = (edge(*i), edge(*j))
                        && !pair(e, f)
                    {
                        return true;
                    }
                }
            }
        }
        true
    }
}
