//! The fill list: phase A (the interpreter and the device, one thread, content order) writes
//! pixel-writing commands in windows; phase B repeats the window on row bands, the 'window × band'
//! tasks — on any free thread (window k of a band — after window k − 1 of the same band). A window
//! is laid out by bands at recording: row commands and sets — only to the bands whose rows they
//! touch, the structure of the compositor stack — to all; a band without commands in the window
//! skips it. The work of B — commands and touched bands, not commands × bands. A band is a pure
//! function of the commands and its own rows: recording a command — the same method [`Band`] or the
//! same compositor stack as in a one-band render, with the band row filter (R1); a command that
//! touches no rows of the band writes nothing there and does not refuse, so the layout does not
//! change the output. The counters and decisions — from A (R4); the additive limit of B — the
//! compositor `pixels` — a shared atomic.
//!

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ifpdf_raster::{Area, Runs};

use crate::band::Band;
use crate::device::compose::{BlendCmd, Replay};
use crate::{Bits, Error, Smooth};

/// Bytes of commands in a window: the window goes to the bands when it has gathered this much (an
/// estimate).
const WINDOW_BYTES: usize = 4 << 20;

/// Bytes of commands in the first window of a sink; each next window is twice as large, up to
/// [`WINDOW_BYTES`]. The bands of a pass with few commands over large areas then start with its
/// first commands, not near the end of phase A. A pass that may be a cheap page
/// ([`Pipeline::with_single`]) has whole windows alone: it counts them. So has one captured within
/// a pass budget ([`Capture::stopping`]): each window cuts the open runs, and the record has to
/// stay within that budget.
const FIRST_WINDOW_BYTES: usize = 256 << 10;

/// The time a fill thread's share of tasks is to take: long enough to save lock grabs on small
/// tasks, short enough that no thread stands idle while another holds bands it has not begun.
const SHARE_TIME: Duration = Duration::from_micros(200);

/// Bytes of the band buffers (R4): the band height — from the width, the number of planes and the
/// bit depth, not from the number of threads; no less than one row.
pub(crate) const BAND_BYTES: u64 = 4 << 20;

/// Windows that a pipeline with a one-pass band ([`Pipeline::with_single`]) holds until the end of
/// phase A: a longer list — the page is not cheap, the windows go to the bands at once. The cheap
/// pages of the measurement — no more than two windows.
const HOLD_WINDOWS: usize = 2;

/// The phase A work `pixels` no greater than which a page without a compositor with a short list is
/// cheap: a repeat by one band for the whole pass ([`Pipeline::settle`]). Measurement: for the
/// cheap ones — up to 4.2·10⁸, for pages with a gain from bands without a compositor — from
/// 1.8·10⁹; 2²⁹ ≈ 5.4·10⁸ — about a quarter of a second of recording by one thread.
///
pub(crate) const CHEAP_PIXELS: u64 = 1 << 29;

/// The values and the drawn plane mask of a command (shared by neighbouring commands).
#[derive(PartialEq, Eq)]
pub(crate) struct Ink {
    values: Vec<u16>,
    mask: Vec<bool>,
}

impl Ink {
    /// The bytes of an `Arc<Ink>`, the pointer to it too.
    fn bytes(&self) -> u64 {
        let own = std::mem::size_of::<Ink>() + 24;
        own as u64 + vec_bytes(&self.values) + vec_bytes(&self.mask)
    }

    /// The allocator's blocks of an `Arc<Ink>`.
    fn blocks(&self) -> u64 {
        crate::kept::arc_block::<Ink>()
            + crate::kept::vec_block(&self.values)
            + crate::kept::vec_block(&self.mask)
    }
}

/// The bytes of a vector's buffer.
fn vec_bytes<T>(v: &Vec<T>) -> u64 {
    (v.capacity() * std::mem::size_of::<T>()) as u64
}

/// A pixel-writing command.
pub(crate) enum Cmd {
    /// Fill, stroke, text ([`Band::put`]).
    Put { runs: Runs, ink: Arc<Ink> },
    /// Image spans recorded as a run: its parts are [`Band::span`] calls.
    Spans(Box<SpanRun>),
    /// An image run ([`Band::span`]); `part`: its pixels are painted in part and keep the greater
    /// value.
    Span {
        y: i32,
        x: (usize, usize),
        ink: Arc<Ink>,
        source: Option<Smooth>,
        part: bool,
    },
    /// The `ImageMask` coverage at a pixel ([`Band::cover`]).
    Cover {
        y: i32,
        x: usize,
        a: u8,
        ink: Arc<Ink>,
    },
    /// A solid shading segment ([`Band::solid`]).
    Solid {
        y: i32,
        x: (i32, i32),
        cv: Arc<[u16]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// A linear shading segment ([`Band::linear`]).
    Linear {
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c: Box<[i64]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// A type 1 shading segment with a colour per pixel ([`Band::pixels`]): `values` holds
    /// the 16-bit value of every plane per pixel.
    Pixels {
        y: i32,
        x: (i32, i32),
        values: Box<[u16]>,
        drawn: Arc<[bool]>,
        smooth: Option<Option<Smooth>>,
    },
    /// A periodic fill with a tiling pattern ([`Band::periodic`]).
    Periodic(Arc<Periodic>),
    /// A fill on a turned or skewed lattice ([`Band::slanted`]).
    Slanted(Arc<Slanted>),
    /// An action on the compositor stack.
    Blend(BlendCmd),
    /// The spans of an image row ([`crate::image::paint_rows`]).
    SourceRow(Box<SourceRow>),
    /// A finished row of a reduced image ([`Band::codes`]).
    PixelRow(Box<PixelRow>),
    /// A test probe: a band panic.
    #[cfg(test)]
    Panic,
}

/// Spans contiguous on one row, each with its own values, and the rows below that repeat them.
/// Its parts, in order: the spans of the first row, then of each repeat.
pub(crate) struct Strip<V> {
    /// The first row.
    y: i32,
    /// The whole rows: the first one and its repeats.
    rows: u32,
    /// The start of the first span; span j ends at `ends[j]`, where span j + 1 starts.
    x0: u32,
    ends: Vec<u32>,
    /// `width` values per span.
    values: Vec<V>,
    width: usize,
    /// The spans of the row below the last whole one matched so far: provisional parts.
    matched: usize,
}

impl<V: Copy + PartialEq> Strip<V> {
    pub(crate) fn new(y: i32, x: (u32, u32), values: &[V]) -> Strip<V> {
        Strip {
            y,
            rows: 1,
            x0: x.0,
            ends: vec![x.1],
            values: values.to_vec(),
            width: values.len(),
            matched: 0,
        }
    }

    /// The span `x` of row `y` with `values` as the next part; `false`: it does not fit.
    pub(crate) fn feed(&mut self, y: i32, x: (u32, u32), values: &[V]) -> bool {
        if values.len() != self.width {
            return false;
        }
        if self.matched == 0 && self.rows == 1 && y == self.y {
            if self.ends.last() != Some(&x.0) {
                return false;
            }
            self.ends.push(x.1);
            self.values.extend_from_slice(values);
            return true;
        }
        let below = i64::from(self.y) + i64::from(self.rows);
        if i64::from(y) != below || self.rows == u32::MAX {
            return false;
        }
        let m = self.matched;
        let start = match m.checked_sub(1) {
            None => Some(&self.x0),
            Some(j) => self.ends.get(j),
        };
        let w = self.width;
        if start != Some(&x.0)
            || self.ends.get(m) != Some(&x.1)
            || self.values.get(m * w..(m + 1) * w) != Some(values)
        {
            return false;
        }
        self.matched += 1;
        if self.matched == self.ends.len() {
            self.rows += 1;
            self.matched = 0;
        }
        true
    }

    /// The provisional parts as a strip of their own, this one left with its whole rows.
    pub(crate) fn split(&mut self) -> Option<Strip<V>> {
        let m = std::mem::take(&mut self.matched);
        if m == 0 {
            return None;
        }
        let w = self.width;
        Some(Strip {
            y: i32::try_from(i64::from(self.y) + i64::from(self.rows)).ok()?,
            rows: 1,
            x0: self.x0,
            ends: self.ends.get(..m)?.to_vec(),
            values: self.values.get(..m * w)?.to_vec(),
            width: w,
            matched: 0,
        })
    }

    pub(crate) fn parts(&self) -> usize {
        self.rows as usize * self.ends.len()
    }

    /// The values per span.
    pub(crate) fn width(&self) -> usize {
        self.width
    }

    /// The rows [first, end).
    pub(crate) fn rows(&self) -> (i64, i64) {
        (i64::from(self.y), i64::from(self.y) + i64::from(self.rows))
    }

    /// The row of part `part`.
    pub(crate) fn row(&self, part: usize) -> i64 {
        i64::from(self.y) + (part / self.ends.len().max(1)) as i64
    }

    pub(crate) fn shrink(&mut self) {
        crate::kept::fit(&mut self.ends);
        crate::kept::fit(&mut self.values);
    }

    /// The heap of its vectors at capacity.
    pub(crate) fn heap(&self) -> usize {
        self.ends.capacity() * std::mem::size_of::<u32>()
            + self.values.capacity() * std::mem::size_of::<V>()
    }

    /// The allocator's blocks of its vectors at capacity.
    pub(crate) fn blocks(&self) -> u64 {
        crate::kept::vec_block(&self.ends) + crate::kept::vec_block(&self.values)
    }

    /// `f(part, y, x, values)` for the parts in `parts` on the rows `rows`, in order, while it
    /// answers `true`.
    pub(crate) fn each(
        &self,
        parts: std::ops::Range<usize>,
        rows: (i64, i64),
        mut f: impl FnMut(usize, i32, (u32, u32), &[V]) -> bool,
    ) {
        let (n, w) = (self.ends.len(), self.width);
        if n == 0 {
            return;
        }
        let skip = usize::try_from(rows.0.saturating_sub(i64::from(self.y))).unwrap_or(0);
        let start = parts.start.max(skip.saturating_mul(n));
        for i in start..parts.end.min(self.parts()) {
            let (r, j) = (i / n, i % n);
            let y = i64::from(self.y) + r as i64;
            if y >= rows.1 {
                return;
            }
            let x0 = match j.checked_sub(1) {
                None => self.x0,
                Some(j) => self.ends.get(j).copied().unwrap_or(0),
            };
            let (Some(&x1), Some(values)) = (self.ends.get(j), self.values.get(j * w..(j + 1) * w))
            else {
                return;
            };
            if !f(i, y as i32, (x0, x1), values) {
                return;
            }
        }
    }
}

/// The allocator's blocks of a run set's two vectors. `Runs` shows only their sum at capacity,
/// so the offsets are taken at one per row and one more, the rest as the spans.
///
pub(crate) fn runs_blocks(runs: &Runs) -> u64 {
    let total = runs.memory();
    if total == 0 {
        return 0;
    }
    let offsets = ((runs.rows().count() as u64 + 1) * 4).min(total);
    crate::kept::block(offsets) + crate::kept::block(total - offsets)
}

/// A run of image spans of one source and mask.
pub(crate) struct SpanRun {
    strip: Strip<u16>,
    mask: Box<[bool]>,
    source: Option<Smooth>,
    part: bool,
}

impl Cmd {
    /// The provisional parts of an open run as a run of their own.
    fn split(&mut self) -> Option<Cmd> {
        match self {
            Cmd::Spans(run) => run.strip.split().map(|strip| {
                Cmd::Spans(Box::new(SpanRun {
                    strip,
                    mask: run.mask.clone(),
                    source: run.source,
                    part: run.part,
                }))
            }),
            Cmd::Blend(cmd) => cmd.split().map(Cmd::Blend),
            _ => None,
        }
    }

    /// A closed run: its vectors shrunk to their length.
    fn shrink(&mut self) {
        match self {
            Cmd::Spans(run) => run.strip.shrink(),
            Cmd::Blend(cmd) => cmd.shrink(),
            _ => {}
        }
    }

    /// The heap a run owns at capacity, its box included; 0 for any other command.
    fn heap(&self) -> usize {
        match self {
            Cmd::Spans(run) => std::mem::size_of::<SpanRun>() + run.strip.heap() + run.mask.len(),
            Cmd::Blend(cmd) => cmd.heap(),
            _ => 0,
        }
    }

    /// The allocator's blocks the command owns, its box included, charged to a capture's store
    /// bytes beside the data bytes it counts. An allocation it shares (an ink, a shading pair,
    /// a source object, a draw) is charged once where it is created.
    pub(crate) fn blocks(&self) -> u64 {
        use crate::kept::{block, block_of};
        match self {
            Cmd::Put { runs, .. } => runs_blocks(runs),
            Cmd::Spans(run) => {
                block(std::mem::size_of::<SpanRun>() as u64)
                    + run.strip.blocks()
                    + block_of::<bool>(run.mask.len())
            }
            Cmd::Span { .. } | Cmd::Cover { .. } | Cmd::Solid { .. } => 0,
            Cmd::Linear { c, .. } => block_of::<i64>(c.len()),
            Cmd::Pixels { values, .. } => block_of::<u16>(values.len()),
            Cmd::Periodic(periodic) => {
                crate::kept::arc_block::<Periodic>()
                    + periodic.sample.blocks()
                    + block(periodic.starts.0.bytes())
                    + block(periodic.starts.1.bytes())
            }
            Cmd::Slanted(fill) => crate::kept::arc_block::<Slanted>() + fill.sample.blocks(),
            Cmd::Blend(cmd) => cmd.blocks(),
            Cmd::SourceRow(row) => {
                block(std::mem::size_of::<SourceRow>() as u64)
                    + block_of::<u32>(row.index.len())
                    + block_of::<u16>(row.values.len())
                    + block_of::<bool>(row.mask.len())
            }
            Cmd::PixelRow(row) => {
                block(std::mem::size_of::<PixelRow>() as u64) + block_of::<u8>(row.codes.len())
            }
            #[cfg(test)]
            Cmd::Panic => 0,
        }
    }

    /// The parts of a run; 1 for any other command.
    fn parts(&self) -> usize {
        match self {
            Cmd::Spans(run) => run.strip.parts(),
            Cmd::Blend(cmd) => cmd.parts().unwrap_or(1),
            _ => 1,
        }
    }

    /// The row of a run's part `part` and the data bytes its command had before runs;
    /// `offset` — the reading position in the run, from part 0 on.
    fn part(&self, part: usize, offset: &mut usize) -> (i64, usize) {
        match self {
            Cmd::Spans(run) => (run.strip.row(part), 0),
            Cmd::Span { y, .. } => (i64::from(*y), 0),
            Cmd::Blend(cmd) => cmd.part(part, offset),
            _ => (0, 0),
        }
    }
}

/// An image row painted in phase B: phase A evaluated its samples and charged its work and pixels;
/// a band paints the places of the draw on its rows with their palette entries, through the clip.
///
pub(crate) struct SourceRow {
    pub(crate) draw: Arc<RowDraw>,
    /// Its device columns.
    pub(crate) cols: (i32, i32),
    /// The palette entry of each place; `u32::MAX` — no paint.
    pub(crate) index: Box<[u32]>,
    /// The palette: `planes` values and drawn flags per entry.
    pub(crate) values: Box<[u16]>,
    pub(crate) mask: Box<[bool]>,
}

/// One device row of an image of one sample a pixel: a byte a pixel, the entry of a table that rows
/// share. A row of a reduced plate has a run every few pixels, so a command a run would take more
/// than the pixels do.
pub(crate) struct PixelRow {
    pub(crate) y: i32,
    /// The device column of the first pixel.
    pub(crate) x0: i32,
    pub(crate) codes: Box<[u8]>,
    pub(crate) table: Arc<CodeInks>,
    /// The clip.
    pub(crate) area: Arc<Area>,
}

/// The table of [`PixelRow`]: `drawn.len()` values an entry, one drawn set for all. The code past
/// the last entry is of a pixel nothing paints.
#[derive(PartialEq)]
pub(crate) struct CodeInks {
    pub(crate) values: Box<[u16]>,
    pub(crate) drawn: Box<[bool]>,
    /// The entries from this one on are of pixels painted in part.
    pub(crate) parts: usize,
}

impl CodeInks {
    /// The bytes of the table and the allocator's blocks of it in its `Arc`.
    pub(crate) fn size(&self) -> (usize, u64) {
        use crate::kept::block_of;
        (
            std::mem::size_of_val(&*self.values) + self.drawn.len(),
            crate::kept::arc_block::<CodeInks>()
                + block_of::<u16>(self.values.len())
                + block_of::<bool>(self.drawn.len()),
        )
    }
}

/// The draw of the image rows of [`SourceRow`] (one per draw).
pub(crate) struct RowDraw {
    /// The device rows of each place of an image row.
    pub(crate) edges: crate::image::Edges,
    /// The clip.
    pub(crate) area: Arc<Area>,
    pub(crate) planes: usize,
}

/// What one execution of the cell writes: built once, in phase A, and shared by all bands. The
/// spans of each row in order, none over another, each with its paint: a mark's own, or the marks
/// one over another there, a later one replacing the planes it writes. A pixel under a span is
/// covered, also where its paint writes no plane.
pub(crate) struct Sample {
    /// The width, px.
    pub(crate) width: usize,
    /// The number of the first span of each row, and of the end of the last one.
    rows: Vec<u32>,
    spans: Vec<([i32; 2], u32)>,
    paints: Vec<Arc<Ink>>,
}

/// Why the build of a [`Sample`] stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Halt {
    /// It came to so many bytes, past its room.
    Memory(u64),
    Cancelled,
}

/// The paints of a [`Sample`] while it is built, and the bytes the build holds.
struct Paints<'a> {
    paints: Vec<Arc<Ink>>,
    /// The paint of a mark over a paint: one for each distinct set of marks, for the marks come in
    /// one order.
    over: std::collections::HashMap<(u32, u32), u32>,
    /// The bytes of the inks.
    inks: u64,
    /// Those of the tables beside the paints: the marks by row, the spans, the row in work.
    tables: u64,
    /// The most bytes there were, and the most there may be.
    peak: u64,
    room: u64,
    cancel: &'a ifpdf_host::Cancel,
}

impl Paints<'_> {
    /// The bytes held now, within the room.
    fn count(&mut self) -> Result<(), Halt> {
        let over = std::mem::size_of::<((u32, u32), u32)>() + 4;
        let bytes = (self.inks)
            .saturating_add(self.tables)
            .saturating_add((self.paints.capacity() * std::mem::size_of::<Arc<Ink>>()) as u64)
            .saturating_add((self.over.capacity() * over) as u64);
        self.peak = self.peak.max(bytes);
        match bytes > self.room {
            true => Err(Halt::Memory(bytes)),
            false => Ok(()),
        }
    }

    /// The cancel flag, read once a mark of a row: the build is one step of phase A.
    fn poll(&self) -> Result<(), Halt> {
        match self.cancel.is_cancelled() {
            true => Err(Halt::Cancelled),
            false => Ok(()),
        }
    }

    /// The paint `top` of a mark over the paint `under`.
    fn compose(&mut self, under: u32, top: u32) -> Result<u32, Halt> {
        if let Some(&paint) = self.over.get(&(under, top)) {
            return Ok(paint);
        }
        let (Some(below), Some(above)) = (
            self.paints.get(under as usize),
            self.paints.get(top as usize),
        ) else {
            return Ok(top);
        };
        let hidden = |(&b, &a): (&bool, &bool)| a || !b;
        let paint = if below.mask.iter().zip(&above.mask).all(hidden) {
            top
        } else if !above.mask.contains(&true) {
            under
        } else {
            let mut ink = Ink {
                values: below.values.clone(),
                mask: below.mask.clone(),
            };
            for (((v, m), &value), _) in (ink.values.iter_mut().zip(&mut ink.mask))
                .zip(&above.values)
                .zip(&above.mask)
                .filter(|(_, paint)| **paint)
            {
                (*v, *m) = (value, true);
            }
            self.inks = self.inks.saturating_add(ink.bytes());
            self.paints.push(Arc::new(ink));
            u32::try_from(self.paints.len() - 1).unwrap_or(u32::MAX)
        };
        self.over.insert((under, top), paint);
        self.count()?;
        Ok(paint)
    }

    /// The span [a, b) of the mark `top` over the spans of a row, by their first column.
    fn lay(
        &mut self,
        row: &mut BTreeMap<i32, (i32, u32)>,
        [a, b]: [i32; 2],
        top: u32,
    ) -> Result<(), Halt> {
        let mut at = a;
        // The span that begins before the mark is cut at its edge.
        if let Some((&from, &(to, paint))) = row.range(..a).next_back()
            && to > a
        {
            row.insert(from, (a, paint));
            row.insert(a, (to, paint));
        }
        while at < b {
            let next = row.range(at..b).next().map(|(&from, &span)| (from, span));
            let Some((from, (to, paint))) = next else {
                row.insert(at, (b, top));
                break;
            };
            if from > at {
                row.insert(at, (from, top));
            }
            if to > b {
                row.insert(b, (to, paint));
            }
            let end = to.min(b);
            row.insert(from, (end, self.compose(paint, top)?));
            at = end;
        }
        Ok(())
    }
}

/// The bytes of a span of the row in work: the entry of the map and its share of a half full node.
const ROW_SPAN: u64 = 32;

impl Sample {
    /// The marks of the cell, in order, on the pixels [0, `width`) × [0, `height`), and the most
    /// bytes the build held; past `room` bytes it stops there. The cost goes by the spans, not by
    /// the pixels.
    pub(crate) fn new(
        cells: &[(Runs, Arc<Ink>)],
        (width, height): (usize, usize),
        room: u64,
        cancel: &ifpdf_host::Cancel,
    ) -> Result<(Sample, u64), Halt> {
        let (w, h) = (
            i32::try_from(width).unwrap_or(i32::MAX),
            i32::try_from(height).unwrap_or(i32::MAX),
        );
        let of = |runs: &Runs| runs.bounds().map_or(0..0, |b| b.y0.max(0)..b.y1.min(h));
        // The tables of the marks by row, before they are made: three numbers a row and one for
        // each mark of it.
        let marks = |sum: u64, (runs, _): &(Runs, _)| sum.saturating_add(of(runs).len() as u64);
        let marks = cells.iter().fold(0u64, marks);
        let lines = (height as u64).saturating_add(1).saturating_mul(12);
        let mut paints = Paints {
            paints: Vec::new(),
            over: std::collections::HashMap::new(),
            inks: cells.iter().map(|(_, ink)| ink.bytes()).sum(),
            tables: marks.saturating_mul(4).saturating_add(lines),
            peak: 0,
            room,
            cancel,
        };
        paints.count()?;
        if u32::try_from(marks).is_err() {
            return Err(Halt::Memory(paints.peak));
        }
        // The marks of each row, in their order: `marks[first[y]..first[y + 1]]`.
        let mut first = vec![0u32; height + 1];
        for (runs, _) in cells {
            paints.poll()?;
            for y in of(runs) {
                if let Some(n) = first.get_mut(y as usize + 1) {
                    *n += 1;
                }
            }
        }
        let mut sum = 0;
        for n in &mut first {
            sum += *n;
            *n = sum;
        }
        let mut marks = vec![0u32; sum as usize];
        let mut next = first.clone();
        for (mark, (runs, _)) in cells.iter().enumerate() {
            paints.poll()?;
            for y in of(runs) {
                if let Some(n) = next.get_mut(y as usize)
                    && let Some(slot) = marks.get_mut(*n as usize)
                {
                    *slot = mark as u32;
                    *n += 1;
                }
            }
        }
        drop(next);
        paints.paints = cells.iter().map(|(_, ink)| Arc::clone(ink)).collect();
        let by_row = paints.tables;
        let mut rows = Vec::with_capacity(height + 1);
        let mut spans: Vec<([i32; 2], u32)> = Vec::new();
        let mut row = BTreeMap::new();
        rows.push(0);
        for (y, ends) in first.windows(2).enumerate() {
            let marks = match ends {
                &[from, to] => marks.get(from as usize..to as usize).unwrap_or_default(),
                _ => &[],
            };
            let of = |mark: u32| {
                (cells.get(mark as usize).into_iter())
                    .flat_map(move |(runs, _)| runs.row(y as i32))
                    .map(move |&[a, b]| [a.max(0), b.min(w)])
                    .filter(|[a, b]| a < b)
            };
            let done = by_row.saturating_add(vec_bytes(&spans));
            if let &[mark] = marks {
                paints.poll()?;
                spans.extend(of(mark).map(|span| (span, mark)));
            } else {
                row.clear();
                for &mark in marks {
                    paints.poll()?;
                    for span in of(mark) {
                        paints.lay(&mut row, span, mark)?;
                    }
                    paints.tables = done.saturating_add(row.len() as u64 * ROW_SPAN);
                    paints.count()?;
                }
                spans.extend(row.iter().map(|(&a, &(b, paint))| ([a, b], paint)));
            }
            let row = row.len() as u64 * ROW_SPAN;
            paints.tables = by_row.saturating_add(vec_bytes(&spans)).saturating_add(row);
            paints.count()?;
            rows.push(u32::try_from(spans.len()).unwrap_or(u32::MAX));
        }
        drop((first, marks, row));
        // The paints a span names, in the order of the spans: those a later mark went over
        // everywhere are gone.
        let Paints {
            paints: all, peak, ..
        } = paints;
        let mut names = vec![u32::MAX; all.len()];
        let mut paints = Vec::new();
        for (_, paint) in &mut spans {
            let Some(name) = names.get_mut(*paint as usize) else {
                continue;
            };
            if *name == u32::MAX
                && let Some(ink) = all.get(*paint as usize)
            {
                *name = u32::try_from(paints.len()).unwrap_or(u32::MAX);
                paints.push(Arc::clone(ink));
            }
            *paint = *name;
        }
        spans.shrink_to_fit();
        paints.shrink_to_fit();
        let sample = Sample {
            width,
            rows,
            spans,
            paints,
        };
        let peak = peak.max(sample.bytes());
        Ok((sample, peak))
    }

    /// The spans of the row `y` that meet the columns [x0, x1), in order, with their paints.
    pub(crate) fn row(
        &self,
        y: usize,
        x0: i32,
        x1: i32,
    ) -> impl Iterator<Item = ([i32; 2], &[u16], &[bool])> {
        let of = |y: usize| self.rows.get(y).map_or(0, |&n| n as usize);
        let spans = self.spans.get(of(y)..of(y + 1)).unwrap_or_default();
        let from = spans.partition_point(|([_, b], _)| *b <= x0);
        (spans.get(from..).unwrap_or_default().iter())
            .take_while(move |([a, _], _)| *a < x1)
            .filter_map(move |&([a, b], paint)| {
                let ink = self.paints.get(paint as usize)?;
                Some(([a.max(x0), b.min(x1)], &*ink.values, &*ink.mask))
            })
    }

    /// Its bytes: the spans and the paints.
    pub(crate) fn bytes(&self) -> u64 {
        let paints: u64 = self.paints.iter().map(|ink| ink.bytes()).sum();
        vec_bytes(&self.rows) + vec_bytes(&self.spans) + paints
    }

    /// The allocator's blocks of its tables.
    fn blocks(&self) -> u64 {
        use crate::kept::vec_block;
        vec_block(&self.rows)
            + vec_block(&self.spans)
            + vec_block(&self.paints)
            + self.paints.iter().map(|ink| ink.blocks()).sum::<u64>()
    }
}

/// A periodic fill: the cell sample on the tiles of an axis-aligned lattice, clipped by the
/// drawing region ([`Band::periodic`]).
pub(crate) struct Periodic {
    pub(crate) sample: Sample,
    pub(crate) x: crate::tiling::Axis,
    pub(crate) y: crate::tiling::Axis,
    /// The shift of the pattern drawing frame, px: the origin of tile k — `frame` + `start` + the
    /// shift of k.
    pub(crate) frame: (i64, i64),
    pub(crate) region: Arc<ifpdf_raster::Area>,
    /// The distinct tile origins along the axes over the region (in the pattern drawing frame).
    pub(crate) starts: (crate::tiling::Starts, crate::tiling::Starts),
}

/// A fill on a lattice not parallel to the device axes: the cell sample on the tiles that meet
/// the drawing region, clipped by it ([`Band::slanted`]).
pub(crate) struct Slanted {
    pub(crate) sample: Sample,
    pub(crate) slant: crate::tiling::Slant,
    /// The shift of the pattern drawing frame, px.
    pub(crate) frame: (i64, i64),
    pub(crate) region: Arc<ifpdf_raster::Area>,
}

/// A cell sample record: the sets [`Target::put`] in the tile frame in order; any other pixel
/// writing (an image, coverage, shading) — the sample does not fit (`other`). Nor do sets past
/// what was left of the page's memory as the record began.
pub(crate) struct Record {
    pub(crate) cells: Vec<(Runs, Arc<Ink>)>,
    /// It holds nothing and takes no more: the tiles go one by one ([`Record::give_way`]).
    pub(crate) other: bool,
    /// The bytes the page came to where they are why.
    pub(crate) short: Option<u64>,
    /// The bytes of the runs, and of the inks.
    runs: u64,
    inks: u64,
    /// What the page held as the record began, and the most it may hold.
    others: u64,
    most: u64,
    planes: usize,
    bits: Bits,
}

impl Record {
    /// A record for a page that holds `others` bytes of at most `most`.
    pub(crate) fn new(planes: usize, bits: Bits, (others, most): (u64, u64)) -> Record {
        Record {
            cells: Vec::new(),
            other: false,
            short: None,
            runs: 0,
            inks: 0,
            others,
            most,
            planes,
            bits,
        }
    }

    /// The bytes of its marks without their inks, which [`Sample::new`] counts itself.
    pub(crate) fn marks(&self) -> u64 {
        self.runs.saturating_add(vec_bytes(&self.cells))
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.marks().saturating_add(self.inks)
    }

    /// The marks are freed and no more are kept; `short`: for the page would come to so many bytes.
    pub(crate) fn give_way(&mut self, short: Option<u64>) {
        self.cells = Vec::new();
        (self.runs, self.inks) = (0, 0);
        self.other = true;
        self.short = self.short.or(short);
    }

    /// The set of pixels `runs` in `ink`.
    fn put(&mut self, runs: &Runs, ink: Ink) {
        if self.other {
            return;
        }
        self.runs = self.runs.saturating_add(runs.memory());
        self.inks = self.inks.saturating_add(ink.bytes());
        self.cells.push((runs.clone(), Arc::new(ink)));
        let need = self.others.saturating_add(self.bytes());
        if need > self.most {
            self.give_way(Some(need));
        }
    }
}

/// Where the device writes: a band for the whole page (writing at once) or a command list.
pub(crate) enum Target {
    Band(Band),
    List(Sink),
    /// The bands after a pass, in row order.
    Bands(Vec<Band>),
    /// A tiling pattern cell sample ([`Record`]).
    Record(Record),
}

impl Target {
    pub(crate) fn planes(&self) -> usize {
        match self {
            Target::Band(band) => band.planes(),
            Target::List(sink) => sink.planes,
            Target::Bands(bands) => bands.first().map_or(0, Band::planes),
            Target::Record(record) => record.planes,
        }
    }

    pub(crate) fn bits(&self) -> Bits {
        match self {
            Target::Band(band) => band.bits(),
            Target::List(sink) => sink.bits,
            Target::Bands(bands) => bands.first().map_or(Bits::Eight, Band::bits),
            Target::Record(record) => record.bits,
        }
    }

    /// [`Band::put`].
    pub(crate) fn put(&mut self, runs: &Runs, values: &[u16], mask: &[bool]) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.put(runs, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                let bytes = runs.memory() as usize;
                sink.push(
                    Cmd::Put {
                        runs: runs.clone(),
                        ink,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                let ink = Ink {
                    values: values.to_vec(),
                    mask: mask.to_vec(),
                };
                record.put(runs, ink);
                Ok(())
            }
        }
    }

    /// [`Band::periodic`].
    pub(crate) fn periodic(&mut self, periodic: Periodic) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.periodic(&periodic),
            Target::List(sink) => {
                let starts = periodic.starts.0.bytes() + periodic.starts.1.bytes();
                let bytes = periodic.sample.bytes().saturating_add(starts);
                let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
                sink.push(Cmd::Periodic(Arc::new(periodic)), bytes);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::slanted`].
    pub(crate) fn slanted(&mut self, fill: Slanted) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.slanted(&fill),
            Target::List(sink) => {
                let bytes = usize::try_from(fill.sample.bytes()).unwrap_or(usize::MAX);
                sink.push(Cmd::Slanted(Arc::new(fill)), bytes);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::span`].
    pub(crate) fn span(
        &mut self,
        y: i32,
        x: (usize, usize),
        values: &[u16],
        mask: &[bool],
        source: Option<Smooth>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.span(y, x.0, x.1, values, mask, (source, false)),
            Target::List(sink) => {
                sink.span(y, x, values, mask, (source, false));
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Target::span`] of pixels painted in part.
    pub(crate) fn part(
        &mut self,
        y: i32,
        x: (usize, usize),
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.span(y, x.0, x.1, values, mask, (None, true)),
            Target::List(sink) => {
                sink.span(y, x, values, mask, (None, true));
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::cover`].
    pub(crate) fn cover(
        &mut self,
        y: i32,
        x: usize,
        a: u8,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.cover(y, x, a, values, mask),
            Target::List(sink) => {
                let ink = sink.ink(values, mask);
                sink.push(Cmd::Cover { y, x, a, ink }, 0);
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::solid`].
    pub(crate) fn solid(
        &mut self,
        y: i32,
        x: (i32, i32),
        cv: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.solid(y, x, cv, drawn, smooth),
            Target::List(sink) => {
                let (cv, drawn) = sink.shade(cv, drawn);
                let bytes = cv.len() * 2;
                sink.push(
                    Cmd::Solid {
                        y,
                        x,
                        cv,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::pixels`]: routed as [`Target::solid`]; its list bytes are its values.
    pub(crate) fn pixels(
        &mut self,
        y: i32,
        x: (i32, i32),
        values: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.pixels(y, x, values, drawn, smooth),
            Target::List(sink) => {
                let (_, drawn) = sink.shade(&[], drawn);
                let bytes = values.len() * 2;
                sink.push(
                    Cmd::Pixels {
                        y,
                        x,
                        values: values.into(),
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }

    /// [`Band::linear`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear(
        &mut self,
        y: i32,
        x: (i32, i32),
        l: (i32, i64),
        c0: &[i64],
        c1: &[i64],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        match self {
            Target::Band(band) => band.linear(y, x, l, c0, c1, drawn, smooth),
            Target::List(sink) => {
                let (_, drawn) = sink.shade(&[], drawn);
                let c: Box<[i64]> = c0.iter().chain(c1).copied().collect();
                let bytes = c.len() * 8;
                sink.push(
                    Cmd::Linear {
                        y,
                        x,
                        l,
                        c,
                        drawn,
                        smooth,
                    },
                    bytes,
                );
                sink.check()
            }
            Target::Bands(_) => Ok(()),
            Target::Record(record) => {
                record.give_way(None);
                Ok(())
            }
        }
    }
}

/// The colour and drawn planes of a shading segment.
type Shade = (Arc<[u16]>, Arc<[bool]>);

/// A command window and its layout by bands.
#[derive(Default)]
pub(crate) struct Window {
    cmds: Vec<Cmd>,
    /// The commands of a window held by a page record, instead of `cmds`: runs of a record's
    /// command chunks, in order (the chunk, its first command, the count).
    parts: Vec<(Arc<Vec<Cmd>>, usize, usize)>,
    /// The number of the first command of the window in the pass (the order of band errors,
    /// [`Pipeline::finish`]).
    base: u64,
    /// The first part of the window's first command and the end part of its last one, `None`:
    /// all of it (only a served window begins or ends inside a run).
    head: usize,
    tail: Option<usize>,
    /// The last command of a served window and the bands it is routed to so far.
    routed: Option<(u32, std::ops::Range<usize>)>,
    /// The command numbers of the window for all bands.
    all: Vec<u32>,
    /// The command numbers of the window by band: the commands that touch the rows of a band but
    /// not of all bands.
    own: Vec<Vec<u32>>,
    /// The bands with their own commands in the window (in order; counted before the pipeline
    /// lock).
    touched: Vec<usize>,
}

impl Window {
    /// The number of commands in the window.
    fn len(&self) -> usize {
        if self.parts.is_empty() {
            self.cmds.len()
        } else {
            self.parts.iter().map(|part| part.2).sum()
        }
    }

    /// The command `k` of the window.
    fn cmd(&self, k: usize) -> Option<&Cmd> {
        if self.parts.is_empty() {
            return self.cmds.get(k);
        }
        let mut k = k;
        for (chunk, from, count) in &self.parts {
            if k < *count {
                return chunk.get(from + k);
            }
            k -= count;
        }
        None
    }

    /// The parts of the window's command `k`.
    fn range(&self, k: usize, len: usize) -> std::ops::Range<usize> {
        let start = if k == 0 { self.head } else { 0 };
        let end = match self.tail {
            Some(tail) if k + 1 == len => tail,
            _ => usize::MAX,
        };
        start..end
    }

    /// The parts of the window's commands.
    #[cfg(test)]
    fn parts(&self) -> usize {
        let len = self.len();
        (0..len)
            .filter_map(|k| {
                let (cmd, range) = (self.cmd(k)?, self.range(k, len));
                Some(range.end.min(cmd.parts()) - range.start.min(cmd.parts()))
            })
            .sum()
    }

    /// A band has no commands in the window.
    fn idle(&self, slot: usize) -> bool {
        self.all.is_empty() && self.own.get(slot).is_none_or(Vec::is_empty)
    }

    /// The window layout for one band for the whole pass: its commands — the commands of all bands
    /// and the band's own commands, in window order, each once; a command that touched no band does
    /// not touch it either.
    fn merge(&mut self) {
        if self.own.is_empty() {
            return;
        }
        let mut mark = vec![false; self.len()];
        for &k in self.all.iter().chain(self.own.iter().flatten()) {
            if let Some(m) = mark.get_mut(k as usize) {
                *m = true;
            }
        }
        self.all = (mark.iter().enumerate())
            .filter(|(_, m)| **m)
            .map(|(k, _)| u32::try_from(k).unwrap_or(u32::MAX))
            .collect();
        self.own = Vec::new();
        self.touched = Vec::new();
    }
}

/// The bytes of a command number in the window layout.
const INDEX_BYTES: usize = std::mem::size_of::<u32>();

/// Recording the commands of phase A: a window up to [`Sink::limit`], then — to the bands.
pub(crate) struct Sink {
    pipe: Arc<Pipeline>,
    /// A hand-over saw the cancel flag: A records nothing more, and every painting call
    /// answers [`Error::Cancelled`].
    cancelled: bool,
    window: Window,
    bytes: usize,
    /// Bytes of the present window ([`FIRST_WINDOW_BYTES`]).
    limit: usize,
    /// No window was handed over yet ([`Sink::room`]).
    first: bool,
    /// The run being recorded: in the window once it closes.
    open: Option<Box<Cmd>>,
    last: Option<Arc<Ink>>,
    shade: Option<Shade>,
    planes: usize,
    bits: Bits,
    /// The capture of a page record and the number of this sink in it.
    capture: Option<(Arc<Mutex<Capture>>, u8)>,
    /// The windows handed over: their commands and parts.
    #[cfg(test)]
    handed: Vec<(usize, usize)>,
}

/// The fill list as a page record keeps it: the commands of phase A in hand-over order, each
/// with the data bytes the [`Sink`] counts, shared with the windows that carried them, without
/// a band layout and without the hand-over batches. A flush forced other than by the byte
/// count is a step of its own, repeated by a replay.
#[derive(Default)]
pub(crate) struct Capture {
    /// The commands of each sink (0: the device, 1: the compositor), in the chunks handed over.
    chunks: [Vec<Arc<Vec<Cmd>>>; 2],
    steps: Vec<Step>,
    /// The heap bytes: the command vectors' capacity and the command data.
    bytes: u64,
    /// The same heap as the allocator's blocks: the bytes a store charges for the record.
    /// `bytes` stays the count of the render's memory and of the limits.
    blocks: u64,
    /// The clip areas its image draws hold, by address, with their blocks: `blocks` counts each
    /// one time. The commands captured keep them alive.
    areas: HashMap<usize, u64>,
    /// The store limit: past it the capture is dropped.
    limit: u64,
    dropped: bool,
    /// The bound of a cut render's capture: the render's flag "the window left something
    /// out" and the bytes a store keeps of such a record; `None` without a bound.
    bound: Option<(Arc<AtomicBool>, u64)>,
    /// The capture was dropped by `bound`.
    past_bound: bool,
    /// The pass budget of a streaming render: past either limit the capture stops the run
    /// ([`Sink`] sets the pipeline's overflow) instead of dropping itself silently.
    stop: bool,
    /// A stopping capture passed a limit.
    over: bool,
    /// The commands and runs captured: the walk of one served pass.
    walked: u64,
    /// The walk limit of a stopping capture: past it the served passes would walk more than one
    /// operators limit (D4).
    walk_limit: u64,
    /// The windows handed over to the capture, also after it was dropped.
    #[cfg(test)]
    handed: usize,
}

#[derive(Clone, Copy)]
enum Step {
    /// A command of a sink with its data bytes.
    Push(u8, usize),
    /// The next parts of a sink's runs, with no other step between them.
    Parts(u8, u32),
    /// A flush of a sink forced other than by the byte count.
    Flush(u8),
}

impl Capture {
    pub(crate) fn new(limit: u64) -> Capture {
        Capture {
            limit,
            ..Capture::default()
        }
    }

    /// A capture for a store of `limit` that keeps at most `bound` bytes of a record whose render
    /// was cut (`cut`, the render's flag; `u64::MAX`: no bound): it drops itself once the render
    /// is cut and the store would refuse its record.
    pub(crate) fn bounded(limit: u64, cut: Arc<AtomicBool>, bound: u64) -> Capture {
        Capture {
            bound: (bound < u64::MAX).then_some((cut, bound)),
            ..Capture::new(limit)
        }
    }

    /// A capture of a pass-local page record: past `limit` bytes, or past `walk_limit`
    /// commands and runs, it stops the run.
    pub(crate) fn stopping(limit: u64, walk_limit: u64) -> Capture {
        Capture {
            limit,
            stop: true,
            walk_limit,
            ..Capture::default()
        }
    }

    /// The bytes a store charges for the capture, its allocator's blocks, each clip area once;
    /// `None` once it was dropped.
    pub(crate) fn bytes(&self) -> Option<u64> {
        (!self.dropped).then_some(self.blocks)
    }

    /// The capture was dropped because its render was cut and it passed the bound of such a
    /// record, not the store limit ([`Capture::bounded`]).
    pub(crate) fn past_bound(&self) -> bool {
        self.past_bound
    }

    /// The heap bytes charged so far, also past the limit: the memory the capture holds or held.
    pub(crate) fn held(&self) -> u64 {
        self.bytes
    }

    /// A stopping capture passed its limit: the run it captured stopped.
    pub(crate) fn over(&self) -> bool {
        self.over
    }

    /// The windows handed over to the capture.
    #[cfg(test)]
    pub(crate) fn handed(&self) -> usize {
        self.handed
    }

    fn charge(&mut self, bytes: usize, blocks: u64) {
        self.bytes = self.bytes.saturating_add(bytes as u64);
        self.blocks = self.blocks.saturating_add(blocks);
        if self.bytes > self.limit {
            self.drop_all();
        }
    }

    /// Past a limit: the capture is dropped, a stopping one stops its run.
    fn drop_all(&mut self) {
        self.dropped = true;
        self.over = self.stop;
        self.chunks = [Vec::new(), Vec::new()];
        self.steps = Vec::new();
        self.areas = HashMap::new();
    }

    /// The bytes a store would charge for the capture as it is: `blocks` with the step and chunk
    /// lists at their length, as [`Capture::shrink`] leaves them.
    fn shrunk(&self) -> u64 {
        let steps = crate::kept::vec_block(&self.steps)
            .saturating_sub(crate::kept::block_of::<Step>(self.steps.len()));
        let chunks = (self.chunks.iter())
            .map(|chunks| {
                crate::kept::vec_block(chunks)
                    .saturating_sub(crate::kept::block_of::<Arc<Vec<Cmd>>>(chunks.len()))
            })
            .sum::<u64>();
        self.blocks.saturating_sub(steps.saturating_add(chunks))
    }

    /// The render is cut and the store would refuse the record: the capture is dropped. The
    /// bytes counted never fall later and never exceed what the put charges, which adds the
    /// record's tables, so no record is dropped that the put would keep.
    fn check_bound(&mut self) {
        if let Some((cut, bound)) = &self.bound
            && cut.load(Ordering::Relaxed)
            && self.shrunk() > *bound
        {
            self.past_bound = true;
            self.drop_all();
        }
    }

    /// One more command or run in the walk of a served pass (D4): a stopping capture past its
    /// walk limit stops its run.
    fn walk(&mut self) {
        self.walked = self.walked.saturating_add(1);
        if self.stop && self.walked > self.walk_limit {
            self.drop_all();
        }
    }

    /// The step `step`, charging `bytes` and the step list's growth, and the same as the
    /// allocator's blocks `blocks`.
    fn step(&mut self, step: Step, bytes: usize, blocks: u64) {
        if self.dropped {
            return;
        }
        let grow = if self.steps.len() == self.steps.capacity() {
            self.steps.capacity().max(4) * std::mem::size_of::<Step>()
        } else {
            0
        };
        let before = crate::kept::vec_block(&self.steps);
        self.steps.push(step);
        let grown = crate::kept::vec_block(&self.steps).saturating_sub(before);
        if matches!(step, Step::Push(..)) {
            self.walk();
        }
        self.charge(bytes + grow, blocks.saturating_add(grown));
    }

    /// A part of a sink's run: the last step's parts grow if it holds that sink's parts.
    fn part(&mut self, id: u8) {
        if self.dropped {
            return;
        }
        if let Some(Step::Parts(last, count)) = self.steps.last_mut()
            && *last == id
            && *count < u32::MAX
        {
            *count += 1;
            return;
        }
        self.step(Step::Parts(id, 1), 0, 0);
    }

    /// The clip area of an image draw, which other draws of the page may hold too: its blocks at
    /// the first of them.
    fn area(&mut self, area: &Arc<Area>) {
        if self.dropped {
            return;
        }
        let blocks = crate::image::area_blocks(area);
        if (self.areas.insert(Arc::as_ptr(area) as usize, blocks)).is_none() {
            self.charge(0, blocks);
        }
    }

    /// The areas of [`Capture::bytes`], taken: a store counts one that several entries hold once.
    pub(crate) fn take_areas(&mut self) -> Vec<(usize, u64)> {
        std::mem::take(&mut self.areas).into_iter().collect()
    }

    /// A closed run's heap.
    fn heap(&mut self, bytes: usize, blocks: u64) {
        if !self.dropped {
            self.charge(bytes, blocks);
        }
    }

    /// A closed run: its heap, and one more run in the walk.
    fn run(&mut self, bytes: usize, blocks: u64) {
        if !self.dropped {
            self.walk();
            self.heap(bytes, blocks);
        }
    }

    /// The step list and the chunk lists shrunk to their length: the capacity freed leaves
    /// the count. The capture is whole: its bound leaves with it.
    pub(crate) fn shrink(&mut self) {
        self.bound = None;
        let lists = |capture: &Capture| {
            crate::kept::vec_block(&capture.steps)
                + (capture.chunks.iter())
                    .map(crate::kept::vec_block)
                    .sum::<u64>()
        };
        let free = self.steps.capacity() - self.steps.len();
        let before = lists(self);
        crate::kept::fit(&mut self.steps);
        for chunks in &mut self.chunks {
            crate::kept::fit(chunks);
        }
        self.bytes = (self.bytes).saturating_sub((free * std::mem::size_of::<Step>()) as u64);
        self.blocks = (self.blocks).saturating_sub(before.saturating_sub(lists(self)));
    }

    /// The commands of a sink's window, handed over: kept as a chunk the window shares.
    fn chunk(&mut self, sink: u8, chunk: &Arc<Vec<Cmd>>) {
        #[cfg(test)]
        {
            self.handed += 1;
        }
        if self.dropped {
            return;
        }
        let mut grow = 0;
        if let Some(chunks) = self.chunks.get_mut(usize::from(sink)) {
            let before = crate::kept::vec_block(chunks);
            chunks.push(Arc::clone(chunk));
            grow = crate::kept::vec_block(chunks).saturating_sub(before);
        }
        self.charge(
            chunk.capacity() * std::mem::size_of::<Cmd>(),
            grow + crate::kept::arc_block::<Vec<Cmd>>() + crate::kept::vec_block(chunk.as_ref()),
        );
        if !self.dropped {
            self.check_bound();
        }
    }

    /// The capture pushed again through `sinks` (the device's and the compositor's), whose
    /// layouts are the replaying render's own: their hand-overs end where a fresh render's would.
    /// Stops at a cancel seen by a hand-over: `false`.
    ///
    /// `local`: a pass of a pass-local record, which has no fresh twin: a command or a run part
    /// whose rows the pass does not cross is skipped, a run whose row hull misses the pass in one
    /// step. A skipped part is routed to no band of the pass, so no band's commands, counters or
    /// pixels change; it only adds no weight to a window.
    pub(crate) fn replay(&self, sinks: &mut [Option<&mut Sink>; 2], local: bool) -> bool {
        // Per sink: the chunk, the command in it, the part of a run and the reading offset.
        let mut next = [(0usize, 0usize, 0usize, 0usize); 2];
        for step in &self.steps {
            match *step {
                Step::Push(id, bytes) => {
                    let i = usize::from(id);
                    let (Some(chunks), Some(at)) = (self.chunks.get(i), next.get_mut(i)) else {
                        continue;
                    };
                    while chunks.get(at.0).is_some_and(|chunk| at.1 >= chunk.len()) {
                        *at = (at.0 + 1, 0, 0, 0);
                    }
                    let (Some(chunk), Some(Some(sink))) = (chunks.get(at.0), sinks.get_mut(i))
                    else {
                        continue;
                    };
                    let skip = local && chunk.get(at.1).is_some_and(|cmd| sink.misses(cmd));
                    if !skip {
                        sink.push_kept(chunk, at.1, bytes);
                    }
                    *at = (at.0, at.1 + 1, 0, 0);
                    if sink.cancelled {
                        return false;
                    }
                }
                Step::Parts(id, count) => {
                    let i = usize::from(id);
                    let (Some(chunks), Some(at), Some(Some(sink))) =
                        (self.chunks.get(i), next.get_mut(i), sinks.get_mut(i))
                    else {
                        continue;
                    };
                    let mut left = count as usize;
                    while left > 0 {
                        while chunks.get(at.0).is_some_and(|chunk| at.1 >= chunk.len()) {
                            *at = (at.0 + 1, 0, 0, 0);
                        }
                        let Some(chunk) = chunks.get(at.0) else {
                            break;
                        };
                        let Some(cmd) = chunk.get(at.1) else {
                            break;
                        };
                        let parts = cmd.parts();
                        // A run whose row hull misses a pass-local pass: its parts in one step
                        // (D5); the reading offset is not read again, as every later part
                        // misses too.
                        if local && sink.misses(cmd) {
                            let k = left.min(parts.saturating_sub(at.2).max(1));
                            left -= k;
                            *at = if at.2 + k >= parts {
                                (at.0, at.1 + 1, 0, 0)
                            } else {
                                (at.0, at.1, at.2 + k, at.3)
                            };
                            continue;
                        }
                        left -= 1;
                        let (row, bytes) = cmd.part(at.2, &mut at.3);
                        if !(local && sink.misses_row(row)) {
                            sink.push_part(chunk, (at.1, at.2), row, bytes);
                        }
                        *at = if at.2 + 1 >= parts {
                            (at.0, at.1 + 1, 0, 0)
                        } else {
                            (at.0, at.1, at.2 + 1, at.3)
                        };
                        if sink.cancelled {
                            return false;
                        }
                    }
                }
                Step::Flush(id) => {
                    if let Some(Some(sink)) = sinks.get_mut(usize::from(id)) {
                        sink.flush();
                        if sink.cancelled {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

impl Sink {
    pub(crate) fn new(pipe: Arc<Pipeline>, planes: usize, bits: Bits) -> Sink {
        let limit = match pipe.lock().single {
            Some(_) => WINDOW_BYTES,
            None => FIRST_WINDOW_BYTES,
        };
        Sink {
            pipe,
            cancelled: false,
            window: Window::default(),
            bytes: 0,
            limit,
            first: true,
            open: None,
            last: None,
            shade: None,
            planes,
            bits,
            capture: None,
            #[cfg(test)]
            handed: Vec::new(),
        }
    }

    /// Room for one more command. A window is no larger than `limit` and has no more commands than
    /// that, so its list is reserved at once. The first one, which on most pages is the only one
    /// and small, begins with [`FIRST_WINDOW_BYTES`] and moves to its full size once.
    fn room(&mut self) {
        let cmds = &mut self.window.cmds;
        if cmds.len() < cmds.capacity() {
            return;
        }
        let bytes = if self.first && cmds.is_empty() {
            self.limit.min(FIRST_WINDOW_BYTES)
        } else {
            self.limit
        };
        let full = bytes / std::mem::size_of::<Cmd>() + 1;
        cmds.reserve_exact(full.saturating_sub(cmds.len()));
    }

    /// Capture the commands for a page record as sink `id` of `capture`.
    pub(crate) fn capture(&mut self, capture: &Arc<Mutex<Capture>>, id: u8) {
        if capture.lock().unwrap_or_else(|e| e.into_inner()).stop {
            self.limit = WINDOW_BYTES;
        }
        self.capture = Some((Arc::clone(capture), id));
    }

    fn captured(&mut self, f: impl FnOnce(&mut Capture, u8)) {
        let over = match &self.capture {
            Some((capture, id)) => {
                let mut capture = capture.lock().unwrap_or_else(|e| e.into_inner());
                f(&mut capture, *id);
                capture.over
            }
            None => false,
        };
        if over {
            self.overflow();
        }
    }

    /// A stopping capture passed its limit: the run stops as at a cancel, without the caller's
    /// flag — the window is dropped, the bands stop, every painting call answers
    /// [`Error::Cancelled`].
    fn overflow(&mut self) {
        self.pipe.overflow();
        self.cancelled = true;
        self.window = Window::default();
        self.bytes = 0;
    }

    /// A command of a page record into the window, by this sink's own band layout: counted as
    /// [`Sink::push`] counts it.
    fn push_kept(&mut self, chunk: &Arc<Vec<Cmd>>, at: usize, bytes: usize) {
        if self.cancelled {
            return;
        }
        let Some(cmd) = chunk.get(at) else {
            return;
        };
        let index = u32::try_from(self.window.len()).unwrap_or(u32::MAX);
        let routed = self.route(cmd, index);
        match self.window.parts.last_mut() {
            Some((last, from, count)) if Arc::ptr_eq(last, chunk) && *from + *count == at => {
                *count += 1;
            }
            _ => self.window.parts.push((Arc::clone(chunk), at, 1)),
        }
        self.window.tail = None;
        self.window.routed = None;
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= self.limit {
            self.hand_over();
        }
    }

    /// Part `at.1` of a page record's run `at.0` into the window, by this sink's own band
    /// layout: counted as its command was before runs, with `bytes` of data and the routing of
    /// its row. A window may begin and end inside the run.
    fn push_part(&mut self, chunk: &Arc<Vec<Cmd>>, at: (usize, usize), row: i64, bytes: usize) {
        if self.cancelled {
            return;
        }
        let same = matches!(self.window.parts.last(),
            Some((last, from, count)) if Arc::ptr_eq(last, chunk) && *from + *count == at.0 + 1);
        if !same {
            match self.window.parts.last_mut() {
                Some((last, from, count)) if Arc::ptr_eq(last, chunk) && *from + *count == at.0 => {
                    *count += 1;
                }
                _ => {
                    if self.window.parts.is_empty() {
                        self.window.head = at.1;
                    }
                    self.window.parts.push((Arc::clone(chunk), at.0, 1));
                }
            }
            self.window.routed = None;
        }
        self.window.tail = Some(at.1 + 1);
        let index = u32::try_from(self.window.len().saturating_sub(1)).unwrap_or(u32::MAX);
        let touched = self.pipe.route_rows((row, row + 1));
        let routed = self.weight(&touched);
        if !touched.is_empty() {
            let bands = self.pipe.rows.len();
            if self.window.own.len() < bands {
                self.window.own.resize_with(bands, Vec::new);
            }
            let from = match &mut self.window.routed {
                Some((i, hull)) if *i == index => {
                    let from = touched.start.max(hull.end);
                    hull.end = hull.end.max(touched.end);
                    from
                }
                _ => {
                    self.window.routed = Some((index, touched.clone()));
                    touched.start
                }
            };
            for slot in from..touched.end {
                if let Some(own) = self.window.own.get_mut(slot) {
                    own.push(index);
                }
            }
        }
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= self.limit {
            self.hand_over();
        }
    }

    /// The routing index bytes of a one-row command touching the bands `touched`.
    fn weight(&self, touched: &std::ops::Range<usize>) -> usize {
        if touched.len() >= self.pipe.rows.len() {
            INDEX_BYTES
        } else {
            touched.len() * INDEX_BYTES
        }
    }

    /// An image span ([`Target::span`]) as the next part of the open span run, or of a new one.
    ///
    fn span(
        &mut self,
        y: i32,
        x: (usize, usize),
        values: &[u16],
        mask: &[bool],
        (source, part): (Option<Smooth>, bool),
    ) {
        if self.cancelled {
            return;
        }
        let (Ok(x0), Ok(x1)) = (u32::try_from(x.0), u32::try_from(x.1)) else {
            let ink = self.ink(values, mask);
            let cmd = Cmd::Span {
                y,
                x,
                ink,
                source,
                part,
            };
            self.push(cmd, 0);
            return;
        };
        let fits = |open: &mut Option<Box<Cmd>>| match open.as_deref_mut() {
            Some(Cmd::Spans(run)) => {
                (run.source, run.part) == (source, part)
                    && *run.mask == *mask
                    && run.strip.feed(y, (x0, x1), values)
            }
            _ => false,
        };
        if !fits(&mut self.open) && !(self.split() && fits(&mut self.open)) {
            self.close();
            self.open = Some(Box::new(Cmd::Spans(Box::new(SpanRun {
                strip: Strip::new(y, (x0, x1), values),
                mask: mask.into(),
                source,
                part,
            }))));
        }
        self.part(i64::from(y), 0);
    }

    /// The sink records nothing more: a cancel, or a capture past its limit ([`Sink::overflow`]).
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// The open run.
    pub(crate) fn open_mut(&mut self) -> Option<&mut Cmd> {
        self.open.as_deref_mut()
    }

    /// A new open run, after the one open is closed.
    pub(crate) fn open(&mut self, cmd: Cmd) {
        if self.cancelled {
            return;
        }
        self.close();
        self.open = Some(Box::new(cmd));
    }

    /// A part just added to the open run, counted as its command was before runs: `bytes` of
    /// data, `size_of::<Cmd>()` and the routing of its row `y`. The window is handed over at
    /// the part where the count reaches [`Sink::limit`].
    pub(crate) fn part(&mut self, y: i64, bytes: usize) {
        if self.cancelled {
            return;
        }
        let touched = self.pipe.route_rows((y, y + 1));
        let routed = self.weight(&touched);
        self.captured(|capture, id| capture.part(id));
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= self.limit {
            self.close();
            self.hand_over();
        }
    }

    /// The open run's whole rows into the window, its provisional parts left open as a run of
    /// their own: `true` if there were any.
    pub(crate) fn split(&mut self) -> bool {
        let Some(rest) = self.open.as_deref_mut().and_then(Cmd::split) else {
            return false;
        };
        if let Some(whole) = self.open.replace(Box::new(rest)) {
            self.place(*whole);
        }
        true
    }

    /// The open run into the window, its provisional parts as a run of their own after it.
    pub(crate) fn close(&mut self) {
        self.split();
        if let Some(cmd) = self.open.take() {
            self.place(*cmd);
        }
    }

    /// A command of a pass-local record touches no band of this sink's pass: a row command or
    /// a run whose rows miss the pass rows; the structure of the compositor stack touches
    /// every band.
    fn misses(&self, cmd: &Cmd) -> bool {
        !self.pipe.rows.is_empty() && self.pipe.route(cmd).is_empty()
    }

    /// The row `row` of a run part lies outside this sink's pass (D5).
    fn misses_row(&self, row: i64) -> bool {
        !self.pipe.rows.is_empty() && self.pipe.route_rows((row, row + 1)).is_empty()
    }

    /// Heap a run shares with others (a mark run's object), charged to the capture once.
    /// `bytes` as the capture's data bytes, `blocks` as its allocator's blocks.
    ///
    pub(crate) fn charge(&mut self, bytes: usize, blocks: u64) {
        self.captured(|capture, _| capture.heap(bytes, blocks));
    }

    /// The clip area of an image draw ([`Capture::area`]).
    pub(crate) fn charge_area(&mut self, area: &Arc<Area>) {
        self.captured(|capture, _| capture.area(area));
    }

    /// A closed run into the window and its layout; the capture charges its heap.
    fn place(&mut self, mut cmd: Cmd) {
        cmd.shrink();
        self.room();
        let index = u32::try_from(self.window.cmds.len()).unwrap_or(u32::MAX);
        self.route(&cmd, index);
        let (heap, blocks) = (cmd.heap(), cmd.blocks());
        self.window.cmds.push(cmd);
        self.captured(|capture, _| capture.run(heap, blocks));
    }

    /// The command `index` of the window into its layout by bands: the routing index bytes.
    fn route(&mut self, cmd: &Cmd, index: u32) -> usize {
        let bands = self.pipe.rows.len();
        let touched = self.pipe.route(cmd);
        if touched.len() >= bands {
            self.window.all.push(index);
            INDEX_BYTES
        } else {
            if self.window.own.len() < bands {
                self.window.own.resize_with(bands, Vec::new);
            }
            for slot in touched.clone() {
                if let Some(own) = self.window.own.get_mut(slot) {
                    own.push(index);
                }
            }
            touched.len() * INDEX_BYTES
        }
    }

    /// A command into the window and into the window layout by bands; `bytes` — its data beyond the
    /// command itself (the layout — into the window count).
    pub(crate) fn push(&mut self, cmd: Cmd, bytes: usize) {
        if self.cancelled {
            return;
        }
        self.close();
        self.room();
        let index = u32::try_from(self.window.cmds.len()).unwrap_or(u32::MAX);
        let routed = self.route(&cmd, index);
        let blocks = cmd.blocks();
        self.window.cmds.push(cmd);
        self.captured(|capture, id| capture.step(Step::Push(id, bytes), bytes, blocks));
        if self.cancelled {
            return;
        }
        self.bytes += bytes + std::mem::size_of::<Cmd>() + routed;
        if self.bytes >= self.limit {
            self.hand_over();
        }
    }

    /// The window — to the bands, forced (a page record repeats it).
    pub(crate) fn flush(&mut self) {
        self.close();
        self.captured(|capture, id| capture.step(Step::Flush(id), 0, 0));
        self.hand_over();
    }

    /// The window — to the bands. Once the cancel flag is set, the window is dropped, the bands
    /// stop, and nothing more is recorded.
    fn hand_over(&mut self) {
        self.close();
        if self.window.len() == 0 {
            return;
        }
        if self.pipe.cancelled() {
            self.cancelled = true;
            self.window = Window::default();
            self.bytes = 0;
            return;
        }
        let mut window = std::mem::take(&mut self.window);
        self.bytes = 0;
        self.limit = (self.limit * 2).min(WINDOW_BYTES);
        self.first = false;
        let mut over = false;
        if let Some((capture, id)) = &self.capture {
            let mut capture = capture.lock().unwrap_or_else(|e| e.into_inner());
            if !capture.dropped && !window.cmds.is_empty() {
                let mut cmds = std::mem::take(&mut window.cmds);
                crate::kept::fit(&mut cmds);
                let chunk = Arc::new(cmds);
                capture.chunk(*id, &chunk);
                let count = chunk.len();
                window.parts = vec![(chunk, 0, count)];
            }
            over = capture.over;
        }
        if over {
            self.overflow();
            return;
        }
        #[cfg(test)]
        self.handed.push((window.len(), window.parts()));
        window.touched = (window.own.iter().enumerate())
            .filter(|(_, own)| !own.is_empty())
            .map(|(slot, _)| slot)
            .collect();
        self.pipe.send(window);
    }

    /// The paint of a command: the same `Arc` as the previous one if the values and the mask are
    /// the same.
    fn ink(&mut self, values: &[u16], mask: &[bool]) -> Arc<Ink> {
        if let Some(last) = &self.last
            && last.values == values
            && last.mask == mask
        {
            return Arc::clone(last);
        }
        let ink = Arc::new(Ink {
            values: values.to_vec(),
            mask: mask.to_vec(),
        });
        // A new shared ink: charged once, here.
        let blocks = ink.blocks();
        self.captured(|capture, _| capture.heap(0, blocks));
        self.last = Some(Arc::clone(&ink));
        ink
    }

    /// The colour and drawn planes of a shading segment (shared by neighbouring ones).
    fn shade(&mut self, cv: &[u16], drawn: &[bool]) -> (Arc<[u16]>, Arc<[bool]>) {
        if let Some((c, d)) = &self.shade
            && &c[..] == cv
            && &d[..] == drawn
        {
            return (Arc::clone(c), Arc::clone(d));
        }
        let pair: (Arc<[u16]>, Arc<[bool]>) = (cv.into(), drawn.into());
        // A new shared pair: charged once, here.
        let blocks = crate::kept::arc_slice_block::<u16>(cv.len())
            + crate::kept::arc_slice_block::<bool>(drawn.len());
        self.captured(|capture, _| capture.heap(0, blocks));
        self.shade = Some((Arc::clone(&pair.0), Arc::clone(&pair.1)));
        pair
    }

    /// [`Error::Cancelled`] once a hand-over saw the cancel flag: a painting call stops its
    /// operator then, so one heavy operator is bounded by the window size.
    fn check(&self) -> Result<(), Error> {
        if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// The band pipeline.
    pub(crate) fn pipe(&self) -> &Arc<Pipeline> {
        &self.pipe
    }
}

/// A run's part applied by a band: the band, the part and its result; `false` stops the run.
type Applied<'f> = dyn FnMut(&mut Job, usize, Result<(), Error>) -> bool + 'f;

/// A phase B band: buffers, the band compositor stack, the first error.
pub(crate) struct Job {
    pub(crate) band: Band,
    pub(crate) replay: Option<Replay>,
    /// The first error of a band: the command number, its part in a run and the error; after
    /// that the band does not write.
    error: Option<((u64, u64), Error)>,
    /// The `pixels` work of the band compositor, already added to the shared counter.
    pixels: u64,
}

impl Job {
    pub(crate) fn new(band: Band, replay: Option<Replay>) -> Job {
        Job {
            band,
            replay,
            error: None,
            pixels: 0,
        }
    }

    /// A band and its compositor stack.
    pub(crate) fn into_parts(self) -> (Band, Option<Replay>) {
        (self.band, self.replay)
    }

    /// A repeat of the window on the band `slot`: its commands and the commands of all bands — in
    /// window order.
    fn run(&mut self, slot: usize, window: &Window, pipe: &Pipeline) {
        let own = window.own.get(slot).map_or(&[][..], Vec::as_slice);
        let (mut own, mut all) = (own.iter().peekable(), window.all.iter().peekable());
        let mut applied = 0u64;
        let len = window.len();
        loop {
            let next = match (own.peek(), all.peek()) {
                (Some(a), Some(b)) if a < b => own.next(),
                (Some(_), None) => own.next(),
                _ => all.next(),
            };
            let Some(&k) = next else {
                break;
            };
            if self.error.is_some() || pipe.stop.load(Ordering::Relaxed) || pipe.cancelled() {
                break;
            }
            let Some(cmd) = window.cmd(k as usize) else {
                continue;
            };
            let index = window.base + u64::from(k);
            if cmd.parts() > 1 || window.range(k as usize, len) != (0..usize::MAX) {
                // A run: each part of the window's range on the band's rows as its own command,
                // with that command's checks.
                let mut go = true;
                self.parts(
                    cmd,
                    window.range(k as usize, len),
                    &mut |job, part, result| {
                        applied += 1;
                        job.after(pipe, (index, part as u64), result);
                        go = !job.halted(pipe);
                        go
                    },
                );
                if !go {
                    break;
                }
                continue;
            }
            applied += 1;
            let result = self.apply(cmd);
            self.after(pipe, (index, 0), result);
        }
        if let Some(replay) = self.replay.as_mut() {
            replay.release_joined();
        }
        pipe.applied.fetch_add(applied, Ordering::Relaxed);
    }

    /// The band stops: an error of its own, the stop of all bands or the cancel flag.
    fn halted(&self, pipe: &Pipeline) -> bool {
        self.error.is_some() || pipe.stop.load(Ordering::Relaxed) || pipe.cancelled()
    }

    /// After a command or a part: the compositor's work and memory against the pass limits, the
    /// band's first error.
    fn after(&mut self, pipe: &Pipeline, index: (u64, u64), result: Result<(), Error>) {
        if let Some(replay) = &self.replay {
            let pixels = replay.pixels();
            let delta = pixels.saturating_sub(self.pixels);
            self.pixels = pixels;
            if delta > 0 && add(&pipe.pixels, delta) > pipe.pixels_limit {
                pipe.stop.store(true, Ordering::Relaxed);
                pipe.over.store(true, Ordering::Relaxed);
            }
            // Memory (R3, R4): the stacks of all bands live the whole pass — the sum of the
            // band peaks is the count, each growth charged to the shared budget before its
            // allocation (on several threads the bands in flight no longer allocate past it
            // before the check). A refusal does not depend on the schedule (a band peak is a
            // function of its commands, the sum is over the limit or not), and the live memory
            // of the bands does not exceed the limit.
            if pipe.memory.used() > pipe.memory.limit() {
                pipe.stop.store(true, Ordering::Relaxed);
                pipe.over_memory.store(true, Ordering::Relaxed);
            }
        }
        if let Err(error) = result {
            self.error = Some((index, error));
        }
    }

    /// The parts `range` of a run on the band's rows, each through `each(job, part, result)`, while
    /// it answers `true`.
    fn parts(&mut self, cmd: &Cmd, range: std::ops::Range<usize>, each: &mut Applied<'_>) {
        let rows = self.band.rows();
        let rows = (rows.start as i64, rows.end as i64);
        match cmd {
            Cmd::Spans(run) => run.strip.each(range, rows, |part, y, x, values| {
                let result = (self.band).span(
                    y,
                    x.0 as usize,
                    x.1 as usize,
                    values,
                    &run.mask,
                    (run.source, run.part),
                );
                each(self, part, result)
            }),
            Cmd::Blend(blend) if blend.parts().is_some() => {
                blend.each_part(range, rows, &mut |part, y, x, src| {
                    let result = match self.replay.as_mut() {
                        Some(replay) => replay.mark_part(y, x, src),
                        None => Ok(()),
                    };
                    each(self, part, result)
                })
            }
            _ => {
                if range.contains(&0) {
                    let result = self.apply(cmd);
                    each(self, 0, result);
                }
            }
        }
    }

    fn apply(&mut self, cmd: &Cmd) -> Result<(), Error> {
        if matches!(cmd, Cmd::Spans(_)) || matches!(cmd, Cmd::Blend(b) if b.parts().is_some()) {
            let mut first = Ok(());
            self.parts(cmd, 0..usize::MAX, &mut |_, _, result| {
                first = result;
                first.is_ok()
            });
            return first;
        }
        let band = &mut self.band;
        match cmd {
            Cmd::Put { runs, ink } => band.put(runs, &ink.values, &ink.mask),
            Cmd::Span {
                y,
                x,
                ink,
                source,
                part,
            } => band.span(*y, x.0, x.1, &ink.values, &ink.mask, (*source, *part)),
            Cmd::Cover { y, x, a, ink } => band.cover(*y, *x, *a, &ink.values, &ink.mask),
            Cmd::Solid {
                y,
                x,
                cv,
                drawn,
                smooth,
            } => band.solid(*y, *x, cv, drawn, *smooth),
            Cmd::Linear {
                y,
                x,
                l,
                c,
                drawn,
                smooth,
            } => {
                let (c0, c1) = c.split_at(c.len() / 2);
                band.linear(*y, *x, *l, c0, c1, drawn, *smooth)
            }
            Cmd::Pixels {
                y,
                x,
                values,
                drawn,
                smooth,
            } => band.pixels(*y, *x, values, drawn, *smooth),
            Cmd::Periodic(periodic) => band.periodic(periodic),
            Cmd::Slanted(fill) => band.slanted(fill),
            Cmd::SourceRow(row) => crate::image::paint_rows(band, row),
            Cmd::PixelRow(row) => crate::image::paint_codes(band, row),
            Cmd::Spans(_) => Ok(()),
            Cmd::Blend(cmd) => match self.replay.as_mut() {
                Some(replay) => replay.apply(cmd, band),
                None => Ok(()),
            },
            #[cfg(test)]
            Cmd::Panic => panic!("test probe: band panic"),
        }
    }
}

/// The bands of a pass and the command windows in progress.
pub(crate) struct Pipeline {
    state: Mutex<State>,
    /// To the fill threads: there is a task or the end.
    ready: Condvar,
    /// To phase A: a window is freed.
    space: Condvar,
    /// The band rows in order (the window layout, [`Pipeline::route`]).
    rows: Vec<(i64, i64)>,
    /// Bands in a row of equal height (the last one not higher): the first row and the height — the
    /// band number of a row by division, without search.
    step: Option<(i64, i64)>,
    /// Applications of 'command × band' (the measure of phase B work: commands and touched bands).
    applied: AtomicU64,
    /// No more windows in progress (the memory budget of the list).
    budget: usize,
    /// The fill threads.
    threads: usize,
    /// The `pixels` work of the compositor of all bands (the additive limit of B, R4).
    pixels: AtomicU64,
    pixels_limit: u64,
    /// The sum of the memory peaks of the band compositors and its limit (the budget of the page
    /// compositor), shared with the band stacks ([`ifpdf_blend::Work::shared`]).
    memory: Arc<ifpdf_blend::Shared>,
    /// The bands no longer write: the sum of `pixels` or of the memory peaks is above the limit, a
    /// panic.
    stop: AtomicBool,
    /// A stopping capture passed its limit: polled as the cancel flag.
    overflowed: AtomicBool,
    over: AtomicBool,
    over_memory: AtomicBool,
    panicked: AtomicBool,
    /// The cancel flag of the run ([`Pipeline::with_cancel`]).
    cancel: ifpdf_host::Cancel,
}

struct State {
    /// The windows in progress and the number of bands that still need the window (bands with
    /// commands in it).
    windows: VecDeque<(Arc<Window>, usize)>,
    /// A band for the whole pass ([`Pipeline::with_single`]): while it exists, the windows of A are
    /// kept in `held` (no more than [`HOLD_WINDOWS`]); `None` — the windows go to the bands at
    /// once. On the heap: the pipeline state under the lock is small (all threads take the lock).
    single: Option<Box<Job>>,
    held: Vec<Window>,
    /// The bands are reduced to one ([`Pipeline::settle`]): the windows — by its layout.
    merged: bool,
    /// The number of the window `windows[0]`.
    first: usize,
    /// Commands in the handed-over windows.
    sent: u64,
    /// A has finished: there will be no new windows.
    closed: bool,
    slots: Vec<Slot>,
    /// Bands with a task: (window number, band), the oldest window first.
    queue: BinaryHeap<Reverse<(usize, usize)>>,
    /// Bands in progress on threads.
    busy: usize,
}

/// A pass band: in progress on a thread (`job` — `None`), in the task queue (the window `next` with
/// its commands) or waiting for a window with its commands (`waiting`).
struct Slot {
    job: Option<Job>,
    /// The window number of a band: in progress or the next one with its commands ([`skip`]).
    next: usize,
    /// There are no commands of the band in the windows in progress; `next` is stale.
    waiting: bool,
}

/// A task: a band, its window.
type Task = (usize, Job, Arc<Window>);

impl Pipeline {
    pub(crate) fn new(
        mut jobs: Vec<Job>,
        threads: usize,
        (pixels_limit, carry): (u64, u64),
        memory_limit: u64,
    ) -> Pipeline {
        let memory = Arc::new(ifpdf_blend::Shared::new(memory_limit));
        for replay in jobs.iter_mut().filter_map(|job| job.replay.as_mut()) {
            replay.work.shared = Some(Arc::clone(&memory));
        }
        let rows: Vec<(i64, i64)> = jobs
            .iter()
            .map(|job| {
                let rows = job.band.rows();
                (rows.start as i64, rows.end as i64)
            })
            .collect();
        let step = rows.first().and_then(|&(start, end)| {
            let height = end - start;
            let last = rows.len() - 1;
            let uniform = rows.iter().enumerate().all(|(i, &(a, b))| {
                a == start + i as i64 * height && (b - a == height || (i == last && b > a))
            });
            (height > 0 && uniform).then_some((start, height))
        });
        Pipeline {
            rows,
            step,
            applied: AtomicU64::new(0),
            state: Mutex::new(State {
                windows: VecDeque::new(),
                single: None,
                held: Vec::new(),
                merged: false,
                first: 0,
                sent: 0,
                closed: false,
                slots: jobs
                    .into_iter()
                    .map(|job| Slot {
                        job: Some(job),
                        next: 0,
                        waiting: true,
                    })
                    .collect(),
                queue: BinaryHeap::new(),
                busy: 0,
            }),
            ready: Condvar::new(),
            space: Condvar::new(),
            budget: 2 * threads.max(1) + 2,
            threads: threads.max(1),
            pixels: AtomicU64::new(carry),
            pixels_limit,
            memory,
            stop: AtomicBool::new(false),
            overflowed: AtomicBool::new(false),
            over: AtomicBool::new(false),
            over_memory: AtomicBool::new(false),
            panicked: AtomicBool::new(false),
            cancel: ifpdf_host::Cancel::new(),
        }
    }

    /// The cancel flag the pipeline polls: per command in phase B, at every hand-over and before
    /// waiting for window space in phase A.
    pub(crate) fn with_cancel(mut self, cancel: ifpdf_host::Cancel) -> Pipeline {
        self.cancel = cancel;
        self
    }

    /// A poll of the cancel flag: once it is set, the bands stop (`stop`), so no thread waits for
    /// them.
    fn cancelled(&self) -> bool {
        let cancelled = self.cancel.is_cancelled() || self.overflowed.load(Ordering::Relaxed);
        if cancelled {
            self.stop.store(true, Ordering::Relaxed);
        }
        cancelled
    }

    /// A stopping capture passed its limit: from now on the pipeline polls as cancelled, so the
    /// bands stop and no thread waits for them.
    pub(crate) fn overflow(&self) {
        self.overflowed.store(true, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
    }

    /// A cheap page: `job` — a band for all rows of the pass. The windows of A are held until
    /// [`Pipeline::settle`], while there are no more than [`HOLD_WINDOWS`] of them; a cheap page is
    /// repeated by this one band — without band buffers and their assembly, the output is the same
    /// (a band is a function of the commands and its own rows).
    ///
    pub(crate) fn with_single(self, job: Job) -> Pipeline {
        self.lock().single = Some(Box::new(job));
        self
    }

    /// The end of phase A recording: `cheap` — the page is cheap, the repeat — by a band for the
    /// whole pass (if the windows are still held); otherwise the held windows — to the bands.
    pub(crate) fn settle(&self, cheap: bool) {
        let mut state = self.lock();
        let Some(single) = state.single.take() else {
            return;
        };
        if cheap {
            state.slots = vec![Slot {
                job: Some(*single),
                next: 0,
                waiting: true,
            }];
            state.merged = true;
        }
        for window in std::mem::take(&mut state.held) {
            self.dispatch(&mut state, window);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bands whose rows a command touches: row commands — the band of the row `y`, sets — the
    /// bands of the frame, the rest (the structure of the compositor stack) — all.
    fn route(&self, cmd: &Cmd) -> std::ops::Range<usize> {
        let rows = match cmd {
            Cmd::Periodic(_) | Cmd::Slanted(_) => {
                let b = match cmd {
                    Cmd::Periodic(fill) => fill.region.outer(),
                    Cmd::Slanted(fill) => fill.region.outer(),
                    _ => return 0..0,
                };
                if b.y0 >= b.y1 {
                    return 0..0;
                }
                (i64::from(b.y0), i64::from(b.y1))
            }
            Cmd::Put { runs, .. } | Cmd::Blend(BlendCmd::Runs { runs, .. }) => {
                match runs.bounds() {
                    Some(b) => (i64::from(b.y0), i64::from(b.y1)),
                    None => return 0..0,
                }
            }
            Cmd::Span { y, .. }
            | Cmd::Cover { y, .. }
            | Cmd::Solid { y, .. }
            | Cmd::Pixels { y, .. }
            | Cmd::Linear { y, .. } => (i64::from(*y), i64::from(*y) + 1),
            Cmd::Blend(BlendCmd::Mark { y, .. }) => (i64::from(*y), i64::from(*y) + 1),
            Cmd::SourceRow(row) => row.draw.edges.rows(),
            Cmd::PixelRow(row) => (i64::from(row.y), i64::from(row.y) + 1),
            Cmd::Spans(run) => run.strip.rows(),
            Cmd::Blend(cmd) => match cmd.rows() {
                Some(rows) => rows,
                None => return 0..self.rows.len(),
            },
            #[cfg(test)]
            Cmd::Panic => return 0..self.rows.len(),
        };
        self.route_rows(rows)
    }

    /// The bands of the rows [`rows.0`, `rows.1`).
    fn route_rows(&self, rows: (i64, i64)) -> std::ops::Range<usize> {
        if let (Some((start, height)), Some(&(_, end))) = (self.step, self.rows.last()) {
            let (a, b) = (rows.0.max(start), rows.1.min(end));
            if a >= b {
                return 0..0;
            }
            let lo = ((a - start) / height) as usize;
            let hi = ((b - 1 - start) / height) as usize + 1;
            return lo..hi.min(self.rows.len());
        }
        let lo = self.rows.partition_point(|&(_, end)| end <= rows.0);
        let hi = self.rows.partition_point(|&(start, _)| start < rows.1);
        lo..hi.max(lo)
    }

    /// The rows of the pass bands: [start, end) of each.
    #[cfg(test)]
    pub(crate) fn band_spans(&self) -> Vec<(i64, i64)> {
        self.rows.clone()
    }

    /// Applications of 'command × band' per pass.
    #[cfg(test)]
    pub(crate) fn applied(&self) -> u64 {
        self.applied.load(Ordering::Relaxed)
    }

    /// A window from A. Windows in progress above the budget — A itself fills the oldest (with one
    /// thread otherwise — a deadlock).
    fn send(&self, window: Window) {
        let mut state = self.lock();
        if state.single.is_some() {
            if state.held.len() < HOLD_WINDOWS {
                state.held.push(window);
                return;
            }
            // A longer list: the page is not cheap.
            state.single = None;
            for held in std::mem::take(&mut state.held) {
                self.dispatch(&mut state, held);
            }
        }
        while state.windows.len() >= self.budget {
            match take(&mut state) {
                Some(task) => {
                    drop(state);
                    let done = self.run(task);
                    state = self.lock();
                    self.put_back(&mut state, done);
                }
                None => {
                    if self.cancelled() {
                        // The window is dropped: the run is cancelled, and A stops at its next
                        // hand-over.
                        return;
                    }
                    state = self.space.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
        self.dispatch(&mut state, window);
    }

    /// The window — into work: to the bands with its commands.
    fn dispatch(&self, state: &mut State, mut window: Window) {
        if state.merged {
            window.merge();
        }
        window.base = state.sent;
        state.sent += window.len() as u64;
        // The bands with the commands of the window: all (shared commands) or their own.
        let targets: Vec<usize> = match window.all.is_empty() {
            true => std::mem::take(&mut window.touched),
            false => (0..state.slots.len()).collect(),
        };
        let index = state.first + state.windows.len();
        state.windows.push_back((Arc::new(window), targets.len()));
        // The waiting bands — into the queue.
        for slot in targets {
            if let Some(s) = state.slots.get_mut(slot)
                && s.waiting
            {
                s.waiting = false;
                s.next = index;
                state.queue.push(Reverse((index, slot)));
                self.ready.notify_one();
            }
        }
        self.release(state);
    }

    /// A task; a band panic — its error and the stop of all bands (no thread waits for a band that
    /// will not return).
    fn run(&self, (slot, mut job, window): Task) -> (usize, Job) {
        if catch_unwind(AssertUnwindSafe(|| job.run(slot, &window, self))).is_err() {
            self.panicked.store(true, Ordering::Relaxed);
            self.stop.store(true, Ordering::Relaxed);
        }
        (slot, job)
    }

    /// A band filled the window: the window is no longer needed by it; the next window with its
    /// commands — into the queue; windows needed by no band are freed.
    fn put_back(&self, state: &mut State, (slot, job): (usize, Job)) {
        state.busy = state.busy.saturating_sub(1);
        let first = state.first;
        let Some(s) = state.slots.get_mut(slot) else {
            return;
        };
        s.job = Some(job);
        let done = s.next;
        s.next += 1;
        if let Some((_, pending)) = done
            .checked_sub(first)
            .and_then(|i| state.windows.get_mut(i))
        {
            *pending = pending.saturating_sub(1);
        }
        let end = state.first + state.windows.len();
        match skip(state, slot) {
            Some(next) if next < end => {
                state.queue.push(Reverse((next, slot)));
                self.ready.notify_one();
            }
            _ => {
                if let Some(s) = state.slots.get_mut(slot) {
                    s.waiting = true;
                }
            }
        }
        self.release(state);
        if state.closed && state.busy == 0 && state.queue.is_empty() {
            self.ready.notify_all();
        }
    }

    /// A task taken and not begun — into the queue again.
    fn give_back(&self, state: &mut State, (slot, job, _): Task) {
        state.busy = state.busy.saturating_sub(1);
        if let Some(s) = state.slots.get_mut(slot) {
            s.job = Some(job);
            state.queue.push(Reverse((s.next, slot)));
            self.ready.notify_one();
        }
    }

    /// The windows at the start that no band needs are freed; A — room for a window.
    fn release(&self, state: &mut State) {
        let mut freed = false;
        while state
            .windows
            .front()
            .is_some_and(|(_, pending)| *pending == 0)
        {
            state.windows.pop_front();
            state.first += 1;
            freed = true;
        }
        if freed {
            self.space.notify_one();
        }
    }

    /// A fill thread: tasks while A has not finished and the windows are not filled.
    pub(crate) fn work(&self) {
        #[cfg(test)]
        crate::worker_class::seen("fill");
        let mut state = self.lock();
        let mut last = None;
        loop {
            let share = share(state.queue.len(), self.threads, last);
            let tasks: Vec<Task> = std::iter::from_fn(|| take(&mut state))
                .take(share)
                .collect();
            if !tasks.is_empty() {
                drop(state);
                let started = Instant::now();
                let mut tasks = tasks.into_iter();
                let mut done = Vec::with_capacity(share);
                for task in tasks.by_ref() {
                    done.push(self.run(task));
                    if started.elapsed() >= SHARE_TIME {
                        break;
                    }
                }
                last = Some(started.elapsed() / u32::try_from(done.len()).unwrap_or(u32::MAX));
                state = self.lock();
                // The rest of a share that took long: other threads have it.
                for task in tasks {
                    self.give_back(&mut state, task);
                }
                for done in done {
                    self.put_back(&mut state, done);
                }
                continue;
            }
            if state.closed && state.busy == 0 {
                self.ready.notify_all();
                return;
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// A has finished; the held windows — to the bands.
    pub(crate) fn close(&self) {
        self.settle(false);
        self.lock().closed = true;
        self.ready.notify_all();
    }

    /// The bands in row order (after [`Pipeline::close`] and [`Pipeline::work`]) and the error of
    /// B: a refusal of the additive limit — before the others; otherwise the first by command
    /// order, with an equal number — the band with the smaller y0.
    pub(crate) fn finish(&self) -> (Vec<Job>, Option<Error>) {
        let mut state = self.lock();
        let jobs: Vec<Job> = state.slots.drain(..).filter_map(|s| s.job).collect();
        if self.panicked.load(Ordering::Relaxed) {
            let error = Error::Pdf(ifpdf_model::Error::new(
                ifpdf_model::ErrorKind::Unsupported,
                "band painting: panic".to_string(),
            ));
            return (jobs, Some(error));
        }
        if self.over_memory.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "memory",
                need: self.memory.limit().saturating_add(1),
                limit: self.memory.limit(),
            };
            return (jobs, Some(error));
        }
        if self.over.load(Ordering::Relaxed) {
            let error = Error::Limit {
                what: "pixels",
                need: self.pixels_limit.saturating_add(1),
                limit: self.pixels_limit,
            };
            return (jobs, Some(error));
        }
        let mut first: Option<((u64, u64), Error)> = None;
        for job in &jobs {
            if let Some((index, error)) = &job.error
                && first.as_ref().is_none_or(|(i, _)| index < i)
            {
                first = Some((*index, error.clone()));
            }
        }
        (jobs, first.map(|(_, error)| error))
    }
}

/// The end of phase A on any exit from it (a panic too): the B threads do not wait forever.
pub(crate) struct Close<'a>(pub(crate) &'a Pipeline);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Add to the shared counter; the result.
fn add(total: &AtomicU64, delta: u64) -> u64 {
    total
        .fetch_add(delta, Ordering::Relaxed)
        .saturating_add(delta)
}

/// How many of the `queued` tasks a fill thread takes at once: its share of the queue, while tasks
/// are as quick as its `last` ones and the share ends within [`SHARE_TIME`] (fewer lock grabs with
/// many bands and few commands in each); one before it has run any.
fn share(queued: usize, threads: usize, last: Option<Duration>) -> usize {
    let quick = last.map_or(1, |last| SHARE_TIME.as_nanos() / last.as_nanos().max(1));
    let quick = usize::try_from(quick).unwrap_or(usize::MAX);
    queued.div_ceil(threads.max(1)).min(quick).max(1)
}

/// The task with the smallest window number (the oldest window is freed first).
fn take(state: &mut State) -> Option<Task> {
    let Reverse((index, slot)) = state.queue.pop()?;
    let window = Arc::clone(&state.windows.get(index.checked_sub(state.first)?)?.0);
    let job = state.slots.get_mut(slot)?.job.take()?;
    state.busy += 1;
    Some((slot, job, window))
}

/// A band not in progress skips the windows where it has no commands; the result — its window (with
/// its commands or the end), `None` — the band is in progress.
fn skip(state: &mut State, slot: usize) -> Option<usize> {
    let State {
        windows,
        first,
        slots,
        ..
    } = state;
    let s = slots.get_mut(slot)?;
    s.job.as_ref()?;
    while s
        .next
        .checked_sub(*first)
        .and_then(|i| windows.get(i))
        .is_some_and(|(w, _)| w.idle(slot))
    {
        s.next += 1;
    }
    Some(s.next)
}

/// Rows in a band (R4): the band buffers are about [`BAND_BYTES`]; no less than one row.
pub(crate) fn band_rows(width: u32, planes: usize, bits: Bits, compose: bool) -> u32 {
    let sample = match bits {
        Bits::Eight => 1u64,
        Bits::Sixteen => 2,
    };
    // Compositor: the page buffer — channels and alpha.
    let planes = planes as u64 + u64::from(compose);
    let row = u64::from(width)
        .saturating_mul(planes.max(1))
        .saturating_mul(sample)
        .max(1);
    u32::try_from((BAND_BYTES / row).max(1)).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use ifpdf_model::Name;
    use ifpdf_raster::PixelRect;

    use super::*;

    /// `n` marks of two rows on `side` columns, each inside the one before it, a column less on
    /// both sides, that write one of two planes in turn.
    fn nested(n: i32, side: i32) -> Vec<(Runs, Arc<Ink>)> {
        (0..n)
            .map(|i| {
                let rect = PixelRect {
                    x0: i,
                    y0: 0,
                    x1: side - i,
                    y1: 2,
                };
                let ink = Ink {
                    values: vec![i as u16 + 1; 2],
                    mask: vec![i % 2 == 0, i % 2 == 1],
                };
                (Runs::from_rect(&rect), Arc::new(ink))
            })
            .collect()
    }

    /// Overlapping marks that leave each other's planes: the sample keeps the paints its spans
    /// name and no other, one a mark here and not two; the build stops where it passes its room,
    /// before its end, and at a cancel.
    #[test]
    fn sample_counts_its_paints() {
        let cancel = ifpdf_host::Cancel::new();
        for n in [4, 64] {
            let cells = nested(n, 200);
            let build = |room| Sample::new(&cells, (200, 2), room, &cancel);
            let (sample, peak) = build(u64::MAX).expect("no limit");
            // Three row numbers; in each row a span on both sides for every mark but the last, 12
            // bytes each; the inks of two planes.
            let (n, ink) = (n as u64, cells[0].1.bytes());
            assert_eq!(
                sample.bytes(),
                3 * 4 + 2 * (2 * n - 1) * 12 + n * ink,
                "{n}"
            );
            assert!(build(peak).is_ok(), "{n}: the peak is enough");
            let room = peak * 3 / 4;
            match build(room) {
                Err(Halt::Memory(bytes)) => {
                    assert!(room < bytes && bytes < peak, "{n}: {room}, {bytes}, {peak}");
                }
                _ => panic!("{n}: past its room"),
            }
        }
        cancel.cancel();
        let halted = Sample::new(&nested(2, 9), (9, 2), u64::MAX, &cancel);
        assert_eq!(halted.err(), Some(Halt::Cancelled));
    }

    /// The result of `f` no later than `seconds` seconds; a hang is a test failure, not an endless
    /// run.
    fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(Duration::from_secs(seconds)) {
            Ok(value) => value,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("hang longer than {seconds} s"),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("panic instead of a result"),
        }
    }

    /// A pass of 8 bands of 2 rows, 20 windows; in the window `bad` — a band panic.
    fn pass(threads: usize, bad: usize) -> Option<Error> {
        let jobs = (0..8)
            .map(|i| {
                let band = Band::new(
                    4,
                    16,
                    i * 2..i * 2 + 2,
                    Bits::Eight,
                    1 << 20,
                    [Name::new(b"Cyan")],
                    false,
                    ifpdf_color::quant::eight,
                );
                Job::new(band, None)
            })
            .collect();
        let pipe = Arc::new(Pipeline::new(jobs, threads, (u64::MAX, 0), u64::MAX));
        let ink = Arc::new(Ink {
            values: vec![65535],
            mask: vec![true],
        });
        std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..threads {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for k in 0..20 {
                let cmd = if k == bad {
                    Cmd::Panic
                } else {
                    let rect = PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: 4,
                        y1: 16,
                    };
                    Cmd::Put {
                        runs: Runs::from_rect(&rect),
                        ink: Arc::clone(&ink),
                    }
                };
                sink.push(cmd, 0);
                sink.flush();
            }
            drop(close);
            pipe.work();
        });
        pipe.finish().1
    }

    /// A band of rows `rows` of a 64 × 600 page, one plane.
    fn strip(rows: std::ops::Range<u32>) -> Band {
        Band::new(
            64,
            600,
            rows,
            Bits::Eight,
            1 << 30,
            [Name::new(b"Cyan")],
            false,
            ifpdf_color::quant::eight,
        )
    }

    /// The plane of the bands in row order.
    fn joined(bands: Vec<Band>) -> Vec<u8> {
        let parts = bands
            .into_iter()
            .map(|band| band.part(false, &[]))
            .collect();
        match crate::band::join(parts, 4)
            .expect("build")
            .0
            .pop()
            .map(|plane| plane.samples)
        {
            Some(crate::Samples::U8(samples)) => samples,
            _ => Vec::new(),
        }
    }

    /// The commands of a 64 × 600 page and their rows: 3 600 row commands (runs, coverages, shading
    /// segments), 40 sets over several rows and one over the whole height.
    fn commands() -> Vec<(Cmd, std::ops::Range<i32>)> {
        let ink = |v: u16| {
            Arc::new(Ink {
                values: vec![v],
                mask: vec![true],
            })
        };
        let rect =
            |y0: i32, y1: i32, x0: i32, x1: i32| Runs::from_rect(&PixelRect { x0, y0, x1, y1 });
        let mut cmds: Vec<(Cmd, std::ops::Range<i32>)> = Vec::new();
        cmds.push((
            Cmd::Put {
                runs: rect(0, 600, 0, 64),
                ink: ink(1000),
            },
            0..600,
        ));
        for y in 0..600i32 {
            let x = (y as usize * 7) % 50;
            cmds.push((
                Cmd::Span {
                    y,
                    x: (x, x + 9),
                    ink: ink(3000 + y as u16),
                    source: None,
                    part: false,
                },
                y..y + 1,
            ));
            cmds.push((
                Cmd::Cover {
                    y,
                    x: x + 3,
                    a: 128,
                    ink: ink(60000),
                },
                y..y + 1,
            ));
            for k in 0..4i32 {
                let x0 = (k * 13 + y) % 60;
                let drawn: Arc<[bool]> = Arc::from([true]);
                let cmd = match k % 2 {
                    0 => Cmd::Solid {
                        y,
                        x: (x0, x0 + 4),
                        cv: Arc::from([(y as u16) * 97]),
                        drawn,
                        smooth: None,
                    },
                    _ => Cmd::Linear {
                        y,
                        x: (x0, x0 + 4),
                        l: (x0, 4),
                        c: Box::new([0, 1 << 30]),
                        drawn,
                        smooth: None,
                    },
                };
                cmds.push((cmd, y..y + 1));
            }
            if y % 15 == 0 {
                let y1 = (y + 1 + (y % 23)).min(600);
                cmds.push((
                    Cmd::Put {
                        runs: rect(y, y1, 5, 40),
                        ink: ink(20000),
                    },
                    y..y1,
                ));
            }
        }
        cmds
    }

    /// The commands [`commands`] on the bands `bands` at 4 threads: the applications of 'command ×
    /// band', the bands touched by the rows of the commands (a count without layout), the plane.
    fn banded(bands: &[std::ops::Range<u32>]) -> (u64, u64, Vec<u8>) {
        let cmds = commands();
        let expected = cmds
            .iter()
            .map(|(_, rows)| {
                let touched = |b: &&std::ops::Range<u32>| {
                    (b.start as i32) < rows.end && rows.start < b.end as i32
                };
                bands.iter().filter(touched).count() as u64
            })
            .sum();
        // Windows of about 500 commands: the layout through many windows.
        let (_, applied, plane) = replayed(bands, 500, None);
        (applied, expected, plane)
    }

    /// The commands [`commands`] on the bands `bands` in windows of `window` commands, 4 threads;
    /// `cheap` — a pipeline with a band for the whole page ([`Pipeline::with_single`]) and the
    /// result [`Pipeline::settle`]. The result: the bands after phase B, the applications, the
    /// plane.
    fn replayed(
        bands: &[std::ops::Range<u32>],
        window: usize,
        cheap: Option<bool>,
    ) -> (usize, u64, Vec<u8>) {
        let cmds = commands();
        let jobs = bands
            .iter()
            .map(|rows| Job::new(strip(rows.clone()), None))
            .collect();
        let pipe = Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX);
        let pipe = Arc::new(match cheap {
            Some(_) => pipe.with_single(Job::new(strip(0..600), None)),
            None => pipe,
        });
        let (jobs, error) = std::thread::scope(|scope| {
            let close = Close(&pipe);
            for _ in 1..4 {
                scope.spawn(|| pipe.work());
            }
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for (cmd, _) in cmds {
                sink.push(cmd, 0);
                if sink.window.cmds.len() >= window {
                    sink.flush();
                }
            }
            sink.flush();
            if let Some(cheap) = cheap {
                pipe.settle(cheap);
            }
            drop(close);
            pipe.work();
            pipe.finish()
        });
        assert!(error.is_none());
        let count = jobs.len();
        let bands = jobs.into_iter().map(|job| job.into_parts().0).collect();
        (count, pipe.applied(), joined(bands))
    }

    /// Span runs keep the hand-over cadence of their spans. Rows of 500 contiguous spans of
    /// distinct values, every second row repeating the one above: the windows hold fewer commands
    /// than spans, as many as the spans' weight before runs gives; a capture served into a layout
    /// of half the rows hands over at the same parts as a fresh push into it.
    #[test]
    fn span_runs_keep_cadence() {
        const ROWS: u32 = 600;
        const SPANS: u32 = 500;
        let layout = |end: u32| {
            let jobs = (0..end)
                .step_by(16)
                .map(|y| {
                    let band = Band::new(
                        4096,
                        ROWS,
                        y..(y + 16).min(end),
                        Bits::Eight,
                        1 << 30,
                        [Name::new(b"Cyan")],
                        false,
                        ifpdf_color::quant::eight,
                    );
                    Job::new(band, None)
                })
                .collect();
            Arc::new(Pipeline::new(jobs, 2, (u64::MAX, 0), u64::MAX))
        };
        let drive = |pipe: Arc<Pipeline>, f: &mut dyn FnMut(Sink) -> Sink| {
            let pipe = &pipe;
            std::thread::scope(|scope| {
                let close = Close(pipe);
                scope.spawn(|| pipe.work());
                let mut sink = f(Sink::new(Arc::clone(pipe), 1, Bits::Eight));
                sink.flush();
                drop(close);
                pipe.work();
                assert!(pipe.finish().1.is_none());
                std::mem::take(&mut sink.handed)
            })
        };
        let spans = |sink: Sink| {
            let mut target = Target::List(sink);
            for y in 0..ROWS {
                for j in 0..SPANS {
                    let x = (j as usize * 8, j as usize * 8 + 8);
                    let value = ((y / 2 * 7 + j * 13) % 65521) as u16;
                    target.span(y as i32, x, &[value], &[true], None).unwrap();
                }
            }
            let Target::List(sink) = target else {
                unreachable!()
            };
            sink
        };
        let n = (ROWS * SPANS) as usize;
        let capture = Arc::new(Mutex::new(Capture::new(u64::MAX)));
        let fresh = drive(layout(ROWS), &mut |mut sink| {
            sink.capture(&capture, 0);
            spans(sink)
        });
        let weight = std::mem::size_of::<Cmd>() + INDEX_BYTES;
        // The windows of 256 KiB to 2 MiB, then whole ones.
        let growing = (WINDOW_BYTES / FIRST_WINDOW_BYTES).trailing_zeros();
        let before = WINDOW_BYTES - FIRST_WINDOW_BYTES;
        let windows = growing as usize + (n * weight - before).div_ceil(WINDOW_BYTES);
        assert_eq!(fresh.iter().map(|w| w.1).sum::<usize>(), n);
        assert!(fresh.iter().map(|w| w.0).sum::<usize>() < n, "{fresh:?}");
        assert!(fresh.len().abs_diff(windows) <= 1, "{fresh:?}, {windows}");
        // The bands start with the first 256 KiB.
        let first = fresh.first().map_or(0, |w| w.1);
        assert_eq!(first, FIRST_WINDOW_BYTES.div_ceil(weight), "{fresh:?}");
        let capture = std::mem::take(&mut *capture.lock().unwrap());
        let half = drive(layout(ROWS / 2), &mut |sink| spans(sink));
        let served = drive(layout(ROWS / 2), &mut |mut sink| {
            capture.replay(&mut [Some(&mut sink), None], false);
            sink
        });
        let parts = |windows: &[(usize, usize)]| windows.iter().map(|w| w.1).collect::<Vec<_>>();
        assert!(half.len() > 1, "{half:?}");
        assert_eq!(parts(&served), parts(&half));
    }

    /// The work of phase B — commands and touched bands, not commands × bands. The page
    /// [`commands`] on 300 bands of 2 rows (the band number — by division) and on 300 bands of 1
    /// and 3 rows (by search): the applications of 'command × band' — as many as the bands touched
    /// by the rows of the commands, and the plane — as for one band.
    ///
    #[test]
    fn band_work_is_linear_in_commands() {
        let mut whole = Job::new(strip(0..600), None);
        let cmds = commands();
        assert!(cmds.len() > 3600);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("one band");
        }
        let plane = joined(vec![whole.band]);
        let even: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        let odd: Vec<_> = (0..150)
            .flat_map(|i| [i * 4..i * 4 + 1, i * 4 + 1..i * 4 + 4])
            .collect();
        for bands in [even, odd] {
            let (applied, expected, banded) = banded(&bands);
            assert_eq!(
                applied,
                expected,
                "commands {}, bands {}: applications {applied}, bands touched {expected}",
                cmds.len(),
                bands.len()
            );
            assert!(banded == plane, "plane of the bands ≠ one band");
        }
    }

    /// A cheap page: a short list (no more than [`HOLD_WINDOWS`] windows) of a cheap page — by one
    /// band for the whole page, each command that touches the page — once; a non-cheap page or a
    /// long list — by bands. The plane — as for one band.
    ///
    #[test]
    fn cheap_page_is_one_band() {
        let cmds = commands();
        let mut whole = Job::new(strip(0..600), None);
        for (cmd, _) in &cmds {
            whole.apply(cmd).expect("one band");
        }
        let plane = joined(vec![whole.band]);
        let on_page = cmds
            .iter()
            .filter(|(_, rows)| rows.start < 600 && rows.end > 0)
            .count() as u64;
        let bands: Vec<_> = (0..300).map(|i| i * 2..i * 2 + 2).collect();
        for (window, cheap, one) in [
            (usize::MAX, true, true),
            (usize::MAX, false, false),
            (cmds.len() / HOLD_WINDOWS + 1, true, true),
            (cmds.len() / (HOLD_WINDOWS + 1), true, false),
        ] {
            let (count, applied, banded) = replayed(&bands, window, Some(cheap));
            let case = format!("windows of {window} commands, cheap {cheap}");
            match one {
                true => {
                    assert_eq!(count, 1, "{case}: bands {count}");
                    assert_eq!(applied, on_page, "{case}: applications {applied}");
                }
                false => assert_eq!(count, bands.len(), "{case}: bands {count}"),
            }
            assert!(banded == plane, "{case}: plane ≠ one band");
        }
    }

    /// A band panic in a fill thread or in the thread of A (with a full window budget it fills
    /// itself) — a pass error, not a hang, at 1 and 4 threads.
    #[test]
    fn band_panic_is_error_not_hang() {
        for threads in [1, 4] {
            for bad in [0, 7, 19] {
                let error = within(120, move || pass(threads, bad).map(|e| format!("{e:?}")));
                assert!(
                    error.as_deref().is_some_and(|e| e.contains("panic")),
                    "threads {threads}, window {bad}: {error:?}"
                );
            }
            assert!(within(120, move || pass(threads, usize::MAX).is_none()));
        }
    }

    /// A thread takes a share of the queue only of quick tasks.
    #[test]
    fn a_share_is_of_quick_tasks() {
        let us = Duration::from_micros;
        assert_eq!(share(60, 17, None), 1);
        assert_eq!(share(60, 17, Some(us(80_000))), 1);
        assert_eq!(share(60, 17, Some(us(201))), 1);
        assert_eq!(share(60, 17, Some(us(100))), 2);
        assert_eq!(share(60, 17, Some(us(1))), 4);
        assert_eq!(share(60, 17, Some(us(0))), 4);
        assert_eq!(share(3, 17, Some(us(1))), 1);
        assert_eq!(share(0, 0, None), 1);
    }

    /// Bands taken and given back are painted as if they had not been taken.
    #[test]
    fn a_task_given_back_is_painted() {
        let paint = |give_back: bool| {
            within(120, move || {
                let jobs = (0..8)
                    .map(|i| Job::new(strip(i * 75..i * 75 + 75), None))
                    .collect();
                let pipe = Arc::new(Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX));
                let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
                for (cmd, _) in commands() {
                    sink.push(cmd, 0);
                }
                sink.flush();
                if give_back {
                    let mut state = pipe.lock();
                    let queued = state.queue.len();
                    let tasks: Vec<Task> =
                        std::iter::from_fn(|| take(&mut state)).take(5).collect();
                    assert_eq!((tasks.len(), state.busy), (5, 5));
                    for task in tasks {
                        pipe.give_back(&mut state, task);
                    }
                    assert_eq!((state.queue.len(), state.busy), (queued, 0));
                }
                pipe.close();
                pipe.work();
                let (jobs, error) = pipe.finish();
                assert!(error.is_none());
                assert_eq!(jobs.len(), 8);
                pipe.applied()
            })
        };
        let applied = paint(false);
        assert!(applied > 0);
        assert_eq!(paint(true), applied);
    }

    /// The bands poll the flag per command, so windows already handed over are not replayed after
    /// a cancel. The page [`commands`] goes in 4 windows (under the window budget, so A fills
    /// none itself) to a 4-thread pipeline; the flag is set after A's last hand-over, so no poll
    /// of A sees it; only then do the band threads start. No command is applied, and the pass
    /// returns.
    #[test]
    fn handed_windows_are_not_replayed_after_cancel() {
        let applied = within(120, || {
            let cancel = ifpdf_host::Cancel::new();
            let jobs = (0..8)
                .map(|i| Job::new(strip(i * 75..i * 75 + 75), None))
                .collect();
            let pipe = Arc::new(
                Pipeline::new(jobs, 4, (u64::MAX, 0), u64::MAX).with_cancel(cancel.clone()),
            );
            let cmds = commands();
            let window = cmds.len().div_ceil(4);
            let mut sink = Sink::new(Arc::clone(&pipe), 1, Bits::Eight);
            for (cmd, _) in cmds {
                sink.push(cmd, 0);
                if sink.window.cmds.len() >= window {
                    sink.flush();
                }
            }
            sink.flush();
            cancel.cancel();
            std::thread::scope(|scope| {
                let close = Close(&pipe);
                for _ in 1..4 {
                    scope.spawn(|| pipe.work());
                }
                drop(close);
                pipe.work();
            });
            let _ = pipe.finish();
            pipe.applied()
        });
        assert_eq!(applied, 0);
    }
}
