//! The CMYK composite and alpha from plates and simple antialiasing by averaging k × k blocks (R6)
//! of the k × ppi raster. With `render.resolution` the raster is k times that resolution on each
//! axis.
//!
//! The module is self-contained — only `ifpdf_render`, `ifpdf_plates`, `ifpdf_model` and
//! `ifpdf_host`: the tests of `ifpdf-render` include it as is (`#[path]`) and compare the preview
//! composite with the `tiffsep` composite on inputs A2 and A3.

use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use ifpdf_model::{Name, Warning};
use ifpdf_plates::{Equivalent, composite_row8};
use ifpdf_render::{Plates, Samples};

/// A plane without a CMYK equivalent, in the 'draft' or when the tint function leaves fewer results
/// than outputs: it is not part of the composite (R5 item 2).
pub const NO_EQUIVALENT: &str = "preview.equivalent";

/// The [`NO_EQUIVALENT`] warning of the plate `name`.
pub(crate) fn no_equivalent(name: &ifpdf_model::Name) -> Warning {
    Warning {
        code: NO_EQUIVALENT,
        text: format!(
            "plate {} has no CMYK equivalent: it is not included in the composite and the preview",
            String::from_utf8_lossy(name.as_bytes())
        ),
        object: None,
        offset: None,
    }
}

/// The size of a group of raster rows in bytes: [`Composer::with_threads`] averages the rows of a
/// consumer of planes ([`Out::PLANES`]) group by group, since starting the threads for a single
/// render band would cost as much as averaging it. A group is consecutive bands, closed once
/// they reach this size. All bands of a pass are in memory before the first one arrives, so within
/// a pass the peak does not grow. The composer does not learn where a pass ends: in a call of
/// several passes an open group, less than this size, stays alive while the next pass renders.
/// `limits.memory` is not charged for it.
pub(crate) const GROUP_BYTES: usize = 32 << 20;

/// The composite and the alpha on the output grid.
#[derive(Clone, Debug)]
pub struct Composed {
    pub width: u32,
    pub height: u32,
    /// C, M, Y, K per pixel, rows top to bottom: the composite on paper.
    pub cmyk: Vec<u8>,
    /// The composite over the painted subpixels is the colour of the transparent background (R5
    /// item 6): each plane is ⌊(Σ + n/2) / n⌋ over the n subpixels of the block where at least one
    /// plane is > 0, and 0 when n = 0. PNG stores the alpha unassociated (W3C PNG, 3rd ed., §6.2):
    /// the pixel colour is the colour of the ink, not of the ink on paper. `None` means a white
    /// background.
    pub ink: Option<Vec<u8>>,
    /// The share of subpixels where at least one plane is > 0 (R5 item 6); `None` means a white
    /// background.
    pub alpha: Option<Vec<u8>>,
    /// [`NO_EQUIVALENT`] is by plate.
    pub warnings: Vec<Warning>,
}

/// The vertical shift of the grids (R6): d = H_k − k·H subpixels. Output row i takes rows k·i + d …
/// k·i + d + k − 1 of the k × ppi raster; there is no horizontal shift.
pub fn shift(h: u32, k: u8, out_h: u32) -> i64 {
    i64::from(h) - i64::from(k.max(1)) * i64::from(out_h)
}

/// The row of the k × ppi raster that falls into row `i` of the output with the shift `j` (0…k −
/// 1); outside the raster — `None` (paper).
fn source_row(h: u32, k: usize, d: i64, i: usize, j: usize) -> Option<usize> {
    let r = i64::try_from(k * i + j).ok()? + d;
    (0..i64::from(h))
        .contains(&r)
        .then(|| usize::try_from(r).ok())
        .flatten()
}

/// A plane sample in the block sums: at 16 bit it is cv ≫ 8, as with 8-bit
/// plates.
trait Value: Copy {
    fn value(self) -> u8;
}

impl Value for u8 {
    fn value(self) -> u8 {
        self
    }
}

impl Value for u16 {
    fn value(self) -> u8 {
        (self >> 8) as u8
    }
}

/// The k × k blocks of a `w × h` raster on the output grid (R6), `d` the vertical shift
/// ([`shift`]): rows and columns outside the raster are paper (0), the excess on the right is
/// dropped. The samples come as a buffer of whole raster rows from row `origin` on; those missing
/// at its end are 0.
#[derive(Clone, Copy)]
pub(crate) struct Blocks {
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) k: usize,
    pub(crate) d: i64,
}

impl Blocks {
    /// The raster row that falls into row `i` of the output with the shift `j` (0…k − 1); empty
    /// outside the raster and the buffer.
    fn row<'a, S>(&self, samples: &'a [S], origin: usize, i: usize, j: usize) -> &'a [S] {
        let width = self.w as usize;
        let row = source_row(self.h, self.k, self.d, i, j)
            .and_then(|r| r.checked_sub(origin))
            .and_then(|r| samples.get(r * width..))
            .unwrap_or_default();
        row.get(..width).unwrap_or(row)
    }

    /// The raster rows of row `i` of the output.
    fn raster_rows(&self, i: usize) -> Range<usize> {
        let first = (self.k * i) as i64 + self.d;
        let inside = |r: i64| usize::try_from(r).unwrap_or(0).min(self.h as usize);
        inside(first)..inside(first + self.k as i64)
    }

    /// The block sums of row `i` of the output.
    fn sums<S: Value>(&self, samples: &[S], origin: usize, i: usize, sums: &mut [u32]) {
        sums.fill(0);
        for j in 0..self.k {
            let row = self.row(samples, origin, i, j);
            match self.k {
                1 => add_blocks::<S, 1>(row, sums),
                2 => add_blocks::<S, 2>(row, sums),
                3 => add_blocks::<S, 3>(row, sums),
                4 => add_blocks::<S, 4>(row, sums),
                k => {
                    for (sum, block) in sums.iter_mut().zip(row.chunks(k)) {
                        *sum += block_sum(block);
                    }
                }
            }
        }
    }

    /// Row `i` of the output on paper; `sums` is scratch of its width.
    fn average<S: Value>(
        &self,
        samples: &[S],
        origin: usize,
        i: usize,
        sums: &mut [u32],
        out: &mut [u8],
    ) {
        if self.k > 1 {
            self.sums(samples, origin, i, sums);
            on_paper(sums, self.k, out);
            return;
        }
        let row = self.row(samples, origin, i, 0);
        for (dst, src) in out.iter_mut().zip(row) {
            *dst = src.value();
        }
        if let Some(rest) = out.get_mut(row.len()..) {
            rest.fill(0);
        }
    }

    /// [`Blocks::sums`] of a plane.
    fn plane_sums(&self, samples: &Samples, origin: usize, i: usize, sums: &mut [u32]) {
        match samples {
            Samples::U8(v) => self.sums(v, origin, i, sums),
            Samples::U16(v) => self.sums(v, origin, i, sums),
        }
    }

    /// [`Blocks::average`] of a plane.
    pub(crate) fn plane_average(
        &self,
        samples: &Samples,
        origin: usize,
        i: usize,
        sums: &mut [u32],
        out: &mut [u8],
    ) {
        match samples {
            Samples::U8(v) => self.average(v, origin, i, sums, out),
            Samples::U16(v) => self.average(v, origin, i, sums, out),
        }
    }
}

/// The samples one row of output pixels of a plane is made of: what a function of
/// [`crate::preview_plates_beside`] is lent.
#[non_exhaustive]
#[derive(Clone, Copy, Debug)]
pub struct BlockRow<'a> {
    /// The ink of the plane; `None` for the shared buffer of free places.
    pub ink: Option<&'a Name>,
    /// k rows of k · w samples, from the top down: pixel x has the samples k·x … k·x + k − 1 of
    /// every row. A sample outside the raster is 0, paper. They are the 8-bit samples of the raster
    /// the mean is made of, so a tint under 1/256 (0.39 %) is 0 here too, unless
    /// [`crate::PreviewOptions::keep_faint`] is set: then it is 1.
    pub rows: &'a [&'a [u8]],
}

/// What a caller makes of a row of blocks: one byte a pixel, into a row that comes as zeros.
pub type BlockFn<'a> = dyn Fn(&BlockRow<'_>, &mut [u8]) + Sync + 'a;

impl Blocks {
    /// The raster rows of row `i` of the output handed to `take` as [`BlockRow::rows`] promises
    /// them for `out_w` pixels: k rows of k · `out_w` samples. A row that has them is lent as it is;
    /// a shorter one goes through `scratch`, filled up with 0.
    fn lend(
        &self,
        samples: &[u8],
        origin: usize,
        i: usize,
        out_w: usize,
        scratch: &mut Vec<u8>,
        take: impl FnOnce(&[&[u8]]),
    ) {
        let width = self.k * out_w;
        let row = |j: usize| self.row(samples, origin, i, j);
        let full: Option<Vec<&[u8]>> = (0..self.k).map(|j| row(j).get(..width)).collect();
        if let Some(rows) = full {
            take(&rows);
            return;
        }
        scratch.resize(self.k * width, 0);
        let lines = scratch.chunks_exact_mut(width.max(1)).enumerate();
        let rows: Vec<&[u8]> = lines
            .map(|(j, line)| {
                let row = row(j);
                if let Some(full) = row.get(..width) {
                    return full;
                }
                let (start, rest) = line.split_at_mut(row.len());
                start.copy_from_slice(row);
                rest.fill(0);
                line
            })
            .collect();
        take(&rows);
    }
}

/// The samples of every plane, the named planes in order, then the shared buffer.
fn all_samples(plates: &Plates) -> Vec<&Samples> {
    plates
        .planes
        .iter()
        .map(|p| &p.samples)
        .chain(plates.shared.as_ref())
        .collect()
}

/// The size of the samples in bytes.
fn bytes(plates: &Plates) -> usize {
    all_samples(plates)
        .iter()
        .map(|samples| match samples {
            Samples::U8(v) => v.len(),
            Samples::U16(v) => 2 * v.len(),
        })
        .sum()
}

/// The sum of a block's samples in one raster row.
fn block_sum<S: Value>(block: &[S]) -> u32 {
    block.iter().map(|s| u32::from(s.value())).sum()
}

/// A raster row added to the block sums, `K` samples to a block, the last one maybe narrower.
fn add_blocks<S: Value, const K: usize>(row: &[S], sums: &mut [u32]) {
    let (blocks, rest) = row.as_chunks::<K>();
    for (sum, block) in sums.iter_mut().zip(blocks) {
        *sum += block_sum(block);
    }
    if let Some(sum) = sums.get_mut(blocks.len()) {
        *sum += block_sum(rest);
    }
}

/// The mean rounded to nearest: ⌊(Σ + n/2) / n⌋, at n = 0 — 0.
fn mean(sum: u32, n: u32) -> u8 {
    if n == 0 {
        return 0;
    }
    ((sum + n / 2) / n).min(255) as u8
}

/// An output row on paper (R6): v = ⌊(Σ + k²/2) / k²⌋.
fn on_paper(sums: &[u32], k: usize, out: &mut [u8]) {
    /// The division by a constant: a shift for K 2 and 4.
    fn paper<const K: u32>(sums: &[u32], out: &mut [u8]) {
        for (dst, &sum) in out.iter_mut().zip(sums) {
            *dst = mean(sum, K * K);
        }
    }
    match k {
        2 => paper::<2>(sums, out),
        3 => paper::<3>(sums, out),
        4 => paper::<4>(sums, out),
        _ => {
            let area = (k * k) as u32;
            for (dst, &sum) in out.iter_mut().zip(sums) {
                *dst = mean(sum, area);
            }
        }
    }
}

/// A `w × h` plane of the k × ppi raster, averaged onto the `out_w × out_h` grid (R6): k × k blocks
/// on the aligned grid, v = ⌊(Σ + k²/2) / k²⌋. The shift is d = h − k·out_h ([`shift`]); rows and
/// columns outside the raster are paper (0). With fewer than `w × h` samples the missing ones are
/// 0. k = 0 counts as 1.
pub fn block_average(plane: &[u8], w: u32, h: u32, k: u8, out_w: u32, out_h: u32) -> Vec<u8> {
    let k = k.max(1);
    let blocks = Blocks {
        w,
        h,
        k: usize::from(k),
        d: shift(h, k, out_h),
    };
    let row = out_w as usize;
    let mut out = vec![0u8; row * out_h as usize];
    let mut sums = vec![0u32; row];
    if row == 0 {
        return out;
    }
    for (i, line) in out.chunks_exact_mut(row).enumerate() {
        blocks.average(plane, 0, i, &mut sums, line);
    }
    out
}

/// The composite of the plates `plates` (a k × ppi raster) on the `out_w × out_h` grid (a ppi
/// raster).
///
/// - Planes with an equivalent are averaged (R6) and merged by `composite_row8` (R5 item 2); for k
///   = 1 the averaging is the identity.
/// - A plane without an equivalent is not part of the composite: [`NO_EQUIVALENT`].
///   The shared buffer of free places is not part of the composite: it has no name and no
///   equivalent.
/// - `alpha`: the share of subpixels of the block where at least one plane (named or the shared
///   buffer) is > 0, ⌊(n·255 + k²/2) / k²⌋; for k = 1 it is 0 or 255 (R5 item 6). With it comes
///   [`Composed::ink`]: the same planes, averaged over those n subpixels.
pub fn compose(plates: &Plates, k: u8, out_w: u32, out_h: u32, alpha: bool) -> Composed {
    compose_polled(plates, k, out_w, out_h, alpha, &ifpdf_host::Cancel::new())
}

/// [`compose`] polling the cancel flag of the run once per preview row: once it is set, no more
/// rows are combined, and the caller's result is `render.cancelled`.
pub(crate) fn compose_polled(
    plates: &Plates,
    k: u8,
    out_w: u32,
    out_h: u32,
    alpha: bool,
    cancel: &ifpdf_host::Cancel,
) -> Composed {
    let mut composer =
        Composer::new(plates, plates.height, k, out_w, out_h, alpha).with_cancel(cancel.clone());
    composer.rows(plates, 0);
    composer.finish()
}

/// Where [`Composer`] puts the preview rows: whole-page buffers ([`Whole`], for [`compose`]
/// and the preview) or a consumer that takes each finished row and keeps no whole composite.
///
pub trait Out {
    /// The buffers of preview row `i`: C, M, Y, K (4·w bytes) and, with alpha, the composite over
    /// the painted subpixels (4·w) and the alpha (w). The composer overwrites every byte of them.
    fn row(&mut self, i: usize) -> RowBuffers<'_>;

    /// Row `i` is complete in the buffers of [`Out::row`]; rows come in order, each once.
    fn done(&mut self, i: usize);

    /// The consumer takes the averaged plane rows ([`Out::planes`]) instead of the composite
    /// rows: then [`Out::row`] and [`Out::done`] are never called, and no composite, ink
    /// composite or alpha is built.
    const PLANES: bool = false;

    /// With [`Out::PLANES`], the buffers of the output rows `rows`, cut into runs of `run` rows
    /// (the last one maybe shorter), one item per run in row order: the run's rows of every
    /// plane, the named planes in order, then the shared buffer; after them the same buffers once
    /// more for each function of [`Composer::with_beside`], in its order. The composer overwrites
    /// every byte of them, each run on a thread of its own.
    fn planes(&mut self, _rows: Range<usize>, _run: usize) -> Vec<Vec<&mut [u8]>> {
        Vec::new()
    }
}

/// The buffers of one preview row ([`Out::row`]): C, M, Y, K; the ink composite; the alpha.
pub type RowBuffers<'a> = (
    Option<&'a mut [u8]>,
    Option<&'a mut [u8]>,
    Option<&'a mut [u8]>,
);

/// The whole-page composite, ink composite and alpha: rows to which no raster rows arrived stay
/// paper.
pub struct Whole {
    row: usize,
    cmyk: Vec<u8>,
    ink: Option<Vec<u8>>,
    opacity: Option<Vec<u8>>,
}

impl Out for Whole {
    fn row(&mut self, i: usize) -> RowBuffers<'_> {
        let row = self.row;
        (
            self.cmyk.get_mut(4 * i * row..4 * (i + 1) * row),
            self.ink
                .as_mut()
                .and_then(|c| c.get_mut(4 * i * row..4 * (i + 1) * row)),
            self.opacity
                .as_mut()
                .and_then(|a| a.get_mut(i * row..(i + 1) * row)),
        )
    }

    fn done(&mut self, _i: usize) {}
}

/// Rows `from..to` of a raster `width` samples wide, copied from `parts` (each with its first
/// row), which hold them in row order: the planes, names and shared buffer of the first part.
///
fn copy_rows(parts: &[(usize, &Plates)], from: usize, to: usize, width: u32) -> Plates {
    let Some((_, head)) = parts.first() else {
        return Plates {
            width,
            height: 0,
            bits: ifpdf_render::Bits::Eight,
            planes: Vec::new(),
            capacity: 0,
            free: 0,
            shared: None,
        };
    };
    let w = width as usize;
    let n = to.saturating_sub(from);
    let copy = |pick: &dyn Fn(&Plates) -> Option<&Samples>, like: &Samples| -> Samples {
        fn take<T: Copy>(
            parts: &[(usize, &Plates)],
            pick: &dyn Fn(&Plates) -> Option<&[T]>,
            (from, to, w, n): (usize, usize, usize, usize),
        ) -> Vec<T> {
            let mut all = Vec::with_capacity(n * w);
            for (origin, plates) in parts {
                let r0 = from.max(*origin);
                let r1 = to.min(origin + plates.height as usize);
                if r0 >= r1 {
                    continue;
                }
                if let Some(rows) =
                    pick(plates).and_then(|s| s.get((r0 - origin) * w..(r1 - origin) * w))
                {
                    all.extend_from_slice(rows);
                }
            }
            all
        }
        let span = (from, to, w, n);
        match like {
            Samples::U8(_) => Samples::U8(take(
                parts,
                &|p| match pick(p) {
                    Some(Samples::U8(v)) => Some(v.as_slice()),
                    _ => None,
                },
                span,
            )),
            Samples::U16(_) => Samples::U16(take(
                parts,
                &|p| match pick(p) {
                    Some(Samples::U16(v)) => Some(v.as_slice()),
                    _ => None,
                },
                span,
            )),
        }
    };
    Plates {
        width,
        height: n as u32,
        bits: head.bits,
        planes: head
            .planes
            .iter()
            .enumerate()
            .map(|(k, plane)| ifpdf_render::Plane {
                name: plane.name.clone(),
                samples: copy(
                    &|p| p.planes.get(k).map(|plane| &plane.samples),
                    &plane.samples,
                ),
                equivalent: plane.equivalent,
            })
            .collect(),
        capacity: head.capacity,
        free: head.free,
        shared: head
            .shared
            .as_ref()
            .map(|like| copy(&|p| p.shared.as_ref(), like)),
    }
}

/// Streaming composite: the rows of the k × ppi raster arrive by render passes
/// ([`Composer::feed`]), a preview row is combined as soon as all its raster rows have arrived —
/// the same bytes as [`compose`] over the whole page. Only the tail of a pass is kept — the rows
/// the next preview row needs. The rows go to `O` ([`Out`]).
pub struct Composer<'f, O: Out = Whole> {
    k: usize,
    w: u32,
    /// The height of the k × ppi raster of the whole page.
    h: u32,
    d: i64,
    out_h: u32,
    row: usize,
    /// The alpha and the composite over the painted subpixels are computed.
    alpha: bool,
    out: O,
    warnings: Vec<Warning>,
    /// The next preview row.
    next: usize,
    /// The arrived raster rows that are still needed: the first row and the rows.
    held: Option<(usize, Plates)>,
    /// The threads and the group size of [`Composer::with_threads`].
    threads: usize,
    group: usize,
    /// With [`Out::PLANES`], instead of `held`: the open group, the raster rows in row order that
    /// arrived and are not averaged yet, first the tail of the group before; and its bytes.
    open: Vec<(usize, Plates)>,
    open_bytes: usize,
    /// The cancel flag of the run: polled once per preview row; once it is set, no more rows are
    /// combined, and the caller's result is `render.cancelled`.
    cancel: ifpdf_host::Cancel,
    /// The functions of [`Composer::with_beside`].
    beside: &'f [&'f BlockFn<'f>],
}

impl Composer<'_> {
    /// The page composer: `head` — the plates (names, equivalents; the samples are not needed), `h`
    /// — the height of the k × ppi raster of the whole page.
    pub fn new(head: &Plates, h: u32, k: u8, out_w: u32, out_h: u32, alpha: bool) -> Self {
        let row = out_w as usize;
        let whole = Whole {
            row,
            cmyk: vec![0u8; 4 * row * out_h as usize],
            ink: alpha.then(|| vec![0u8; 4 * row * out_h as usize]),
            opacity: alpha.then(|| vec![0u8; row * out_h as usize]),
        };
        Composer::with_out(head, h, k, out_w, out_h, alpha, whole)
    }

    /// The result: preview rows to which no raster rows arrived are paper.
    pub fn finish(self) -> Composed {
        Composed {
            width: self.row as u32,
            height: self.out_h,
            cmyk: self.out.cmyk,
            ink: self.out.ink,
            alpha: self.out.opacity,
            warnings: self.warnings,
        }
    }
}

impl<'f, O: Out> Composer<'f, O> {
    /// The page composer handing its rows to `out`; the arguments are those of
    /// [`Composer::new`].
    pub fn with_out(
        head: &Plates,
        h: u32,
        k: u8,
        out_w: u32,
        out_h: u32,
        alpha: bool,
        out: O,
    ) -> Self {
        let k8 = k.max(1);
        let row = out_w as usize;
        let warnings = head
            .planes
            .iter()
            .filter(|plane| plane.equivalent.is_none())
            .map(|plane| no_equivalent(&plane.name))
            .collect();
        Composer {
            k: usize::from(k8),
            w: head.width,
            h,
            d: shift(h, k8, out_h),
            out_h,
            row,
            alpha,
            out,
            warnings,
            next: if row == 0 { out_h as usize } else { 0 },
            held: None,
            threads: 1,
            group: 0,
            open: Vec::new(),
            open_bytes: 0,
            cancel: ifpdf_host::Cancel::new(),
            beside: &[],
        }
    }

    /// The composer lending the blocks of an [`Out::PLANES`] consumer to the functions `beside` as
    /// well; the consumer has the buffers for what they make ([`Out::planes`]).
    pub(crate) fn with_beside(mut self, beside: &'f [&'f BlockFn<'f>]) -> Self {
        self.beside = beside;
        self
    }

    /// The composer averaging the planes of an [`Out::PLANES`] consumer on up to `threads`
    /// threads, the calling one among them, in groups of `group` bytes ([`GROUP_BYTES`]). One
    /// thread takes no groups: the rows of a [`Composer::feed`] are averaged at once.
    pub(crate) fn with_threads(mut self, threads: usize, group: usize) -> Self {
        self.threads = threads.max(1);
        self.group = if self.threads > 1 { group } else { 0 };
        self
    }

    /// The composer polling `cancel`.
    pub(crate) fn with_cancel(mut self, cancel: ifpdf_host::Cancel) -> Self {
        self.cancel = cancel;
        self
    }

    /// Raster rows from `y0` (in row order): all preview rows whose raster rows have arrived are
    /// combined; the tail the next preview row needs is kept until the next call. A chunk is
    /// never appended to the tail: a preview row whose raster rows straddle the tail and the chunk
    /// is combined from a copy of only those rows, the others from the chunk itself, and the new
    /// tail is a copy of the rows the next preview row needs. With [`Out::PLANES`] the same is
    /// done for a group of chunks ([`Composer::with_threads`]).
    pub fn feed(&mut self, y0: u32, rows: Plates) {
        let at = y0 as usize;
        if O::PLANES {
            self.open_bytes += bytes(&rows);
            self.open.push((at, rows));
            if self.open_bytes >= self.group {
                self.close_group();
            }
            return;
        }
        let end = at + rows.height as usize;
        let tail = self.held.take();
        if let Some((origin, tail)) = &tail {
            // The straddling preview rows read fewer than k rows of the chunk.
            let reach = end.min(at + self.k.saturating_sub(1));
            let joined = copy_rows(&[(*origin, tail), (at, &rows)], *origin, reach, self.w);
            self.rows(&joined, *origin);
        }
        if self.next >= self.out_h as usize {
            return;
        }
        if tail.is_none() || self.first() >= at {
            self.rows(&rows, at);
            if self.next >= self.out_h as usize {
                return;
            }
        }
        // The rows the next preview row needs, up to the chunk's end.
        let first = self.first().min(end);
        let parts: Vec<(usize, &Plates)> = match &tail {
            Some((origin, tail)) => vec![(*origin, tail), (at, &rows)],
            None => vec![(at, &rows)],
        };
        let from = first.max(parts.first().map_or(at, |(origin, _)| *origin));
        self.held = Some((from, copy_rows(&parts, from, end, self.w)));
    }

    /// The first raster row the next preview row needs (0 above the raster).
    fn first(&self) -> usize {
        usize::try_from((self.k * self.next) as i64 + self.d).unwrap_or(0)
    }

    /// Preview rows from `self.next` whose raster rows are in `plates` with the first row `origin`
    /// (or outside the raster).
    pub(crate) fn rows(&mut self, plates: &Plates, origin: usize) {
        if O::PLANES {
            self.plane_rows(&[(origin, plates)]);
            return;
        }
        let (k, w, h, d, row) = (self.k, self.w, self.h, self.d, self.row);
        let blocks = Blocks { w, h, k, d };
        let end = origin + plates.height as usize;
        let inked: Vec<(&Samples, Equivalent)> = plates
            .planes
            .iter()
            .filter_map(|p| p.equivalent.map(|e| (&p.samples, Equivalent(e))))
            .collect();
        let all = all_samples(plates);
        let alpha = self.alpha;
        let mut sums = vec![0u32; row];
        let mut counts = vec![0u32; row];
        let mut lines: Vec<Vec<u8>> = vec![vec![0u8; row]; inked.len()];
        let mut ink_lines: Vec<Vec<u8>> = vec![vec![0u8; row]; if alpha { inked.len() } else { 0 }];
        let mut any = vec![false; w as usize];
        while self.next < self.out_h as usize {
            if self.cancel.is_cancelled() {
                break;
            }
            let i = self.next;
            // The last raster row of this preview row has arrived (or is outside the raster).
            let last = (k * i + k - 1) as i64 + d;
            if last >= 0 && last < i64::from(h) && last >= end as i64 {
                break;
            }
            let (cmyk_row, ink_row, alpha_row) = self.out.row(i);
            if let Some(alpha_row) = alpha_row {
                coverage_row(
                    &all,
                    w,
                    h,
                    k,
                    d,
                    i,
                    origin,
                    &mut any,
                    &mut counts,
                    alpha_row,
                );
            }
            for (p, ((samples, _), line)) in inked.iter().zip(lines.iter_mut()).enumerate() {
                let Some(ink_line) = ink_lines.get_mut(p) else {
                    blocks.plane_average(samples, origin, i, &mut sums, line);
                    continue;
                };
                blocks.plane_sums(samples, origin, i, &mut sums);
                on_paper(&sums, k, line);
                for ((dst, &sum), &n) in ink_line.iter_mut().zip(&sums).zip(&counts) {
                    *dst = mean(sum, n);
                }
            }
            if let Some(out) = cmyk_row {
                composite_row8(&with_equivalents(&lines, &inked), out);
            }
            if let Some(ink_row) = ink_row {
                composite_row8(&with_equivalents(&ink_lines, &inked), ink_row);
            }
            self.out.done(i);
            self.next += 1;
        }
    }

    /// The open group averaged; what stays open is its tail, the rows the next preview row needs.
    fn close_group(&mut self) {
        let open = std::mem::take(&mut self.open);
        self.open_bytes = 0;
        let parts: Vec<(usize, &Plates)> = open.iter().map(|(at, rows)| (*at, rows)).collect();
        self.plane_rows(&parts);
        let (Some((first, _)), Some((last, rows))) = (parts.first(), parts.last()) else {
            return;
        };
        let end = last + rows.height as usize;
        let from = self.first().max(*first);
        if self.next < self.out_h as usize && from < end {
            self.open = vec![(from, copy_rows(&parts, from, end, self.w))];
        }
    }

    /// The rows of [`Composer::rows`] for a consumer of planes ([`Out::PLANES`]) from raster rows
    /// in consecutive `parts`, each with its first row: every plane, the shared buffer last,
    /// averaged by the calls the composite uses and lent to the functions of
    /// [`Composer::with_beside`]. The preview rows are cut into one contiguous run
    /// per thread; what a helper that did not start leaves, the calling thread does.
    fn plane_rows(&mut self, parts: &[(usize, &Plates)]) {
        /// Under this share of a group the threads are not worth starting.
        const WORTH: usize = 8;
        let blocks = Blocks {
            w: self.w,
            h: self.h,
            k: self.k,
            d: self.d,
        };
        let (row, next, out_h) = (self.row, self.next, self.out_h as usize);
        let (Some((start, head)), Some((last, rows))) = (parts.first(), parts.last()) else {
            return;
        };
        // Preview row i is complete with raster row k * i + d + k - 1, which is inside the raster.
        let end = (last + rows.height as usize) as i64;
        let ready = usize::try_from((end - blocks.d).div_euclid(blocks.k as i64)).unwrap_or(0);
        let ready = ready.min(out_h);
        if ready <= next {
            return;
        }
        let size: usize = parts.iter().map(|(_, rows)| bytes(rows)).sum();
        let workers = if size < self.group / WORTH {
            1
        } else {
            self.threads.min(ready - next)
        };
        let run = (ready - next).div_ceil(workers);
        let sources: Vec<(usize, usize, Vec<&Samples>)> = parts
            .iter()
            .map(|(at, rows)| (*at, at + rows.height as usize, all_samples(rows)))
            .collect();
        let cancel = &self.cancel;
        let beside = self.beside;
        let average = |first: usize, planes: &mut [&mut [u8]]| {
            let mut sums = vec![0u32; row];
            // The rows lent to `beside` that the raster is too narrow or too short for.
            let mut scratch = Vec::new();
            for (n, i) in (first..ready).take(run).enumerate() {
                if cancel.is_cancelled() {
                    return;
                }
                let mut fill = |origin: usize, samples: &[&Samples]| {
                    let count = samples.len().min(planes.len());
                    let (means, others) = planes.split_at_mut(count);
                    for (p, (samples, plane)) in samples.iter().zip(means).enumerate() {
                        if let Some(line) = plane.get_mut(n * row..(n + 1) * row) {
                            blocks.plane_average(samples, origin, i, &mut sums, line);
                        }
                        // The functions, on the same rows while they are in the cache.
                        if beside.is_empty() {
                            continue;
                        }
                        let Samples::U8(samples) = samples else {
                            continue;
                        };
                        let ink = head.planes.get(p).map(|plane| &plane.name);
                        blocks.lend(samples, origin, i, row, &mut scratch, |rows| {
                            let lent = BlockRow { ink, rows };
                            let sets = others.chunks_mut(count);
                            for (function, set) in beside.iter().zip(sets) {
                                let line = set
                                    .get_mut(p)
                                    .and_then(|plane| plane.get_mut(n * row..(n + 1) * row));
                                if let Some(line) = line {
                                    line.fill(0);
                                    function(&lent, line);
                                }
                            }
                        });
                    }
                };
                let raster = blocks.raster_rows(i);
                let within = sources
                    .iter()
                    .find(|(at, end, _)| *at <= raster.start && raster.end <= *end);
                if let Some((at, _, samples)) = within {
                    fill(*at, samples);
                } else {
                    let from = raster.start.max(*start);
                    let joined = copy_rows(parts, from, raster.end, blocks.w);
                    fill(from, &all_samples(&joined));
                }
            }
        };
        let runs = Mutex::new((next..).step_by(run).zip(self.out.planes(next..ready, run)));
        let work = || {
            loop {
                let taken = runs.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((first, mut planes)) = taken else {
                    return;
                };
                average(first, &mut planes);
            }
        };
        if workers == 1 {
            work();
        } else {
            // The helpers take the calling thread's priority class.
            let class = ifpdf_host::ThreadClass::current();
            let helper = || {
                class.apply();
                work();
            };
            std::thread::scope(|scope| {
                for _ in 1..workers {
                    if std::thread::Builder::new()
                        .spawn_scoped(scope, helper)
                        .is_err()
                    {
                        break;
                    }
                }
                work();
            });
        }
        self.next = ready;
    }

    /// The last open group is averaged ([`Composer::with_threads`]), and the rows to which no raster
    /// rows arrived go to the consumer as paper (polling the cancel flag per row, as
    /// [`Composer::feed`] does); the consumer and the [`NO_EQUIVALENT`] warnings.
    pub fn into_out(mut self) -> (O, Vec<Warning>) {
        if O::PLANES {
            self.close_group();
            let rows = self.next..self.out_h as usize;
            for buffer in self.out.planes(rows, 1).into_iter().flatten() {
                if self.cancel.is_cancelled() {
                    break;
                }
                buffer.fill(0);
            }
            return (self.out, self.warnings);
        }
        while self.next < self.out_h as usize && !self.cancel.is_cancelled() {
            let (cmyk, ink, alpha) = self.out.row(self.next);
            for buffer in [cmyk, ink, alpha].into_iter().flatten() {
                buffer.fill(0);
            }
            self.out.done(self.next);
            self.next += 1;
        }
        (self.out, self.warnings)
    }
}

/// Plane rows with their equivalents — the input of `composite_row8`.
fn with_equivalents<'a>(
    lines: &'a [Vec<u8>],
    inked: &[(&Samples, Equivalent)],
) -> Vec<(&'a [u8], Equivalent)> {
    lines
        .iter()
        .zip(inked)
        .map(|(line, (_, e))| (line.as_slice(), *e))
        .collect()
}

/// The alpha row: the subpixels of a block where at least one plane is > 0; their count is in
/// `sums`.
#[allow(clippy::too_many_arguments)]
fn coverage_row(
    planes: &[&Samples],
    w: u32,
    h: u32,
    k: usize,
    d: i64,
    i: usize,
    origin: usize,
    any: &mut [bool],
    sums: &mut [u32],
    out: &mut [u8],
) {
    let width = w as usize;
    let area = (k * k) as u32;
    sums.fill(0);
    for j in 0..k {
        let Some(r) = source_row(h, k, d, i, j).and_then(|r| r.checked_sub(origin)) else {
            continue;
        };
        let base = r * width;
        any.fill(false);
        for plane in planes {
            match plane {
                Samples::U8(v) => {
                    let src = v.get(base..base + width).unwrap_or_default();
                    for (hit, &s) in any.iter_mut().zip(src) {
                        *hit |= s > 0;
                    }
                }
                Samples::U16(v) => {
                    let src = v.get(base..base + width).unwrap_or_default();
                    for (hit, &s) in any.iter_mut().zip(src) {
                        *hit |= s >> 8 > 0;
                    }
                }
            }
        }
        for (x, sum) in sums.iter_mut().enumerate() {
            for c in 0..k {
                if any.get(k * x + c).copied().unwrap_or(false) {
                    *sum += 1;
                }
            }
        }
    }
    for (dst, &n) in out.iter_mut().zip(sums.iter()) {
        *dst = ((n * 255 + area / 2) / area).min(255) as u8;
    }
}
