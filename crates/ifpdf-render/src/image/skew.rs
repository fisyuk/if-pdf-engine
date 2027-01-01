//! A turned (`Skew`) image under the compositor's fill list: its rows go to the bands in blocks of
//! consecutive image rows, one command a block, whose paints are those of the rows one after
//! another.
//!
//! One body makes a block ([`Block`]), whoever makes it: the calling thread, or, where the draw's
//! rows are in memory and its colours have a fork, a worker of [`crate::ahead::colors`]
//! ([`Blocks`]). The calling thread takes a worker's block at its first row, charges its work and
//! records it; what a worker gives up it makes itself. Phase B sees no difference between a block
//! and as many commands of one row: the paints and their order are the same.

use std::sync::{Arc, Mutex, PoisonError};

use ifpdf_color::ImageFork;
use ifpdf_image::Decode;
use ifpdf_raster::image::Placement;
use ifpdf_raster::{Area, PixelRect};

use super::{
    Colors, Edges, ImageDraw, ImageRow, InkSource, Kept, NO_ENTRY, Outcome, RowMarks, Sampler,
    SkewPaint, Steps, charge, edge_clip, span,
};
use crate::Error;
use crate::ahead::colors::{Ahead, Make, Measure};
use crate::ahead::{Params, Rec};
use crate::device::Device;
use crate::device::compose::{EntryBuilder, EntryForm, RowFrame, RowInks};

/// The paints a block is meant to hold, by which its rows are counted.
const PAINTS: u64 = 4096;
/// The most paints of a block, and of a block of one row: powers of two, as the first room of the
/// buffers, so that doubling ends at them.
const BOUND: usize = 16 << 10;
const BOUND_ROW: usize = 32 << 10;
/// The places of a worker's colour map, at most.
const PLACES: usize = 1024;

#[cfg(test)]
thread_local! {
    /// The commands of more than one image row recorded on this thread.
    pub(crate) static BLOCKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The size of a draw's blocks.
#[derive(Clone, Copy, Debug)]
struct Size {
    /// The image rows of a block, at most.
    rows: u32,
    /// The paints of a block, at most; the calling thread's row alone may pass it.
    paints: usize,
    /// The pixels of the held area over the rows that meet it: no less than the paints expected of
    /// a row.
    row: usize,
}

impl Size {
    fn of(held: &PixelRect, (j0, j1): (u32, u32), params: Params) -> Size {
        let side = |a: i32, b: i32| u64::try_from(i64::from(b) - i64::from(a)).unwrap_or(0);
        let pixels = side(held.x0, held.x1).saturating_mul(side(held.y0, held.y1));
        let row = pixels.div_ceil(u64::from(j1.saturating_sub(j0)).max(1));
        let rows = (PAINTS / row.saturating_add(1)).clamp(1, u64::from(params.rows.max(1)));
        let bound = if rows == 1 { BOUND_ROW } else { BOUND };
        #[cfg(test)]
        let bound = params.bound.unwrap_or(bound);
        Size {
            rows: rows as u32,
            paints: bound,
            row: usize::try_from(row).unwrap_or(usize::MAX).clamp(1, bound),
        }
    }

    /// The first room of a block's buffers, in paints.
    fn room(&self) -> usize {
        self.room_of(self.row.saturating_mul(self.rows as usize))
    }

    fn room_of(&self, paints: usize) -> usize {
        (paints.checked_next_power_of_two()).map_or(self.paints, |room| room.min(self.paints))
    }
}

/// What the blocks of a draw are made by, the same on every thread.
#[derive(Clone)]
struct Plan {
    draw: Arc<ImageDraw>,
    /// [`RowFrame::top`].
    top: PixelRect,
    form: EntryForm,
    /// The planes of an entry.
    planes: usize,
    size: Size,
}

/// The recorder's state over the paints of a block that mark, in no reliance on their order.
#[derive(Clone, Copy, Default)]
struct Marks {
    /// Their device rows, [start, end).
    rows: Option<(i32, i32)>,
    /// A piece lies inside the object's window.
    any: bool,
    /// The frame of the pieces inside the top level's frame (the 16-bit `bbox`, the base level's
    /// first event).
    inside: Option<PixelRect>,
}

impl Marks {
    fn add(&mut self, plan: &Plan, p: &SkewPaint) {
        let (draw, top) = (&*plan.draw, plan.top);
        self.rows = Some(match self.rows {
            None => (p.y, p.y + 1),
            Some((r0, r1)) => (r0.min(p.y), r1.max(p.y + 1)),
        });
        let Some((lo, hi)) = draw.window.of(p.y) else {
            return;
        };
        if p.y >= top.y0 && p.y < top.y1 {
            let (a, b) = (p.x0.max(lo).max(top.x0), p.x1.min(hi).min(top.x1));
            if a < b
                && let Some((first, _)) = edge_clip(&draw.area, p.y, a, b, false)
                && let Some((_, last)) = edge_clip(&draw.area, p.y, a, b, true)
            {
                self.inside = Some(match self.inside {
                    None => PixelRect {
                        x0: first,
                        y0: p.y,
                        x1: last,
                        y1: p.y + 1,
                    },
                    Some(r) => PixelRect {
                        x0: r.x0.min(first),
                        y0: r.y0.min(p.y),
                        x1: r.x1.max(last),
                        y1: r.y1.max(p.y + 1),
                    },
                });
                self.any = true;
                return;
            }
        }
        let (a, b) = (p.x0.max(lo), p.x1.min(hi));
        if !self.any && a < b && edge_clip(&draw.area, p.y, a, b, false).is_some() {
            self.any = true;
        }
    }
}

/// A block of image rows in the making. A row comes in steps: [`Block::walk`], [`Block::colour`],
/// [`Block::entries`], [`Block::add`]; until the last one it is the row in hand, and the block is
/// that of the rows before it. The buffers stay from block to block.
struct Block {
    /// The paints of the block's rows that have an entry, `whole` of them, then those of the row
    /// in hand: `k` is the block's entry, or in the row in hand its sample, then its colour.
    paints: Vec<SkewPaint>,
    whole: usize,
    /// The image rows of the block and the sum of their work.
    rows: u32,
    work: u64,
    marks: Marks,
    /// The drawn planes of every entry of the block; empty before the first.
    drawn: Vec<bool>,
    inks: EntryBuilder,
    /// The colours of the row in hand: `planes` values and drawn flags each, and the block's entry
    /// of each.
    values: Vec<u16>,
    mask: Vec<bool>,
    kept: Vec<u32>,
    /// The buffers of [`EntryForm::entry`].
    scratch: (Vec<bool>, Vec<u8>, Vec<u16>),
}

impl Block {
    fn new(plan: &Plan) -> Block {
        let size = &plan.size;
        let row = size.room_of(size.row);
        Block {
            paints: Vec::with_capacity(size.room()),
            whole: 0,
            rows: 0,
            work: 0,
            marks: Marks::default(),
            drawn: Vec::new(),
            inks: plan.form.builder(size.room()),
            values: Vec::with_capacity(row.saturating_mul(plan.planes)),
            mask: Vec::with_capacity(row.saturating_mul(plan.planes)),
            kept: Vec::with_capacity(row),
            scratch: (Vec::new(), Vec::new(), Vec::new()),
        }
    }

    /// The most bytes a block's buffers reach within the bound: its paints, the colours of a row
    /// of as many, and its inks.
    fn bytes(plan: &Plan) -> u64 {
        let paints = plan.size.paints as u64;
        let row = 4 + 3 * plan.planes as u64;
        (paints.saturating_mul(size_of::<SkewPaint>() as u64 + row))
            .saturating_add(plan.form.row_bytes(paints))
    }

    /// The paints of row `j` as those of the row in hand, `rec`'s where it is given, and the
    /// row's work; `None` where the block would hold more than `most`.
    fn walk(
        &mut self,
        plan: &Plan,
        rec: Option<&Rec>,
        (j, left): (u32, u64),
        most: usize,
    ) -> Option<Result<u64, ifpdf_raster::Error>> {
        let draw = &*plan.draw;
        let paints = &mut self.paints;
        paints.truncate(self.whole);
        let mut past = false;
        let done = crate::ahead::spans(&draw.placement, rec, j, &draw.vis, left, |y, x0, x1, k| {
            match paints.len() < most {
                true => paints.push(SkewPaint { y, x0, x1, k }),
                false => past = true,
            }
        });
        (!past).then_some(done)
    }

    /// The colour of each paint of the row in hand in place of its sample, asked in the order of
    /// the paints, as the per-span path asks (a repeat of the sample before is the sampler's memo,
    /// no evaluation); [`NO_ENTRY`] without one. The error of a colour comes with the paints
    /// before it.
    fn colour<S: InkSource>(
        &mut self,
        source: &mut S,
        (colors, sampler): (&mut Colors, &mut Sampler<'_>),
        (row, j): (&[u8], u32),
    ) -> Result<(), (usize, S::Error)> {
        let planes = colors.planes;
        self.values.clear();
        self.mask.clear();
        let mut count = 0u32;
        // The colour of the memo's outcome in this row.
        let mut memo: Option<u32> = None;
        let paints = self.paints.get_mut(self.whole..).unwrap_or_default();
        for (at, p) in paints.iter_mut().enumerate() {
            match sampler.outcome(source, colors, row, p.k, j) {
                Ok((Outcome::Slot(slot), hit)) => {
                    let colour = match memo {
                        Some(colour) if hit => colour,
                        _ => {
                            let (v, m) = colors.slot(slot);
                            // A sample of fewer than 8 bits has no memo: a colour equal to the one
                            // before is shared.
                            let last = count.checked_sub(1).filter(|&last| {
                                let from = last as usize * planes;
                                self.values.get(from..) == Some(v)
                                    && self.mask.get(from..) == Some(m)
                            });
                            last.unwrap_or_else(|| {
                                self.values.extend_from_slice(v);
                                self.mask.extend_from_slice(m);
                                count += 1;
                                count - 1
                            })
                        }
                    };
                    memo = Some(colour);
                    p.k = colour;
                }
                Ok((_, hit)) => {
                    if !hit {
                        memo = None;
                    }
                    p.k = NO_ENTRY;
                }
                Err(error) => return Err((at, error)),
            }
        }
        Ok(())
    }

    /// The colours of the row in hand among the block's entries. `false`: they do not fit it, by
    /// their drawn planes or their template, and the block is as it was. No image reaches that: one
    /// image converts with overprint mode 0, so its colours draw one set of planes.
    ///
    fn entries(&mut self, plan: &Plan) -> bool {
        let planes = plan.planes.max(1);
        let set = match self.drawn.is_empty() {
            true => self.mask.get(..planes).unwrap_or_default(),
            false => &self.drawn,
        };
        if self.mask.chunks_exact(planes).any(|of| of != set) {
            return false;
        }
        let before = self.inks.entries();
        self.kept.clear();
        let (set, ink, ink16) = &mut self.scratch;
        let colours = self.values.chunks_exact(planes);
        for (values, drawn) in colours.zip(self.mask.chunks_exact(planes)) {
            let scratch = (&mut *set, &mut *ink, &mut *ink16);
            match plan.form.entry(values, drawn, scratch, &mut self.inks) {
                Some(entry) => self.kept.push(entry.unwrap_or(NO_ENTRY)),
                None => {
                    self.inks.cut(before);
                    return false;
                }
            }
        }
        if self.drawn.is_empty() {
            let set = self.mask.get(..planes).unwrap_or_default();
            self.drawn.extend_from_slice(set);
        }
        true
    }

    /// The row in hand, of the work `done`, into the block: its paints that have an entry, with
    /// the block's numbers, and their marks.
    fn add(&mut self, plan: &Plan, done: u64) {
        let mut end = self.whole;
        for at in self.whole..self.paints.len() {
            let Some(&p) = self.paints.get(at) else {
                break;
            };
            let k = self.kept.get(p.k as usize).copied().unwrap_or(NO_ENTRY);
            if k == NO_ENTRY {
                continue;
            }
            let p = SkewPaint { k, ..p };
            if let Some(slot) = self.paints.get_mut(end) {
                *slot = p;
                end += 1;
            }
            self.marks.add(plan, &p);
        }
        self.paints.truncate(end);
        self.whole = end;
        self.rows += 1;
        self.work = self.work.saturating_add(done);
    }

    /// The paints of the block's rows.
    fn whole(&self) -> &[SkewPaint] {
        self.paints.get(..self.whole).unwrap_or_default()
    }

    /// The next block, which the row in hand opens.
    fn next(&mut self) {
        self.paints.drain(..self.whole.min(self.paints.len()));
        self.whole = 0;
        self.rows = 0;
        self.work = 0;
        self.marks = Marks::default();
        self.drawn.clear();
        self.inks.abandon();
    }
}

/// The state of a `Skew` draw under the compositor's fill list on the calling thread: what its
/// blocks are made by, the open one, and those of the workers.
pub(super) struct SkewComposed {
    plan: Plan,
    /// [`RowFrame::image_op`].
    image_op: bool,
    /// A command of the draw is in the list (the clip runs are counted with the first one).
    sent: bool,
    block: Block,
    ahead: Option<InBlocks>,
    /// The blocks taken from the workers and used.
    used: u64,
}

/// The blocks of a draw that go ahead: the image rows `from..to`, `rows` a block.
struct InBlocks {
    ahead: Ahead<Blocks>,
    from: u32,
    to: u32,
    rows: u32,
    /// The rows before this one are recorded.
    until: u32,
}

/// A block of rows a worker made, with what the calling thread unites when it takes it.
struct Made {
    paints: Box<[SkewPaint]>,
    inks: RowInks,
    marks: Marks,
    drawn: Box<[bool]>,
    work: u64,
    /// [`ImageFork::take_marks`].
    notes: u16,
    /// [`Sampler::differs`].
    differs: bool,
}

/// A worker's answer for a block ([`Make::Row`]).
enum Answer {
    Made(Box<Made>),
    /// This block alone is the calling thread's: the walk of a row is an error, its paints pass
    /// the bound, or a row does not fit.
    Alone,
}

/// What the workers of a draw make its blocks from; a worker keeps a fork of the converter, a
/// colour map and the buffers of a block.
struct Blocks {
    kept: Arc<Kept>,
    decode: Decode,
    key: Option<ifpdf_image::ColorKey>,
    steps: Steps,
    plan: Plan,
    /// The image rows, `plan.size.rows` a block.
    from: u32,
    to: u32,
    /// The work left at the draw's first block.
    left: u64,
    /// The settings of the draw's map, and a worker's places.
    colors: Colors,
    slots: usize,
    /// The fork each worker clones.
    fork: Mutex<ImageFork>,
}

impl SkewComposed {
    /// The state of a draw over the held area `held`, which the rows `rows` meet; `None` without
    /// an object started.
    pub(super) fn new(
        dev: &Device<'_>,
        placement: &Placement,
        (held, rows): (PixelRect, (u32, u32)),
        area: &Arc<Area>,
        frame: RowFrame,
        planes: usize,
    ) -> Option<SkewComposed> {
        // The same over the draw.
        let form = dev.compose_entry_form()?;
        let plan = Plan {
            draw: Arc::new(ImageDraw {
                placement: placement.clone(),
                vis: held,
                area: Arc::clone(area),
                window: frame.window,
                edges: Edges::none(),
            }),
            top: frame.top,
            form,
            planes,
            size: Size::of(&held, rows, dev.ahead.block()),
        };
        Some(SkewComposed {
            block: Block::new(&plan),
            plan,
            image_op: frame.image_op,
            sent: false,
            ahead: None,
            used: 0,
        })
    }

    /// The blocks of the rows `from..to` ahead, where the draw's colours may go so: its colours
    /// so far are plain, its converter gives a fork for the last of them, and there is room.
    /// Whether they go.
    pub(super) fn start(
        &mut self,
        dev: &mut Device<'_>,
        (colors, sampler): (&Colors, &Sampler<'_>),
        kept: Arc<Kept>,
        (from, to): (u32, u32),
    ) -> bool {
        if colors.plain != Some(true) || colors.palette.is_some() {
            return false;
        }
        let plan = &self.plan;
        let (rows, to) = (plan.size.rows, to.min(kept.count()));
        let slots = colors.state.len().clamp(1, PLACES);
        let paints = plan.size.paints as u64;
        let measure = Measure {
            samples: None,
            row: (paints.saturating_mul(size_of::<SkewPaint>() as u64))
                .saturating_add(plan.form.row_bytes(paints)),
            worker: colors
                .fresh(slots)
                .bytes()
                .saturating_add(Block::bytes(plan)),
        };
        let blocks = 0..to.saturating_sub(from).div_ceil(rows);
        let ahead = crate::ahead::colors::start(dev, measure, blocks, |dev| {
            let converter = dev.converter.as_mut()?;
            let fork = converter.with_default_mark(colors.default_in_mask, |converter| {
                converter.image_fork(
                    &colors.space,
                    &colors.scratch,
                    colors.intent,
                    colors.flag,
                    0,
                    colors.padded,
                    colors.exact,
                    true,
                )
            })?;
            Some(Blocks {
                kept,
                decode: sampler.decode.clone(),
                key: sampler.key.cloned(),
                steps: sampler.steps,
                plan: plan.clone(),
                from,
                to,
                left: dev.limits.work.saturating_sub(dev.spent.work),
                colors: colors.fresh(1),
                slots,
                fork: Mutex::new(fork),
            })
        });
        self.ahead = ahead.map(|ahead| InBlocks {
            ahead,
            from,
            to,
            rows,
            until: from,
        });
        self.ahead.is_some()
    }

    /// Whether row `j` is of a worker's block: at the block's first row it is taken, its marks and
    /// note united with the draw's, its work charged, its command recorded. A block of more work
    /// than `left` is dropped, so that the refusal falls at its row.
    pub(super) fn taken(
        &mut self,
        dev: &mut Device<'_>,
        sampler: &mut Sampler<'_>,
        (j, left): (u32, u64),
    ) -> Result<bool, Error> {
        let Some(blocks) = self.ahead.as_mut() else {
            return Ok(false);
        };
        if j < blocks.until {
            return Ok(true);
        }
        if j >= blocks.to || !(j - blocks.from).is_multiple_of(blocks.rows) {
            return Ok(false);
        }
        let until = j.saturating_add(blocks.rows).min(blocks.to);
        let block = blocks.ahead.take((j - blocks.from) / blocks.rows);
        let Some(Answer::Made(made)) = block else {
            return Ok(false);
        };
        if made.work > left {
            return Ok(false);
        }
        self.close(dev);
        let marks = made.marks;
        if marks.any && !self.block.inks.adopt(made.inks) {
            return Ok(false);
        }
        if let Some(blocks) = self.ahead.as_mut() {
            blocks.until = until;
        }
        self.used += 1;
        if let Some(converter) = dev.converter.as_mut() {
            converter.add_image_marks(made.notes);
        }
        sampler.differs |= made.differs;
        charge(dev, made.work)?;
        if marks.any {
            let (inks, bytes, blocks) = self.block.inks.take();
            #[cfg(test)]
            BLOCKS.set(BLOCKS.get() + u64::from(until - j > 1));
            let entries = (inks, bytes, blocks);
            self.send(dev, made.paints, entries, marks, &made.drawn);
        }
        Ok(true)
    }

    /// Image row `j` on the calling thread, into the open block: its walk, from `rec` where it is
    /// given, the colours of its paints, its work charged. The paints before an error go by span,
    /// after the open block, as the per-span path makes them.
    pub(super) fn row(
        &mut self,
        dev: &mut Device<'_>,
        (colors, sampler): (&mut Colors, &mut Sampler<'_>),
        (row, j): (&[u8], u32),
        left: u64,
        rec: Option<&Rec>,
    ) -> Result<(), Error> {
        let walked = self.block.walk(&self.plan, rec, (j, left), usize::MAX);
        let done = match walked.unwrap_or(Ok(0)) {
            Ok(done) => done,
            Err(error) => {
                self.close(dev);
                let area = &*self.plan.draw.area;
                for p in &self.block.paints {
                    if let (Outcome::Slot(k), _) = sampler.outcome(dev, colors, row, p.k, j)? {
                        let (values, mask) = colors.slot(k);
                        span(dev, area, p.y, p.x0, p.x1, values, mask, None, None)?;
                    }
                }
                return Err(dev.raster_error(error));
            }
        };
        let size = self.plan.size;
        if self.block.rows > 0 && self.block.paints.len() > size.paints {
            self.close(dev);
        }
        // The converter holds the space's record over the row, as over [`super::Palette::build`]'s.
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        let coloured = self.block.colour(dev, (colors, sampler), (row, j));
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        if let Err((at, error)) = coloured {
            self.close(dev);
            self.paint(dev, at)?;
            return Err(error);
        }
        // What a worker calls an event: the later blocks are this thread's.
        if colors.plain == Some(false)
            && let Some(blocks) = self.ahead.as_mut()
        {
            blocks.ahead.give_up();
        }
        if !self.block.entries(&self.plan) {
            self.close(dev);
            self.paint(dev, usize::MAX)?;
            return charge(dev, done);
        }
        charge(dev, done)?;
        self.block.add(&self.plan, done);
        if self.block.rows >= size.rows || self.block.whole >= size.paints {
            self.close(dev);
        }
        Ok(())
    }

    /// The end of the draw's rows, whatever ended them: the open block recorded, the workers'
    /// blocks dropped, those used counted.
    pub(super) fn end(&mut self, dev: &mut Device<'_>) {
        self.close(dev);
        self.ahead = None;
        let counts = &mut dev.ahead.counts;
        counts.blocks = counts.blocks.saturating_add(std::mem::take(&mut self.used));
    }

    /// The open block as one command, where it marks; the row in hand opens the next one.
    fn close(&mut self, dev: &mut Device<'_>) {
        let marks = self.block.marks;
        if marks.any {
            #[cfg(test)]
            BLOCKS.set(BLOCKS.get() + u64::from(self.block.rows > 1));
            let heap = self.block.inks.heap();
            let (inks, fresh, blocks) = self.block.inks.share();
            let paints = self.block.whole().into();
            let drawn = std::mem::take(&mut self.block.drawn);
            self.send(dev, paints, (inks, heap + fresh, blocks), marks, &drawn);
            self.block.drawn = drawn;
        }
        self.block.next();
    }

    /// The command of the paints `paints`, which mark by `marks`, with their entries, the bytes of
    /// these and the allocator's blocks of the templates they made.
    fn send(
        &mut self,
        dev: &mut Device<'_>,
        paints: Box<[SkewPaint]>,
        (inks, kept, fresh): (crate::device::compose::EntryInks, usize, u64),
        marks: Marks,
        drawn: &[bool],
    ) {
        let draw = &self.plan.draw;
        // The draw's own data (the clip runs) counted with its first command, its clip area's
        // blocks apart.
        let (first, own) = match (self.sent, &*draw.area) {
            (true, _) => (0, 0),
            (false, area) => {
                let runs = match area {
                    Area::Rect(_) => 0,
                    Area::Runs(runs) | Area::Cut { runs, .. } => runs.memory() as usize,
                };
                let own = crate::kept::arc_block::<ImageDraw>() + draw.edges.block();
                (runs, own)
            }
        };
        let bytes = (size_of::<ImageRow>() + std::mem::size_of_val(&*paints))
            .saturating_add(kept)
            .saturating_add(first);
        let row = ImageRow {
            draw: Arc::clone(draw),
            rows: marks.rows.unwrap_or_default(),
            cols: (0, 0),
            marks: RowMarks::Paints(paints),
            inks,
        };
        let shared = self.image_op.then_some(drawn);
        dev.compose_image_row(row, marks.inside, shared, bytes, fresh + own, !self.sent);
        self.sent = true;
    }

    /// The first `count` paints of the row in hand, which no block's rows precede, from their
    /// colours through [`span`], as [`super::Palette::paint`] makes them; the first error stops.
    fn paint(&self, dev: &mut Device<'_>, count: usize) -> Result<(), Error> {
        let (block, planes) = (&self.block, self.plan.planes);
        for p in block.paints.iter().take(count).filter(|p| p.k != NO_ENTRY) {
            let at = (p.k as usize).saturating_mul(planes);
            let of = at..at.saturating_add(planes);
            if let (Some(values), Some(mask)) = (block.values.get(of.clone()), block.mask.get(of)) {
                let area = &*self.plan.draw.area;
                span(dev, area, p.y, p.x0, p.x1, values, mask, None, None)?;
            }
        }
        Ok(())
    }
}

impl Make for Blocks {
    type Worker = (ImageFork, Colors, Block);
    type Row = Answer;

    fn worker(&self) -> (ImageFork, Colors, Block) {
        let fork = (self.fork.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (fork, self.colors.fresh(self.slots), Block::new(&self.plan))
    }

    /// Block `k`.
    fn row(&self, (fork, colors, block): &mut Self::Worker, k: u32) -> Option<Answer> {
        // A block given up left its rows and marks.
        block.paints.clear();
        block.next();
        fork.take_marks();
        let plan = &self.plan;
        let from = self.from.saturating_add(k.saturating_mul(plan.size.rows));
        let to = from.saturating_add(plan.size.rows).min(self.to);
        // The block alone, as a row of [`super::RowColors`].
        let mut sampler = Sampler {
            decode: &self.decode,
            key: self.key.as_ref(),
            steps: self.steps,
            numbers: vec![0f32; self.colors.comps],
            memo: None,
            differs: false,
            log: None,
        };
        for j in from..to {
            let row = self.kept.row(j)?;
            let walked = block.walk(plan, None, (j, self.left), plan.size.paints);
            let Some(Ok(done)) = walked else {
                return Some(Answer::Alone);
            };
            let with = (&mut *colors, &mut sampler);
            block.colour(fork, with, (row, j)).ok()?;
            if !block.entries(plan) {
                return Some(Answer::Alone);
            }
            block.add(plan, done);
        }
        Some(Answer::Made(Box::new(Made {
            paints: block.whole().into(),
            inks: block.inks.apart(),
            marks: block.marks,
            drawn: block.drawn.as_slice().into(),
            work: block.work,
            notes: fork.take_marks(),
            differs: sampler.differs,
        })))
    }
}
