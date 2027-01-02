//! Stack of buffers: page, groups (ISO 32000-2 11.4), soft masks (11.5), output.
//!
//! **Memory.** The page buffer is full planes (C, M, Y, K, spot colourants, alpha): these are the
//! plates, output is in place. A group or mask buffer creates a row on first touch (lazy backdrop,
//! R12): a non-isolated group copies the parent's row into it, the knockout snapshot is not stored
//! but read from the parent — the parent does not change while the group is open. Memory and work
//! — by touched rows.

use crate::depth::{D8, Depth, Sample};
use crate::fixed::{Chan, PlaneSet};
use crate::mode::{Layout, Mode};
use crate::pixel::{Ctx, Set, blended};
use crate::rules::Rules;
use crate::span::{self, Scratch, Span};
use crate::work::{Error, GS_ERRORS, NON_SEPARABLE, Rect, Work, filled, reserve, zeros};

/// The source colour: one for all pixels or per pixel (`channels` values per point, starting at
/// `x0` of the call).
#[derive(Clone, Copy, Debug)]
pub enum Ink<'a, D: Depth = D8> {
    Const(&'a [D::S]),
    Row(&'a [D::S]),
}

/// The drawn overprint channels and the flag 'OPM 1 applies'.
#[derive(Clone, Copy, Debug)]
pub struct Drawn<'a> {
    pub channels: &'a [bool],
    pub opm1: bool,
    /// A fill or stroke of an outline, a glyph: for overprint in a 16-bit knockout group —
    /// [`Rules::knockout_overprint16`]. Shading and an image (`false`) gs marks by the common rule
    /// relative to BD.
    ///
    pub flat: bool,
}

/// Composing a gs group in `CompatibleOverprint` mode.
#[derive(Clone, Copy, Debug)]
enum Co<'a> {
    /// Text group `TK` with `op` (error O8): the set of drawn channels of the last application.
    Text(Drawn<'a>),
    /// Nested group of a Type 3 glyph drawing operation without a cache (error O9).
    Glyph(Drawn<'a>),
    /// Image group with `op` under a mask: the object's set of drawn channels; `gs_co` — gs
    /// error O12 applies to the group ([`Rules::gs_image_co`]).
    Image { drawn: Drawn<'a>, gs_co: bool },
}

/// An object to mark: the colour in the top buffer's space (colourant for CMYK and spot colourants,
/// as is for RGB and Gray), alpha, shape (`⌊255·shape + ½⌋`), mode and overprint
/// (`CompatibleOverprint`).
#[derive(Clone, Copy, Debug)]
pub struct Source<'a, D: Depth = D8> {
    pub ink: Ink<'a, D>,
    pub alpha: D::S,
    pub shape: D::S,
    pub mode: Mode,
    pub overprint: Option<Drawn<'a>>,
}

/// Group parameters: isolated, knockout, group alpha, mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params<D: Depth = D8> {
    pub isolated: bool,
    pub knockout: bool,
    pub alpha: D::S,
    pub mode: Mode,
}

/// The page group (ISO 32000-2 11.4.7): knockout by `/K` and the process channels (CMYK 4, RGB 3,
/// Gray 1). Always isolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageGroup {
    pub knockout: bool,
    pub process: u8,
}

/// Conversion of the buffer's process channels between spaces: `src` — `from` values
/// per point (gray and RGB as they are, CMYK — colourant), `dst` — `to` values.
pub trait Convert<S = u8> {
    fn convert(&mut self, from: u8, to: u8, src: &[S], dst: &mut [S]);
}

/// A ready soft mask: the values after `/TR` inside the box and outside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask<D: Depth = D8> {
    frame: Rect,
    rows: Blocks<Option<Box<[D::S]>>>,
    untouched: D::S,
    outside: D::S,
    bytes: u64,
}

impl<D: Depth> Mask<D> {
    /// The mask value μ = T[m] at a pixel.
    pub fn value(&self, x: u32, y: u32) -> D::S {
        if !self.frame.contains(x, y) {
            return self.outside;
        }
        match self.rows.row(y - self.frame.y0) {
            Some(r) => r
                .get((x - self.frame.x0) as usize)
                .copied()
                .unwrap_or(self.untouched),
            _ => self.untouched,
        }
    }

    /// The mask box.
    pub fn frame(&self) -> Rect {
        self.frame
    }

    /// The mask memory in bytes (already counted in [`Work`] at construction).
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Free the mask: return its memory to the count.
    pub fn release(self, work: &mut Work) {
        work.free(self.bytes);
    }

    /// The alpha of an object (group) `alpha` under a mask at a pixel: π = M(A, μ) inside the box.
    /// Outside the box at 16 bits gs takes the 8-bit formula on 16-bit numbers (error O2): t
    /// = A·μ + 32768, π = ⌊(t + ⌊t/256⌋)/256⌋ mod 65536; by the standard (ISO 32000-1 11.6.5.2) —
    /// M₁₆(A, μ). `differs[1]` — pixels where the formulas give different results (while the error
    /// is off).
    pub(crate) fn pi(
        &self,
        alpha: D::S,
        x: u32,
        y: u32,
        rules: &Rules,
        differs: &mut [u64; GS_ERRORS],
    ) -> D::S {
        let mu = self.value(x, y);
        let standard = D::S::of(D::mul(alpha.get(), mu.get(), rules));
        if !D::SIXTEEN || self.frame.contains(x, y) {
            return standard;
        }
        let t = i64::from(alpha.get()) * i64::from(mu.get()) + 32768;
        let gs = D::S::of((((t + (t >> 8)) >> 8) & 0xffff) as i32);
        if rules.gs_mask_outside {
            return gs;
        }
        if gs != standard {
            differs[1] += 1;
        }
        standard
    }
}

/// Add the count of 16-bit gs errors to [`Work`].
fn add_differs(work: &mut Work, differs: &[u64; GS_ERRORS]) {
    for (w, d) in work.gs_differs.iter_mut().zip(differs) {
        *w = w.saturating_add(*d);
    }
}

/// Add to [`Work`] the counts of the fast path (`span::mark`): gs errors O4 (overprint at 16
/// bits), O13 (SoftLight 16 bits) and the Ts8 points.
fn add_counts(work: &mut Work, counts: span::Counts) {
    for (slot, n) in [(3, counts.o4), (12, counts.o13)] {
        if let Some(w) = work.gs_differs.get_mut(slot) {
            *w = w.saturating_add(n);
        }
    }
    add_luminosity_differs(work, counts.ts8);
}

/// Add to [`Work`] the Ts8 points (non-separable modes per ISO, [`Work::luminosity_differs`]).
fn add_luminosity_differs(work: &mut Work, n: u64) {
    work.luminosity_differs = work.luminosity_differs.saturating_add(n);
}

/// More ink is the less of an additive value and the greater of a colourant's; more light the other
/// way round.
fn less_is_more(layout: Layout, channel: usize, light: bool) -> bool {
    (layout.additive() && channel < usize::from(layout.process)) != light
}

fn further<S: Sample>(old: S, new: S, less: bool) -> bool {
    match less {
        true => old.get() < new.get(),
        false => old.get() > new.get(),
    }
}

/// The parent's shape after composing a group pixel; `None` — does not change.
/// At 8 bits (as gs) — only for a composed pixel: for a knockout parent — the group shape f′,
/// for the others — Union(f_P, f′). At 16 bits per the standard — for a composed pixel
/// Union(f_P, f′) = U₁₆ for any parent (ISO 32000-1 §11.3.7.3, §11.4.8: f_g_i = Union(f_g_{i−1},
/// f_s_i)). gs at 16 bits (error O5) — 'or': 65535 if at least one of the shapes f_P, f′ is not 0,
/// otherwise 0; for any parent at π ≠ 0, also for a skipped pixel (if f′ ≠ 0).
///
///
fn parent_shape<D: Depth>(
    (f_p, f, pi): (i32, i32, i32),
    composed: bool,
    knockout: bool,
    rules: &Rules,
    differs: &mut [u64; GS_ERRORS],
) -> Option<D::S> {
    if !D::SIXTEEN {
        return composed.then(|| {
            if knockout {
                D::S::of(f)
            } else {
                D::S::of(D::union(f_p, f, rules))
            }
        });
    }
    let standard = composed.then(|| D::S::of(D::union(f_p, f, rules)));
    let gs = (pi != 0 && (composed || f != 0))
        .then(|| D::S::of(if f_p != 0 || f != 0 { 65535 } else { 0 }));
    if rules.gs_parent_shape {
        return gs;
    }
    let old = D::S::of(f_p);
    if gs.unwrap_or(old) != standard.unwrap_or(old) {
        differs[4] += 1;
    }
    standard
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind<D: Depth> {
    Base,
    Group(Params<D>),
    Mask { outside: D::S },
}

/// Initial content of a buffer row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Init<S> {
    /// Zeros: colourant 0, alpha 0.
    Zero,
    /// Mask with `/BC`: grey `g`, alpha `MAX`.
    Gray(S),
    /// Copy of the parent.
    Parent,
    /// Initial backdrop of the knockout parent.
    ParentInitial,
}

/// Rows of the finished mask (`None` — the row is not touched).
type MaskRows<S> = Blocks<Option<Box<[S]>>>;

struct Row<S> {
    data: Box<[S]>,
    lo: u32,
    hi: u32,
    /// What lies under the level in this row.
    beneath: Beneath,
}

/// Where a level takes the initial content of a row from. Nothing below an open level changes, so
/// the row keeps the answer of the one walk that made it ([`beneath`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beneath {
    /// Zeros: colourant 0, alpha 0.
    Nothing,
    /// The initial content of the level with this index.
    Initial(u32),
    /// The row of the level with this index.
    Row(u32),
}

/// What the rows of a frame hold, by blocks of [`BLOCK`] rows, the last one shorter. A block is made
/// for the first row that needs it, the table for the first block: a frame that nothing touches
/// costs nothing for its height.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Blocks<T> {
    table: Vec<Option<Box<[T]>>>,
    /// Rows of the frame.
    height: u32,
}

/// The rows of a block: the bits of a column of one are a word.
const BLOCK: u32 = 64;

impl<T> Blocks<T> {
    fn new(height: u32) -> Blocks<T> {
        Blocks {
            table: Vec::new(),
            height,
        }
    }

    /// No block is made.
    fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    fn block(&self, row: u32) -> Option<&[T]> {
        self.table.get((row / BLOCK) as usize)?.as_deref()
    }

    /// The block of `row`, a row of the frame, made where it is not: `len` values of `fill` for the
    /// rows it holds. What is made goes to `work` before its allocation, and to `bytes`.
    fn make(
        &mut self,
        row: u32,
        len: impl Fn(u32) -> u64,
        fill: impl FnMut() -> T,
        (bytes, work): (&mut u64, &mut Work),
    ) -> Result<&mut [T], Error> {
        let mut count = |n: u64| {
            work.alloc(n)?;
            *bytes += n;
            Ok(())
        };
        if self.table.is_empty() {
            let blocks = self.height.div_ceil(BLOCK);
            count(u64::from(blocks) * std::mem::size_of::<Option<Box<[T]>>>() as u64)?;
            self.table = filled(blocks as usize, || None)?;
        }
        let first = row - row % BLOCK;
        let Some(slot) = self.table.get_mut((row / BLOCK) as usize) else {
            return Err(Error::Order("a row outside its frame"));
        };
        let block = match slot.take() {
            Some(block) => block,
            None => {
                let len = len(BLOCK.min(self.height - first));
                count(len.saturating_mul(std::mem::size_of::<T>() as u64))?;
                filled(usize::try_from(len).unwrap_or(usize::MAX), fill)?.into_boxed_slice()
            }
        };
        Ok(slot.insert(block))
    }
}

impl<T> Blocks<Option<T>> {
    fn row(&self, row: u32) -> Option<&T> {
        self.block(row)?.get((row % BLOCK) as usize)?.as_ref()
    }

    fn row_mut(&mut self, row: u32) -> Option<&mut T> {
        let block = self.table.get_mut((row / BLOCK) as usize)?.as_mut()?;
        block.get_mut((row % BLOCK) as usize)?.as_mut()
    }

    fn put(&mut self, row: u32, value: T, count: (&mut u64, &mut Work)) -> Result<(), Error> {
        let block = self.make(row, u64::from, || None, count)?;
        if let Some(slot) = block.get_mut((row % BLOCK) as usize) {
            *slot = Some(value);
        }
        Ok(())
    }

    /// The rows there are, from the top.
    fn rows(&self) -> impl Iterator<Item = (u32, &T)> {
        let blocks = (0..).step_by(BLOCK as usize).zip(&self.table);
        blocks
            .filter_map(|(first, block)| Some((first..).zip(block.as_deref()?)))
            .flatten()
            .filter_map(|(row, value)| Some((row, value.as_ref()?)))
    }
}

enum Store<S> {
    /// Full planes (page).
    Planes(Vec<Vec<S>>),
    /// Rows by touch (groups, masks).
    Rows(Blocks<Option<Row<S>>>),
}

struct Level<D: Depth> {
    kind: Kind<D>,
    frame: Rect,
    layout: Layout,
    isolated: bool,
    knockout: bool,
    shape: bool,
    ag: bool,
    init: Init<D::S>,
    store: Store<D::S>,
    bytes: u64,
    /// 'After mask': an object at this level is applied in a graphics state with a soft mask
    /// (`/SMask` is a dictionary), and it has no mask buffer — gs at 16 bits puts it in an implicit
    /// group of one object: in a knockout group — by the common rule relative to BD, not by the
    /// knockout formulas, the a_g plane is `U₁₆` (accumulation of a_g of a knockout group — O6).
    /// Set by [`Stack::pop_group`] with a mask and [`Stack::mask_state`].
    ///
    after_mask: bool,
    /// Nested glyph group of Type 3 (gs error O9, [`Stack::push_glyph_group`]): overprint inside —
    /// undrawn channels are a copy of the backdrop, without keeping 'colourant × alpha'.
    ///
    glyph: bool,
    /// The alpha and the mask of the group are its shape ([`Stack::alpha_is_shape`]).
    alpha_shape: bool,
    /// Coverage of the group's applications over the whole page ([`Stack::set_cover`]): the band
    /// stack takes it from phase A; `None` — coverage by its own rows.
    cover: Option<Rect>,
    /// A bit for each pixel of the frame, set where its object paints it in part
    /// ([`Stack::mark_noted`]); empty until the first.
    part: Blocks<u64>,
}

impl<D: Depth> Level<D> {
    /// The word of the block of row `y` and the bit in it that a pixel has in [`Level::part`].
    fn part_at(&self, x: u32, y: u32) -> Option<(usize, u64)> {
        let (dx, dy) = (x - self.frame.x0, (y - self.frame.y0) % BLOCK);
        let at = u64::from(dy) * u64::from(self.frame.width()) + u64::from(dx);
        Some((usize::try_from(at / 64).ok()?, 1 << (at % 64)))
    }

    /// Note the pixels [x0, x1) of row y, which lie in the frame, as painted in part.
    fn note_part(&mut self, y: u32, (x0, x1): (u32, u32), work: &mut Work) -> Result<(), Error> {
        let width = u64::from(self.frame.width());
        let words = |rows: u32| (u64::from(rows) * width).div_ceil(64);
        let count = (&mut self.bytes, work);
        let mut part = std::mem::replace(&mut self.part, Blocks::new(self.frame.height()));
        let block = part.make(y - self.frame.y0, words, || 0, count)?;
        for x in x0..x1 {
            if let Some((at, bit)) = self.part_at(x, y)
                && let Some(word) = block.get_mut(at)
            {
                *word |= bit;
            }
        }
        self.part = part;
        Ok(())
    }

    fn in_part(&self, x: u32, y: u32) -> bool {
        let Some(block) = self.part.block(y - self.frame.y0) else {
            return false;
        };
        self.part_at(x, y)
            .and_then(|(at, bit)| Some(block.get(at)? & bit != 0))
            .unwrap_or(false)
    }

    fn channels(&self) -> usize {
        self.layout.channels()
    }

    fn planes(&self) -> usize {
        self.channels() + 1 + usize::from(self.shape) + usize::from(self.ag)
    }

    fn shape_plane(&self) -> Option<usize> {
        self.shape.then(|| self.channels() + 1)
    }

    fn ag_plane(&self) -> Option<usize> {
        self.ag
            .then(|| self.channels() + 1 + usize::from(self.shape))
    }

    fn has_row(&self, y: u32) -> bool {
        match &self.store {
            Store::Planes(_) => true,
            Store::Rows(rows) => rows.row(y - self.frame.y0).is_some(),
        }
    }

    /// Planes of row `y` for writing (the row must be created).
    fn row_mut(&mut self, y: u32) -> Option<PlaneSet<'_, D::S>> {
        let w = self.frame.width() as usize;
        let yy = (y.checked_sub(self.frame.y0)?) as usize;
        match &mut self.store {
            Store::Planes(planes) => PlaneSet::collect(
                planes.len(),
                planes.iter_mut().map(|p| p.get_mut(yy * w..(yy + 1) * w)),
            ),
            Store::Rows(rows) => {
                let row = rows.row_mut(y - self.frame.y0)?;
                let planes = row.data.chunks_exact_mut(w.max(1));
                PlaneSet::collect(planes.len(), planes.map(Some))
            }
        }
    }

    /// Plane of row `y` for reading.
    fn row_plane(&self, y: u32, p: usize) -> Option<&[D::S]> {
        let w = self.frame.width() as usize;
        let yy = (y.checked_sub(self.frame.y0)?) as usize;
        match &self.store {
            Store::Planes(planes) => planes.get(p)?.get(yy * w..(yy + 1) * w),
            Store::Rows(rows) => (rows.row(y - self.frame.y0)?.data).get(p * w..(p + 1) * w),
        }
    }

    fn touch(&mut self, y: u32, lo: u32, hi: u32) {
        if let Store::Rows(rows) = &mut self.store
            && let Some(row) = rows.row_mut(y - self.frame.y0)
        {
            if row.lo >= row.hi {
                row.lo = lo;
                row.hi = hi;
            } else {
                row.lo = row.lo.min(lo);
                row.hi = row.hi.max(hi);
            }
        }
    }
}

/// The compositor's buffer stack of one page; `D` is the bit depth.
pub struct Stack<D: Depth = D8> {
    page: Rect,
    levels: Vec<Level<D>>,
    /// The base buffer was created by a mark (not by opening a group); `None` — not yet.
    base_by_mark: Option<bool>,
    page_group: bool,
    rules: Rules,
    /// Scratch vectors of the marking fast path (V5).
    scratch: Scratch<D::S>,
    /// The initial backdrop of a knockout group on a span, reused by marks and composing: it
    /// grows to the longest span of the buffer and lives with the stack.
    backdrop: Strip<D::S>,
    /// The result alphas of the knockout Normal span, reused as [`Stack::backdrop`].
    knockout_alpha: Vec<i32>,
    /// The pixels under a mark painted in part ([`Stack::mark_part`]).
    under: Strip<D::S>,
    /// The marking fast path (V5) of a non-knockout buffer, the opaque Normal span and the
    /// overprint span included; `false` — the pixel path only (a test of path equality).
    ///
    mark_span: bool,
    /// The marking fast path into a knockout non-isolated group (A8 of step 5v); `false` — the
    /// pixel path only (a test of path equality).
    knockout_span: bool,
    /// The composing fast path of a non-isolated Normal group with alpha 1 without a mask onto a
    /// non-knockout parent (A8 of step 5v); `false` — the pixel path only.
    group_span: bool,
    /// Frequent composing cases — by the row functions `compose_row_normal` and
    /// `compose_row_knockout`; `false` — only the general `compose` loop (a test of path equality).
    ///
    row_paths: bool,
}

/// Colour and alpha planes of span `[x0, x1)` of the row: `len` values per plane.
struct Strip<S> {
    data: Vec<S>,
    len: usize,
}

impl<S: Sample> Strip<S> {
    /// Zeros for `planes` planes of `len` values in the same storage: it grows to the longest span
    /// and is kept. OS refusal of memory — `Limit` `memory` (R12).
    fn reset(&mut self, planes: usize, len: usize) -> Result<(), Error> {
        let need = planes.saturating_mul(len);
        self.data.clear();
        reserve(&mut self.data, need)?;
        self.data.resize(need, S::default());
        self.len = len;
        Ok(())
    }

    fn plane_mut(&mut self, p: usize) -> &mut [S] {
        let len = self.len;
        self.data.get_mut(p * len..(p + 1) * len).unwrap_or(&mut [])
    }

    fn get(&self, p: usize, i: usize) -> S {
        self.data.get(p * self.len + i).copied().unwrap_or_default()
    }

    fn plane(&self, p: usize) -> &[S] {
        self.data
            .get(p * self.len..(p + 1) * self.len)
            .unwrap_or(&[])
    }
}

/// The levels of a walk ([`beneath`]) that the price of a row covers; each past them counts one
/// sample, for a level takes about 1 ns.
const LEVELS: u64 = 64;

/// Where row `y` of a level over `below` starts from, by its `init`, and the levels walked to it:
/// the nearest one that has the row or an initial content of its own.
fn beneath<D: Depth>(below: &[Level<D>], init: Init<D::S>, y: u32) -> (Beneath, u64) {
    let mut init = init;
    let mut walked = 0;
    for (at, level) in below.iter().enumerate().rev() {
        // With the rows made since its opening, or as it was at it.
        let now = match init {
            Init::Parent => true,
            Init::ParentInitial => false,
            Init::Zero | Init::Gray(_) => break,
        };
        walked += 1;
        #[cfg(test)]
        tests::WALKED.with(|n| n.set(n.get() + 1));
        if now && (y < level.frame.y0 || y >= level.frame.y1) {
            break;
        }
        if now && level.has_row(y) {
            return (Beneath::Row(at as u32), walked);
        }
        if let Init::Gray(_) = level.init {
            return (Beneath::Initial(at as u32), walked);
        }
        init = level.init;
    }
    (Beneath::Nothing, walked)
}

/// Read what [`beneath`] found, in a row span of zeros (colour and alpha).
fn read_beneath<D: Depth>(
    below: &[Level<D>],
    beneath: Beneath,
    (y, x0): (u32, u32),
    out: &mut Strip<D::S>,
) {
    let (at, row) = match beneath {
        Beneath::Nothing => return,
        Beneath::Initial(at) => (at, false),
        Beneath::Row(at) => (at, true),
    };
    let Some(level) = below.get(at as usize) else {
        return;
    };
    if !row {
        read_gray(level, y, x0, out);
        return;
    }
    let (lo, hi) = clip(level.frame, y, x0, out.len);
    let off = (x0 + lo as u32 - level.frame.x0) as usize;
    // The row of a group is one piece of memory: it is found once for its planes.
    let w = level.frame.width() as usize;
    let held = match &level.store {
        Store::Planes(_) => None,
        Store::Rows(rows) => rows.row(y - level.frame.y0),
    };
    for p in 0..=level.channels() {
        let src = match held {
            Some(row) => row.data.get(p * w..(p + 1) * w),
            None => level.row_plane(y, p),
        };
        if let (Some(src), Some(dst)) = (src, out.plane_mut(p).get_mut(lo..hi))
            && let Some(src) = src.get(off..off + (hi - lo))
        {
            dst.copy_from_slice(src);
        }
    }
}

/// The gray initial content of a mask in a row span of zeros.
fn read_gray<D: Depth>(level: &Level<D>, y: u32, x0: u32, out: &mut Strip<D::S>) {
    let Init::Gray(g) = level.init else {
        return;
    };
    let (lo, hi) = clip(level.frame, y, x0, out.len);
    for (plane, value) in [(0, g), (level.channels(), D::S::MAX)] {
        if let Some(plane) = out.plane_mut(plane).get_mut(lo..hi) {
            plane.fill(value);
        }
    }
}

/// The part of span `[x0, x0 + len)` of row `y` inside the frame — span indices.
fn clip(frame: Rect, y: u32, x0: u32, len: usize) -> (usize, usize) {
    if y < frame.y0 || y >= frame.y1 {
        return (0, 0);
    }
    let a = frame.x0.max(x0);
    let b = frame.x1.min(x0.saturating_add(len as u32));
    if a >= b {
        (0, 0)
    } else {
        ((a - x0) as usize, (b - x0) as usize)
    }
}

/// Bytes for `samples` samples of depth `D`.
fn sample_bytes<D: Depth>(samples: u64) -> u64 {
    samples.saturating_mul(std::mem::size_of::<D::S>() as u64)
}

impl Stack<D8> {
    /// The page buffer `page` (usually `0, 0, width, height`) with channels `layout` (process ones
    /// — by the page group) and the page group, if there is one. The rules are [`Rules::ENGINE`];
    /// at 8 bits it differs from [`Rules::GS`] only by O8–O12 (in the stack — O8,
    /// [`Stack::pop_text_group`] with `Some`, and O12, [`Stack::pop_image_group`]; O9–O11 are
    /// decided by the caller).
    pub fn new(
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        work: &mut Work,
    ) -> Result<Stack, Error> {
        Stack::with_rules(page, layout, page_group, Rules::ENGINE, work)
    }

    /// The same with a rule set (fallbacks A2).
    pub fn with_rules(
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Stack, Error> {
        Stack::with_depth(page, layout, page_group, rules, work)
    }
}

impl<D: Depth> Stack<D> {
    /// A page buffer of bit depth `D` with a rule set.
    pub fn with_depth(
        page: Rect,
        layout: Layout,
        page_group: Option<PageGroup>,
        rules: Rules,
        work: &mut Work,
    ) -> Result<Stack<D>, Error> {
        let mut layout = layout;
        if let Some(g) = page_group {
            layout.process = g.process;
        }
        if !matches!(layout.process, 1 | 3 | 4) {
            return Err(Error::Order("process colourant count is not 1, 3 or 4"));
        }
        let planes = layout.channels() + 1;
        let area = page.area();
        let samples = area.saturating_mul(planes as u64);
        let bytes = sample_bytes::<D>(samples);
        work.alloc(bytes)?;
        work.spend(samples)?;
        let plane = usize::try_from(area).map_err(|_| Error::Limit {
            what: "memory",
            need: bytes,
            limit: work.memory_limit,
        })?;
        let store = Store::Planes(
            (0..planes)
                .map(|_| zeros(plane))
                .collect::<Result<Vec<_>, Error>>()?,
        );
        let base = Level {
            kind: Kind::Base,
            frame: page,
            layout,
            isolated: true,
            knockout: page_group.is_some_and(|g| g.knockout),
            shape: false,
            ag: false,
            init: Init::Zero,
            store,
            bytes,
            after_mask: false,
            glyph: false,
            alpha_shape: false,
            cover: None,
            part: Blocks::new(page.height()),
        };
        Ok(Stack {
            page,
            levels: vec![base],
            base_by_mark: if page_group.is_some() {
                Some(false)
            } else {
                None
            },
            page_group: page_group.is_some(),
            rules,
            scratch: Scratch::default(),
            backdrop: Strip {
                data: Vec::new(),
                len: 0,
            },
            knockout_alpha: Vec::new(),
            under: Strip {
                data: Vec::new(),
                len: 0,
            },
            mark_span: true,
            knockout_span: true,
            group_span: true,
            row_paths: true,
        })
    }

    /// The first event of the base buffer: whether it was created by a mark (`Some(true)`)
    /// or by opening a group (`Some(false)`); `None` — no events yet.
    pub fn base_by_mark(&self) -> Option<bool> {
        self.base_by_mark
    }

    /// The page's decision on the first event of the base buffer, given to a band before its
    /// marks: a mark outside the band does not give a decision of its own, and the decision is
    /// read only when a group is composed, after the first event.
    pub fn set_base_by_mark(&mut self, by_mark: bool) {
        self.base_by_mark = Some(by_mark);
    }

    /// The extent of the marks of the top group on the whole page: the stack of a page row band
    /// takes it from whoever sees all rows — the rule O7 'untouched extent pixels' covers the box
    /// of all marks of the group, not only the band rows. Set before closing the group; without it
    /// — the extent by its own rows (the page stack).
    ///
    pub fn set_cover(&mut self, cover: Rect) {
        if let Some(top) = self.levels.last_mut() {
            top.cover = Some(cover);
        }
    }

    /// The page box.
    pub fn page(&self) -> Rect {
        self.page
    }

    /// The number of open groups and masks.
    pub fn depth(&self) -> usize {
        self.levels.len() - 1
    }

    /// The channels of the top buffer.
    pub fn top_layout(&self) -> Layout {
        self.levels.last().map(|l| l.layout).unwrap_or(Layout {
            process: 4,
            spots: 0,
        })
    }

    /// The box of the top buffer.
    pub fn top_frame(&self) -> Rect {
        self.levels.last().map(|l| l.frame).unwrap_or_default()
    }

    /// The top buffer is a knockout group: marking into it again changes nothing (every
    /// object goes onto the group's initial backdrop, ISO 32000-2 11.4.6).
    pub fn top_knockout(&self) -> bool {
        self.levels.last().is_some_and(|l| l.knockout)
    }

    /// The top buffer is a soft mask under construction.
    pub fn in_mask(&self) -> bool {
        self.levels
            .iter()
            .any(|l| matches!(l.kind, Kind::Mask { .. }))
    }

    /// Mark an object onto the segment `[x0, x1)` of row `y` of the top buffer.
    pub fn mark(
        &mut self,
        y: u32,
        x0: u32,
        x1: u32,
        src: &Source<'_, D>,
        work: &mut Work,
    ) -> Result<(), Error> {
        let rules = self.rules;
        let knockout_span = self.knockout_span;
        let Some((top, below)) = self.levels.split_last_mut() else {
            return Err(Error::Order("no buffer"));
        };
        let (lo, hi) = clip(top.frame, y, x0, x1.saturating_sub(x0) as usize);
        if lo >= hi {
            return Ok(());
        }
        if below.is_empty() && self.base_by_mark.is_none() {
            self.base_by_mark = Some(true);
        }
        let planes = top.planes() as u64;
        work.spend((hi - lo) as u64 * (planes + mode_price(src.mode)))?;
        ensure_row(below, top, y, &rules, work)?;
        let n = top.channels();
        let ax0 = x0 + lo as u32;
        let len = hi - lo;
        // Initial backdrop of a knockout non-isolated group — from the parent.
        let bd = if top.knockout && !top.isolated {
            let s = &mut self.backdrop;
            s.reset(n + 1, len)?;
            read_initial(below, top, y, ax0, s);
            Some(&self.backdrop)
        } else {
            None
        };
        let layout = top.layout;
        let knockout = top.knockout;
        let after_mask = D::SIXTEEN && rules.after_mask && top.after_mask;
        let glyph = top.glyph;
        let (shape_p, ag_p) = (top.shape_plane(), top.ag_plane());
        let fx = (ax0 - top.frame.x0) as usize;
        let set = blended(src.mode, layout.process, layout.spots, knockout, &rules);
        let Some(mut row) = top.row_mut(y) else {
            return Err(Error::Order("buffer row is not allocated"));
        };
        // Fast path of a knockout non-isolated group (A8 of step 5v: `B` under transparency — such
        // a group for every object): the backdrop of every object is the group's initial backdrop
        // `bd`, then — computing `Ctx::knockout` by span. Byte for byte equal to the pixel path
        // below (test `knockout_span_equals_pixel`). Zero alpha — by the pixel path (there a pixel
        // without alpha and backdrop stays as before).
        if knockout
            && knockout_span
            && src.overprint.is_none()
            && src.alpha.get() != 0
            && !(D::SIXTEEN && src.mode != Mode::Normal)
            && !after_mask
            && let Some(bd) = bd
        {
            let a_s = src.alpha;
            let ink = |p: usize, i: usize| -> D::S {
                match src.ink {
                    Ink::Const(v) => v.get(p),
                    Ink::Row(v) => v.get((lo + i) * n + p),
                }
                .copied()
                .unwrap_or_default()
            };
            if src.mode == Mode::Normal && rules.knockout_normal && a_s != D::S::MAX {
                // Own Normal formula, like `Ctx::knockout`.
                let as_ = a_s.get();
                let a_r = &mut self.knockout_alpha;
                a_r.clear();
                reserve(a_r, len)?;
                a_r.extend(
                    bd.plane(n)
                        .iter()
                        .map(|&ab| D::knockout_alpha(ab.get(), as_, &rules)),
                );
                let a_r = &*a_r;
                for p in 0..n {
                    let k = span::complement::<D::S>(layout.process, p, &rules);
                    let Some(plane) = row.get_mut(p).and_then(|pl| pl.get_mut(fx..fx + len)) else {
                        continue;
                    };
                    for (i, (px, (&b, &ar))) in plane
                        .iter_mut()
                        .zip(bd.plane(p).iter().zip(a_r))
                        .enumerate()
                    {
                        if ar == 0 {
                            continue;
                        }
                        let ab = bd.get(n, i).get();
                        let (b, sv) = ((b ^ k).get(), (ink(p, i) ^ k).get());
                        *px = D::S::of(D::knockout_px(b, sv, ab, as_, ar)) ^ k;
                    }
                }
                if let Some(plane) = row.get_mut(n).and_then(|pl| pl.get_mut(fx..fx + len)) {
                    for (px, &ar) in plane.iter_mut().zip(a_r) {
                        if ar != 0 {
                            *px = D::S::of(ar);
                        }
                    }
                }
            } else {
                for p in 0..=n {
                    if let Some(plane) = row.get_mut(p).and_then(|pl| pl.get_mut(fx..fx + len)) {
                        plane.copy_from_slice(bd.plane(p).get(..len).unwrap_or(&[]));
                    }
                }
                let span = Span {
                    n,
                    process: layout.process,
                    fx,
                    len,
                    lo,
                    ink: src.ink,
                    alpha: a_s,
                    shape: src.shape,
                    mode: src.mode,
                    set: if src.mode == Mode::Normal {
                        Set::None
                    } else {
                        set
                    },
                    shape_plane: None,
                    ag_plane: None,
                    drawn: None,
                    no_scale: false,
                };
                add_counts(work, span::mark(&mut row, &span, &rules, &mut self.scratch));
            }
            for (plane, v) in [(shape_p, src.shape), (ag_p, a_s)] {
                if let Some(plane) = plane
                    .and_then(|p| row.get_mut(p))
                    .and_then(|pl| pl.get_mut(fx..fx + len))
                {
                    plane.fill(v);
                }
            }
            drop(row);
            top.touch(y, ax0 - top.frame.x0, ax0 - top.frame.x0 + len as u32);
            return Ok(());
        }
        // A grey buffer without spot colourants at 16 bits (gs error O1) — by the pixel
        // path, where the O1 branch is possible: mode not Normal or group alpha and shape planes.
        let gray16 = D::SIXTEEN
            && layout.process == 1
            && layout.spots == 0
            && (src.mode != Mode::Normal || shape_p.is_some() || ag_p.is_some());
        // After mask (`after_mask`) otherwise only knockout and the a_g plane.
        let after_mask_px = after_mask && (knockout || ag_p.is_some());
        // Fast path (V5): byte for byte the same as the pixel one below.
        if self.mark_span && span::fits(knockout) && !gray16 && !after_mask_px {
            let span = Span {
                n,
                process: layout.process,
                fx,
                len,
                lo,
                ink: src.ink,
                alpha: src.alpha,
                shape: src.shape,
                mode: src.mode,
                set,
                shape_plane: shape_p,
                ag_plane: ag_p,
                drawn: src.overprint.map(|d| (d.channels, d.opm1)),
                no_scale: glyph,
            };
            add_counts(work, span::mark(&mut row, &span, &rules, &mut self.scratch));
            drop(row);
            top.touch(y, ax0 - top.frame.x0, ax0 - top.frame.x0 + len as u32);
            return Ok(());
        }
        let mut ctx = Ctx::<D>::new(rules, layout.process, layout.spots);
        ctx.planes = shape_p.is_some() || ag_p.is_some();
        ctx.general_knockout = after_mask;
        ctx.no_scale = glyph;
        let mut c = Chan::<D::S>::new(n);
        let mut s = Chan::<D::S>::new(n);
        let mut bdc = Chan::<D::S>::new(n);
        let drawn = src.overprint.map(|d| (d.channels, d.opm1, d.flat));
        for i in 0..len {
            let x = fx + i;
            for (p, v) in c.iter_mut().enumerate() {
                *v = row
                    .get(p)
                    .and_then(|pl| pl.get(x))
                    .copied()
                    .unwrap_or_default();
            }
            let a_b = row
                .get(n)
                .and_then(|pl| pl.get(x))
                .copied()
                .unwrap_or_default();
            match src.ink {
                Ink::Const(v) => {
                    for (d, &v) in s.iter_mut().zip(v) {
                        *d = v;
                    }
                }
                Ink::Row(v) => {
                    let off = (lo + i) * n;
                    for (k, d) in s.iter_mut().enumerate() {
                        *d = v.get(off + k).copied().unwrap_or_default();
                    }
                }
            }
            let a_s = src.alpha;
            let new_a = if knockout {
                let bd_px = bd.map(|st| {
                    for (p, v) in bdc.iter_mut().enumerate() {
                        *v = st.get(p, i);
                    }
                    st.get(n, i)
                });
                let bdref = bd_px.map(|a| (&*bdc, a));
                ctx.knockout(&mut c, bdref, &s, a_s, src.mode, set, drawn)
            } else if let Some((ch, opm1, _)) = drawn {
                Some(ctx.overprint(&mut c, a_b, &s, a_s, ch, opm1))
            } else {
                Some(ctx.mark(&mut c, a_b, &s, a_s, src.mode, set))
            };
            if let Some(a) = new_a {
                for (p, &v) in c.iter().enumerate() {
                    if let Some(px) = row.get_mut(p).and_then(|pl| pl.get_mut(x)) {
                        *px = v;
                    }
                }
                if let Some(px) = row.get_mut(n).and_then(|pl| pl.get_mut(x)) {
                    *px = a;
                }
            }
            if let Some(px) = shape_p
                .and_then(|p| row.get_mut(p))
                .and_then(|pl| pl.get_mut(x))
            {
                *px = if knockout {
                    src.shape
                } else {
                    D::S::of(D::union_plane(px.get(), src.shape.get(), &rules))
                };
            }
            if let Some(px) = ag_p
                .and_then(|p| row.get_mut(p))
                .and_then(|pl| pl.get_mut(x))
            {
                *px = if knockout && after_mask {
                    // O6: gs accumulates a_g in a knockout group too; per the standard — aₛ.
                    let gs = D::S::of(D::union(px.get(), a_s.get(), &rules));
                    if rules.gs_after_mask_ko {
                        gs
                    } else {
                        if gs != a_s {
                            ctx.differs[5] += 1;
                        }
                        a_s
                    }
                } else if knockout {
                    a_s
                } else if after_mask {
                    D::S::of(D::union(px.get(), a_s.get(), &rules))
                } else {
                    D::S::of(D::union_plane(px.get(), a_s.get(), &rules))
                };
            }
        }
        drop(row);
        add_differs(work, &ctx.differs);
        add_luminosity_differs(work, ctx.lum_differs);
        top.touch(y, ax0 - top.frame.x0, ax0 - top.frame.x0 + len as u32);
        Ok(())
    }

    /// [`Stack::mark`] of pixels that the object paints only in part, so that its opacity there is 0
    /// at one point and full at another: each channel gets of the old value and of the one the mark
    /// gives the further: towards more ink, or, `light`, towards the light, as inside a luminosity
    /// mask. The alpha and the group's own planes are those of the mark. Over an old alpha of 0 there is no old value.
    pub fn mark_part(
        &mut self,
        y: u32,
        x0: u32,
        x1: u32,
        src: &Source<'_, D>,
        light: bool,
        work: &mut Work,
    ) -> Result<(), Error> {
        let rules = self.rules;
        let Some((top, below)) = self.levels.split_last_mut() else {
            return Err(Error::Order("no buffer"));
        };
        let (lo, hi) = clip(top.frame, y, x0, x1.saturating_sub(x0) as usize);
        if lo >= hi {
            return Ok(());
        }
        ensure_row(below, top, y, &rules, work)?;
        let (n, len, layout) = (top.channels(), hi - lo, top.layout);
        work.spend((len as u64).saturating_mul(n as u64 + 1))?;
        let fx = (x0 + lo as u32 - top.frame.x0) as usize;
        self.under.reset(n + 1, len)?;
        if let Some(row) = top.row_mut(y) {
            for p in 0..=n {
                if let Some(old) = row.get(p).and_then(|plane| plane.get(fx..fx + len)) {
                    self.under.plane_mut(p).copy_from_slice(old);
                }
            }
        }
        self.mark(y, x0, x1, src, work)?;
        let Some(mut row) = self.levels.last_mut().and_then(|top| top.row_mut(y)) else {
            return Err(Error::Order("buffer row is not allocated"));
        };
        let alpha = self.under.plane(n);
        for p in 0..n {
            let less = less_is_more(layout, p, light);
            let Some(plane) = row.get_mut(p).and_then(|plane| plane.get_mut(fx..fx + len)) else {
                continue;
            };
            for ((px, &old), a) in plane.iter_mut().zip(self.under.plane(p)).zip(alpha) {
                if a.get() > 0 && further(old, *px, less) {
                    *px = old;
                }
            }
        }
        Ok(())
    }

    /// [`Stack::mark`] of pixels that an object in a group of its own paints in part: the top level
    /// notes them for [`Stack::pop_between`].
    pub fn mark_noted(
        &mut self,
        y: u32,
        x0: u32,
        x1: u32,
        src: &Source<'_, D>,
        work: &mut Work,
    ) -> Result<(), Error> {
        self.mark(y, x0, x1, src, work)?;
        let Some(top) = self.levels.last_mut() else {
            return Err(Error::Order("no buffer"));
        };
        let (lo, hi) = clip(top.frame, y, x0, x1.saturating_sub(x0) as usize);
        if lo >= hi {
            return Ok(());
        }
        top.note_part(y, (x0 + lo as u32, x0 + hi as u32), work)
    }

    /// Open a group with the box `frame` (cropped by the parent's box). `layout` — the
    /// process channels of an isolated group with its own `/CS`; not considered for a
    /// non-isolated one.
    pub fn push_group(
        &mut self,
        frame: Rect,
        p: Params<D>,
        layout: Option<Layout>,
        work: &mut Work,
    ) -> Result<(), Error> {
        let Some(parent) = self.levels.last() else {
            return Err(Error::Order("no buffer"));
        };
        if self.levels.len() == 1 && self.base_by_mark.is_none() {
            self.base_by_mark = Some(false);
        }
        let frame = frame.intersect(&parent.frame);
        let layout = match layout {
            Some(l) if p.isolated => {
                if !matches!(l.process, 1 | 3 | 4) || l.spots != parent.layout.spots {
                    return Err(Error::Order("group channels"));
                }
                l
            }
            _ => parent.layout,
        };
        let init = if p.isolated {
            Init::Zero
        } else if parent.knockout {
            Init::ParentInitial
        } else {
            Init::Parent
        };
        let level = Level {
            kind: Kind::Group(p),
            frame,
            layout,
            isolated: p.isolated,
            knockout: p.knockout,
            shape: parent.shape || parent.knockout,
            ag: !p.isolated,
            init,
            store: Store::Rows(Blocks::new(frame.height())),
            bytes: 0,
            after_mask: false,
            glyph: false,
            alpha_shape: false,
            cover: None,
            part: Blocks::new(frame.height()),
        };
        self.push_level(level, work)
    }

    /// Open a nested group of a painting operation of a Type 3 glyph without a cache with `op` (gs
    /// error O9): non-isolated, non-knockout, alpha `alpha`, mode `CompatibleOverprint`. The
    /// object inside is marked with alpha 1: drawn channels — ŝ, non-drawn — a copy of the
    /// backdrop, without keeping 'colourant × alpha'. Closed by [`Stack::pop_glyph_group`].
    ///
    ///
    ///
    pub fn push_glyph_group(
        &mut self,
        frame: Rect,
        alpha: D::S,
        work: &mut Work,
    ) -> Result<(), Error> {
        let p = Params {
            isolated: false,
            knockout: false,
            alpha,
            mode: Mode::CompatibleOverprint,
        };
        self.push_group(frame, p, None, work)?;
        if let Some(top) = self.levels.last_mut() {
            top.glyph = true;
        }
        Ok(())
    }

    /// The 'after mask' state (`Level::after_mask`) of the top level is a property of the object's
    /// graphics state: `on` — the `/SMask` in the state is a dictionary, not `/None` (set by `gs`
    /// with a mask, kept by `q`, restored by `Q`, cleared by `/SMask /None`), and does not depend
    /// on whether the mask buffer is alive. The caller sets it before every object marked directly
    /// (without a temporary mask group); inside a form group and an object's temporary group it is
    /// cleared.
    pub fn mask_state(&mut self, on: bool) {
        if let Some(l) = self.levels.last_mut() {
            l.after_mask = on;
        }
    }

    /// The alpha of the top group and the mask it closes with are its shape, not its opacity
    /// (`/AIS true`, ISO 32000-2 §11.6.4.3): the shape of its pixels is then below 1, so a pixel of
    /// opacity 0 does not knock out in full ([`Work::ko_iso_zero`]). The caller sets it right after
    /// [`Stack::push_group`].
    pub fn alpha_is_shape(&mut self) {
        if let Some(l) = self.levels.last_mut() {
            l.alpha_shape = true;
        }
    }

    fn push_level(&mut self, level: Level<D>, work: &mut Work) -> Result<(), Error> {
        self.levels.push(level);
        if !self.rules.lazy {
            let rules = self.rules;
            if let Some((top, below)) = self.levels.split_last_mut() {
                for y in top.frame.y0..top.frame.y1 {
                    ensure_row(below, top, y, &rules, work)?;
                }
            }
        }
        Ok(())
    }

    /// Close a group and compose it with the parent. `mask` — the group's soft
    /// mask; `convert` — conversion of the group space to the parent space: always applied
    /// if given (whether the profiles of the group and the parent differ is decided by the caller,
    /// also when the channel counts are equal); with different channel counts it is required.
    ///
    /// The mask here is from the graphics state: after it the parent level at 16 bits is 'after
    /// mask' (`Level::after_mask`) until the caller sets otherwise [`Stack::mask_state`] (the scene
    /// model: objects in their own `q … Q`, `/SMask` — at the level).
    pub fn pop_group(
        &mut self,
        mask: Option<&Mask<D>>,
        convert: Option<&mut dyn Convert<D::S>>,
        work: &mut Work,
    ) -> Result<(), Error> {
        self.pop_group_matte(mask, None, convert, work)?;
        if mask.is_some()
            && let Some(top) = self.levels.last_mut()
        {
            top.after_mask = true;
        }
        Ok(())
    }

    /// Close an image group with its own `/SMask` and `/Matte` (ISO 32000-1 11.6.5.3): before
    /// blending the group colour is 'un-premultiplied' by the mask μ — [`unmatte`]. `matte` — m per
    /// channel of the group buffer (process ones, then spot colourants), extra ones — 0. `convert`
    /// given — the group profile is not equal to the parent profile: `/Matte` is removed before the
    /// conversion, by the standard; not given — the profiles are equal, `/Matte` is in composing,
    /// where 16 bits have the gs error O3. The image's own mask does not set the 'after mask'
    /// state.
    pub fn pop_group_matte(
        &mut self,
        mask: Option<&Mask<D>>,
        matte: Option<&[D::S]>,
        convert: Option<&mut dyn Convert<D::S>>,
        work: &mut Work,
    ) -> Result<(), Error> {
        let rules = self.rules;
        if self.levels.len() < 2
            || !matches!(self.levels.last().map(|l| l.kind), Some(Kind::Group(_)))
        {
            return Err(Error::Order("no open group"));
        }
        let Some(group) = self.levels.pop() else {
            return Err(Error::Order("no open group"));
        };
        let result = self.compose(&group, (mask, matte), convert, None, &rules, work);
        work.free(group.bytes);
        result
    }

    /// Close a text `TK` group: by the standard — Normal, alpha 1, a copy of the group pixel
    /// (ISO 32000-1 §9.3.8). `co` — at the first painting show `op` was in effect: gs composes the
    /// group in `CompatibleOverprint` mode with the drawn set `co` of the last marking (error O8)
    /// — in the gs mode ([`Rules::gs_text_co`]) it is done so, in work — by the standard with the
    /// count `gs_differs[7]`. With a knockout parent — by the standard.
    pub fn pop_text_group(&mut self, co: Option<Drawn<'_>>, work: &mut Work) -> Result<(), Error> {
        self.pop_co(co.map(Co::Text), work)
    }

    /// Close a nested group of a painting operation of a Type 3 glyph without a cache (gs error O9;
    /// the group is non-isolated, non-knockout, alpha `ca`, mode `CompatibleOverprint`, opened by
    /// the caller in the gs mode): with a knockout parent (`TK` group) — β = ŝ for the drawn
    /// channels `drawn` and BD for the rest, the step m for all, the parent's a_g ← U(a_g, aₛ);
    /// with other parents — as any non-isolated group, in the group's mode.
    ///
    pub fn pop_glyph_group(&mut self, drawn: Drawn<'_>, work: &mut Work) -> Result<(), Error> {
        self.pop_co(Some(Co::Glyph(drawn)), work)
    }

    /// Close an image group with `op` under a mask: its own `/SMask` (`matte` — its `/Matte`, as
    /// in [`Stack::pop_group_matte`]) or a state mask (`state`: after it the parent is 'after
    /// mask', as in [`Stack::pop_group`]). The group is composed as an elementary object with
    /// overprint (ISO 32000-1 §11.6.4.3, §11.7.4.3): α_G = M(α_g, π), drawn channels `drawn` —
    /// composing, non-drawn — 'colourant × alpha' is preserved ([`Ctx::overprint`]); with a
    /// knockout parent — the same relative to the initial backdrop BD (like marking an object with
    /// overprint in a knockout group, [`Stack::mark`]). `gs_co` — the gs error O12 applies to the
    /// group (its own `/SMask` in the gs overprint space): with a non-knockout parent gs composes
    /// the group in `CompatibleOverprint` — non-drawn ones do not change, α ← U(α_P, α_G)
    /// ([`Ctx::overprint_co`]). In the gs mode ([`Rules::gs_image_co`]) it is done so, in work —
    /// by the standard with the count `gs_differs[11]`. Without `gs_co` — by the standard under
    /// any rules, without a count.
    ///
    #[allow(clippy::too_many_arguments)]
    pub fn pop_image_group(
        &mut self,
        mask: Option<&Mask<D>>,
        matte: Option<&[D::S]>,
        state: bool,
        convert: Option<&mut dyn Convert<D::S>>,
        drawn: Drawn<'_>,
        gs_co: bool,
        work: &mut Work,
    ) -> Result<(), Error> {
        let rules = self.rules;
        if self.levels.len() < 2
            || !matches!(self.levels.last().map(|l| l.kind), Some(Kind::Group(_)))
        {
            return Err(Error::Order("no open group"));
        }
        let Some(group) = self.levels.pop() else {
            return Err(Error::Order("no open group"));
        };
        let co = Some(Co::Image { drawn, gs_co });
        let result = self.compose(&group, (mask, matte), convert, co, &rules, work);
        work.free(group.bytes);
        result?;
        if state
            && mask.is_some()
            && let Some(top) = self.levels.last_mut()
        {
            top.after_mask = true;
        }
        Ok(())
    }

    /// Close the group of one object that covers each pixel with a least and a greatest opacity:
    /// `mask` gives the greatest, `least` the least (`None`: that of `mask`), and it is 0 where the
    /// pixel is painted in part ([`Stack::mark_noted`]). Each channel takes the further of the two
    /// results, towards more ink or, with `light`, towards the light; the alpha is that of the
    /// greatest opacity. The group is closed by the rules of [`Stack::pop_group`], with `co` (the
    /// drawn set and `gs_co`) by those of [`Stack::pop_image_group`]; `state`: `mask` is that of
    /// the graphics state. `beneath`: the parent is a group of the same object, closed after this
    /// one: here the greatest opacity acts alone, and the parent notes as painted in part the
    /// pixels where the two differ. Where they never do, it is one composition without a copy.
    #[allow(clippy::type_complexity)]
    pub fn pop_between(
        &mut self,
        (mask, least): (Option<&Mask<D>>, Option<&Mask<D>>),
        state: bool,
        co: Option<(Drawn<'_>, bool)>,
        (light, beneath): (bool, bool),
        work: &mut Work,
    ) -> Result<(), Error> {
        if self.levels.len() < 2
            || !matches!(self.levels.last().map(|l| l.kind), Some(Kind::Group(_)))
        {
            return Err(Error::Order("no open group"));
        }
        let Some(group) = self.levels.pop() else {
            return Err(Error::Order("no open group"));
        };
        let co = co.map(|(drawn, gs_co)| Co::Image { drawn, gs_co });
        let mut held = 0;
        let result = self.compose_between(
            &group,
            (mask, least),
            co,
            (light, beneath),
            (&mut held, work),
        );
        work.free(held);
        work.free(group.bytes);
        result?;
        if state
            && mask.is_some()
            && let Some(top) = self.levels.last_mut()
        {
            top.after_mask = true;
        }
        Ok(())
    }

    /// [`Stack::pop_between`] of the group `g`, taken off the stack; `held`: the bytes of the
    /// copies.
    #[allow(clippy::type_complexity)]
    fn compose_between(
        &mut self,
        g: &Level<D>,
        (mask, least): (Option<&Mask<D>>, Option<&Mask<D>>),
        co: Option<Co<'_>>,
        (light, beneath): (bool, bool),
        (held, work): (&mut u64, &mut Work),
    ) -> Result<(), Error> {
        let rules = self.rules;
        let Store::Rows(rows) = &g.store else {
            return Err(Error::Order("not a group"));
        };
        let masks = mask.zip(least);
        let (width, alpha) = (g.frame.width() as usize, g.channels());
        // The rows with a pixel whose two opacities differ, from the first to past the last; what is
        // held of the parent.
        let mut spans = Vec::new();
        let mut twice = false;
        for (yy, row) in rows.rows() {
            let y = g.frame.y0 + yy;
            if row.lo >= row.hi || masks.is_none() && g.part.is_empty() {
                continue;
            }
            work.spend_row(u64::from(row.hi - row.lo))?;
            let mut span: Option<(u32, u32)> = None;
            for i in row.lo..row.hi {
                let (x, at) = (g.frame.x0 + i, alpha * width + i as usize);
                if row.data.get(at).is_none_or(|a| a.get() == 0) {
                    continue;
                }
                let part = g.in_part(x, y);
                if part || masks.is_some_and(|(m, l)| m.value(x, y) != l.value(x, y)) {
                    twice |= !part;
                    span = Some((span.map_or(x, |s| s.0), x + 1));
                }
            }
            if let Some(span) = span {
                reserve(&mut spans, 1)?;
                spans.push((y, span));
            }
        }
        if beneath {
            self.compose(g, (mask, None), None, co, &rules, work)?;
            let Some(top) = self.levels.last_mut() else {
                return Err(Error::Order("no parent"));
            };
            for (y, (x0, x1)) in spans {
                for x in x0..x1 {
                    let differ = masks.is_some_and(|(m, l)| m.value(x, y) != l.value(x, y));
                    if differ || g.in_part(x, y) {
                        top.note_part(y, (x, x + 1), work)?;
                    }
                }
            }
            return Ok(());
        }
        if spans.is_empty() {
            return self.compose(g, (mask, None), None, co, &rules, work);
        }
        if twice {
            // Two compositions, and each paints all of the group: every pixel of it is put back
            // between them, not only those whose opacities differ.
            spans.clear();
            for (yy, row) in rows.rows() {
                if row.lo < row.hi {
                    reserve(&mut spans, 1)?;
                    spans.push((g.frame.y0 + yy, (g.frame.x0 + row.lo, g.frame.x0 + row.hi)));
                }
            }
        }
        // The parent as it is: the result at the opacity 0.
        let Some((parent, below)) = self.levels.split_last_mut() else {
            return Err(Error::Order("no parent"));
        };
        let (planes, layout, x0) = (parent.planes(), parent.layout, parent.frame.x0);
        for &(y, _) in &spans {
            ensure_row(below, parent, y, &rules, work)?;
        }
        let mut old = self.held_rows(&spans, planes, (held, work))?;
        if twice {
            let counts = (work.gs_differs, work.luminosity_differs, work.ko_iso_zero);
            self.compose(g, (least, None), None, co, &rules, work)?;
            (work.gs_differs, work.luminosity_differs, work.ko_iso_zero) = counts;
            let Some(parent) = self.levels.last_mut() else {
                return Err(Error::Order("no parent"));
            };
            // The parent takes back what it was, `old` the results at the least opacity; that of a
            // pixel painted in part is 0, whatever the mask, so there `old` stays.
            let mut from = old.as_mut_slice();
            for &(y, (a, b)) in &spans {
                let (fx, len) = ((a - x0) as usize, (b - a) as usize);
                let Some(mut row) = parent.row_mut(y) else {
                    return Err(Error::Order("parent row is not allocated"));
                };
                for p in 0..planes {
                    let (Some((held, rest)), Some(plane)) = (
                        from.split_at_mut_checked(len),
                        row.get_mut(p).and_then(|v| v.get_mut(fx..fx + len)),
                    ) else {
                        return Err(Error::Order("parent row is not allocated"));
                    };
                    for (x, (was, now)) in (a..b).zip(held.iter_mut().zip(plane)) {
                        if g.in_part(x, y) {
                            *now = *was;
                        } else {
                            std::mem::swap(was, now);
                        }
                    }
                    from = rest;
                }
            }
        }
        self.compose(g, (mask, None), None, co, &rules, work)?;
        let Some(parent) = self.levels.last_mut() else {
            return Err(Error::Order("no parent"));
        };
        let (n, mut at) = (parent.channels(), 0);
        for &(y, (a, b)) in &spans {
            let (fx, len) = ((a - x0) as usize, (b - a) as usize);
            let Some(mut row) = parent.row_mut(y) else {
                return Err(Error::Order("parent row is not allocated"));
            };
            let least = |p: usize| old.get(at + p * len..at + (p + 1) * len);
            for (i, x) in (a..b).enumerate() {
                let differ =
                    g.in_part(x, y) || masks.is_some_and(|(m, l)| m.value(x, y) != l.value(x, y));
                let drawn = least(n).and_then(|v| v.get(i)).is_some_and(|a| a.get() > 0);
                if !differ || !drawn {
                    continue;
                }
                for p in 0..n {
                    if let (Some(&old), Some(px)) = (
                        least(p).and_then(|v| v.get(i)),
                        row.get_mut(p).and_then(|v| v.get_mut(fx + i)),
                    ) && further(old, *px, less_is_more(layout, p, light))
                    {
                        *px = old;
                    }
                }
            }
            at += planes * len;
        }
        Ok(())
    }

    /// The top level's samples in `spans`, plane after plane of each.
    #[allow(clippy::type_complexity)]
    fn held_rows(
        &mut self,
        spans: &[(u32, (u32, u32))],
        planes: usize,
        (held, work): (&mut u64, &mut Work),
    ) -> Result<Vec<D::S>, Error> {
        let samples = (spans.iter())
            .fold(0u64, |n, (_, (a, b))| n + u64::from(b - a))
            .saturating_mul(planes as u64);
        let bytes = sample_bytes::<D>(samples);
        for (_, (a, b)) in spans {
            work.spend_row(u64::from(b - a).saturating_mul(planes as u64))?;
        }
        work.alloc(bytes)?;
        *held += bytes;
        let mut out = Vec::new();
        reserve(&mut out, usize::try_from(samples).unwrap_or(usize::MAX))?;
        let Some(top) = self.levels.last_mut() else {
            return Err(Error::Order("no parent"));
        };
        let x0 = top.frame.x0;
        for &(y, (a, b)) in spans {
            let Some(row) = top.row_mut(y) else {
                return Err(Error::Order("parent row is not allocated"));
            };
            for p in 0..planes {
                match row
                    .get(p)
                    .and_then(|v| v.get((a - x0) as usize..(b - x0) as usize))
                {
                    Some(plane) => out.extend_from_slice(plane),
                    None => return Err(Error::Order("parent row is not allocated")),
                }
            }
        }
        Ok(out)
    }

    fn pop_co(&mut self, co: Option<Co<'_>>, work: &mut Work) -> Result<(), Error> {
        let rules = self.rules;
        if self.levels.len() < 2
            || !matches!(self.levels.last().map(|l| l.kind), Some(Kind::Group(_)))
        {
            return Err(Error::Order("no open group"));
        }
        let Some(group) = self.levels.pop() else {
            return Err(Error::Order("no open group"));
        };
        let result = self.compose(&group, (None, None), None, co, &rules, work);
        work.free(group.bytes);
        result
    }

    fn compose(
        &mut self,
        g: &Level<D>,
        (mask, matte): (Option<&Mask<D>>, Option<&[D::S]>),
        mut convert: Option<&mut dyn Convert<D::S>>,
        co: Option<Co<'_>>,
        rules: &Rules,
        work: &mut Work,
    ) -> Result<(), Error> {
        let Kind::Group(params) = g.kind else {
            return Err(Error::Order("not a group"));
        };
        let fast = rules.fast_path
            && self.levels.len() == 1
            && self.base_by_mark == Some(true)
            && !self.page_group
            && g.isolated
            && params.mode == Mode::Normal
            && !g.shape
            && g.layout.spots == 0
            && !(D::SIXTEEN && matte.is_some());
        // Fast path under a mask at 16 bits — union `U′`.
        let prime = fast && mask.is_some();
        let Some((parent, below)) = self.levels.split_last_mut() else {
            return Err(Error::Order("no parent"));
        };
        let Store::Rows(rows) = &g.store else {
            return Ok(());
        };
        let n = parent.channels();
        let gn = g.channels();
        let pl = parent.layout;
        let set = blended(params.mode, pl.process, pl.spots, parent.knockout, rules);
        let g_shape = g.shape_plane();
        let g_ag = g.ag_plane();
        let (p_shape, p_ag) = (parent.shape_plane(), parent.ag_plane());
        let parent_knockout = parent.knockout;
        // π is written only for an isolated knockout parent (a non-isolated one has a snapshot —
        // the mask flag is reset), and the whole coverage of the group's applications is
        // traversed, untouched pixels included.
        let mask_skip = D::SIXTEEN && mask.is_some() && parent_knockout && parent.isolated;
        // gs `CompatibleOverprint`: group `TK` — for a non-knockout parent (O8), the nested
        // glyph group — for a knockout one (O9).
        let text_co = match co {
            Some(Co::Text(d)) if !parent_knockout && !g.isolated => Some(d),
            _ => None,
        };
        let glyph_co = match co {
            Some(Co::Glyph(d)) if parent_knockout && !g.isolated => Some(d),
            _ => None,
        };
        // Image group with `op` under a mask: for any parent.
        let image_co = match co {
            Some(Co::Image { drawn, gs_co }) if g.isolated => Some((drawn, gs_co)),
            _ => None,
        };
        let row_paths = self.row_paths;
        let group_span = self.group_span
            && co.is_none()
            && !(D::SIXTEEN && g_shape.is_some() && p_shape.is_some())
            && !g.isolated
            && gn == n
            && mask.is_none()
            && matte.is_none()
            && convert.is_none()
            && !parent_knockout
            && params.mode == Mode::Normal
            && params.alpha == D::S::MAX;
        // The fast path of `group_span` goes by planes: its pixel vectors are empty, without an
        // allocation per group.
        let (process, spots) = if group_span {
            (0, 0)
        } else {
            (pl.process, pl.spots)
        };
        let mut ctx = Ctx::<D>::new(*rules, process, spots);
        let px = usize::from(process) + spots;
        let mut gc = Chan::<D::S>::new(px);
        let mut pc = Chan::<D::S>::new(px);
        let mut bdc = Chan::<D::S>::new(px);
        let mut conv_src = Vec::new();
        let mut conv_dst = Vec::new();
        let mut closing = Closing {
            isolated: g.isolated,
            skip_zero: rules.gs_ko_iso_zero || g.alpha_shape,
            zero: 0,
        };
        for (yy, row) in rows.rows() {
            if row.lo >= row.hi {
                continue;
            }
            let y = g.frame.y0 + yy;
            let ax0 = g.frame.x0 + row.lo;
            let len = (row.hi - row.lo) as usize;
            let samples = (g.planes() + parent.planes()) as u64 + mode_price(params.mode);
            work.spend_row(len as u64 * samples)?;
            work.touched = work.touched.saturating_add(len as u64);
            ensure_row(below, parent, y, rules, work)?;
            let w = g.frame.width() as usize;
            let gp = |p: usize, i: usize| -> D::S {
                row.data
                    .get(p * w + row.lo as usize + i)
                    .copied()
                    .unwrap_or_default()
            };
            // Conversion of the group's process channels to the parent's space: always if it
            // is given (whether the profiles differ, also at an equal number of channels, is
            // decided by the caller); without it — only at an equal number of channels.
            let gproc = usize::from(g.layout.process);
            let pproc = usize::from(pl.process);
            let converted = if let Some(cv) = convert.as_deref_mut() {
                conv_src.clear();
                reserve(&mut conv_src, len.saturating_mul(gproc))?;
                for i in 0..len {
                    let at = conv_src.len();
                    for p in 0..gproc {
                        conv_src.push(gp(p, i));
                    }
                    // `/Matte` — in the group's space, before conversion: the profiles of the group
                    // and the parent differ.
                    if let (Some(matte), Some(m), Some(px)) = (matte, mask, conv_src.get_mut(at..))
                    {
                        unmatte_d::<D>(
                            px,
                            matte,
                            m.value(ax0 + i as u32, y),
                            false,
                            rules,
                            &mut ctx.differs,
                        );
                    }
                }
                conv_dst.clear();
                reserve(&mut conv_dst, len.saturating_mul(pproc))?;
                conv_dst.resize(len * pproc, D::S::default());
                cv.convert(g.layout.process, pl.process, &conv_src, &mut conv_dst);
                true
            } else if gproc != pproc {
                return Err(Error::Order("group space conversion is needed"));
            } else {
                false
            };
            let bd = if parent.knockout {
                self.backdrop.reset(n + 1, len)?;
                read_initial(below, parent, y, ax0, &mut self.backdrop);
                Some(&self.backdrop)
            } else {
                None
            };
            let fx = (ax0 - parent.frame.x0) as usize;
            let Some(mut prow) = parent.row_mut(y) else {
                return Err(Error::Order("parent row is not allocated"));
            };
            // Fast path (A8 of step 5v: implicit group `B`, ISO 32000-2 11.7.4.4, for every
            // object): where the group alpha `x` ≠ 0, the group pixel is copied (colour and alpha —
            // if the pixel alpha ≠ 0), `x` and the shape are united with the parent's. Byte for
            // byte equal to the pixel path below (test `knockout_span_equals_pixel`).
            if group_span {
                let lo = row.lo as usize;
                let plane = |p: usize| row.data.get(p * w + lo..p * w + lo + len);
                if let (Some(ag), Some(alpha_g)) = (g_ag.and_then(plane), plane(gn)) {
                    for p in 0..=n {
                        let (Some(src), Some(dst)) = (
                            plane(p),
                            prow.get_mut(p).and_then(|pl| pl.get_mut(fx..fx + len)),
                        ) else {
                            continue;
                        };
                        for (d, (&v, (&x, &a))) in
                            dst.iter_mut().zip(src.iter().zip(ag.iter().zip(alpha_g)))
                        {
                            if x.get() != 0 && a.get() != 0 {
                                *d = v;
                            }
                        }
                    }
                    if let Some(dst) = p_ag
                        .and_then(|p| prow.get_mut(p))
                        .and_then(|pl| pl.get_mut(fx..fx + len))
                    {
                        for (d, &x) in dst.iter_mut().zip(ag) {
                            if x.get() != 0 {
                                *d = D::S::of(D::union(d.get(), x.get(), rules));
                            }
                        }
                    }
                    if let (Some(shape), Some(dst)) = (
                        g_shape.and_then(plane),
                        p_shape
                            .and_then(|p| prow.get_mut(p))
                            .and_then(|pl| pl.get_mut(fx..fx + len)),
                    ) {
                        for (d, (&f, &x)) in dst.iter_mut().zip(shape.iter().zip(ag)) {
                            if x.get() != 0 {
                                *d = D::S::of(D::union(d.get(), f.get(), rules));
                            }
                        }
                    }
                }
                drop(prow);
                parent.touch(y, ax0 - parent.frame.x0, ax0 - parent.frame.x0 + len as u32);
                continue;
            }
            // Frequent cases — without text `TK`, glyph O9, `/Matte` and conversion — by separate
            // row functions: the same computation as in the loop below, but their code does not
            // depend on the size of `compose`. Byte for byte equal to the loop (test
            // `knockout_span_equals_pixel` with `row_paths = false`).
            let args = RowArgs {
                data: &row.data,
                w,
                lo: row.lo as usize,
                gn,
                g_shape,
                g_ag,
                p_shape,
                p_ag,
                n,
                fx,
                len,
                ax0,
                y,
                mask,
                params,
                isolated: g.isolated,
                parent_knockout,
                set,
                fast: (fast, prime),
            };
            if row_paths
                && bd.is_none()
                && text_co.is_none()
                && image_co.is_none()
                && matte.is_none()
                && !converted
            {
                compose_row_normal(&mut ctx, &mut prow, args, (&mut gc, &mut pc), rules);
                drop(prow);
                parent.touch(y, ax0 - parent.frame.x0, ax0 - parent.frame.x0 + len as u32);
                continue;
            }
            // Knockout parent (show operations under a mask in group `TK`).
            if row_paths
                && let Some(bd) = &bd
                && glyph_co.is_none()
                && image_co.is_none()
                && matte.is_none()
                && !converted
            {
                compose_row_knockout(
                    &mut ctx,
                    &mut prow,
                    args,
                    Backdrop {
                        bd,
                        bdc: &mut bdc,
                        mask_skip,
                    },
                    (&mut gc, &mut pc),
                    (rules, &mut closing),
                );
                drop(prow);
                parent.touch(y, ax0 - parent.frame.x0, ax0 - parent.frame.x0 + len as u32);
                continue;
            }
            for i in 0..len {
                let x = fx + i;
                for (p, v) in gc.iter_mut().enumerate() {
                    *v = if converted && p < pproc {
                        conv_dst.get(i * pproc + p).copied().unwrap_or_default()
                    } else if converted {
                        gp(gproc + (p - pproc), i)
                    } else {
                        gp(p, i)
                    };
                }
                if let (Some(matte), Some(m)) = (matte, mask) {
                    let mu = m.value(ax0 + i as u32, y);
                    if converted {
                        // Process channels — already before conversion; spot colourants (m₈ 0) — at
                        // 8 bits. At 16 bits `/Matte` at conversion is removed only from process
                        // channels.
                        if let Some(spots) = gc.get_mut(pproc..)
                            && !D::SIXTEEN
                        {
                            unmatte_d::<D>(spots, &[], mu, true, rules, &mut ctx.differs);
                        }
                    } else {
                        // Profiles are equal — `/Matte` in composing (O3).
                        unmatte_d::<D>(&mut gc, matte, mu, true, rules, &mut ctx.differs);
                    }
                }
                let alpha_g = gp(gn, i);
                let shape_g = g_shape.map(|p| gp(p, i));
                let ag_g = g_ag.map(|p| gp(p, i));
                for (p, v) in pc.iter_mut().enumerate() {
                    *v = prow
                        .get(p)
                        .and_then(|pl| pl.get(x))
                        .copied()
                        .unwrap_or_default();
                }
                let alpha_p = prow
                    .get(n)
                    .and_then(|pl| pl.get(x))
                    .copied()
                    .unwrap_or_default();
                let pi = match mask {
                    Some(m) => m.pi(params.alpha, ax0 + i as u32, y, rules, &mut ctx.differs),
                    None => params.alpha,
                };
                let px = Px {
                    gc: &mut gc,
                    alpha_g,
                    shape_g,
                    ag_g,
                    pc: &mut pc,
                    alpha_p,
                };
                let (out, outside) = if let Some(bd) = &bd {
                    for (p, v) in bdc.iter_mut().enumerate() {
                        *v = bd.get(p, i);
                    }
                    let bd_px = (&*bdc, bd.get(n, i));
                    let out = match (glyph_co, image_co) {
                        (Some(d), _) => compose_glyph(&mut ctx, px, bd_px, pi, d, rules),
                        (None, Some((d, _))) => compose_image_knockout(&mut ctx, px, bd_px, pi, d),
                        (None, None) => {
                            compose_knockout(&mut ctx, px, bd_px, pi, params, &mut closing, rules)
                        }
                    };
                    match out {
                        Ok(out) => (Some(out), false),
                        Err(outside) => (None, outside),
                    }
                } else if let Some(d) = text_co {
                    (compose_text(&mut ctx, px, pi, params, set, d, rules), false)
                } else if let Some(co) = image_co {
                    (compose_image(&mut ctx, px, pi, co, rules), false)
                } else {
                    let out = compose_normal(
                        &mut ctx,
                        px,
                        pi,
                        params,
                        g.isolated,
                        set,
                        (fast, prime),
                        rules,
                    );
                    (out, false)
                };
                let composed = out.is_some();
                // gs at 16 bits at a skip 'outside shape' under a mask with an isolated knockout
                // parent writes π into the parent's alpha; per the standard the pixel does not
                // change.
                if outside
                    && mask_skip
                    && let Some(px) = prow.get_mut(n).and_then(|pl| pl.get_mut(x))
                {
                    mask_skip_px(px, pi, rules, &mut ctx.differs);
                }
                if let (Some(f), Some(px)) = (
                    shape_g,
                    p_shape
                        .and_then(|p| prow.get_mut(p))
                        .and_then(|pl| pl.get_mut(x)),
                ) && let Some(v) = parent_shape::<D>(
                    (px.get(), f.get(), pi.get()),
                    composed,
                    parent_knockout,
                    rules,
                    &mut ctx.differs,
                ) {
                    *px = v;
                }
                let Some(out) = out else { continue };
                if let Some(a) = out.alpha {
                    for (p, &v) in pc.iter().enumerate() {
                        if let Some(px) = prow.get_mut(p).and_then(|pl| pl.get_mut(x)) {
                            *px = v;
                        }
                    }
                    if let Some(px) = prow.get_mut(n).and_then(|pl| pl.get_mut(x)) {
                        *px = a;
                    }
                }
                if let (Some(v), Some(px)) = (
                    out.ag,
                    p_ag.and_then(|p| prow.get_mut(p))
                        .and_then(|pl| pl.get_mut(x)),
                ) {
                    *px = D::S::of(D::union(px.get(), v.get(), rules));
                }
            }
            drop(prow);
            parent.touch(y, ax0 - parent.frame.x0, ax0 - parent.frame.x0 + len as u32);
        }
        work.ko_iso_zero = work.ko_iso_zero.saturating_add(closing.zero);
        if mask_skip && let Some(m) = mask {
            outside_cover(
                g.cover,
                g,
                rows,
                below,
                parent,
                m,
                params.alpha,
                rules,
                &mut ctx,
                work,
            )?;
        }
        add_differs(work, &ctx.differs);
        add_luminosity_differs(work, ctx.lum_differs);
        Ok(())
    }

    /// Open the construction of a soft mask: a gray buffer with the box `frame` (cropped by
    /// the page); `gray_backdrop` — GB from `/BC` (for Luminosity), `None` — none.
    pub fn push_mask(
        &mut self,
        frame: Rect,
        gray_backdrop: Option<f32>,
        work: &mut Work,
    ) -> Result<(), Error> {
        let frame = frame.intersect(&self.page);
        let (init, outside) = match gray_backdrop {
            Some(gb) if gb > 0.0 => {
                let (inside, outside) = D::mask_backdrop(gb, &self.rules);
                (inside.map_or(Init::Zero, Init::Gray), outside)
            }
            _ => (Init::Zero, D::S::default()),
        };
        let level = Level {
            kind: Kind::Mask { outside },
            frame,
            layout: Layout {
                process: 1,
                spots: 0,
            },
            isolated: true,
            knockout: false,
            shape: false,
            ag: false,
            init,
            store: Store::Rows(Blocks::new(frame.height())),
            bytes: 0,
            after_mask: false,
            glyph: false,
            alpha_shape: false,
            cover: None,
            part: Blocks::new(frame.height()),
        };
        self.push_level(level, work)
    }

    /// Finish a mask: `alpha` — `/S /Alpha`, otherwise Luminosity; `transfer` — the `/TR`
    /// table `T[i] = ⌊255·f(i/255) + ½⌋`.
    pub fn pop_mask(
        &mut self,
        alpha: bool,
        transfer: &D::Transfer,
        work: &mut Work,
    ) -> Result<Mask<D>, Error> {
        let rules = self.rules;
        let Some(Kind::Mask { outside }) = self.levels.last().map(|l| l.kind) else {
            return Err(Error::Order("no mask under construction"));
        };
        let Some(level) = self.levels.pop() else {
            return Err(Error::Order("no mask under construction"));
        };
        let t = |v: D::S| D::transfer(transfer, v, &rules);
        let value = |g: D::S, a: D::S| -> D::S {
            if alpha {
                a
            } else if !rules.luminosity_over_black || a == D::S::MAX {
                g
            } else if a.get() == 0 {
                D::S::default()
            } else {
                D::S::of(D::luminosity(g.get(), a.get()))
            }
        };
        let (g0, a0) = match level.init {
            Init::Gray(g) => (g, D::S::MAX),
            _ => (D::S::default(), D::S::default()),
        };
        let untouched = t(value(g0, a0));
        let w = level.frame.width() as usize;
        // Memory of the finished mask — before allocating each part; the build buffer lives to the
        // end (R12: area × 2 at build).
        let mut bytes = 0u64;
        let built = (|| -> Result<MaskRows<D::S>, Error> {
            let mut out_rows = Blocks::new(level.frame.height());
            if let Store::Rows(rows) = &level.store {
                for (yy, row) in rows.rows() {
                    work.spend_row(2 * w as u64)?;
                    work.alloc(sample_bytes::<D>(w as u64))?;
                    bytes += sample_bytes::<D>(w as u64);
                    let mut vals = zeros::<D::S>(w)?.into_boxed_slice();
                    for (i, v) in vals.iter_mut().enumerate() {
                        let g = row.data.get(i).copied().unwrap_or_default();
                        let a = row.data.get(w + i).copied().unwrap_or_default();
                        *v = t(value(g, a));
                    }
                    out_rows.put(yy, vals, (&mut bytes, &mut *work))?;
                }
            }
            Ok(out_rows)
        })();
        work.free(level.bytes);
        let out_rows = match built {
            Ok(rows) => rows,
            Err(error) => {
                work.free(bytes);
                return Err(error);
            }
        };
        work.masks += 1;
        Ok(Mask {
            frame: level.frame,
            rows: out_rows,
            untouched,
            outside: t(outside),
            bytes,
        })
    }

    /// Finish the page: the channels are put onto white in place; an RGB or Gray page group
    /// is converted to CMYK (`convert`), a CMYK page group with its own profile too, if `convert`
    /// is given (the caller decides: the group profile is not equal to the output one). Returns the
    /// planes C, M, Y, K and spot colourants — colourant 0…255.
    pub fn finish(
        mut self,
        convert: Option<&mut dyn Convert<D::S>>,
        work: &mut Work,
    ) -> Result<Vec<Vec<D::S>>, Error> {
        if self.levels.len() != 1 {
            return Err(Error::Order("groups or masks are open"));
        }
        let Some(base) = self.levels.pop() else {
            return Err(Error::Order("no buffer"));
        };
        let layout = base.layout;
        let _ = base.bytes;
        let Store::Planes(mut planes) = base.store else {
            return Err(Error::Order("page buffer"));
        };
        let n = layout.channels();
        work.spend(self.page.area().saturating_mul(n as u64 + 1))?;
        let alpha = planes.pop().unwrap_or_default();
        let process = usize::from(layout.process);
        let additive = layout.additive();
        for (p, plane) in planes.iter_mut().enumerate() {
            let add = additive && p < process;
            for (v, &a) in plane.iter_mut().zip(&alpha) {
                *v = D::S::of(if add {
                    D::plate_additive(v.get(), a.get())
                } else {
                    D::plate(v.get(), a.get())
                });
            }
        }
        drop(alpha);
        // The alpha is handed over; the colour planes are plates, their memory stays in the count.
        let area = self.page.area();
        work.free(sample_bytes::<D>(area));
        let Some(cv) = convert else {
            if additive {
                return Err(Error::Order("page group conversion to CMYK is needed"));
            }
            return Ok(planes);
        };
        let w = self.page.width() as usize;
        if !additive {
            // A CMYK page group with its own profile (ICCBased): conversion in place by rows, spot
            // colourants are not touched.
            work.spend(area.saturating_mul(4))?;
            let mut src = zeros(w.saturating_mul(4))?;
            let mut dst = zeros(w.saturating_mul(4))?;
            for y in 0..self.page.height() as usize {
                for (x, chunk) in src.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    for (p, v) in chunk.iter_mut().enumerate() {
                        *v = planes
                            .get(p)
                            .and_then(|pl| pl.get(y * w + x))
                            .copied()
                            .unwrap_or_default();
                    }
                }
                cv.convert(4, 4, &src, &mut dst);
                for (x, chunk) in dst.as_chunks::<4>().0.iter().enumerate() {
                    for (p, &v) in chunk.iter().enumerate() {
                        if let Some(px) = planes.get_mut(p).and_then(|pl| pl.get_mut(y * w + x)) {
                            *px = v;
                        }
                    }
                }
            }
            return Ok(planes);
        }
        let cmyk_samples = area.saturating_mul(4);
        work.alloc(sample_bytes::<D>(cmyk_samples))?;
        work.spend(cmyk_samples)?;
        let len = usize::try_from(area).unwrap_or(0);
        let mut cmyk: Vec<Vec<D::S>> = (0..4).map(|_| zeros(len)).collect::<Result<_, Error>>()?;
        let mut src = zeros(w.saturating_mul(process))?;
        let mut dst = zeros(w.saturating_mul(4))?;
        for y in 0..self.page.height() as usize {
            for (x, chunk) in src.chunks_exact_mut(process.max(1)).enumerate() {
                for (p, v) in chunk.iter_mut().enumerate() {
                    *v = planes
                        .get(p)
                        .and_then(|pl| pl.get(y * w + x))
                        .copied()
                        .unwrap_or_default();
                }
            }
            cv.convert(layout.process, 4, &src, &mut dst);
            for (x, chunk) in dst.as_chunks::<4>().0.iter().enumerate() {
                for (p, &v) in chunk.iter().enumerate() {
                    if let Some(px) = cmyk.get_mut(p).and_then(|pl| pl.get_mut(y * w + x)) {
                        *px = v;
                    }
                }
            }
        }
        let spots = planes.split_off(process.min(planes.len()));
        drop(planes);
        work.free(sample_bytes::<D>(area.saturating_mul(process as u64)));
        cmyk.extend(spots);
        Ok(cmyk)
    }
}

impl<D: Depth> Stack<D> {
    /// Finish a page of an RGB or gray device (ISO 32000-2 §11.4.7): the page buffer is in the
    /// device space (`to` channels) or in the `/CS` of the page group; no spot colourants.
    ///
    ///
    /// - Without `alpha` the channels are put onto white: C = (1 − α)·W + α·C_g (for a CMYK buffer
    ///   white is 0), then a non-device buffer is converted by `convert` (the order — measurement
    ///   M12).
    /// - With `alpha` the channels are not put onto white: the colour is unmultiplied, converted if
    ///   needed; an empty pixel is the device white; the last plane is alpha (M11, M13, M17).
    ///
    /// Returns `to` device planes, with `alpha` also the alpha. A non-device buffer without
    /// `convert` is an order error.
    pub fn finish_device(
        mut self,
        to: u8,
        convert: Option<&mut dyn Convert<D::S>>,
        alpha: bool,
        work: &mut Work,
    ) -> Result<Vec<Vec<D::S>>, Error> {
        if self.levels.len() != 1 {
            return Err(Error::Order("groups or masks are open"));
        }
        let Some(base) = self.levels.pop() else {
            return Err(Error::Order("no buffer"));
        };
        let layout = base.layout;
        let Store::Planes(mut planes) = base.store else {
            return Err(Error::Order("page buffer"));
        };
        let n = layout.channels();
        let area = self.page.area();
        work.spend(area.saturating_mul(n as u64 + 1))?;
        let a = planes.pop().unwrap_or_default();
        let process = usize::from(layout.process);
        let additive = layout.additive();
        let spots = planes.len().saturating_sub(process);
        planes.truncate(process);
        work.free(sample_bytes::<D>(area.saturating_mul(spots as u64)));
        let white = if additive { D::S::MAX } else { D::S::default() };
        for plane in planes.iter_mut() {
            for (v, &a) in plane.iter_mut().zip(&a) {
                *v = if alpha {
                    if a.get() == 0 { white } else { *v }
                } else if additive {
                    D::S::of(D::plate_additive(v.get(), a.get()))
                } else {
                    D::S::of(D::plate(v.get(), a.get()))
                };
            }
        }
        let mut planes = match convert {
            None if process == usize::from(to) => planes,
            None => {
                return Err(Error::Order(
                    "page group conversion to device space is needed",
                ));
            }
            Some(cv) => {
                let out = usize::from(to);
                let w = self.page.width() as usize;
                work.alloc(sample_bytes::<D>(area.saturating_mul(out as u64)))?;
                work.spend(area.saturating_mul(out as u64))?;
                let len = usize::try_from(area).unwrap_or(0);
                let mut device: Vec<Vec<D::S>> =
                    (0..out).map(|_| zeros(len)).collect::<Result<_, Error>>()?;
                let mut src = zeros(w.saturating_mul(process))?;
                let mut dst = zeros(w.saturating_mul(out))?;
                for y in 0..self.page.height() as usize {
                    for (x, chunk) in src.chunks_exact_mut(process.max(1)).enumerate() {
                        for (p, v) in chunk.iter_mut().enumerate() {
                            *v = planes
                                .get(p)
                                .and_then(|pl| pl.get(y * w + x))
                                .copied()
                                .unwrap_or_default();
                        }
                    }
                    cv.convert(layout.process, to, &src, &mut dst);
                    for (x, chunk) in dst.chunks_exact(out.max(1)).enumerate() {
                        for (p, &v) in chunk.iter().enumerate() {
                            if let Some(px) = device.get_mut(p).and_then(|pl| pl.get_mut(y * w + x))
                            {
                                *px = v;
                            }
                        }
                    }
                }
                drop(planes);
                work.free(sample_bytes::<D>(area.saturating_mul(process as u64)));
                device
            }
        };
        if alpha {
            // An empty pixel is device white (of the additive one), also after conversion (M17).
            for plane in planes.iter_mut() {
                for (v, &a) in plane.iter_mut().zip(&a) {
                    if a.get() == 0 {
                        *v = D::S::MAX;
                    }
                }
            }
            planes.push(a);
        } else {
            drop(a);
            work.free(sample_bytes::<D>(area));
        }
        Ok(planes)
    }
}

/// Initial content of `top` (knockout snapshot) in a span of zeros of a row that is made.
fn read_initial<D: Depth>(
    below: &[Level<D>],
    top: &Level<D>,
    y: u32,
    x0: u32,
    out: &mut Strip<D::S>,
) {
    let beneath = match &top.store {
        Store::Rows(rows) => rows.row(y - top.frame.y0).map(|row| row.beneath),
        Store::Planes(_) => None,
    };
    read_beneath(below, beneath.unwrap_or(Beneath::Nothing), (y, x0), out);
    read_gray(top, y, x0, out);
}

/// What a pixel counts for the mode `mode` beside its samples.
fn mode_price(mode: Mode) -> u64 {
    match mode.non_separable() {
        true => NON_SEPARABLE,
        false => 0,
    }
}

/// Create row `y` of the top level: the initial content from the parent (lazy backdrop).
fn ensure_row<D: Depth>(
    below: &[Level<D>],
    top: &mut Level<D>,
    y: u32,
    rules: &Rules,
    work: &mut Work,
) -> Result<(), Error> {
    let Store::Rows(rows) = &top.store else {
        return Ok(());
    };
    let yy = y - top.frame.y0;
    if yy >= rows.height || rows.row(yy).is_some() {
        return Ok(());
    }
    let (beneath, walked) = beneath(below, top.init, y);
    let w = top.frame.width() as usize;
    let planes = top.planes();
    let samples = (w * planes) as u64;
    let bytes = sample_bytes::<D>(samples);
    work.alloc(bytes)?;
    work.spend_row(samples.saturating_add(walked.saturating_sub(LEVELS)))?;
    top.bytes += bytes;
    let n = top.channels();
    // The strip is filled in the buffer of the row itself: a small group (a pattern tile) is mostly
    // the price of its allocations.
    let mut data = Vec::new();
    reserve(&mut data, w.saturating_mul(planes))?;
    data.resize((n + 1) * w, D::S::default());
    let mut strip = Strip { data, len: w };
    read_beneath(below, beneath, (y, top.frame.x0), &mut strip);
    read_gray(top, y, top.frame.x0, &mut strip);
    let mut data = strip.data;
    data.resize(w * planes, D::S::default());
    let data = data.into_boxed_slice();
    let _ = rules;
    let row = Row {
        data,
        lo: 0,
        hi: 0,
        beneath,
    };
    match &mut top.store {
        Store::Rows(rows) => rows.put(yy, row, (&mut top.bytes, work)),
        Store::Planes(_) => Ok(()),
    }
}

/// O7 at a skipped 'outside shape' pixel: gs at 16 bits writes π into the parent's alpha
/// (`gs_mask_skip`); per the standard the pixel does not change, and the count `differs[6]` — where
/// the parent's alpha ≠ π.
fn mask_skip_px<S: Sample>(alpha: &mut S, pi: S, rules: &Rules, differs: &mut [u64; GS_ERRORS]) {
    if *alpha == pi {
        return;
    }
    if rules.gs_mask_skip {
        *alpha = pi;
    } else {
        differs[6] += 1;
    }
}

/// O7 at untouched pixels of the group's coverage: coverage — the frame of all the group's
/// applications (row spans), clipped by the parent's frame; a coverage pixel outside the
/// touched span of its row — shape 0 and a_g 0, 'outside shape' (item 3).
#[allow(clippy::too_many_arguments)]
fn outside_cover<D: Depth>(
    page: Option<Rect>,
    g: &Level<D>,
    rows: &Blocks<Option<Row<D::S>>>,
    below: &[Level<D>],
    parent: &mut Level<D>,
    mask: &Mask<D>,
    alpha: D::S,
    rules: &Rules,
    ctx: &mut Ctx<D>,
    work: &mut Work,
) -> Result<(), Error> {
    let mut cover: Option<(u32, u32, u32, u32)> = None;
    for (yy, row) in rows.rows().filter(|(_, row)| row.lo < row.hi) {
        let y = g.frame.y0 + yy;
        let (x0, x1) = (g.frame.x0 + row.lo, g.frame.x0 + row.hi);
        cover = Some(match cover {
            None => (x0, y, x1, y + 1),
            Some((a, b, c, d)) => (a.min(x0), b.min(y), c.max(x1), d.max(y + 1)),
        });
    }
    let cover = match (page, cover) {
        (Some(page), _) => page,
        (None, Some((cx0, cy0, cx1, cy1))) => Rect::new(cx0, cy0, cx1, cy1),
        (None, None) => return Ok(()),
    };
    let cover = cover.intersect(&parent.frame);
    if cover.is_empty() {
        return Ok(());
    }
    let n = parent.channels();
    for y in cover.y0..cover.y1 {
        let (lo, hi) = match rows.row(y - g.frame.y0).filter(|row| row.lo < row.hi) {
            Some(row) => (g.frame.x0 + row.lo, g.frame.x0 + row.hi),
            None => (cover.x1, cover.x1),
        };
        let free =
            cover.width() as u64 - u64::from(hi.min(cover.x1).saturating_sub(lo.max(cover.x0)));
        if free == 0 {
            continue;
        }
        work.spend_row(free * parent.planes() as u64)?;
        ensure_row(below, parent, y, rules, work)?;
        let px0 = parent.frame.x0;
        let Some(mut prow) = parent.row_mut(y) else {
            return Err(Error::Order("parent row is not allocated"));
        };
        for x in (cover.x0..cover.x1).filter(|&x| x < lo || x >= hi) {
            // The O2 count is not needed here: π goes only to O7.
            let pi = mask.pi(alpha, x, y, rules, &mut [0; GS_ERRORS]);
            if let Some(px) = prow
                .get_mut(n)
                .and_then(|pl| pl.get_mut((x - px0) as usize))
            {
                mask_skip_px(px, pi, rules, &mut ctx.differs);
            }
        }
        drop(prow);
        parent.touch(y, cover.x0 - px0, cover.x1 - px0);
    }
    Ok(())
}

/// Composing pixel: group and parent.
struct Px<'a, S> {
    gc: &'a mut [S],
    alpha_g: S,
    shape_g: Option<S>,
    ag_g: Option<S>,
    pc: &'a mut [S],
    alpha_p: S,
}

/// Result of composing a pixel: the parent's new alpha (`None` — colour and alpha do not change)
/// and the contribution to the parent's a_g.
struct Out<S> {
    alpha: Option<S>,
    ag: Option<S>,
}

/// Decomposition of a non-isolated group: the backdrop is subtracted from the group.
/// `/Matte`: at 0 < μ < 255 for each channel `c` (in colourant terms) with m₈ = `matte[i]`
/// (extra ones — 0): v = c − m₈, q = trunc(255·v·256 / μ), c' = clamp(⌊q / 256⌋ + m₈, 0, 255).
///
pub fn unmatte(c: &mut [u8], matte: &[u8], mu: u8) {
    unmatte_d::<D8>(c, matte, mu, true, &Rules::GS, &mut [0; GS_ERRORS])
}

/// `/Matte` of depth `D` on the stored values of the group
/// buffer (colourant for CMYK and spot colourants, as is for Gray and RGB). `compose` — `/Matte` in
/// the composing step: the profile of the image group equals the parent's profile, nothing to
/// convert. Then at 16 bits for v < 0 gs divides unsigned (error O3, `gs_matte`); per the standard
/// (ISO 32000-1 11.6.5.3) — signed, truncation toward zero, clamping to 0…65535. Otherwise
/// (`compose` = `false`: the profiles differ, `/Matte` is removed before conversion, branch 1) — at
/// 16 bits only per the standard, without a count.
fn unmatte_d<D: Depth>(
    c: &mut [D::S],
    matte: &[D::S],
    mu: D::S,
    compose: bool,
    rules: &Rules,
    differs: &mut [u64; GS_ERRORS],
) {
    if mu.get() == 0 || mu == D::S::MAX {
        return;
    }
    if D::SIXTEEN {
        let m_u = i64::from(mu.get());
        let mut differ = false;
        for (i, v) in c.iter_mut().enumerate() {
            let m = i64::from(matte.get(i).copied().unwrap_or_default().get());
            let d = i64::from(v.get()) - m;
            let standard = ((65535 * d) / m_u + m).clamp(0, 65535);
            if !compose {
                *v = D::S::of(standard as i32);
                continue;
            }
            let q = u64::from(((d * 65535) as u64 & 0xffff_ffff) as u32) / m_u as u64;
            let gs = i64::from((q as u32).wrapping_add(m as u32) as i32).clamp(0, 65535);
            differ |= gs != standard;
            *v = D::S::of(if rules.gs_matte { gs } else { standard } as i32);
        }
        if differ && !rules.gs_matte {
            differs[2] += 1;
        }
        return;
    }
    for (i, v) in c.iter_mut().enumerate() {
        let m = i64::from(matte.get(i).copied().unwrap_or_default().get());
        let q = 255 * (i64::from(v.get()) - m) * 256 / i64::from(mu.get());
        *v = D::S::of(((q >> 8) + m).clamp(0, 255) as i32);
    }
}

fn decompose<D: Depth>(
    ctx: &Ctx<D>,
    gc: &mut [D::S],
    pc: &[D::S],
    x: D::S,
    alpha_p: D::S,
    rules: &Rules,
) {
    if !rules.decompose || x == D::S::MAX || alpha_p.get() == 0 {
        return;
    }
    let k = D::decompose_k(alpha_p.get(), x.get());
    for (i, (g, &p)) in gc.iter_mut().zip(pc).enumerate() {
        let inv = ctx.inv.get(i).copied().unwrap_or_default();
        let (gh, ph) = ((*g ^ inv).get(), (p ^ inv).get());
        *g = D::S::of(D::decompose(gh, ph, k, rules)) ^ inv;
    }
}

/// Row of frequent cases [`Stack::compose`] ([`compose_row_normal`], [`compose_row_knockout`]):
/// without text `TK`, glyph O9, `/Matte` and conversion.
struct RowArgs<'a, D: Depth> {
    data: &'a [D::S],
    w: usize,
    lo: usize,
    gn: usize,
    g_shape: Option<usize>,
    g_ag: Option<usize>,
    p_shape: Option<usize>,
    p_ag: Option<usize>,
    n: usize,
    fx: usize,
    len: usize,
    ax0: u32,
    y: u32,
    mask: Option<&'a Mask<D>>,
    params: Params<D>,
    isolated: bool,
    parent_knockout: bool,
    set: Set,
    fast: (bool, bool),
}

/// Pixels of a row of the frequent case — the same computation as in the general loop of
/// [`Stack::compose`] (without a knockout parent `outside` does not occur, so there is no O7 here).
#[inline(never)]
fn compose_row_normal<D: Depth>(
    ctx: &mut Ctx<D>,
    prow: &mut [&mut [D::S]],
    r: RowArgs<'_, D>,
    (gc, pc): (&mut [D::S], &mut [D::S]),
    rules: &Rules,
) {
    let gp = |p: usize, i: usize| -> D::S {
        r.data.get(p * r.w + r.lo + i).copied().unwrap_or_default()
    };
    for i in 0..r.len {
        let x = r.fx + i;
        let alpha_g = gp(r.gn, i);
        let shape_g = r.g_shape.map(|p| gp(p, i));
        let ag_g = r.g_ag.map(|p| gp(p, i));
        let pi = match r.mask {
            Some(m) => m.pi(
                r.params.alpha,
                r.ax0 + i as u32,
                r.y,
                rules,
                &mut ctx.differs,
            ),
            None => r.params.alpha,
        };
        // The compose skip and copy: a pixel `compose_normal` leaves as it is, and an opaque
        // Normal one it copies — without reading the pixel vectors.
        if quick(&r, i) {
            let max = D::S::MAX;
            let x_g = ag_g.unwrap_or_default();
            let nothing = if r.isolated {
                alpha_g.get() == 0 || (pi != max && D::mul(alpha_g.get(), pi.get(), rules) == 0)
            } else {
                x_g.get() == 0
            };
            if nothing {
                continue;
            }
            // `!r.fast.1` is a precaution, not a needed guard.
            let copy = r.params.mode == Mode::Normal
                && pi == max
                && (!r.isolated || (alpha_g == max && !r.fast.1));
            if copy {
                if alpha_g.get() != 0 {
                    for p in 0..=r.n {
                        let v = if p == r.n { alpha_g } else { gp(p, i) };
                        if let Some(px) = prow.get_mut(p).and_then(|pl| pl.get_mut(x)) {
                            *px = v;
                        }
                    }
                }
                let ag = if r.isolated { alpha_g } else { x_g };
                if let Some(px) = r
                    .p_ag
                    .and_then(|p| prow.get_mut(p))
                    .and_then(|pl| pl.get_mut(x))
                {
                    *px = D::S::of(D::union(px.get(), ag.get(), rules));
                }
                if let (Some(f), Some(px)) = (
                    shape_g,
                    r.p_shape
                        .and_then(|p| prow.get_mut(p))
                        .and_then(|pl| pl.get_mut(x)),
                ) && let Some(v) = parent_shape::<D>(
                    (px.get(), f.get(), pi.get()),
                    true,
                    r.parent_knockout,
                    rules,
                    &mut ctx.differs,
                ) {
                    *px = v;
                }
                continue;
            }
        }
        for (p, v) in gc.iter_mut().enumerate() {
            *v = gp(p, i);
        }
        for (p, v) in pc.iter_mut().enumerate() {
            *v = prow
                .get(p)
                .and_then(|pl| pl.get(x))
                .copied()
                .unwrap_or_default();
        }
        let alpha_p = prow
            .get(r.n)
            .and_then(|pl| pl.get(x))
            .copied()
            .unwrap_or_default();
        let px = Px {
            gc: &mut *gc,
            alpha_g,
            shape_g,
            ag_g,
            pc: &mut *pc,
            alpha_p,
        };
        let out = compose_normal(ctx, px, pi, r.params, r.isolated, r.set, r.fast, rules);
        let composed = out.is_some();
        if let (Some(f), Some(px)) = (
            shape_g,
            r.p_shape
                .and_then(|p| prow.get_mut(p))
                .and_then(|pl| pl.get_mut(x)),
        ) && let Some(v) = parent_shape::<D>(
            (px.get(), f.get(), pi.get()),
            composed,
            r.parent_knockout,
            rules,
            &mut ctx.differs,
        ) {
            *px = v;
        }
        let Some(out) = out else { continue };
        if let Some(a) = out.alpha {
            for (p, &v) in pc.iter().enumerate() {
                if let Some(px) = prow.get_mut(p).and_then(|pl| pl.get_mut(x)) {
                    *px = v;
                }
            }
            if let Some(px) = prow.get_mut(r.n).and_then(|pl| pl.get_mut(x)) {
                *px = a;
            }
        }
        if let (Some(v), Some(px)) = (
            out.ag,
            r.p_ag
                .and_then(|p| prow.get_mut(p))
                .and_then(|pl| pl.get_mut(x)),
        ) {
            *px = D::S::of(D::union(px.get(), v.get(), rules));
        }
    }
}

/// Whether pixel `i` of the row may take the compose skip or copy: there the general loop changes
/// no plane and no counter beyond them. Not at 16 bits with the shape planes of the group and the
/// parent (`parent_shape`: the gs value under `gs_parent_shape`, else O5, also on a skipped pixel)
/// and not at 16 bits outside the mask frame (`Mask::pi`: the gs value under `gs_mask_outside`,
/// else O2).
fn quick<D: Depth>(r: &RowArgs<'_, D>, i: usize) -> bool {
    let shapes = r.g_shape.is_some() && r.p_shape.is_some();
    let outside = r
        .mask
        .is_some_and(|m| !m.frame().contains(r.ax0 + i as u32, r.y));
    !(D::SIXTEEN && (shapes || outside))
}

/// The group being closed into a knockout parent ([`compose_knockout`]).
struct Closing {
    isolated: bool,
    /// A pixel of shape 1 and opacity 0 at π ≠ `MAX` is skipped: the gs rule
    /// ([`Rules::gs_ko_iso_zero`]), or π is the group's shape ([`Stack::alpha_is_shape`]).
    skip_zero: bool,
    /// The count [`Work::ko_iso_zero`] of this close.
    zero: u64,
}

/// Initial backdrop of the knockout parent for [`compose_row_knockout`]: span `bd`, pixel `bdc`, O7
/// — `mask_skip`.
struct Backdrop<'a, S> {
    bd: &'a Strip<S>,
    bdc: &'a mut [S],
    mask_skip: bool,
}

/// Pixels of a row with a knockout parent — the same computation as in the general loop of
/// [`Stack::compose`]: initial backdrop `bd`, [`compose_knockout`], O7 at `mask_skip`.
#[inline(never)]
fn compose_row_knockout<D: Depth>(
    ctx: &mut Ctx<D>,
    prow: &mut [&mut [D::S]],
    r: RowArgs<'_, D>,
    k: Backdrop<'_, D::S>,
    (gc, pc): (&mut [D::S], &mut [D::S]),
    (rules, closing): (&Rules, &mut Closing),
) {
    let Backdrop { bd, bdc, mask_skip } = k;
    let gp = |p: usize, i: usize| -> D::S {
        r.data.get(p * r.w + r.lo + i).copied().unwrap_or_default()
    };
    for i in 0..r.len {
        let x = r.fx + i;
        let alpha_g = gp(r.gn, i);
        let shape_g = r.g_shape.map(|p| gp(p, i));
        let ag_g = r.g_ag.map(|p| gp(p, i));
        // The compose skip: a pixel outside the group's shape, which `compose_knockout` skips,
        // without O7's write (`mask_skip`).
        if !mask_skip && quick(&r, i) {
            let f = shape_g.unwrap_or(D::S::MAX);
            let outside = if r.isolated {
                ag_g.is_some_and(|a| a.get() == 0)
            } else {
                ag_g.is_none_or(|a| a.get() == 0)
            };
            // π is not needed: under `quick` it changes no counter.
            if f.get() == 0 || outside {
                continue;
            }
        }
        for (p, v) in gc.iter_mut().enumerate() {
            *v = gp(p, i);
        }
        for (p, v) in pc.iter_mut().enumerate() {
            *v = prow
                .get(p)
                .and_then(|pl| pl.get(x))
                .copied()
                .unwrap_or_default();
        }
        let alpha_p = prow
            .get(r.n)
            .and_then(|pl| pl.get(x))
            .copied()
            .unwrap_or_default();
        let pi = match r.mask {
            Some(m) => m.pi(
                r.params.alpha,
                r.ax0 + i as u32,
                r.y,
                rules,
                &mut ctx.differs,
            ),
            None => r.params.alpha,
        };
        let px = Px {
            gc: &mut *gc,
            alpha_g,
            shape_g,
            ag_g,
            pc: &mut *pc,
            alpha_p,
        };
        for (p, v) in bdc.iter_mut().enumerate() {
            *v = bd.get(p, i);
        }
        let (out, outside) = match compose_knockout(
            ctx,
            px,
            (&*bdc, bd.get(r.n, i)),
            pi,
            r.params,
            closing,
            rules,
        ) {
            Ok(out) => (Some(out), false),
            Err(outside) => (None, outside),
        };
        let composed = out.is_some();
        if outside
            && mask_skip
            && let Some(px) = prow.get_mut(r.n).and_then(|pl| pl.get_mut(x))
        {
            mask_skip_px(px, pi, rules, &mut ctx.differs);
        }
        if let (Some(f), Some(px)) = (
            shape_g,
            r.p_shape
                .and_then(|p| prow.get_mut(p))
                .and_then(|pl| pl.get_mut(x)),
        ) && let Some(v) = parent_shape::<D>(
            (px.get(), f.get(), pi.get()),
            composed,
            r.parent_knockout,
            rules,
            &mut ctx.differs,
        ) {
            *px = v;
        }
        let Some(out) = out else { continue };
        if let Some(a) = out.alpha {
            for (p, &v) in pc.iter().enumerate() {
                if let Some(px) = prow.get_mut(p).and_then(|pl| pl.get_mut(x)) {
                    *px = v;
                }
            }
            if let Some(px) = prow.get_mut(r.n).and_then(|pl| pl.get_mut(x)) {
                *px = a;
            }
        }
        if let (Some(v), Some(px)) = (
            out.ag,
            r.p_ag
                .and_then(|p| prow.get_mut(p))
                .and_then(|pl| pl.get_mut(x)),
        ) {
            *px = D::S::of(D::union(px.get(), v.get(), rules));
        }
    }
}

/// Composing with a non-knockout parent. `#[inline(always)]`: inlined into
/// [`compose_row_normal`] and the general loop of `compose`; a call per pixel costs more.
///
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn compose_normal<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    pi: D::S,
    params: Params<D>,
    isolated: bool,
    set: Set,
    (fast, prime): (bool, bool),
    rules: &Rules,
) -> Option<Out<D::S>> {
    if isolated {
        if px.alpha_g.get() == 0 {
            return None;
        }
        let a = if pi != D::S::MAX {
            D::S::of(D::mul(px.alpha_g.get(), pi.get(), rules))
        } else {
            px.alpha_g
        };
        if a.get() == 0 {
            return None;
        }
        let r = ctx.composite_with(px.pc, px.alpha_p, px.gc, a, params.mode, set, fast, prime);
        return Some(Out {
            alpha: Some(r),
            ag: Some(a),
        });
    }
    let x = px.ag_g.unwrap_or_default();
    if x.get() == 0 {
        return None;
    }
    if params.mode == Mode::Normal && pi == D::S::MAX {
        px.pc.copy_from_slice(px.gc);
        return Some(Out {
            alpha: (px.alpha_g.get() != 0).then_some(px.alpha_g),
            ag: Some(x),
        });
    }
    decompose(ctx, px.gc, px.pc, x, px.alpha_p, rules);
    let a = D::S::of(D::mul(x.get(), pi.get(), rules));
    if a.get() == 0 {
        return Some(Out {
            alpha: None,
            ag: Some(D::S::default()),
        });
    }
    let r = ctx.composite(px.pc, px.alpha_p, px.gc, a, params.mode, set, false);
    Some(Out {
        alpha: (r.get() != 0).then_some(r),
        ag: Some(a),
    })
}

/// Group `TK` with a non-knockout parent: per the standard — [`compose_normal`] (Normal, alpha 1: a
/// copy); gs — `CompatibleOverprint` mode without a copy: x = a_g of the group, decomposition of a
/// non-isolated group, α_G = M(x, π), the parent's a_g ← U(a_g, α_G), at α_P = 0 — (ĝ, α_G),
/// otherwise the drawn channels `drawn` — L(p̂, ĝ, R(α_G, aᵣ)), the others do not change. In normal
/// operation — per the standard, with the count `differs[7]` where the branches give different
/// results.
fn compose_text<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    pi: D::S,
    params: Params<D>,
    set: Set,
    drawn: Drawn<'_>,
    rules: &Rules,
) -> Option<Out<D::S>> {
    let x = px.ag_g.unwrap_or_default();
    let mut gc = px.gc.to_vec();
    let mut pc = px.pc.to_vec();
    let gs = (x.get() != 0).then(|| {
        decompose(ctx, &mut gc, &pc, x, px.alpha_p, rules);
        let a = D::S::of(D::mul(x.get(), pi.get(), rules));
        if a.get() == 0 {
            return Out {
                alpha: None,
                ag: Some(a),
            };
        }
        let r = ctx.overprint_co(&mut pc, px.alpha_p, &gc, a, (drawn.channels, drawn.opm1));
        Out {
            alpha: Some(r),
            ag: Some(a),
        }
    });
    if rules.gs_text_co {
        if gs.as_ref().is_some_and(|o| o.alpha.is_some()) {
            px.pc.copy_from_slice(&pc);
        }
        return gs;
    }
    let alpha_p = px.alpha_p;
    let Px {
        gc: g_std,
        pc: p_std,
        alpha_g,
        shape_g,
        ag_g,
        ..
    } = px;
    let standard = compose_normal(
        ctx,
        Px {
            gc: &mut *g_std,
            alpha_g,
            shape_g,
            ag_g,
            pc: &mut *p_std,
            alpha_p,
        },
        pi,
        params,
        false,
        set,
        (false, false),
        rules,
    );
    // Result of the parent's pixel for each branch: colour and alpha (if changed), contribution to
    // a_g.
    let result = |out: &Option<Out<D::S>>, c: &[D::S]| match out {
        Some(o) => (o.alpha.map(|a| (a, c.to_vec())), o.ag),
        None => (None, None),
    };
    if result(&standard, p_std) != result(&gs, &pc) {
        ctx.differs[7] += 1;
    }
    standard
}

/// Nested Type 3 glyph group with a knockout parent: x = a_g of the group, aₛ = M(x, π),
/// relative to the initial backdrop BD — [`Ctx::composite_drawn`]; the parent's a_g ← U(a_g,
/// aₛ) (the caller).
fn compose_glyph<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    (bdc, a_bd): (&[D::S], D::S),
    pi: D::S,
    drawn: Drawn<'_>,
    rules: &Rules,
) -> Result<Out<D::S>, Skip> {
    let f = px.shape_g.unwrap_or(D::S::MAX);
    let x = px.ag_g.unwrap_or_default();
    if f.get() == 0 || x.get() == 0 {
        return Err(true);
    }
    decompose(ctx, px.gc, px.pc, x, px.alpha_p, rules);
    let a_s = D::S::of(D::mul(x.get(), pi.get(), rules));
    px.pc.copy_from_slice(bdc);
    if a_s.get() == 0 {
        return Ok(Out {
            alpha: Some(a_bd),
            ag: Some(a_s),
        });
    }
    if a_bd.get() == 0 {
        px.pc.copy_from_slice(px.gc);
        return Ok(Out {
            alpha: Some(a_s),
            ag: Some(a_s),
        });
    }
    let r = ctx.composite_drawn(px.pc, a_bd, px.gc, a_s, (drawn.channels, drawn.opm1));
    Ok(Out {
        alpha: Some(r),
        ag: Some(a_s),
    })
}

/// Image group with `op` under a mask with a non-knockout parent: α_G = M(α_g, π) (`/Matte` was
/// removed earlier). Per the standard — application of an object with overprint [`Ctx::overprint`]
/// (undrawn — 'colourant × alpha'; ISO 32000-1 11.3.6, 11.7.4.2). `gs_co` — gs composes the group
/// in `CompatibleOverprint` (error O12, [`Ctx::overprint_co`]: undrawn do not change): with
/// [`Rules::gs_image_co`] — so, otherwise per the standard with the count `differs[11]` where the
/// branches give different results. The standard here — under any rules: there is no O4 application
/// error for this group and its count is not kept (the gs rule for the group is O12; without
/// `gs_co` the difference is carried by the caller's entries).
///
fn compose_image<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    pi: D::S,
    (drawn, gs_co): (Drawn<'_>, bool),
    rules: &Rules,
) -> Option<Out<D::S>> {
    if px.alpha_g.get() == 0 {
        return None;
    }
    let a = if pi != D::S::MAX {
        D::S::of(D::mul(px.alpha_g.get(), pi.get(), rules))
    } else {
        px.alpha_g
    };
    if a.get() == 0 {
        return None;
    }
    let ch = (drawn.channels, drawn.opm1);
    if gs_co && rules.gs_image_co {
        let r = ctx.overprint_co(px.pc, px.alpha_p, px.gc, a, ch);
        return Some(Out {
            alpha: Some(r),
            ag: Some(a),
        });
    }
    let gs = gs_co.then(|| {
        let mut pc = px.pc.to_vec();
        let r = ctx.overprint_co(&mut pc, px.alpha_p, px.gc, a, ch);
        (r, pc)
    });
    let (o4, kept) = (ctx.differs[3], ctx.rules);
    ctx.rules.gs_overprint_last = false;
    let r = ctx.overprint(px.pc, px.alpha_p, px.gc, a, drawn.channels, drawn.opm1);
    (ctx.differs[3], ctx.rules) = (o4, kept);
    if let Some((r_gs, pc_gs)) = gs
        && (r_gs != r || pc_gs.as_slice() != &*px.pc)
    {
        ctx.differs[11] += 1;
    }
    Some(Out {
        alpha: Some(r),
        ag: Some(a),
    })
}

/// Image group with `op` under a mask with a knockout parent: an elementary object with overprint
/// relative to the initial backdrop BD — α_G = M(α_g, π), ISO 32000-1 §11.3.6 with B = c_s for
/// drawn channels and c_b for the others (§11.7.4.3) — [`Ctx::composite_drawn`], as for the nested
/// glyph group O9. Outside the group's shape — the skip 'outside shape' ([`Skip`], as for
/// [`compose_knockout`]).
///
///
///
///
/// The [`compose_knockout`] branch of an isolated group 'π ≠ `MAX` and (f ≠ `MAX` or α_g = 0) —
/// skip without writing' is absent here: it is unreachable. The group holds one image with shape 0
/// or `MAX` and content alpha `MAX` (the object alpha is the group's, set by the caller in
/// `ifpdf-render`), so f ≠ `MAX` and α_g = 0 occur only at f = 0 — this is the skip 'outside shape'
/// above.
fn compose_image_knockout<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    (bdc, a_bd): (&[D::S], D::S),
    pi: D::S,
    drawn: Drawn<'_>,
) -> Result<Out<D::S>, Skip> {
    let rules = ctx.rules;
    let f = px.shape_g.unwrap_or(D::S::MAX);
    if f.get() == 0 {
        return Err(true);
    }
    let alpha = if pi != D::S::MAX {
        D::S::of(D::mul(px.alpha_g.get(), pi.get(), &rules))
    } else {
        px.alpha_g
    };
    px.pc.copy_from_slice(bdc);
    if alpha.get() == 0 {
        return Ok(Out {
            alpha: Some(a_bd),
            ag: Some(alpha),
        });
    }
    if a_bd.get() == 0 {
        px.pc.copy_from_slice(px.gc);
        return Ok(Out {
            alpha: Some(alpha),
            ag: Some(alpha),
        });
    }
    let r = ctx.composite_drawn(px.pc, a_bd, px.gc, alpha, (drawn.channels, drawn.opm1));
    Ok(Out {
        alpha: Some(r),
        ag: Some(alpha),
    })
}

/// Skip of a group pixel with a knockout parent: `true` — 'outside shape' (shape of an isolated
/// group 0, a_g of a non-isolated one 0), where gs at 16 bits under a mask writes π into the alpha
/// of the isolated parent; `false` — a skip without writing (an isolated group with a fractional
/// shape or α_G = 0 at π ≠ `MAX`).
type Skip = bool;

/// Composing with a knockout parent (ISO 32000-2 11.4.6): the result relative to its initial
/// backdrop `bd`; `Err` — the pixel is skipped ([`Skip`]). `#[inline(always)]`: inlined into
/// [`compose_row_knockout`] and the general loop of `compose`; a call per pixel costs more.
///
#[inline(always)]
fn compose_knockout<D: Depth>(
    ctx: &mut Ctx<D>,
    px: Px<'_, D::S>,
    bd: (&[D::S], D::S),
    pi: D::S,
    params: Params<D>,
    closing: &mut Closing,
    rules: &Rules,
) -> Result<Out<D::S>, Skip> {
    let f = px.shape_g.unwrap_or(D::S::MAX);
    let (bdc, a_bd) = bd;
    let alpha;
    if closing.isolated {
        if f.get() == 0 || px.ag_g.is_some_and(|a| a.get() == 0) {
            return Err(true);
        }
        if pi != D::S::MAX {
            if f != D::S::MAX {
                return Err(false);
            }
            // Shape 1, opacity 0: by ISO 32000-2 §11.4.6 the initial backdrop, as at π = `MAX`.
            if px.alpha_g.get() == 0 {
                if closing.skip_zero {
                    return Err(false);
                }
                // Counted where the gs rule would leave another pixel.
                if px.alpha_p != a_bd || *px.pc != *bdc {
                    closing.zero = closing.zero.saturating_add(1);
                }
            }
            alpha = D::S::of(D::mul(px.alpha_g.get(), pi.get(), rules));
        } else {
            alpha = px.alpha_g;
        }
    } else {
        let x = px.ag_g.unwrap_or_default();
        if f.get() == 0 || x.get() == 0 {
            return Err(true);
        }
        // Normal and π = 255 — a copy of the group pixel [measurement S148].
        if params.mode == Mode::Normal && pi == D::S::MAX {
            px.pc.copy_from_slice(px.gc);
            return Ok(Out {
                alpha: Some(px.alpha_g),
                ag: Some(x),
            });
        }
        decompose(ctx, px.gc, px.pc, x, px.alpha_p, rules);
        alpha = D::S::of(D::mul(x.get(), pi.get(), rules));
    }
    if alpha.get() == 0 {
        px.pc.copy_from_slice(bdc);
        return Ok(Out {
            alpha: Some(a_bd),
            ag: Some(alpha),
        });
    }
    if a_bd.get() == 0 {
        px.pc.copy_from_slice(px.gc);
        return Ok(Out {
            alpha: Some(alpha),
            ag: Some(alpha),
        });
    }
    px.pc.copy_from_slice(bdc);
    let set = if params.mode == Mode::Normal {
        Set::None
    } else {
        Set::All
    };
    let r = ctx.composite(px.pc, a_bd, px.gc, alpha, params.mode, set, false);
    Ok(Out {
        alpha: Some(r),
        ag: Some(alpha),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The steps of [`beneath`].
        pub(super) static WALKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    use crate::stack::Source;

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }

        /// Sample of depth `S`: 0 and `MAX` more often than the others; at 8 bits — the former
        /// byte.
        fn sample<S: Sample>(&mut self) -> S {
            match self.below(8) {
                0 => S::default(),
                1 => S::MAX,
                _ => S::of((self.next() & S::MAX.get() as u64) as i32),
            }
        }
    }

    /// Modes of the scene [`scene`]; the last one, `CompatibleOverprint`, only for application.
    const MODES: [Mode; 17] = [
        Mode::Normal,
        Mode::Multiply,
        Mode::Screen,
        Mode::Overlay,
        Mode::HardLight,
        Mode::ColorDodge,
        Mode::ColorBurn,
        Mode::Darken,
        Mode::Lighten,
        Mode::Difference,
        Mode::Exclusion,
        Mode::Hue,
        Mode::Saturation,
        Mode::Color,
        Mode::Luminosity,
        Mode::SoftLight,
        Mode::CompatibleOverprint,
    ];

    /// Where the scene [`scene`] runs: a page with a group of 4, 3 or 1 process channels or the
    /// content of a soft mask.
    #[derive(Clone, Copy, Debug)]
    enum Where {
        Page(u8),
        Mask,
    }

    /// Conversion of an RGB and Gray page group to CMYK at output: any deterministic one — both
    /// scene paths convert the same.
    struct Naive;

    impl<S: Sample> Convert<S> for Naive {
        fn convert(&mut self, from: u8, to: u8, src: &[S], dst: &mut [S]) {
            let (from, to) = (usize::from(from.max(1)), usize::from(to.max(1)));
            let max = S::MAX.get();
            for (s, d) in src.chunks_exact(from).zip(dst.chunks_exact_mut(to)) {
                for (k, v) in d.iter_mut().enumerate() {
                    *v = S::of(max - ((s[k % from].get() + k as i32 * 37) & max));
                }
            }
        }
    }

    /// Page: backdrop, then (sometimes in an isolated or knockout group) a non-isolated knockout
    /// group with objects — the result by the pixel path and the fast one. In the mask content —
    /// the same in the mask buffer (grey, without spot colourants); the result is the mask values.
    /// `fast = false` — without the fast paths of application and composing and without row
    /// functions (the general loop). The second — the count of gs error O13 (`gs_differs[12]`): the
    /// rules of normal operation ([`Rules::ENGINE`]) or gs mode without the gs rule of SoftLight:
    /// SoftLight 16 bits per the standard with a count.
    fn scene<D: Depth>(seed: u64, place: Where, fast: bool) -> Scene<D> {
        let page = Rect::new(0, 0, 9, 5);
        let (planes, _, w) = scene_on::<D>(seed, place, fast, page, None, false);
        (planes, w.gs_differs, w.luminosity_differs)
    }

    /// The result of [`scene`]: the planes, the whole `gs_differs` and `luminosity_differs`.
    type Scene<D> = (Vec<Vec<<D as Depth>::S>>, [u64; GS_ERRORS], u64);

    /// The drawn channels of an overprint source of `n` channels in a buffer of `process` process
    /// channels: a random subset, non-empty after OPM 1's exclusion of spot colourants; OPM 1 only
    /// with four process channels.
    fn drawn_of(rng: &mut Lcg, process: u8, n: usize) -> (Vec<bool>, bool) {
        let opm1 = process == 4 && rng.below(2) == 0;
        let mut drawn: Vec<bool> = (0..n).map(|_| rng.below(2) == 0).collect();
        let reach = if opm1 { usize::from(process) } else { n };
        if !drawn.iter().take(reach).any(|&d| d) {
            let i = rng.below(reach.max(1) as u64) as usize;
            if let Some(d) = drawn.get_mut(i) {
                *d = true;
            }
        }
        (drawn, opm1)
    }

    /// Scene [`scene`] on the page buffer `page` (the whole 9 × 5 page or a band of its rows);
    /// `base` — the page's decision about the first event of the base buffer (a band — before the
    /// marks); `apart` — a mark with an ink per pixel handed over as a mark per pixel. The result is
    /// the planes, the decision about the first event, the work.
    fn scene_on<D: Depth>(
        seed: u64,
        place: Where,
        fast: bool,
        page: Rect,
        base: Option<bool>,
        apart: bool,
    ) -> (Vec<Vec<D::S>>, Option<bool>, Work) {
        let mut rng = Lcg(seed);
        let mut rules = Rules::GS;
        match rng.below(10) {
            0 => rules.knockout_normal = false,
            1 => rules.rounding = false,
            2 => rules.complement = false,
            3 => rules.knockout_spots = false,
            4 => rules = Rules::ENGINE,
            5 => rules.gs_softlight16 = false,
            // `parent_shape`'s and `Mask::pi`'s 16-bit branches alone.
            6 => rules.gs_parent_shape = false,
            7 => rules.gs_mask_outside = false,
            _ => {}
        }
        let spots = rng.below(3) as usize;
        let mut w = Work::new(u64::MAX, u64::MAX);
        let (page_group, process, spots_in) = match place {
            Where::Page(4) => (None, 4u8, spots),
            Where::Page(p) => (
                Some(PageGroup {
                    knockout: false,
                    process: p,
                }),
                p,
                spots,
            ),
            Where::Mask => (None, 1, 0),
        };
        let layout = Layout { process: 4, spots };
        let mut st =
            Stack::<D>::with_depth(page, layout, page_group, rules, &mut w).expect("stack");
        if let Some(by_mark) = base {
            st.set_base_by_mark(by_mark);
        }
        st.mark_span = fast;
        st.knockout_span = fast;
        st.group_span = fast;
        st.row_paths = fast;
        if let Where::Mask = place {
            let backdrop = (rng.below(2) == 0).then(|| rng.below(256) as f32 / 255.0);
            st.push_mask(Rect::new(0, 1, 8, 5), backdrop, &mut w)
                .expect("mask");
        }
        let n = usize::from(process) + spots_in;
        let mut inks: Vec<Vec<D::S>> = Vec::new();
        let mark = |st: &mut Stack<D>, rng: &mut Lcg, inks: &mut Vec<Vec<D::S>>, w: &mut Work| {
            let y = rng.below(5) as u32;
            let x0 = rng.below(9) as u32;
            let x1 = x0 + 1 + rng.below(9) as u32;
            let row = rng.below(2) == 0;
            let len = (x1 - x0) as usize;
            let ink: Vec<D::S> = (0..if row { len * n } else { n })
                .map(|_| rng.sample())
                .collect();
            inks.push(ink);
            let ink = inks.last().map(Vec::as_slice).unwrap_or_default();
            // Overprint sources: the V5 span path takes them.
            let (drawn, opm1) = drawn_of(rng, st.top_layout().process, n);
            let overprint = (rng.below(3) == 0).then_some(Drawn {
                channels: &drawn,
                opm1,
                flat: rng.below(2) == 0,
            });
            let src = Source {
                ink: if row { Ink::Row(ink) } else { Ink::Const(ink) },
                alpha: rng.sample(),
                shape: rng.sample(),
                mode: MODES[rng.below(17) as usize],
                overprint,
            };
            if apart && row {
                for (x, pixel) in (x0..x1).zip(ink.chunks_exact(n)) {
                    let ink = Ink::Const(pixel);
                    st.mark(y, x, x + 1, &Source { ink, ..src }, w)
                        .expect("pixel");
                }
                return;
            }
            st.mark(y, x0, x1, &src, w).expect("mark");
        };
        // 'After mask' on some levels: the 16-bit exclusions of the span paths.
        //
        let after_mask = |st: &mut Stack<D>, rng: &mut Lcg| {
            if rng.below(4) == 0 {
                st.mask_state(true);
            }
        };
        after_mask(&mut st, &mut rng);
        for _ in 0..rng.below(6) {
            mark(&mut st, &mut rng, &mut inks, &mut w);
        }
        // Outer groups (isolated, knockout, non-isolated, non-isolated in a knockout one, a Type 3
        // glyph group — `true` in the third place — alone and in a knockout one): the group alpha
        // and the parent's shape are visible when it is composed; overprint in a glyph group is
        // without keeping 'colourant × alpha'.
        let outer: &[(bool, bool, bool)] = match rng.below(7) {
            0 => &[],
            1 => &[(true, false, false)],
            2 => &[(false, true, false)],
            3 => &[(false, false, false)],
            4 => &[(false, true, false), (false, false, false)],
            5 => &[(false, false, true)],
            _ => &[(false, true, false), (false, false, true)],
        };
        for &(isolated, knockout, glyph) in outer {
            if glyph {
                st.push_glyph_group(Rect::new(0, 0, 8, 5), rng.sample(), &mut w)
                    .expect("glyph group");
            } else {
                // Opaque Normal groups at alpha 1: the compose copy.
                let opaque = rng.below(3) == 0;
                let p = Params::<D> {
                    isolated,
                    knockout,
                    alpha: if opaque { D::S::MAX } else { rng.sample() },
                    mode: if opaque {
                        Mode::Normal
                    } else {
                        MODES[rng.below(16) as usize]
                    },
                };
                st.push_group(Rect::new(0, 0, 8, 5), p, None, &mut w)
                    .expect("group");
            }
            after_mask(&mut st, &mut rng);
            for _ in 0..rng.below(3) {
                mark(&mut st, &mut rng, &mut inks, &mut w);
            }
        }
        // Implicit group `B` (alpha 1, Normal) — every second one.
        let plain = rng.below(2) == 0;
        let p = Params::<D> {
            isolated: false,
            knockout: true,
            alpha: if plain { D::S::MAX } else { rng.sample() },
            mode: if plain {
                Mode::Normal
            } else {
                MODES[rng.below(16) as usize]
            },
        };
        let frame = Rect::new(rng.below(3) as u32, 0, 6 + rng.below(4) as u32, 5);
        st.push_group(frame, p, None, &mut w).expect("knockout");
        after_mask(&mut st, &mut rng);
        for _ in 0..1 + rng.below(6) {
            mark(&mut st, &mut rng, &mut inks, &mut w);
        }
        // Some groups close through a soft mask on a frame narrower than the group: composed
        // pixels outside the mask frame, π rounding to 0. Not in the mask content scenes.
        //
        let close = |st: &mut Stack<D>, rng: &mut Lcg, w: &mut Work| {
            if matches!(place, Where::Mask) || rng.below(3) != 0 {
                st.pop_group(None, None, w).expect("close");
                return;
            }
            let backdrop = (rng.below(2) == 0).then(|| rng.below(256) as f32 / 255.0);
            st.push_mask(Rect::new(0, 1, 8, 5), backdrop, w)
                .expect("soft mask");
            for _ in 0..rng.below(4) {
                let gray = [rng.sample::<D::S>()];
                let src = Source {
                    ink: Ink::Const(&gray),
                    alpha: rng.sample(),
                    shape: rng.sample(),
                    mode: Mode::Normal,
                    overprint: None,
                };
                let (y, x0) = (rng.below(5) as u32, rng.below(9) as u32);
                st.mark(y, x0, x0 + 1 + rng.below(9) as u32, &src, w)
                    .expect("soft mask mark");
            }
            let mask = st
                .pop_mask(rng.below(2) == 0, &D::identity(), w)
                .expect("soft mask");
            st.pop_group(Some(&mask), None, w)
                .expect("close through the mask");
            mask.release(w);
        };
        close(&mut st, &mut rng, &mut w);
        for &(_, _, glyph) in outer.iter().rev() {
            if glyph {
                let (drawn, opm1) = drawn_of(&mut rng, st.top_layout().process, n);
                let drawn = Drawn {
                    channels: &drawn,
                    opm1,
                    flat: true,
                };
                st.pop_glyph_group(drawn, &mut w)
                    .expect("close the glyph group");
            } else {
                close(&mut st, &mut rng, &mut w);
            }
        }
        if let Where::Mask = place {
            let alpha = rng.below(2) == 0;
            let mask = st.pop_mask(alpha, &D::identity(), &mut w).expect("mask");
            let values = vec![
                (0..5)
                    .flat_map(|y| (0..9).map(move |x| (x, y)))
                    .map(|(x, y)| mask.value(x, y))
                    .collect(),
            ];
            return (values, st.base_by_mark(), w);
        }
        let additive = process != 4;
        let by_mark = st.base_by_mark();
        let planes = st
            .finish(
                additive.then_some(&mut Naive as &mut dyn Convert<D::S>),
                &mut w,
            )
            .expect("page");
        (planes, by_mark, w)
    }

    /// Bands = page: the same scene on band buffers of rows [y0, y1) with the page's decision about
    /// the first event of the base buffer, glued in order — the same planes; the per-row work
    /// counters (`pixels`, `touched`, `gs_differs`) summed over bands — the same as for the page.
    ///
    #[test]
    fn bands_join_to_page() {
        fn check<D: Depth>(seed: u64, place: Where, fast: bool) {
            let (whole, by_mark, work) =
                scene_on::<D>(seed, place, fast, Rect::new(0, 0, 9, 5), None, false);
            for height in [1u32, 2, 3] {
                let mut planes: Vec<Vec<D::S>> = vec![Vec::new(); whole.len()];
                let (mut pixels, mut touched, mut differs) = (0u64, 0u64, [0u64; GS_ERRORS]);
                let mut y0 = 0;
                while y0 < 5 {
                    let y1 = (y0 + height).min(5);
                    let band = Rect::new(0, y0, 9, y1);
                    let (got, _, w) = scene_on::<D>(seed, place, fast, band, by_mark, false);
                    assert_eq!(got.len(), whole.len(), "seed {seed}, planes");
                    for (all, part) in planes.iter_mut().zip(got) {
                        all.extend(part);
                    }
                    pixels += w.pixels;
                    touched += w.touched;
                    for (d, g) in differs.iter_mut().zip(w.gs_differs) {
                        *d += g;
                    }
                    y0 = y1;
                }
                let at = format!("seed {seed}, {place:?}, fast {fast}, band {height}");
                assert!(planes == whole, "{at}: planes");
                assert_eq!(pixels, work.pixels, "{at}: pixels");
                assert_eq!(touched, work.touched, "{at}: touched");
                assert_eq!(differs, work.gs_differs, "{at}: gs_differs");
            }
        }
        // The page's first event — a mark of row 0, then an isolated Normal group (fast composing
        // path): for bands without row 0 the decision comes from the page.
        fn first_mark<D: Depth>(seed: u64, page: Rect, base: Option<bool>) -> Vec<Vec<D::S>> {
            let mut rng = Lcg(seed);
            let mut w = Work::new(u64::MAX, u64::MAX);
            let layout = Layout {
                process: 4,
                spots: 0,
            };
            let mut st =
                Stack::<D>::with_depth(page, layout, None, Rules::ENGINE, &mut w).expect("stack");
            if let Some(by_mark) = base {
                st.set_base_by_mark(by_mark);
            }
            let mark = |st: &mut Stack<D>, rng: &mut Lcg, y: u32, w: &mut Work| {
                let ink: Vec<D::S> = (0..4).map(|_| rng.sample()).collect();
                let src = Source {
                    ink: Ink::Const(&ink),
                    alpha: rng.sample(),
                    shape: D::S::MAX,
                    mode: Mode::Normal,
                    overprint: None,
                };
                st.mark(y, rng.below(4) as u32, 5 + rng.below(5) as u32, &src, w)
                    .expect("mark");
            };
            mark(&mut st, &mut rng, 0, &mut w);
            // Soft mask of the group (at 16 bits — `U′` of the fast path).
            st.push_mask(Rect::new(0, 0, 9, 5), None, &mut w)
                .expect("mask");
            for y in 0..5 {
                let gray: Vec<D::S> = vec![rng.sample()];
                let src = Source {
                    ink: Ink::Const(&gray),
                    alpha: D::S::MAX,
                    shape: D::S::MAX,
                    mode: Mode::Normal,
                    overprint: None,
                };
                st.mark(
                    y,
                    rng.below(3) as u32,
                    6 + rng.below(4) as u32,
                    &src,
                    &mut w,
                )
                .expect("mask mark");
            }
            let soft = st.pop_mask(false, &D::identity(), &mut w).expect("mask");
            let p = Params::<D> {
                isolated: true,
                knockout: false,
                alpha: rng.sample(),
                mode: Mode::Normal,
            };
            st.push_group(Rect::new(0, 0, 9, 5), p, None, &mut w)
                .expect("group");
            for y in 1..5 {
                mark(&mut st, &mut rng, y, &mut w);
            }
            st.pop_group(Some(&soft), None, &mut w).expect("close");
            st.finish(None, &mut w).expect("page")
        }
        fn first_event<D: Depth>(seed: u64) {
            let whole = first_mark::<D>(seed, Rect::new(0, 0, 9, 5), None);
            let mut planes: Vec<Vec<D::S>> = vec![Vec::new(); whole.len()];
            for (y0, y1) in [(0, 1), (1, 5)] {
                let got = first_mark::<D>(seed, Rect::new(0, y0, 9, y1), Some(true));
                for (all, part) in planes.iter_mut().zip(got) {
                    all.extend(part);
                }
            }
            assert!(planes == whole, "seed {seed}: the first page event");
        }
        for seed in 0..64 {
            first_event::<D8>(seed);
            first_event::<crate::depth::D16>(seed);
        }
        for seed in 0..400 {
            for place in [Where::Page(4), Where::Page(3), Where::Page(1)] {
                for fast in [true, false] {
                    check::<D8>(seed, place, fast);
                    check::<crate::depth::D16>(seed, place, fast);
                }
            }
        }
    }

    /// The parent's shape per the standard — Union (ISO 32000-1 §11.3.7.3, b + s − b·s in `f64`),
    /// in gs mode — 'or'; at shapes 0 and 65535 the branches coincide, at a fractional shape they
    /// diverge.
    #[test]
    fn parent_shape_kernel() {
        use crate::depth::D16;
        let shape = |fp, f, composed, rules: &Rules, d: &mut [u64; GS_ERRORS]| {
            parent_shape::<D16>((fp, f, 65535), composed, false, rules, d)
        };
        let mut d = [0u64; GS_ERRORS];
        for (fp, f) in [(0, 0), (0, 65535), (65535, 0), (65535, 65535)] {
            let gs = shape(fp, f, true, &Rules::GS, &mut d);
            let std = shape(fp, f, true, &Rules::ENGINE, &mut d);
            assert_eq!(gs, std, "{fp} {f}");
        }
        assert_eq!(d, [0; GS_ERRORS]);
        for (fp, f) in [(0, 32768), (16384, 16384), (40000, 20000)] {
            let gs = shape(fp, f, true, &Rules::GS, &mut d).expect("gs");
            let std = shape(fp, f, true, &Rules::ENGINE, &mut d).expect("standard");
            let (b, s) = (f64::from(fp) / 65535.0, f64::from(f) / 65535.0);
            let iso = (b + s - b * s) * 65535.0;
            assert!(
                (f64::from(std) - iso).abs() <= 1.0,
                "{fp} {f}: {std} against {iso}"
            );
            assert_eq!(gs, 65535);
        }
        assert_eq!(d[4], 3);
        // Skipped pixel: per the standard the parent's shape does not change, gs — 'or'.
        assert_eq!(shape(0, 19661, false, &Rules::ENGINE, &mut d), None);
        assert_eq!(shape(0, 19661, false, &Rules::GS, &mut d), Some(65535));
        assert_eq!(d[4], 4);
    }

    /// O2 (R4): an object outside the mask frame. Per the standard (ISO 32000-1 11.6.5.2) π =
    /// A·μ(bg) — in `f64` with μ(bg) as given (interpolation of `/TR` is not part of the
    /// comparison, R11); the gs branch — an 8-bit formula on 16-bit numbers.
    #[test]
    fn mask_outside_kernel() {
        use crate::depth::D16;
        for gb in [0.9f32, 0.5, 0.2] {
            let mut w = Work::new(u64::MAX, u64::MAX);
            let page = Rect::new(0, 0, 2, 1);
            let layout = Layout {
                process: 4,
                spots: 0,
            };
            let mut st =
                Stack::<D16>::with_depth(page, layout, None, Rules::ENGINE, &mut w).expect("stack");
            st.push_mask(Rect::new(0, 0, 1, 1), Some(gb), &mut w)
                .expect("mask");
            let id = D16::identity();
            let mask = st.pop_mask(false, &id, &mut w).expect("mask");
            let mu = mask.value(1, 0);
            let mut d = [0u64; GS_ERRORS];
            // A — `ca 0,7`.
            let std = mask.pi(45875, 1, 0, &Rules::ENGINE, &mut d);
            let gs = mask.pi(45875, 1, 0, &Rules::GS, &mut d);
            let iso = 45875.0 * f64::from(mu) / 65535.0;
            assert!(
                (f64::from(std) - iso).abs() <= 1.0,
                "{gb}: {std} against {iso}"
            );
            assert_ne!(gs, std, "{gb}");
            assert_eq!(d[1], 1);
        }
    }

    /// The fast paths of a knockout non-isolated group — application and composing (A8 of step 5v)
    /// — and the row functions `compose_row_normal`, `compose_row_knockout` are byte for byte equal
    /// to the general pixel loop at 8 and 16 bits: 20,000 random CMYK pages each — modes, alpha and
    /// shape (0 and `MAX` included), colour by span and constant, spot colourants, rules with
    /// rollbacks, a group inside isolated, knockout and non-isolated ones; 5,000 pages each with an
    /// RGB and Gray page group and scenes in soft mask content. Modes — and SoftLight, the O13
    /// count of the paths is the same: at 16 bits it is present in at least some of the scenes, at
    /// 8 bits it is absent (O13 is a 16-bit error).
    ///
    #[test]
    fn knockout_span_equals_pixel() {
        fn check<D: Depth>() -> usize {
            let mut counted = 0;
            for seed in 0..20_000u64 {
                let seed = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5120_5c5c;
                let mut places = vec![Where::Page(4)];
                if seed % 4 == 0 {
                    places.extend([Where::Page(3), Where::Page(1), Where::Mask]);
                }
                for place in places {
                    let fast = scene::<D>(seed, place, true);
                    assert_eq!(
                        fast,
                        scene::<D>(seed, place, false),
                        "{} bits, seed {seed:#x}, {place:?}",
                        D::BITS
                    );
                    counted += usize::from(fast.1[12] > 0);
                }
            }
            counted
        }
        assert_eq!(check::<D8>(), 0, "8 bits: O13 count");
        assert!(
            check::<crate::depth::D16>() > 0,
            "16 bits: O13 count never happened"
        );
    }

    /// A mark with an ink per pixel gives what its pixels marked one by one give (a run of image
    /// samples is one mark): the planes, the decision about the first event and the work, over
    /// 2,000 scenes of [`knockout_span_equals_pixel`]'s places at 8 and 16 bits.
    #[test]
    fn row_mark_equals_its_pixels() {
        fn check<D: Depth>() {
            for seed in 0..2_000u64 {
                let seed = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5130_7000;
                let mut places = vec![Where::Page(4)];
                if seed % 4 == 0 {
                    places.extend([Where::Page(3), Where::Page(1), Where::Mask]);
                }
                for place in places {
                    let page = Rect::new(0, 0, 9, 5);
                    let [row, pixels] = [false, true].map(|apart| {
                        let (planes, by_mark, w) =
                            scene_on::<D>(seed, place, true, page, None, apart);
                        (planes, by_mark, format!("{w:?}"))
                    });
                    assert_eq!(row, pixels, "{} bits, seed {seed:#x}, {place:?}", D::BITS);
                }
            }
        }
        check::<D8>();
        check::<crate::depth::D16>();
    }

    /// The widest layout: CMYK and 60 spot colourants, the engine's maximum
    /// (`ifpdf_color::MAX_SPOTS`), marked on the page and in a group with shape and group-alpha
    /// planes (67 planes), 64 spot colourants with those planes (71: the blend sets no cap of its
    /// own at `MAX_SPOTS`), and 9 spot colourants with those planes (16, the inline capacity of
    /// `fixed.rs`, its boundary). Since V1 the three wide runs all take the heap branches of
    /// `Chan::new` and `PlaneSet::collect` (above 13 channels and 16 planes). The objects: an
    /// opaque Normal span, a Normal span with alpha, a Multiply span, an overprint span with a
    /// drawn subset, an overprint span in a knockout non-isolated group, a Normal group with alpha
    /// composed onto the page.
    ///
    ///
    #[test]
    fn widest_layout() {
        fn run(spots: usize, planes: bool) -> u64 {
            let mut w = Work::new(u64::MAX, u64::MAX);
            let layout = Layout { process: 4, spots };
            let mut st =
                Stack::<D8>::with_depth(Rect::new(0, 0, 8, 2), layout, None, Rules::GS, &mut w)
                    .expect("stack");
            let n = 4 + spots;
            let ink = |k: usize, len: usize| -> Vec<u8> {
                (0..n * len)
                    .map(|i| ((i * 37 + k * 59 + 11) % 256) as u8)
                    .collect()
            };
            let group = |isolated, knockout, alpha| Params::<D8> {
                isolated,
                knockout,
                alpha,
                mode: Mode::Normal,
            };
            let whole = Rect::new(0, 0, 8, 2);
            if planes {
                st.push_group(whole, group(false, true, 255), None, &mut w)
                    .expect("knockout");
                st.push_group(whole, group(false, false, 255), None, &mut w)
                    .expect("planes");
            }
            let drawn: Vec<bool> = (0..n).map(|p| p % 3 == 0).collect();
            let overprint = Drawn {
                channels: &drawn,
                opm1: false,
                flat: true,
            };
            let (a, b, c, d) = (ink(1, 1), ink(2, 6), ink(3, 1), ink(4, 1));
            let marks = [
                (0, 0, 6, Ink::Const(&a), 255, Mode::Normal, None),
                (0, 2, 8, Ink::Row(&b), 128, Mode::Normal, None),
                (1, 1, 7, Ink::Const(&c), 200, Mode::Multiply, None),
                (1, 0, 8, Ink::Const(&d), 180, Mode::Normal, Some(overprint)),
            ];
            for (y, x0, x1, ink, alpha, mode, overprint) in marks {
                let src = Source {
                    ink,
                    alpha,
                    shape: 255,
                    mode,
                    overprint,
                };
                st.mark(y, x0, x1, &src, &mut w).expect("mark");
            }
            if planes {
                st.pop_group(None, None, &mut w)
                    .expect("close the planes group");
            } else {
                st.push_group(whole, group(false, true, 255), None, &mut w)
                    .expect("knockout");
            }
            let e = ink(5, 1);
            let src = Source {
                ink: Ink::Const(&e),
                alpha: 160,
                shape: 255,
                mode: Mode::Normal,
                overprint: Some(overprint),
            };
            st.mark(0, 1, 8, &src, &mut w)
                .expect("overprint in knockout");
            st.pop_group(None, None, &mut w)
                .expect("close the knockout group");
            st.push_group(whole, group(false, false, 150), None, &mut w)
                .expect("group");
            let f = ink(6, 1);
            let src = Source {
                ink: Ink::Const(&f),
                alpha: 255,
                shape: 255,
                mode: Mode::Normal,
                overprint: None,
            };
            st.mark(1, 0, 5, &src, &mut w).expect("mark in group");
            st.pop_group(None, None, &mut w).expect("close the group");
            let page = st.finish(None, &mut w).expect("page");
            assert_eq!(page.len(), n, "planes");
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for v in page.iter().flatten() {
                h = (h ^ u64::from(*v)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            h
        }
        let got = [run(60, false), run(60, true), run(64, true), run(9, true)];
        assert_eq!(
            got,
            [
                0x1a3e_a35d_9e82_e6c6,
                0x7004_117a_f8f7_1501,
                0xeb2d_02cf_47b1_f837,
                0xb120_c4a1_a1a4_e993
            ],
            "FNV-1a 64 of the page planes"
        );
    }

    /// A 1×16 page, CMYK and two spot colourants (C, M, Y, K, A, B). Pixel x = 4i + j: backdrop
    /// alpha `A_B[i]`, mask value `MU[j]`; the backdrop — C ½, A 0.7, B 0.4; the object —
    /// colourant A (only A is drawn), group alpha `ca`.
    const S140_W: u32 = 16;
    const S140_DRAWN: [bool; 6] = [false, false, false, false, true, false];

    fn s140_scale<D: Depth>(v: f64) -> D::S {
        D::S::of((v * f64::from(D::S::MAX.get())).round() as i32)
    }

    fn s140_ab<D: Depth>(i: usize) -> D::S {
        s140_scale::<D>([1.0, 0.5, 0.25, 0.0][i])
    }

    fn s140_mu<D: Depth>(j: usize) -> D::S {
        s140_scale::<D>([1.0, 0.5, 0.1, 0.0][j])
    }

    fn s140_layout() -> Layout {
        Layout {
            process: 4,
            spots: 2,
        }
    }

    fn s140_drawn() -> Drawn<'static> {
        Drawn {
            channels: &S140_DRAWN,
            opm1: false,
            flat: false,
        }
    }

    /// Backdrop by pixels and the soft mask `MU` (Luminosity, `/TR` identity).
    fn s140_page<D: Depth>(rules: Rules) -> (Stack<D>, Mask<D>, Work) {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let page = Rect::new(0, 0, S140_W, 1);
        let mut st =
            Stack::<D>::with_depth(page, s140_layout(), None, rules, &mut w).expect("stack");
        let back = [
            s140_scale::<D>(0.5),
            D::S::default(),
            D::S::default(),
            D::S::default(),
            s140_scale::<D>(0.7),
            s140_scale::<D>(0.4),
        ];
        for x in 0..S140_W {
            let src = Source::<D> {
                ink: Ink::Const(&back),
                alpha: s140_ab::<D>(x as usize / 4),
                shape: D::S::MAX,
                mode: Mode::Normal,
                overprint: None,
            };
            st.mark(0, x, x + 1, &src, &mut w).expect("backdrop");
        }
        st.push_mask(page, None, &mut w).expect("mask");
        let mu: Vec<D::S> = (0..S140_W as usize).map(|x| s140_mu::<D>(x % 4)).collect();
        let src = Source::<D> {
            ink: Ink::Row(&mu),
            alpha: D::S::MAX,
            shape: D::S::MAX,
            mode: Mode::Normal,
            overprint: None,
        };
        st.mark(0, 0, S140_W, &src, &mut w).expect("mask");
        let mask = st.pop_mask(false, &D::identity(), &mut w).expect("mask");
        (st, mask, w)
    }

    fn s140_ink<D: Depth>() -> [D::S; 6] {
        let mut s = [D::S::default(); 6];
        s[4] = s140_scale::<D>(0.8);
        s
    }

    /// The object's alpha under a mask at pixel x, as for the group: α_G = M(α_g = 1, π), π = M(ca,
    /// μ), μ — the value of the finished mask (after `/TR`).
    fn s140_alpha<D: Depth>(rules: &Rules, ca: D::S, mask: &Mask<D>, x: u32) -> D::S {
        let pi = D::S::of(D::mul(ca.get(), mask.value(x, 0).get(), rules));
        if pi == D::S::MAX {
            D::S::MAX
        } else {
            D::S::of(D::mul(D::S::MAX.get(), pi.get(), rules))
        }
    }

    /// Page planes (colour and alpha) as is.
    fn s140_raw<D: Depth>(st: &Stack<D>) -> Vec<Vec<D::S>> {
        let n = s140_layout().channels() + 1;
        (0..n)
            .map(|p| st.levels[0].row_plane(0, p).expect("plane").to_vec())
            .collect()
    }

    /// Image group: isolated, alpha `ca`, inside — an object with overprint.
    fn s140_group<D: Depth>(st: &mut Stack<D>, ca: D::S, w: &mut Work) {
        let page = Rect::new(0, 0, S140_W, 1);
        let p = Params::<D> {
            isolated: true,
            knockout: false,
            alpha: ca,
            mode: Mode::Normal,
        };
        st.push_group(page, p, None, w).expect("group");
        let ink = s140_ink::<D>();
        let src = Source::<D> {
            ink: Ink::Const(&ink),
            alpha: D::S::MAX,
            shape: D::S::MAX,
            mode: Mode::CompatibleOverprint,
            overprint: Some(s140_drawn()),
        };
        st.mark(0, 0, S140_W, &src, w).expect("image");
    }

    /// R1 per the standard: an image group with `op` under its own mask = an elementary object with
    /// overprint (ISO 32000-1 §11.7.4.3, application [`Stack::mark`]) with alpha mask × `ca`; for
    /// an opaque backdrop and a transparent one — byte for byte.
    #[test]
    fn s140_image_group_is_overprinted_object() {
        fn check<D: Depth>() {
            let rules = Rules::ENGINE;
            for ca in [D::S::MAX, s140_scale::<D>(0.6)] {
                let (mut st, mask, mut w) = s140_page::<D>(rules);
                s140_group(&mut st, ca, &mut w);
                st.pop_image_group(Some(&mask), None, false, None, s140_drawn(), true, &mut w)
                    .expect("closing");
                let (mut obj, _, mut w2) = s140_page::<D>(rules);
                let ink = s140_ink::<D>();
                for x in 0..S140_W {
                    let src = Source::<D> {
                        ink: Ink::Const(&ink),
                        alpha: s140_alpha::<D>(&rules, ca, &mask, x),
                        shape: D::S::MAX,
                        mode: Mode::CompatibleOverprint,
                        overprint: Some(s140_drawn()),
                    };
                    obj.mark(0, x, x + 1, &src, &mut w2).expect("object");
                }
                assert_eq!(s140_raw(&st), s140_raw(&obj), "{} bits, ca {ca:?}", D::BITS);
                // The difference from gs (O12) is only for a semi-transparent backdrop, and it
                // exists.
                assert!(w.gs_differs[11] > 0, "{} bits", D::BITS);
                let others: u64 = w.gs_differs.iter().take(11).sum();
                assert_eq!(others, 0, "{} bits: {:?}", D::BITS, w.gs_differs);
            }
        }
        check::<D8>();
        check::<crate::depth::D16>();
    }

    /// R1, gs mode (O12): the group is composed by [`Ctx::overprint_co`] — undrawn channels do not
    /// change; for an opaque and an empty backdrop this is the same as per the standard (count 0
    /// there). Without `gs_co` — per the standard under any rules, without a count.
    #[test]
    fn s140_image_group_gs_co() {
        fn check<D: Depth>() {
            let ca = s140_scale::<D>(0.6);
            let (_, mask, _) = s140_page::<D>(Rules::GS);
            let gs = |gs_co: bool, rules: Rules| {
                let (mut st, mask, mut w) = s140_page::<D>(rules);
                let before = s140_raw(&st);
                s140_group(&mut st, ca, &mut w);
                st.pop_image_group(Some(&mask), None, false, None, s140_drawn(), gs_co, &mut w)
                    .expect("closing");
                (before, s140_raw(&st), w.gs_differs)
            };
            let (before, got, counts) = gs(true, Rules::GS);
            assert_eq!(counts, [0; GS_ERRORS]);
            let (_, standard, engine_counts) = gs(true, Rules::ENGINE);
            let n = s140_layout().channels();
            let ink = s140_ink::<D>();
            let mut ctx = Ctx::<D>::new(Rules::GS, 4, 2);
            let mut differ = 0;
            for x in 0..S140_W as usize {
                let mut c: Vec<D::S> = (0..n).map(|p| before[p][x]).collect();
                let a_b = before[n][x];
                let a = s140_alpha::<D>(&Rules::GS, ca, &mask, x as u32);
                let r = ctx.overprint_co(&mut c, a_b, &ink, a, (&S140_DRAWN, false));
                let want: Vec<D::S> = c.iter().copied().chain([r]).collect();
                let have: Vec<D::S> = (0..=n).map(|p| got[p][x]).collect();
                assert_eq!(have, want, "{} bits, x {x}", D::BITS);
                let std_px: Vec<D::S> = (0..=n).map(|p| standard[p][x]).collect();
                let opaque_or_empty = a_b == D::S::MAX || a_b.get() == 0;
                if opaque_or_empty {
                    assert_eq!(have, std_px, "{} bits, x {x}: backdrop 0 or 1", D::BITS);
                }
                differ += u64::from(have != std_px);
            }
            assert!(differ > 0, "{} bits", D::BITS);
            assert_eq!(engine_counts[11], differ, "{} bits", D::BITS);
            // Without `gs_co` (R1a, R3) — per the standard also in gs mode, without a count.
            let (_, off, off_counts) = gs(false, Rules::GS);
            assert_eq!(off, standard, "{} bits", D::BITS);
            assert_eq!(off_counts[11], 0);
            let (_, off_engine, off_engine_counts) = gs(false, Rules::ENGINE);
            assert_eq!(off_engine, standard, "{} bits", D::BITS);
            assert_eq!(off_engine_counts[11], 0);
        }
        check::<D8>();
        check::<crate::depth::D16>();
    }

    /// R1, knockout parent (Zh3): the image group is composed by the formula of ISO 32000-1 §11.3.6
    /// relative to the initial backdrop BD ([`Ctx::composite_drawn`]) under any rules, without the
    /// O12 count; with the application of an object with overprint in a knockout group per the
    /// standard (undrawn — 'colourant × alpha') — the same formula, the difference only in rounding
    /// (not more than 1).
    #[test]
    fn s140_image_group_knockout_parent() {
        fn check<D: Depth>() {
            let page = Rect::new(0, 0, S140_W, 1);
            let ca = s140_scale::<D>(0.6);
            let n = s140_layout().channels();
            for rules in [Rules::ENGINE, Rules::GS] {
                for isolated in [false, true] {
                    let ko = Params::<D> {
                        isolated,
                        knockout: true,
                        alpha: D::S::MAX,
                        mode: Mode::Normal,
                    };
                    let (mut st, mask, mut w) = s140_page::<D>(rules);
                    let before = s140_raw(&st);
                    st.push_group(page, ko, None, &mut w).expect("knockout");
                    s140_group(&mut st, ca, &mut w);
                    st.pop_image_group(Some(&mask), None, false, None, s140_drawn(), true, &mut w)
                        .expect("closing");
                    assert_eq!(w.gs_differs[11], 0);
                    let top = st.levels.last().expect("knockout");
                    let ink = s140_ink::<D>();
                    let mut ctx = Ctx::<D>::new(rules, 4, 2);
                    for x in 0..S140_W as usize {
                        let (mut c, a_bd) = if isolated {
                            (vec![D::S::default(); n], D::S::default())
                        } else {
                            ((0..n).map(|p| before[p][x]).collect(), before[n][x])
                        };
                        let a = s140_alpha::<D>(&rules, ca, &mask, x as u32);
                        let r = if a.get() == 0 {
                            a_bd
                        } else if a_bd.get() == 0 {
                            c.copy_from_slice(&ink);
                            a
                        } else {
                            ctx.composite_drawn(&mut c, a_bd, &ink, a, (&S140_DRAWN, false))
                        };
                        let want: Vec<D::S> = c.iter().copied().chain([r]).collect();
                        let have: Vec<D::S> = (0..=n)
                            .map(|p| top.row_plane(0, p).expect("plane")[x])
                            .collect();
                        assert_eq!(have, want, "{} bits, isolated {isolated}, x {x}", D::BITS);
                    }
                    st.pop_group(None, None, &mut w).expect("knockout");
                    // Applying an object in gs mode carries O4 too (16 bits) — comparison per the
                    // standard.
                    if rules != Rules::ENGINE {
                        continue;
                    }
                    let (mut obj, _, mut w2) = s140_page::<D>(rules);
                    obj.push_group(page, ko, None, &mut w2).expect("knockout");
                    for x in 0..S140_W {
                        let src = Source::<D> {
                            ink: Ink::Const(&ink),
                            alpha: s140_alpha::<D>(&rules, ca, &mask, x),
                            shape: D::S::MAX,
                            mode: Mode::CompatibleOverprint,
                            overprint: Some(s140_drawn()),
                        };
                        obj.mark(0, x, x + 1, &src, &mut w2).expect("object");
                    }
                    obj.pop_group(None, None, &mut w2).expect("knockout");
                    for (a, b) in s140_raw(&st).iter().zip(s140_raw(&obj)) {
                        for (u, v) in a.iter().zip(b) {
                            assert!(
                                (u.get() - v.get()).abs() <= 1,
                                "{} bits, isolated {isolated}: {u:?} and {v:?}",
                                D::BITS
                            );
                        }
                    }
                }
            }
        }
        check::<D8>();
        check::<crate::depth::D16>();
    }

    /// R1, state mask (Zh7): after closing an image group with a state mask the parent is 'after
    /// mask', as after [`Stack::pop_group`] with a mask; 16 bits, an object after the closing in a
    /// non-isolated group (the a_g plane).
    #[test]
    fn s140_image_group_after_mask() {
        type D = crate::depth::D16;
        let page = Rect::new(0, 0, S140_W, 1);
        let ca = s140_scale::<D>(0.6);
        let run = |state: bool, mask_state: bool, a: u16| {
            let (mut st, mask, mut w) = s140_page::<D>(Rules::ENGINE);
            let outer = Params::<D> {
                isolated: false,
                knockout: false,
                alpha: s140_scale::<D>(0.7),
                mode: Mode::Normal,
            };
            st.push_group(page, outer, None, &mut w).expect("group");
            s140_group(&mut st, ca, &mut w);
            st.pop_image_group(Some(&mask), None, state, None, s140_drawn(), true, &mut w)
                .expect("closing");
            if mask_state {
                st.mask_state(true);
            }
            let ink = [0, 30000, 0, 0, 0, 20000];
            let src = Source::<D> {
                ink: Ink::Const(&ink),
                alpha: a,
                shape: 65535,
                mode: Mode::Normal,
                overprint: None,
            };
            st.mark(0, 0, S140_W, &src, &mut w).expect("object");
            st.pop_group(None, None, &mut w).expect("group");
            s140_raw(&st)
        };
        let mut changed = 0;
        for a in [1000u16, 20000, 32768, 45000, 60000] {
            assert_eq!(run(true, false, a), run(false, true, a), "alpha {a}");
            changed += usize::from(run(true, false, a) != run(false, false, a));
        }
        assert!(changed > 0, "'after mask' has no effect in any case");
    }

    /// An isolated group holding only a `ca 0` fill, closed at π into a knockout group, against
    /// the same page without the closed group (the initial backdrop, ISO 32000-2 §11.4.6) and
    /// without its close (the pixel before it). The two rules part, and the count is above 0,
    /// only at π ≠ `MAX` with π an opacity (measure `m6_ko_ca0`).
    #[test]
    fn ko_iso_zero_by_the_standard_and_gs() {
        let box1 = Rect::new(0, 0, 2, 2);
        let run_case = |rules: Rules, parent_ko: bool, group: (f32, bool), fill_ca: f32| {
            let mut w = Work {
                memory_limit: 1 << 20,
                pixels_limit: 1 << 20,
                ..Work::default()
            };
            let mut st = Stack::<D8>::with_rules(
                box1,
                Layout {
                    process: 4,
                    spots: 0,
                },
                None,
                rules,
                &mut w,
            )
            .expect("stack");
            let cyan = [255u8, 0, 0, 0];
            st.mark(
                0,
                0,
                2,
                &Source {
                    ink: Ink::Const(&cyan),
                    alpha: 255,
                    shape: 255,
                    mode: Mode::Normal,
                    overprint: None,
                },
                &mut w,
            )
            .expect("cyan");
            let outer = Params::<D8> {
                isolated: false,
                knockout: parent_ko,
                alpha: 255,
                mode: Mode::Normal,
            };
            st.push_group(box1, outer, None, &mut w).expect("outer");
            let magenta = [0u8, 255, 0, 0];
            st.mark(
                0,
                0,
                2,
                &Source {
                    ink: Ink::Const(&magenta),
                    alpha: 255,
                    shape: 255,
                    mode: Mode::Normal,
                    overprint: None,
                },
                &mut w,
            )
            .expect("mag");
            let inner = Params::<D8> {
                isolated: true,
                knockout: false,
                alpha: (group.0 * 255.0).round() as u8,
                mode: Mode::Normal,
            };
            st.push_group(box1, inner, None, &mut w).expect("inner");
            if group.1 {
                st.alpha_is_shape();
            }
            let yellow = [0u8, 0, 255, 0];
            st.mark(
                0,
                0,
                2,
                &Source {
                    ink: Ink::Const(&yellow),
                    alpha: (fill_ca * 255.0).round() as u8,
                    shape: 255,
                    mode: Mode::Normal,
                    overprint: None,
                },
                &mut w,
            )
            .expect("fill");
            st.pop_group(None, None, &mut w).expect("pop inner");
            st.pop_group(None, None, &mut w).expect("pop outer");
            let planes: Vec<u8> = (0..4)
                .map(|p| st.levels[0].row_plane(0, p).expect("plane")[0])
                .collect();
            (planes, w.ko_iso_zero)
        };

        let (backdrop, before) = (vec![255u8, 0, 0, 0], vec![0u8, 255, 0, 0]);
        // An opaque fill in the group, and a parent that is not knockout: no count.
        assert_eq!(run_case(Rules::ENGINE, false, (0.5, false), 0.0).1, 0);
        assert_eq!(run_case(Rules::ENGINE, true, (0.5, false), 1.0).1, 0);
        // π = `MAX`: both rules knock out, no count.
        for rules in [Rules::ENGINE, Rules::GS] {
            let (planes, count) = run_case(rules, true, (1.0, false), 0.0);
            assert_eq!((planes, count), (backdrop.clone(), 0));
        }
        // π ≠ `MAX`: the standard knocks out and counts, gs keeps the pixel before.
        let (planes, count) = run_case(Rules::ENGINE, true, (0.5, false), 0.0);
        assert_eq!(planes, backdrop);
        assert!(count > 0);
        assert_eq!(
            run_case(Rules::GS, true, (0.5, false), 0.0),
            (before.clone(), 0)
        );
        // `/AIS true`: π is the shape of the group, no full knockout.
        assert_eq!(run_case(Rules::ENGINE, true, (0.5, true), 0.0), (before, 0));
    }

    const CMYK: Layout = Layout {
        process: 4,
        spots: 0,
    };
    const KNOCKOUT: Params = Params {
        isolated: false,
        knockout: true,
        alpha: 255,
        mode: Mode::Normal,
    };
    const GRAY: Source = Source {
        ink: Ink::Const(&[9, 9, 9, 9]),
        alpha: 128,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };

    /// A stack on the page `frame`, as the render makes it.
    fn lazy(frame: Rect) -> (Stack, Work) {
        let mut work = Work::new(u64::MAX, u64::MAX);
        let stack = Stack::with_rules(frame, CMYK, None, Rules::ENGINE, &mut work);
        (stack.expect("a stack"), work)
    }

    /// A frame costs by the blocks of rows that something touched, not by its height: nothing for
    /// 1,000 empty groups and masks, two blocks for a row in the first and in the last one, one
    /// block of bits for a pixel noted as painted in part.
    #[test]
    fn rows_are_made_by_blocks() {
        fn made<T>(blocks: &Blocks<T>) -> usize {
            blocks.table.iter().flatten().count()
        }
        let frame = Rect::new(0, 0, 100, 10_000);
        let (mut stack, mut work) = lazy(frame);
        let before = (work.memory, work.peak, work.pixels);
        for _ in 0..1000 {
            stack.push_group(frame, KNOCKOUT, None, &mut work).unwrap();
            stack.pop_group(None, None, &mut work).unwrap();
            stack.push_mask(frame, None, &mut work).unwrap();
            let mask = stack.pop_mask(true, &[0; 256], &mut work).unwrap();
            assert!(mask.rows.is_empty());
            assert_eq!(mask.bytes(), 0);
        }
        assert_eq!((work.memory, work.peak, work.pixels), before);

        stack.push_group(frame, KNOCKOUT, None, &mut work).unwrap();
        for y in [3, 9_999] {
            stack.mark(y, 0, 100, &GRAY, &mut work).unwrap();
        }
        let top = stack.levels.last().unwrap();
        let Store::Rows(rows) = &top.store else {
            panic!("rows by touch");
        };
        assert_eq!(made(rows), 2);
        let found: Vec<u32> = rows.rows().map(|(row, _)| row).collect();
        assert_eq!(found, [3, 9_999]);
        assert_eq!(top.bytes, work.memory - before.0);

        let held = work.memory;
        stack.mark_noted(3, 5, 6, &GRAY, &mut work).unwrap();
        let top = stack.levels.last().unwrap();
        assert_eq!(made(&top.part), 1);
        // The table and the bits of 64 rows of 100 pixels.
        assert_eq!(work.memory - held, 157 * 16 + 64 * 100 / 8);
        let noted = (0..100).filter(|&x| top.in_part(x, 3));
        assert_eq!(noted.collect::<Vec<_>>(), [5]);
        assert!(!top.in_part(5, 9_999));
        stack.pop_group(None, None, &mut work).unwrap();
        assert_eq!(work.memory, before.0);
    }

    /// A row in `levels` nested knockout groups is walked to its backdrop once, whatever the number
    /// of marks, and each level past the first 64 counts 1.
    #[test]
    fn the_backdrop_of_a_row_is_found_once() {
        let marked = |levels: usize, rows: u32, marks: usize| {
            let frame = Rect::new(0, 0, 4, 4);
            let (mut stack, mut work) = lazy(frame);
            for _ in 0..levels {
                stack.push_group(frame, KNOCKOUT, None, &mut work).unwrap();
            }
            let before = (WALKED.get(), work.pixels);
            for _ in 0..marks {
                for y in 0..rows {
                    stack.mark(y, 0, 4, &GRAY, &mut work).unwrap();
                }
            }
            (WALKED.get() - before.0, work.pixels - before.1)
        };
        for rows in [1, 2] {
            let few = marked(2, rows, 1).1;
            assert_eq!(marked(64, rows, 1).1, few);
            assert_eq!(marked(65, rows, 1).1, few + u64::from(rows));
        }
        let (steps, pixels) = marked(1000, 1, 1000);
        assert_eq!(steps, 1000);
        assert_eq!(pixels, marked(2, 1, 1000).1 + 936);
    }
}
