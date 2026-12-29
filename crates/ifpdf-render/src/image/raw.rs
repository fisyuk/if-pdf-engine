//! An upright draw of one component and at most 8 bits a sample goes by its raw values. The colour
//! of a sample depends on its raw value alone, so a draw evaluates each value once, at its first
//! sample ([`Sampler::outcome`]), and a row is the bytes of its painted samples beside a table that
//! the rows of the draw share (D1 to D4). The bytes stand in paint order, a byte a place of
//! [`Edges`]: bit depth, mirroring and reduction are gone by then.

use std::sync::Arc;

use ifpdf_image::Decode;
use ifpdf_raster::image::{Orientation, Placement};
use ifpdf_raster::{Area, PixelRect};

use super::{
    Colors, Composed, Edges, NO_ENTRY, Outcome, Palette, RowAt, RowMarks, Sampler, charge, span,
};
use crate::Error;
use crate::device::Device;
use crate::device::compose::{EntryBuilder, EntryInks};

/// The place of a raw value not met yet in a table of the values.
const UNMET: u32 = u32::MAX - 1;

/// How the painted samples of a row are read: one byte a sample, in paint order.
pub(super) enum Gather {
    /// 8-bit samples one after the other, from this one.
    Bytes(usize),
    /// Samples of 1, 2 or 4 bits one after the other, from this one: a load a byte.
    Packed(usize, u8),
    /// A load a sample: mirrored, or with samples skipped.
    Each(u8),
}

/// One `T` for each raw value.
struct ByRaw<T>([T; 256]);

impl<T: Copy> ByRaw<T> {
    /// The one of `v` (a byte is inside the array: no branch is left).
    fn get(&self, v: u8) -> Option<T> {
        self.0.get(usize::from(v)).copied()
    }

    fn set(&mut self, v: u8, to: T) {
        if let Some(slot) = self.0.get_mut(usize::from(v)) {
            *slot = to;
        }
    }
}

/// The samples of each byte at `bits` (1, 2, 4) bits a sample, the first ones of the eight.
// Evaluated by the compiler alone: a panic is a build error.
#[allow(clippy::indexing_slicing)]
const fn unpacked(bits: usize) -> ByRaw<[u8; 8]> {
    let mut table = [[0; 8]; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut i = 0;
        while i < 8 / bits {
            table[byte][i] = (byte >> (8 - bits * (i + 1))) as u8 & ((1 << bits) - 1) as u8;
            i += 1;
        }
        byte += 1;
    }
    ByRaw(table)
}

static UNPACKED: [ByRaw<[u8; 8]>; 3] = [unpacked(1), unpacked(2), unpacked(4)];

impl Gather {
    /// The reading of rows of `bits` bits a sample for the paint order `order`.
    pub(super) fn new(bits: u8, order: &[u32]) -> Gather {
        let first = order.first().map_or(0, |&i| i as usize);
        let follow = (order.iter().zip(first..)).all(|(&i, at)| i as usize == at);
        match bits {
            8 if follow => Gather::Bytes(first),
            1 | 2 | 4 if follow => Gather::Packed(first, bits),
            _ => Gather::Each(bits),
        }
    }

    /// The samples `order` of `row`; one past the row's data is 0, as [`Decode::sample`] has it.
    pub(super) fn row(&self, row: &[u8], order: &[u32]) -> Vec<u8> {
        let n = order.len();
        let mut out = Vec::with_capacity(n);
        match *self {
            Gather::Bytes(first) => {
                let have = row.get(first..).unwrap_or_default();
                out.extend_from_slice(have.get(..n).unwrap_or(have));
            }
            Gather::Packed(first, bits) => {
                let each = 8 / usize::from(bits);
                let table = match bits {
                    1 => &UNPACKED[0],
                    2 => &UNPACKED[1],
                    _ => &UNPACKED[2],
                };
                let (from, skip) = (first / each, first % each);
                let mut bytes = row.get(from..).unwrap_or_default().iter();
                if let Some(&byte) = bytes.next() {
                    let samples = table.get(byte).unwrap_or_default();
                    let head = samples.get(skip..each).unwrap_or_default();
                    out.extend_from_slice(head.get(..n).unwrap_or(head));
                }
                let whole = (n - out.len()) / each;
                for &byte in bytes.by_ref().take(whole) {
                    let samples = table.get(byte).unwrap_or_default();
                    out.extend_from_slice(samples.get(..each).unwrap_or_default());
                }
                if let Some(&byte) = bytes.next() {
                    let samples = table.get(byte).unwrap_or_default();
                    out.extend_from_slice(samples.get(..(n - out.len()).min(each)).unwrap_or(&[]));
                }
            }
            Gather::Each(bits) => {
                out.extend(order.iter().map(|&i| super::sample(row, i, bits) as u8));
            }
        }
        out.resize(n, 0);
        out
    }
}

/// A table the rows of a draw share (D2): the entry of each raw value over the entries `T`.
pub(crate) struct Table<T> {
    of: Box<[u32]>,
    pub(crate) entries: T,
}

impl<T> Table<T> {
    #[cfg(test)]
    pub(crate) fn of<const N: usize>(of: [u32; N], entries: T) -> Table<T> {
        let of = Box::new(of);
        Table { of, entries }
    }

    /// The entry of the raw value `v`; `None` — no paint, or its object marks nothing.
    pub(crate) fn entry(&self, v: u8) -> Option<u32> {
        painted(self.of.get(usize::from(v)).copied())
    }

    /// The allocator's blocks of the table in its `Arc`, but for those of its entries.
    fn blocks(&self) -> u64 {
        crate::kept::arc_block::<Table<T>>() + crate::kept::block_of::<u32>(self.of.len())
    }
}

/// The entry in a table of raw values, where there is one.
fn painted(entry: Option<u32>) -> Option<u32> {
    entry.filter(|&k| k < UNMET)
}

/// The credit that pays a draw's shared tables (D2): 3 bytes a painted sample (its byte in a row
/// takes 1 of the 4 of an index), so they take no more than that however the values come.
#[derive(Default)]
struct Credit(usize);

/// What a row that marks takes its entries from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Take {
    /// The last shared table.
    Last,
    /// A new shared table.
    New,
    /// Entries of its own, by index.
    Own,
}

impl Credit {
    /// A row of `samples` painted samples.
    fn earn(&mut self, samples: usize) {
        self.0 = self.0.saturating_add(samples.saturating_mul(3));
    }

    /// The table of a row, `lacks`: the last one lacks a value of it; a new one takes `bytes`. And
    /// the bytes the row is charged for it: those of a table once, with the row that made it.
    fn take(&mut self, lacks: bool, bytes: usize) -> (Take, usize) {
        if !lacks {
            return (Take::Last, 0);
        }
        match self.0.checked_sub(bytes) {
            Some(left) => {
                self.0 = left;
                (Take::New, bytes)
            }
            None => (Take::Own, 0),
        }
    }
}

/// The draw's settings [`ByValue::row`] reads.
pub(super) struct Place<'a> {
    pub(super) placement: &'a Placement,
    pub(super) vis: &'a PixelRect,
    pub(super) area: &'a Area,
    /// The sample of each place ([`Placement::row_samples`]).
    pub(super) order: &'a [u32],
    /// The largest of them + 1.
    pub(super) len: usize,
}

/// The image rows of a [`Block`] and the bytes of their samples, at most (D5).
const BLOCK_ROWS: usize = 64;
const BLOCK_BYTES: usize = 256 << 10;

/// Rows of a turned draw under the compositor that go as one command (D5): one after another, of
/// one table, their columns in one order.
struct Block {
    table: Arc<Table<EntryInks>>,
    /// The device rows and the columns of all of them.
    at: RowAt,
    bytes: Vec<u8>,
    cols: Vec<(i32, i32)>,
    inside: Option<PixelRect>,
    /// The bytes and the allocator's blocks of the table, where a row of these made it.
    kept: (usize, u64),
}

impl Block {
    /// The next row: its samples, columns and the frame of its marks; `kept`: see the field.
    fn push(
        &mut self,
        bytes: &[u8],
        cols: (i32, i32),
        inside: Option<PixelRect>,
        kept: (usize, u64),
    ) {
        self.bytes.extend_from_slice(bytes);
        self.cols.push(cols);
        self.at.cols = (self.at.cols.0.min(cols.0), self.at.cols.1.max(cols.1));
        self.inside = match (self.inside, inside) {
            (Some(a), Some(b)) => Some(PixelRect {
                x0: a.x0.min(b.x0),
                y0: a.y0.min(b.y0),
                x1: a.x1.max(b.x1),
                y1: a.y1.max(b.y1),
            }),
            (a, b) => a.or(b),
        };
        self.kept.0 += kept.0;
        self.kept.1 += kept.1;
    }

    /// Whether a row of `places` samples in the columns `cols` with `table` can be the next one.
    fn takes(&self, table: &Arc<Table<EntryInks>>, cols: (i32, i32), places: usize) -> bool {
        let after = |a: (i32, i32), b: (i32, i32)| a.1 <= b.0;
        let follows = match (self.cols.first(), self.cols.last()) {
            (Some(&first), Some(&last)) => {
                (first <= last && after(last, cols)) || (first >= last && after(cols, last))
            }
            _ => true,
        };
        follows
            && Arc::ptr_eq(&self.table, table)
            && self.cols.len() < BLOCK_ROWS
            && self.bytes.len() + places <= BLOCK_BYTES
    }
}

/// The state of a draw by raw values.
pub(super) struct ByValue {
    gather: Gather,
    /// The number of raw values: 2^bits.
    count: usize,
    /// The palette entry of each value: [`UNMET`], [`NO_ENTRY`] (no paint), or its number.
    slot: ByRaw<u32>,
    /// The same for the entries of `inks`, under the compositor.
    mark: ByRaw<u32>,
    /// 1 for the values a row is looked through for: those the last shared table lacks, or, in a
    /// draw that makes none, those not met. `watching`: there is one.
    watch: ByRaw<u8>,
    watching: bool,
    /// A value met has no paint.
    blank: bool,
    /// The draw's palette: `planes` values and drawn flags an entry.
    values: Vec<u16>,
    mask: Vec<bool>,
    planes: usize,
    /// The draw's entries under the compositor.
    inks: EntryBuilder,
    /// The rows may go with a shared table.
    tabled: bool,
    credit: Credit,
    table: Option<Arc<Table<EntryInks>>>,
    /// The tint function failed ([`Colors::left`]): no sample paints any more.
    left: bool,
    /// The edges of a draw by span.
    edges: Option<Edges>,
    /// The rows of a turned draw not sent yet.
    block: Option<Block>,
}

impl ByValue {
    /// `tabled`: the rows go by commands, else by span.
    pub(super) fn new(bits: u8, place: &Place<'_>, planes: usize, tabled: bool) -> ByValue {
        let mut draw = ByValue {
            gather: Gather::new(bits, place.order),
            count: 1 << bits.min(8),
            slot: ByRaw([UNMET; 256]),
            mark: ByRaw([UNMET; 256]),
            watch: ByRaw([0; 256]),
            watching: true,
            blank: false,
            values: Vec::new(),
            mask: Vec::new(),
            planes,
            inks: EntryBuilder::default(),
            tabled,
            credit: Credit::default(),
            table: None,
            left: false,
            edges: match tabled {
                true => None,
                false => Edges::new(place.placement, place.vis),
            },
            block: None,
        };
        draw.rewatch();
        draw
    }

    /// The values to look for anew, after a new table or without tables.
    fn rewatch(&mut self) {
        let last = self.table.as_ref().map(|table| &table.of);
        for (v, watch) in self.watch.0.iter_mut().enumerate().take(self.count) {
            let lacks = match (self.tabled, last) {
                (true, Some(of)) => of.get(v) == Some(&UNMET),
                (true, None) => true,
                (false, _) => self.slot.0.get(v) == Some(&UNMET),
            };
            *watch = u8::from(lacks);
        }
        self.watching = self.watch.0.contains(&1);
    }

    /// Image row `j`, which paints over `place.vis`: its new values evaluated, its paints given to
    /// `ways`, its work charged.
    pub(super) fn row(
        &mut self,
        dev: &mut Device<'_>,
        (colors, sampler): (&mut Colors, &mut Sampler<'_>),
        (row, j): (&[u8], u32),
        place: &Place<'_>,
        mut composed: Option<&mut Composed>,
        left: u64,
    ) -> Result<(), Error> {
        let bytes = self.gather.row(row, place.order);
        self.credit.earn(bytes.len());
        // The one visit of the samples on this thread.
        let lacks = self.watching
            && (bytes.iter()).fold(0, |any, &v| any | self.watch.get(v).unwrap_or(1)) != 0;
        let mut upto = if self.left { 0 } else { bytes.len() };
        let mut failed = None;
        if lacks {
            let met = self.meet(dev, (colors, sampler), (row, j), place, &bytes, &composed);
            match met {
                Ok(Some(at)) => upto = upto.min(at),
                Ok(None) => {}
                Err((at, error)) => {
                    upto = upto.min(at);
                    failed = place.order.get(at).map(|&i| (i, error));
                }
            }
            if !self.tabled {
                self.rewatch();
            }
        }
        if upto < bytes.len() || failed.is_some() {
            if let Some(composed) = composed.as_deref_mut() {
                self.close(dev, composed);
            }
            let palette = self.palette(place, &bytes, upto, failed);
            return by_palette(dev, palette, place, j, composed, left);
        }
        if let Some(composed) = composed {
            return self.image_row(dev, composed, place, bytes, &Go { lacks, left }, j);
        }
        if let Some(edges) = &self.edges
            && let Some(done) = by_runs(dev, edges, place, (j, &bytes), left, false, |v| {
                self.colour(v)
            })
        {
            return done;
        }
        let palette = self.palette(place, &bytes, upto, None);
        by_palette(dev, palette, place, j, None, left)
    }

    /// The values of `bytes` not met, each evaluated at its first sample, in paint order. The place
    /// from which nothing paints, where the tint function fails in this row; the place and the error
    /// of [`Colors::get`], after which nothing is evaluated.
    fn meet(
        &mut self,
        dev: &mut Device<'_>,
        (colors, sampler): (&mut Colors, &mut Sampler<'_>),
        (row, j): (&[u8], u32),
        place: &Place<'_>,
        bytes: &[u8],
        composed: &Option<&mut Composed>,
    ) -> Result<Option<usize>, (usize, Error)> {
        let mut from = None;
        let mut result = Ok(());
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_begin();
        }
        for (at, (&v, &i)) in bytes.iter().zip(place.order).enumerate() {
            if self.slot.get(v) != Some(UNMET) {
                continue;
            }
            match sampler.outcome(dev, colors, row, i, j) {
                Ok((Outcome::Slot(k), _)) => {
                    let (values, mask) = colors.slot(k);
                    self.entry(dev, v, (values, mask), composed.as_deref());
                }
                Ok(_) => {
                    self.blank = true;
                    self.slot.set(v, NO_ENTRY);
                    self.mark.set(v, NO_ENTRY);
                }
                Err(error) => {
                    result = Err((at, error));
                    break;
                }
            }
            if colors.left && !self.left {
                self.left = true;
                self.tabled = false;
                from = Some(at);
            }
        }
        if let Some(converter) = dev.converter.as_mut() {
            converter.image_row_end();
        }
        result.map(|()| from)
    }

    /// The raw value `v` gets the colour `values` with the drawn flags `mask`.
    fn entry(
        &mut self,
        dev: &mut Device<'_>,
        v: u8,
        (values, mask): (&[u16], &[bool]),
        composed: Option<&Composed>,
    ) {
        self.slot
            .set(v, (self.values.len() / self.planes.max(1)) as u32);
        self.values.extend_from_slice(values);
        self.mask.extend_from_slice(mask);
        let Some(composed) = composed.filter(|_| self.tabled) else {
            return;
        };
        // D2: one drawn set for all rows of an image under overprint, else today's form.
        let one = !composed.frame.image_op || self.mask.get(..self.planes) == Some(mask);
        match dev.compose_entry(values, mask, &mut self.inks) {
            Some(k) if one => self.mark.set(v, k.unwrap_or(NO_ENTRY)),
            _ => self.tabled = false,
        }
    }

    /// The colour of the raw value `v`; `None` — no paint.
    fn colour(&self, v: u8) -> Option<(&[u16], &[bool])> {
        let at = painted(self.slot.get(v))? as usize * self.planes;
        let end = at + self.planes;
        Some((self.values.get(at..end)?, self.mask.get(at..end)?))
    }

    /// Today's palette of the row, without a conversion: the entries of its first `upto` places.
    fn palette(
        &self,
        place: &Place<'_>,
        bytes: &[u8],
        upto: usize,
        failed: Option<(u32, Error)>,
    ) -> Palette {
        let mut palette = Palette::empty(place.len, self.planes);
        let mut own = ByRaw([NO_ENTRY; 256]);
        let mut entries = 0;
        for (&v, &i) in bytes.iter().zip(place.order).take(upto) {
            if own.get(v) == Some(NO_ENTRY) {
                let Some((values, mask)) = self.colour(v) else {
                    continue;
                };
                palette.values.extend_from_slice(values);
                palette.mask.extend_from_slice(mask);
                own.set(v, entries);
                entries += 1;
            }
            if let (Some(index), Some(entry)) = (palette.index.get_mut(i as usize), own.get(v)) {
                *index = entry;
            }
        }
        palette.failed = failed;
        palette
    }

    /// A row under the compositor as one command (D3): its bytes with the shared table.
    fn image_row(
        &mut self,
        dev: &mut Device<'_>,
        composed: &mut Composed,
        place: &Place<'_>,
        bytes: Vec<u8>,
        go: &Go,
        j: u32,
    ) -> Result<(), Error> {
        let at = composed.at(j, go.left).filter(|_| self.tabled);
        let Some(at) = at else {
            self.close(dev, composed);
            let palette = self.palette(place, &bytes, bytes.len(), None);
            return by_palette(dev, palette, place, j, Some(composed), go.left);
        };
        let marks = |k: u32| {
            let v = bytes.get(k as usize).copied().unwrap_or(0);
            painted(self.mark.get(v)).is_some()
        };
        let (any, inside) = composed.marks(&at, &marks);
        if !any {
            return charge(dev, at.work);
        }
        let map = self.count * std::mem::size_of::<u32>();
        let (take, charged) = self.credit.take(go.lacks, self.inks.heap() + map);
        let (mut fresh, mut blocks) = (0, 0);
        let table = match (take, &self.table) {
            (Take::Last, Some(table)) => Arc::clone(table),
            (Take::New, _) => {
                let inks;
                (inks, fresh, blocks) = self.inks.share();
                let table = Arc::new(Table {
                    of: self.mark.0.get(..self.count).unwrap_or_default().into(),
                    entries: inks,
                });
                blocks += table.blocks() + table.entries.blocks();
                self.table = Some(Arc::clone(&table));
                self.rewatch();
                table
            }
            _ => {
                self.close(dev, composed);
                let palette = self.palette(place, &bytes, bytes.len(), None);
                return by_palette(dev, palette, place, j, Some(composed), go.left);
            }
        };
        charge(dev, at.work)?;
        if place.placement.orientation == Orientation::Landscape {
            let kept = (charged + fresh, blocks);
            self.turned(dev, composed, (at, inside), &bytes, table, kept);
            return Ok(());
        }
        let kept = bytes.len() + charged + fresh;
        let shared = self.drawn_set(composed);
        let marks = RowMarks::Values(crate::kept::boxed(bytes), table);
        let row = (marks, EntryInks::none());
        composed.send(dev, at, row, (kept, blocks), (shared, inside));
        Ok(())
    }

    /// The drawn set of the draw's entries under an image's overprint ([`super::RowFrame`]): one for
    /// all, as long as the draw goes with tables.
    fn drawn_set(&self, composed: &Composed) -> Option<&[bool]> {
        (composed.frame.image_op).then(|| self.mask.get(..self.planes).unwrap_or_default())
    }

    /// A turned row under the compositor, its work charged, into the open block (D5); `kept`: the
    /// bytes and blocks of the table it made.
    fn turned(
        &mut self,
        dev: &mut Device<'_>,
        composed: &mut Composed,
        (at, inside): (RowAt, Option<PixelRect>),
        bytes: &[u8],
        table: Arc<Table<EntryInks>>,
        kept: (usize, u64),
    ) {
        if !(self.block.as_ref()).is_some_and(|block| block.takes(&table, at.cols, bytes.len())) {
            self.close(dev, composed);
        }
        let cols = at.cols;
        let block = self.block.get_or_insert_with(|| Block {
            table,
            at,
            bytes: Vec::new(),
            cols: Vec::new(),
            inside: None,
            kept: (0, 0),
        });
        block.push(bytes, cols, inside, kept);
    }

    /// The open block goes as one command.
    pub(super) fn close(&mut self, dev: &mut Device<'_>, composed: &mut Composed) {
        let Some(block) = self.block.take() else {
            return;
        };
        let bytes = block.bytes.len() + block.cols.len() * std::mem::size_of::<(i32, i32)>();
        let marks = RowMarks::Block(
            crate::kept::boxed(block.bytes),
            crate::kept::boxed(block.cols),
            block.table,
        );
        let row = (marks, EntryInks::none());
        let kept = (bytes + block.kept.0, block.kept.1);
        let shared = self.drawn_set(composed);
        composed.send(dev, block.at, row, kept, (shared, block.inside));
    }
}

/// What [`ByValue::row`] knows of a row: the last shared table lacks a value of it, and the work
/// left.
struct Go {
    lacks: bool,
    left: u64,
}

/// Image row `j` from its palette, as a draw whose colours are its samples' goes.
fn by_palette(
    dev: &mut Device<'_>,
    mut palette: Palette,
    place: &Place<'_>,
    j: u32,
    composed: Option<&mut Composed>,
    left: u64,
) -> Result<(), Error> {
    let (placement, vis) = (place.placement, place.vis);
    if let Some(composed) = composed
        && let Some(result) = palette.compose(dev, composed, j, left)
    {
        return result;
    }
    let done = palette.paint(dev, placement, j, vis, left, place.area, None, None)?;
    charge(dev, done)
}

/// Image row `j` with the samples `bytes`, painted by span (D4): on each device row one span a run
/// of equal values, each with its `colour`, and the work of [`Placement::row_spans`]. `None`: the
/// row marks nowhere, or may cross `left` or the `pixels` limit, and goes the way that refuses at
/// its paint. `cancel`: the cancel flag at each device row.
fn by_runs<'c>(
    dev: &mut Device<'_>,
    edges: &Edges,
    place: &Place<'_>,
    (j, bytes): (u32, &[u8]),
    left: u64,
    cancel: bool,
    colour: impl Fn(u8) -> Option<(&'c [u16], &'c [bool])>,
) -> Option<Result<(), Error>> {
    let (placement, vis) = (place.placement, place.vis);
    // `None` too for a turned row: its runs are no spans.
    let rows = placement.portrait_rows(j, vis)?;
    let cols = edges.extent();
    let height = u64::from(rows.1.abs_diff(rows.0));
    let work = (edges.places() as u64).saturating_mul(height);
    let pixels = height.saturating_mul(u64::from(vis.x1.abs_diff(vis.x0)));
    if work == 0 || work > left || dev.spent.pixels.saturating_add(pixels) > dev.limits.pixels {
        return None;
    }
    let paint = |dev: &mut Device<'_>, y: i32, (a, b): (i32, i32), v: u8| match colour(v) {
        Some((values, mask)) => span(dev, place.area, y, a, b, values, mask, None, None),
        None => Ok(()),
    };
    let done = (rows.0..rows.1).try_for_each(|y| {
        if cancel && dev.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        edges.runs(cols, bytes, |a, b, v| paint(dev, y, (a, b), v))
    });
    Some(done.and_then(|()| charge(dev, work)))
}

/// The rows of an upright image mask by runs of painting samples (D6).
pub(super) struct MaskRuns {
    gather: Gather,
    order: Vec<u32>,
    edges: Edges,
    /// Whether each raw value paints.
    paints: [bool; 2],
}

impl MaskRuns {
    /// `None` for a mask that is not `Portrait` or not of 1 bit.
    pub(super) fn new(
        placement: &Placement,
        vis: &PixelRect,
        bits: u8,
        decode: &Decode,
    ) -> Option<MaskRuns> {
        if placement.orientation != Orientation::Portrait || bits != 1 {
            return None;
        }
        let order = placement.row_samples(vis)?;
        let paints = [0, 1].map(|i| {
            let mut number = [0f32; 1];
            // The samples 0 and 1.
            decode.numbers(&[0b0100_0000], i, &mut number);
            number[0] == 0.0
        });
        Some(MaskRuns {
            gather: Gather::new(bits, &order),
            edges: Edges::new(placement, vis)?,
            order,
            paints,
        })
    }

    /// Image row `j`; `None` as [`by_runs`] has it.
    pub(super) fn row(
        &self,
        dev: &mut Device<'_>,
        (placement, vis, area): (&Placement, &PixelRect, &Area),
        (row, j): (&[u8], u32),
        (values, mask): (&[u16], &[bool]),
    ) -> Option<Result<(), Error>> {
        let left = dev.limits.work.saturating_sub(dev.spent.work);
        let place = Place {
            placement,
            vis,
            area,
            order: &self.order,
            len: 0,
        };
        let bytes = self.gather.row(row, &self.order);
        by_runs(dev, &self.edges, &place, (j, &bytes), left, true, |v| {
            let paints = self.paints.get(usize::from(v)) == Some(&true);
            paints.then_some((values, mask))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ifpdf_raster::PixelRect;

    use super::{Block, Credit, EntryInks, RowAt, Table, Take};

    /// The frame of a block holds the frame of each of its rows, whichever comes first, and a row
    /// without a mark adds nothing.
    #[test]
    fn a_block_frames_all_its_rows() {
        let rect = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
        let rows = [
            ((8, 10), None),
            ((6, 8), Some(rect(6, 4, 8, 9))),
            ((4, 6), Some(rect(5, 2, 6, 7))),
            ((2, 4), Some(rect(2, 5, 4, 12))),
        ];
        for backwards in [false, true] {
            let mut block = Block {
                table: Arc::new(Table::of([0], EntryInks::none())),
                at: RowAt {
                    rows: (0, 20),
                    work: 0,
                    cols: if backwards { (2, 4) } else { (8, 10) },
                },
                bytes: Vec::new(),
                cols: Vec::new(),
                inside: None,
                kept: (0, 0),
            };
            let mut push = |&(cols, inside): &_| block.push(&[0], cols, inside, (0, 0));
            match backwards {
                false => rows.iter().for_each(&mut push),
                true => rows.iter().rev().for_each(&mut push),
            }
            assert_eq!(block.inside, Some(rect(2, 2, 8, 12)), "{backwards}");
            assert_eq!(block.at.cols, (2, 10), "{backwards}");
        }
    }

    /// The tables of a draw take at most 3 bytes a painted sample, however its values come, and
    /// each is charged once, with the row that made it.
    #[test]
    fn tables_are_paid_by_samples() {
        // 256 rows of one sample, each a new value, at 2 bytes a value of a table.
        let (mut credit, mut made, mut charged) = (Credit::default(), 0, 0);
        for v in 1..=256 {
            credit.earn(1);
            let (take, bytes) = credit.take(true, 2 * v);
            made += if take == Take::New { 2 * v } else { 0 };
            charged += bytes;
        }
        assert!(made > 0 && made <= 3 * 256, "{made} bytes of tables");
        assert_eq!(charged, made);
        // Rows of 2,550 samples of the same 250 values: the first makes the table of all.
        let (mut credit, mut takes, mut charged) = (Credit::default(), Vec::new(), 0);
        for row in 0..3 {
            credit.earn(2550);
            let (take, bytes) = credit.take(row == 0, 8 * 250);
            takes.push(take);
            charged += bytes;
        }
        assert_eq!(takes, [Take::New, Take::Last, Take::Last]);
        assert_eq!(charged, 8 * 250);
    }
}
