//! A set of pixels by rows: the fill result and the clip region (§5).

/// A rectangle of pixels: columns [x0, x1), rows [y0, y1). Empty if x1 ≤ x0 or y1 ≤ y0; the corners
/// of an empty one are stored as they are, its place is the point (x1, y1) (§5.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct PixelRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PixelRect {
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// The smallest rectangle that holds both.
    pub fn join(&self, other: &PixelRect) -> PixelRect {
        PixelRect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// The intersection: the largest x0, y0 and the smallest x1, y1; for an empty one the place is
    /// its (x1, y1), as for any empty one (§5.2).
    pub fn intersect(&self, other: &PixelRect) -> PixelRect {
        PixelRect {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    pub fn area(&self) -> u64 {
        if self.is_empty() {
            0
        } else {
            (i64::from(self.x1) - i64::from(self.x0)) as u64
                * (i64::from(self.y1) - i64::from(self.y0)) as u64
        }
    }
}

#[cfg(test)]
thread_local! {
    /// The segments compared or walked by [`Runs::clip_rect`] and [`Runs::intersect`].
    static LOOKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A segment is compared or walked; only the tests count it.
#[inline]
fn looked() {
    #[cfg(test)]
    LOOKED.with(|n| n.set(n.get() + 1));
}

/// Pixels by rows: in a row, segments of columns [x0, x1) in ascending order, without overlaps and
/// touches.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Runs {
    top: i32,
    /// The start of a row in `spans`; the rows are `offsets.len() − 1`.
    offsets: Vec<u32>,
    spans: Vec<[i32; 2]>,
    /// The box (§5.3) computed at construction: [`Runs::bounds`] and `Area::outer` —
    /// without walking the rows. An empty set — `None`.
    frame: Option<PixelRect>,
}

/// The rows from one up to another, each of the same segments: in ascending order, without overlaps,
/// touches and empty ones.
pub type Band<'a> = ((i32, i32), &'a [[i32; 2]]);

impl Runs {
    /// Rows in order: the row number and its segments.
    pub fn rows(&self) -> impl Iterator<Item = (i32, &[[i32; 2]])> {
        self.offsets
            .windows(2)
            .enumerate()
            .filter_map(move |(index, pair)| {
                let (&[from, to], row) = (<&[u32; 2]>::try_from(pair).ok()?, index as i32);
                let spans = self.spans.get(from as usize..to as usize)?;
                (!spans.is_empty()).then_some((self.top + row, spans))
            })
    }

    /// The segments of row `row`.
    pub fn row(&self, row: i32) -> &[[i32; 2]] {
        let Some(index) = row
            .checked_sub(self.top)
            .and_then(|i| usize::try_from(i).ok())
        else {
            return &[];
        };
        match (self.offsets.get(index), self.offsets.get(index + 1)) {
            (Some(&from), Some(&to)) => self.spans.get(from as usize..to as usize).unwrap_or(&[]),
            _ => &[],
        }
    }

    /// The segments of the row `row` that meet the columns [`x0`, `x1`), whole, in order: the first is
    /// found by a search of the row, the last from it by steps that double ([`lead`]), so that a
    /// narrow piece of a long row reads no segment far from it.
    #[inline]
    pub fn met(&self, row: i32, x0: i32, x1: i32) -> &[[i32; 2]] {
        if x0 >= x1 {
            return &[];
        }
        let spans = self.row(row);
        let from = spans.partition_point(|s| {
            looked();
            s[1] <= x0
        });
        let spans = spans.get(from..).unwrap_or_default();
        let to = lead(spans, |s| s[0] < x1);
        spans.get(..to).unwrap_or_default()
    }

    /// The rows from the first one to the one after the last.
    fn range(&self) -> (i32, i32) {
        let rows = self.offsets.len().saturating_sub(1);
        (self.top, self.top.saturating_add_unsigned(rows as u32))
    }

    /// Pixels in total.
    pub fn count(&self) -> u64 {
        self.spans
            .iter()
            .map(|[a, b]| (i64::from(*b) - i64::from(*a)) as u64)
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The box of the set in whole pixels (§5.3); an empty one — `None`. Stored from construction.
    pub fn bounds(&self) -> Option<PixelRect> {
        self.frame
    }

    /// The box by walking the rows — the way it was computed before storing (tests: stored = walk).
    #[cfg(test)]
    pub(crate) fn walked_bounds(&self) -> Option<PixelRect> {
        let mut rows = self.rows();
        let (first, spans) = rows.next()?;
        let mut b = PixelRect {
            x0: spans.first()?[0],
            y0: first,
            x1: spans.last()?[1],
            y1: first + 1,
        };
        for (row, spans) in rows {
            if let (Some(a), Some(z)) = (spans.first(), spans.last()) {
                b.x0 = b.x0.min(a[0]);
                b.x1 = b.x1.max(z[1]);
                b.y1 = row + 1;
            }
        }
        Some(b)
    }

    /// An estimate of bytes.
    pub fn memory(&self) -> u64 {
        (self.offsets.capacity() * 4 + self.spans.capacity() * 8) as u64
    }

    /// The set is one rectangle: consecutive rows, each with the same segment.
    pub fn as_rect(&self) -> Option<PixelRect> {
        let bounds = self.bounds()?;
        let height = i64::from(bounds.y1) - i64::from(bounds.y0);
        let whole = self.offsets.len() as i64 - 1 == height
            && self.spans.len() as i64 == height
            && self.spans.iter().all(|s| *s == [bounds.x0, bounds.x1]);
        whole.then_some(bounds)
    }

    /// Adds the set `more`, all of whose rows lie below those of this one.
    pub fn append(&mut self, more: Runs) {
        let (Some(own), Some(new)) = (self.frame, more.frame) else {
            if self.frame.is_none() {
                *self = more;
            }
            return;
        };
        debug_assert!(own.y1 <= new.y0, "the rows of a set are added in order");
        let base = self.spans.len() as u32;
        let gap = usize::try_from(i64::from(new.y0) - i64::from(own.y1)).unwrap_or(0);
        self.offsets.extend(std::iter::repeat_n(base, gap));
        self.offsets
            .extend(more.offsets.iter().skip(1).map(|at| at + base));
        self.spans.extend(more.spans);
        self.frame = Some(PixelRect {
            x0: own.x0.min(new.x0),
            x1: own.x1.max(new.x1),
            y1: new.y1,
            ..own
        });
    }

    /// The union of `bands`, in any order; they may share rows.
    pub fn from_bands(bands: &mut [Band<'_>]) -> Runs {
        bands.sort_unstable_by_key(|&((y0, _), _)| y0);
        let Some(&((top, _), _)) = bands.first() else {
            return Runs::default();
        };
        let mut b = Builder::sized(top, Runs::bands_size(bands));
        let mut ahead = bands.iter().peekable();
        let mut open: Vec<Band<'_>> = Vec::new();
        let mut buf = Vec::new();
        let mut y = top;
        loop {
            open.retain(|&((_, y1), _)| y < y1);
            while let Some(&band) = ahead.next_if(|&&((y0, _), _)| y0 <= y) {
                open.push(band);
            }
            if open.is_empty() {
                match ahead.peek() {
                    Some(&&((y0, _), _)) => y = y0,
                    None => return b.finish(),
                }
                continue;
            }
            let own = open.iter().flat_map(|(_, spans)| spans.iter());
            buf.extend(own.map(|&[x0, x1]| (i64::from(x0), i64::from(x1))));
            b.row(y, &mut buf);
            y += 1;
        }
    }

    /// The rows and the segments that [`Runs::from_bands`] takes room for: those of `bands`
    /// together, before any join.
    fn bands_size(bands: &[Band<'_>]) -> (usize, usize) {
        let top = bands.iter().map(|&((y0, _), _)| i64::from(y0)).min();
        let end = bands.iter().map(|&((_, y1), _)| i64::from(y1)).max();
        let rows = end.zip(top).map_or(0, |(end, top)| end - top);
        let spans = bands.iter().fold(0usize, |sum, &((y0, y1), spans)| {
            let rows = usize::try_from(i64::from(y1) - i64::from(y0)).unwrap_or(0);
            sum.saturating_add(rows.saturating_mul(spans.len()))
        });
        (usize::try_from(rows).unwrap_or(0), spans)
    }

    /// The bytes that [`Runs::from_bands`] takes for its rows and segments.
    pub fn bands_memory(bands: &[Band<'_>]) -> u64 {
        let (rows, spans) = Runs::bands_size(bands);
        (rows as u64 + 1)
            .saturating_mul(4)
            .saturating_add((spans as u64).saturating_mul(8))
    }

    /// The number of segments.
    pub fn spans(&self) -> usize {
        self.spans.len()
    }

    /// A set of separate pixels `(row, column)`; `pixels` is sorted.
    pub(crate) fn from_pixels(pixels: &mut [(i64, i64)]) -> Runs {
        pixels.sort_unstable();
        let Some(&(top, _)) = pixels.first() else {
            return Runs::default();
        };
        let mut b = Builder::new(top as i32);
        let mut row = top;
        let mut buf: Vec<(i64, i64)> = Vec::new();
        for &(r, c) in pixels.iter() {
            if r != row {
                b.row(row as i32, &mut buf);
                row = r;
            }
            buf.push((c, c + 1));
        }
        b.row(row as i32, &mut buf);
        b.finish()
    }

    /// A rectangle as a set.
    pub fn from_rect(rect: &PixelRect) -> Runs {
        let mut b = Builder::new(rect.y0);
        if !rect.is_empty() {
            for row in rect.y0..rect.y1 {
                b.row(row, &mut vec![(i64::from(rect.x0), i64::from(rect.x1))]);
            }
        }
        b.finish()
    }

    /// A bitmap as a set (painting a glyph by a mask): `rows` rows of `pitch` bytes from top to
    /// bottom, the most significant bit on the left; the top-left pixel is (`x`, `y`). A pixel
    /// with bit 1 is in the set; bytes beyond the end of `bits` are zeros. Rows and columns beyond
    /// the `i32` limit are not included.
    pub fn from_bitmap(x: i32, y: i32, width: u32, rows: u32, pitch: u32, bits: &[u8]) -> Runs {
        let mut b = Builder::new(y);
        let mut buf: Vec<(i64, i64)> = Vec::new();
        for r in 0..rows {
            let Some(row) = y.checked_add_unsigned(r) else {
                break;
            };
            let start = r as usize * pitch as usize;
            let line = bits.get(start..).unwrap_or_default();
            let mut open: Option<i64> = None;
            for c in 0..width {
                let on = line
                    .get((c / 8) as usize)
                    .is_some_and(|byte| byte & (0x80 >> (c % 8)) != 0);
                let col = i64::from(x) + i64::from(c);
                match (on, open) {
                    (true, None) => open = Some(col),
                    (false, Some(from)) => {
                        buf.push((from, col));
                        open = None;
                    }
                    _ => {}
                }
            }
            if let Some(from) = open {
                buf.push((from, i64::from(x) + i64::from(width)));
            }
            buf.retain(|&(a, z)| a >= i64::from(i32::MIN) && z <= i64::from(i32::MAX));
            b.row(row, &mut buf);
        }
        b.finish()
    }

    /// The intersection with a rectangle.
    pub fn clip_rect(&self, rect: &PixelRect) -> Runs {
        let mut b = Builder::new(rect.y0.max(self.top));
        if rect.is_empty() {
            return b.finish();
        }
        let mut buf = Vec::new();
        let (top, end) = self.range();
        for row in top.max(rect.y0)..end.min(rect.y1) {
            buf.clear();
            // Walked from the first one that is met to the first one past the columns: each segment
            // is read once, where [`Runs::met`] would count them first.
            let spans = self.row(row);
            let from = spans.partition_point(|s| {
                looked();
                s[1] <= rect.x0
            });
            for [a, z] in spans.get(from..).unwrap_or_default() {
                looked();
                if *a >= rect.x1 {
                    break;
                }
                let (a, z) = ((*a).max(rect.x0), (*z).min(rect.x1));
                if a < z {
                    buf.push((i64::from(a), i64::from(z)));
                }
            }
            b.row(row, &mut buf);
        }
        b.finish()
    }

    /// The rows that both sets may have pixels in.
    fn shared_rows(&self, other: &Runs) -> (i32, i32) {
        let ((top, end), (own, last)) = (self.range(), other.range());
        (top.max(own), end.min(last))
    }

    /// The rows and the segments of the intersection with `other` where one of the two has a single
    /// segment in each row of both: a rectangle or a box around the other set.
    fn met_by_one(&self, other: &Runs) -> Option<(usize, usize)> {
        let (mut first, mut last, mut sum) = (None, 0, 0);
        let (top, end) = self.shared_rows(other);
        for row in top..end {
            let met = match (self.row(row), other.row(row)) {
                (_, []) | ([], _) => continue,
                ([one], _) => other.met(row, one[0], one[1]).len(),
                (_, [one]) => self.met(row, one[0], one[1]).len(),
                _ => return None,
            };
            if met > 0 {
                (first, last) = (first.or(Some(i64::from(row))), i64::from(row));
                sum += met;
            }
        }
        let rows = first.map_or(0, |first| last - first + 1);
        Some((usize::try_from(rows).unwrap_or(0), sum))
    }

    /// The intersection of sets: a merge of the segments of each row, in which a side that lies
    /// before the other one catches up by a search ([`past`]).
    pub fn intersect(&self, other: &Runs) -> Runs {
        let mut b = match self.met_by_one(other) {
            Some(size) => Builder::sized(self.top.max(other.top), size),
            None => Builder::new(self.top.max(other.top)),
        };
        let mut buf = Vec::new();
        let (top, end) = self.shared_rows(other);
        for row in top..end {
            let (spans, theirs) = (self.row(row), other.row(row));
            if spans.is_empty() || theirs.is_empty() {
                continue;
            }
            buf.clear();
            let (mut i, mut j) = (0, 0);
            looked();
            while let (Some([a0, a1]), Some([b0, b1])) = (spans.get(i), theirs.get(j)) {
                let (lo, hi) = ((*a0).max(*b0), (*a1).min(*b1));
                if a1 <= b0 {
                    i = past(spans, i, *b0);
                } else if b1 <= a0 {
                    j = past(theirs, j, *a0);
                } else {
                    looked();
                    buf.push((i64::from(lo), i64::from(hi)));
                    if a1 < b1 {
                        i += 1;
                    } else {
                        j += 1;
                    }
                }
            }
            b.row(row, &mut buf);
        }
        b.finish()
    }
}

/// The place of the first segment of `spans` after the one at `at` that ends past the column `x`,
/// which that one does not.
fn past(spans: &[[i32; 2]], at: usize, x: i32) -> usize {
    let rest = spans.get(at + 1..).unwrap_or_default();
    at + 1 + lead(rest, |s| s[1] <= x)
}

/// The number of the first segments of `spans` that `holds` is true of: by steps that double what is
/// known, then by a search inside the last of them. So a count of none costs one comparison and of one
/// two, as in a walk, and a large one few.
#[inline]
fn lead(spans: &[[i32; 2]], holds: impl Fn(&[i32; 2]) -> bool) -> usize {
    let holds = |s: &[i32; 2]| {
        looked();
        holds(s)
    };
    let (mut known, mut step) = (0, 1);
    while spans.get(known + step - 1).is_some_and(holds) {
        known += step;
        step = known;
    }
    if step == 1 {
        return known;
    }
    let rest = spans.get(known..(known + step - 1).min(spans.len()));
    known + rest.unwrap_or_default().partition_point(holds)
}

/// The [`Runs`] builder: rows ascending, spans in a row in any order; they are sorted and merged.
pub(crate) struct Builder {
    runs: Runs,
    next: i32,
    started: bool,
}

impl Builder {
    pub(crate) fn new(top: i32) -> Builder {
        Builder {
            runs: Runs {
                top,
                offsets: vec![0],
                spans: Vec::new(),
                frame: None,
            },
            next: top,
            started: false,
        }
    }

    /// With the room for `rows` rows and `spans` segments, which the caller has counted.
    pub(crate) fn sized(top: i32, (rows, spans): (usize, usize)) -> Builder {
        let mut b = Builder::new(top);
        b.runs.offsets.reserve_exact(rows);
        b.runs.spans.reserve_exact(spans);
        b
    }

    /// The spans of the row `row` (not less than the earlier rows); `spans` is emptied.
    pub(crate) fn row(&mut self, row: i32, spans: &mut Vec<(i64, i64)>) {
        spans.retain(|(a, z)| a < z);
        if spans.is_empty() || row < self.next {
            spans.clear();
            return;
        }
        if !self.started {
            self.runs.top = row;
            self.next = row;
            self.started = true;
        }
        while self.next < row {
            self.runs.offsets.push(self.runs.spans.len() as u32);
            self.next += 1;
        }
        spans.sort_unstable();
        let mut open: Option<(i64, i64)> = None;
        for &(a, z) in spans.iter() {
            if a >= z {
                continue;
            }
            match &mut open {
                Some((_, end)) if a <= *end => *end = (*end).max(z),
                _ => {
                    if let Some((s, e)) = open.take() {
                        self.runs.spans.push([s as i32, e as i32]);
                    }
                    open = Some((a, z));
                }
            }
        }
        if let Some((s, e)) = open {
            self.runs.spans.push([s as i32, e as i32]);
        }
        // box: the first span of a row is the leftmost, the last is the rightmost
        let from = self.runs.offsets.last().copied().unwrap_or(0) as usize;
        if let (Some(first), Some(last)) = (
            self.runs.spans.get(from),
            self.runs.spans.get(from..).and_then(<[_]>::last),
        ) {
            let frame = self.runs.frame.get_or_insert(PixelRect {
                x0: first[0],
                y0: row,
                x1: last[1],
                y1: row + 1,
            });
            frame.x0 = frame.x0.min(first[0]);
            frame.x1 = frame.x1.max(last[1]);
            frame.y1 = row + 1;
        }
        self.runs.offsets.push(self.runs.spans.len() as u32);
        self.next = row + 1;
        spans.clear();
    }

    /// The result in one form: the top is the first non-empty row, the empty set is `default`.
    pub(crate) fn finish(mut self) -> Runs {
        if !self.started {
            return Runs::default();
        }
        self.runs.offsets.shrink_to_fit();
        self.runs.spans.shrink_to_fit();
        self.runs
    }
}

/// A region: a rectangle or a set by rows (§5).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Area {
    Rect(PixelRect),
    Runs(Runs),
    /// A set known in some rows only: `outer` is the box of the whole set, which is neither empty
    /// nor one rectangle; `runs` are its pixels in the rows of `held`, maybe none.
    ///
    Cut {
        outer: PixelRect,
        held: PixelRect,
        runs: Runs,
    },
}

impl Area {
    /// The outer box: a rectangle or the box of a set (§4.2, §5.3); an empty set is an empty
    /// rectangle.
    pub fn outer(&self) -> PixelRect {
        match self {
            Area::Rect(rect) | Area::Cut { outer: rect, .. } => *rect,
            Area::Runs(runs) => runs.bounds().unwrap_or(PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            }),
        }
    }

    /// The inner box: for a rectangle — itself, for a set — none (§4.2).
    pub fn inner(&self) -> Option<PixelRect> {
        match self {
            Area::Rect(rect) => Some(*rect),
            Area::Runs(_) | Area::Cut { .. } => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Area::Rect(rect) => rect.is_empty(),
            Area::Runs(runs) => runs.is_empty(),
            Area::Cut { .. } => false,
        }
    }

    /// Whether the pixels of the rows [`rows.0`, `rows.1`) are known: all but those of a
    /// [`Area::Cut`] outside its `held`.
    pub fn holds(&self, rows: (i32, i32)) -> bool {
        match self {
            Area::Cut { outer, held, .. } => {
                let (a, z) = (rows.0.max(outer.y0), rows.1.min(outer.y1));
                a >= z || a >= held.y0 && z <= held.y1
            }
            _ => true,
        }
    }

    /// The set `runs` cropped by the region.
    pub fn cut(&self, runs: &Runs) -> Runs {
        match self {
            Area::Rect(rect) => runs.clip_rect(rect),
            Area::Runs(area) => runs.intersect(area),
            Area::Cut { runs: area, .. } => {
                debug_assert!(
                    runs.bounds().is_none_or(|b| self.holds((b.y0, b.y1))),
                    "a cut clip read outside the rows it holds"
                );
                runs.intersect(area)
            }
        }
    }

    /// [`Area::cut`] and its price in [`Work::records`](crate::Work::records): an eighth of the
    /// segments written, rounded down, where the region is no rectangle. A segment is copied in 3 to 4
    /// ns, and each row of a piece has paid a record.
    pub(crate) fn cut_paid(&self, runs: &Runs) -> (Runs, u64) {
        let cut = self.cut(runs);
        let price = match self {
            Area::Rect(_) => 0,
            Area::Runs(_) | Area::Cut { .. } => cut.spans() as u64 / 8,
        };
        (cut, price)
    }

    /// An estimate of bytes.
    pub fn memory(&self) -> u64 {
        match self {
            Area::Rect(_) => 16,
            Area::Runs(runs) | Area::Cut { runs, .. } => 16 + runs.memory(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(rows: &[(i32, &[(i64, i64)])]) -> Runs {
        let mut b = Builder::new(0);
        for (row, spans) in rows {
            b.row(*row, &mut spans.to_vec());
        }
        b.finish()
    }

    #[test]
    fn builder_merges_and_skips_rows() {
        let r = runs(&[(3, &[(5, 7), (1, 2), (2, 4), (9, 9)]), (6, &[(0, 1)])]);
        assert_eq!(r.row(3), &[[1, 4], [5, 7]]);
        assert_eq!(r.row(4), &[] as &[[i32; 2]]);
        assert_eq!(r.row(6), &[[0, 1]]);
        assert_eq!(r.count(), 6);
        assert_eq!(
            r.bounds(),
            Some(PixelRect {
                x0: 0,
                y0: 3,
                x1: 7,
                y1: 7
            })
        );
    }

    #[test]
    fn intersections() {
        let a = runs(&[(0, &[(0, 10)]), (1, &[(0, 3), (5, 9)])]);
        let b = runs(&[(1, &[(2, 6), (8, 20)]), (2, &[(0, 5)])]);
        let c = a.intersect(&b);
        assert_eq!(
            c.rows().collect::<Vec<_>>(),
            vec![(1, &[[2, 3], [5, 6], [8, 9]][..])]
        );
        let rect = PixelRect {
            x0: 1,
            y0: 1,
            x1: 6,
            y1: 5,
        };
        assert_eq!(a.clip_rect(&rect), a.intersect(&Runs::from_rect(&rect)));
    }

    const RECT: PixelRect = PixelRect {
        x0: -7,
        y0: -3,
        x1: 9,
        y1: 6,
    };

    /// Random sets, every fourth of up to 39 segments in a row.
    fn random_sets() -> Vec<Runs> {
        let mut state = 0x5137_0009u64;
        let mut next = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n) as i64
        };
        let mut sets = Vec::new();
        for k in 0..3000 {
            let (most, wide) = if k % 4 == 3 { (40, 3) } else { (5, 8) };
            let mut b = Builder::new(next(20) as i32 - 10);
            let mut row = next(30) as i32 - 15;
            for _ in 0..next(12) {
                row += next(3) as i32;
                let mut spans: Vec<(i64, i64)> = (0..next(most))
                    .map(|_| {
                        let a = next(60) - 30;
                        (a, a + next(wide) - 1)
                    })
                    .collect();
                b.row(row, &mut spans);
            }
            sets.push(b.finish());
        }
        let bits: Vec<u8> = (0..64).map(|_| next(256) as u8).collect();
        sets.push(Runs::from_bitmap(-5, 3, 21, 7, 3, &bits));
        sets.push(Runs::from_bitmap(0, 0, 8, 2, 1, &[0, 0]));
        sets.push(Runs::from_rect(&RECT));
        sets
    }

    /// A search finds the segments of a row, and two dense rows are merged as before, each of their
    /// segments looked at once.
    #[test]
    fn a_row_of_many_segments_is_searched() {
        let of = |spans: &[[i32; 2]]| Runs::from_bands(&mut [((0, 20), spans)]);
        let comb = |shift: i32| -> Vec<[i32; 2]> {
            let bar = |k: i32| [4 * k + shift, 4 * k + shift + 2];
            (0..1000).map(bar).collect()
        };
        let all = of(&comb(0));
        let looked = |name: &str, most: u64, run: &dyn Fn() -> Runs| {
            LOOKED.set(0);
            assert!(!run().is_empty(), "{name}");
            let n = LOOKED.get();
            assert!(n <= most, "{name}: {n} over {most}");
        };
        for (name, spans) in [
            ("one at the right", &[[3996, 3998]][..]),
            ("one at each end", &[[0, 2], [3996, 3998]]),
        ] {
            let few = of(spans);
            looked(name, 20 * 63, &|| all.intersect(&few));
            looked(name, 20 * 63, &|| few.intersect(&all));
        }
        for (name, y0, y1) in [("a column", 0, 20), ("a row", 7, 8)] {
            let (x0, x1) = (3996, 3997);
            let rect = PixelRect { x0, y0, x1, y1 };
            looked(name, 63 * (y1 - y0) as u64, &|| all.clip_rect(&rect));
        }
        let moved = of(&comb(1));
        looked("two dense sets", 20 * 2000, &|| all.intersect(&moved));
    }

    /// The box stored from construction = the box by walking the rows — for sets from spans,
    /// bitmaps, rectangles, intersections and clipping by a rectangle.
    #[test]
    fn stored_frame_equals_walked_bounds() {
        let (sets, rect) = (random_sets(), RECT);
        for k in 0..sets.len() - 1 {
            let (a, b) = (&sets[k], &sets[k + 1]);
            for set in [
                a.clone(),
                a.intersect(b),
                a.clip_rect(&rect),
                Runs::default(),
            ] {
                assert_eq!(set.bounds(), set.walked_bounds(), "{set:?}");
                let area = Area::Runs(set.clone());
                let walked = set.walked_bounds().unwrap_or(PixelRect {
                    x0: 0,
                    y0: 0,
                    x1: 0,
                    y1: 0,
                });
                assert_eq!(area.outer(), walked);
            }
        }
    }

    /// What the searches find is what a table of pixels holds.
    #[test]
    fn searched_segments_equal_pixels() {
        let sets = random_sets();
        let held = |set: &Runs, y: i32, x: i32| set.row(y).iter().any(|s| s[0] <= x && x < s[1]);
        let (ys, xs) = (-16..40, -31..46);
        let of = |is: &dyn Fn(i32, i32) -> bool| {
            let mut pixels = Vec::new();
            for y in ys.clone() {
                let row = xs.clone().filter(|&x| is(y, x));
                pixels.extend(row.map(|x| (i64::from(y), i64::from(x))));
            }
            Runs::from_pixels(&mut pixels)
        };
        for (k, pair) in sets.windows(2).enumerate().step_by(3) {
            let (a, b) = (&pair[0], &pair[1]);
            let both = of(&|y, x| held(a, y, x) && held(b, y, x));
            assert_eq!(a.intersect(b), both, "{k}");
            assert_eq!(b.intersect(a), both, "{k}");
            let side = k as i32 % 30;
            let rect = PixelRect {
                x0: RECT.x0 - side,
                x1: RECT.x1 - side / 2,
                ..RECT
            };
            let PixelRect { x0, y0, x1, y1 } = rect;
            let inside = |y, x| (y0..y1).contains(&y) && (x0..x1).contains(&x);
            let cut = of(&|y, x| inside(y, x) && held(a, y, x));
            assert_eq!(a.clip_rect(&rect), cut, "{k}");
            for y in ys.clone() {
                let met = a.row(y).iter().filter(|s| s[0] < x1 && s[1] > x0);
                assert!(a.met(y, x0, x1).iter().eq(met), "{k}: {y}");
                assert!(a.met(y, x0, x0).is_empty(), "{k}: {y}");
            }
        }
    }

    /// A bitmap: the most significant bit on the left, `pitch` greater than the width, a bit beyond
    /// the width does not count; the set equals a per-pixel enumeration.
    #[test]
    fn bitmap_runs() {
        // 10 × 3, pitch 3: row 0 — 1100_0000 0110_0000 (column 9 — yes, 10 beyond the width — no;
        // the third byte of the row — also beyond the width), row 1 — empty, row 2 — 1111_1111
        // 1100_0000.
        let bits = [0xC0, 0x60, 0xFF, 0, 0, 0, 0xFF, 0xC0, 0x00];
        let r = Runs::from_bitmap(-3, 7, 10, 3, 3, &bits);
        let mut want = Vec::new();
        for row in 0..3u32 {
            for c in 0..10u32 {
                let byte = bits[(row * 3 + c / 8) as usize];
                if byte & (0x80 >> (c % 8)) != 0 {
                    want.push((7 + row as i32, -3 + c as i32));
                }
            }
        }
        let mut got = Vec::new();
        for (row, spans) in r.rows() {
            for [a, z] in spans {
                got.extend((*a..*z).map(|c| (row, c)));
            }
        }
        assert_eq!(got, want);
        assert_eq!(r.row(7), &[[-3, -1], [6, 7]]);
        assert!(r.row(8).is_empty());
        // A short buffer — zeros past the end.
        assert_eq!(Runs::from_bitmap(0, 0, 16, 2, 2, &[0x80]).count(), 1);
    }
}
