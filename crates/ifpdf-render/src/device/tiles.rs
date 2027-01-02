//! Tiling patterns on the device. Drawing with a pattern puts its region (path ∩ clip, the stroke
//! area) into the queue; the interpreter, executing the cell, asks for the number of tiles
//! ([`Device::tiles_begin`]) and then for each ([`Device::tile_at`]). The lattice —
//! [`crate::tiling`] (axis-aligned M) or exact shifts through M (rotation and skew). A tile is
//! executed with the base region 'region ∩ tile frame' and an integer shift of paths and images
//! ([`Device::offset`]); a nested pattern is the next stack level, its frame is the tile frame of
//! the outer one.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use ifpdf_content::{
    CellTransparency, Clip, GState, Matrix, PatternRef, Tile, Tiling, TilingOwned,
};
use ifpdf_model::{Document, ObjId, Object, Value};
use ifpdf_raster::image::{Interpolation, Joint, Placement};
use ifpdf_raster::{Area, PixelRect, Runs};

use super::Device;
use super::compose::{self, FsGroup, FsSpec, TilesGroup, TilesPaint};
use super::stroke::Scalars;
use crate::list::{Halt, Periodic, Record, Sample, Slanted, Target};
use crate::shading::{numbers, pattern_matrix, resolve};
use crate::tiling::{
    self, Axis, AxisIn, Lattice, Lay, Line, MAX_LINES, Mode, Over, RowSums, Slant, Walk,
};
use crate::{Bits, Error};

/// A box of no pixel.
const NOTHING: PixelRect = PixelRect {
    x0: 0,
    y0: 0,
    x1: 0,
    y1: 0,
};

/// The pixels of a box.
fn pixels(rect: &PixelRect) -> u64 {
    let side = |a: i32, b: i32| i64::from(b).saturating_sub(i64::from(a)).max(0) as u64;
    side(rect.x0, rect.x1).saturating_mul(side(rect.y0, rect.y1))
}

/// Parts of a text or stencil region before merging (as for the union of a glyph with a cache).
const MERGE: usize = 64;

/// Stencil segments before a region part (12 bytes each).
const SPANS: usize = 1 << 16;

/// The frame of the segments [y, x0, x1].
fn spans_bounds(spans: &[[i32; 3]]) -> Option<PixelRect> {
    let x0 = spans.iter().map(|&[_, a, _]| a).min()?;
    let x1 = spans.iter().map(|&[_, _, b]| b).max()?;
    let y0 = spans.iter().map(|&[y, _, _]| y).min()?;
    let y1 = spans.iter().map(|&[y, _, _]| y).max()?.checked_add(1)?;
    Some(PixelRect { x0, y0, x1, y1 })
}

/// The region of drawing with a tiling pattern, waiting for the tiles of the interpreter.
struct Pending {
    stroke: bool,
    pattern: Option<ObjId>,
    region: Arc<Area>,
    /// Under the compositor — the parameters of the drawing state (rule 2).
    paint: Option<TilesPaint>,
    /// The region is a stencil (`ImageMask`; the record [`TILING_STENCIL16_ALPHA`]).
    stencil: bool,
    /// What the region holding H's rows alone is built from ([`Wide::tall`]).
    source: Option<Box<Source>>,
    /// The drawing state has a soft mask.
    masked: bool,
    /// A fill under transparency: the implicit group it opens if a late stroke follows
    /// (`Tiling::then_stroke`), and the fill's area under a mask.
    fs: Option<Box<(FsSpec, Option<Runs>)>>,
    /// The areas painted after this one, each with the same paint.
    more: Vec<Built>,
    /// A pixel of them is painted more than once.
    meets: bool,
    /// By the state, painting a pixel again changes it.
    repeats: bool,
}

/// The areas of a show that wait for the tiles of those before them, and the pattern that paints
/// them all ([`Device::tiles_again_answer`]).
struct Waits {
    tiling: Arc<TilingOwned>,
    areas: VecDeque<Pending>,
}

/// The bytes of `source`, in a number of steps that no show makes larger.
fn source_memory(source: Option<&Source>) -> u64 {
    source.map_or(0, Source::memory)
}

impl Pending {
    /// Its bytes in the queue: what it is built from, and the areas painted after it.
    fn queued(&self) -> u64 {
        let more = self.more.iter().map(|(area, source)| {
            passed();
            let source = source_memory(source.as_deref());
            (source.saturating_add(area.memory())).saturating_add(size_of::<Built>() as u64)
        });
        more.fold(source_memory(self.source.as_deref()), u64::saturating_add)
    }

    /// Its bytes as an area of [`Waits`].
    fn waiting(&self) -> u64 {
        passed();
        source_memory(self.source.as_deref())
            .saturating_add(self.region.memory())
            .saturating_add(size_of::<Pending>() as u64)
    }
}

impl Waits {
    fn memory(&self) -> u64 {
        (self.areas.iter().map(Pending::waiting)).fold(0, u64::saturating_add)
    }
}

/// A debug build checks the total of a [`Queue`] of at most so many areas: a larger one is checked as
/// it empties, so that a large page does not cost it a square.
const FEW: usize = 8;

/// The areas that wait for their tiles, with their bytes: a page asks for these at every check of
/// its memory, of which there is one for each area at least, so they are a total and no sum. An
/// area in the lists does not change, so it leaves the total by the bytes it came with.
#[derive(Default)]
pub(super) struct Queue {
    /// The regions drawn with tiling patterns.
    regions: Vec<Pending>,
    /// What the glyphs of a show paint again after its first area, by the depth of tiling cells
    /// of the show ([`Device::tiles_again_answer`]).
    shows: Vec<Option<Waits>>,
    bytes: u64,
}

impl Queue {
    fn memory(&self) -> u64 {
        self.bytes
    }

    /// [`Queue::memory`] from the lists.
    fn sum(&self) -> u64 {
        let shows = self.shows.iter().flatten().map(Waits::memory);
        (self.regions.iter().map(Pending::queued))
            .chain(shows)
            .fold(0, u64::saturating_add)
    }

    /// The lists took `more` bytes or lost `less`.
    fn changed(&mut self, more: u64, less: u64) {
        self.bytes = self.bytes.saturating_add(more).saturating_sub(less);
        debug_assert!(!self.few() || self.bytes == self.sum());
    }

    /// Whether at most [`FEW`] areas wait.
    fn few(&self) -> bool {
        let shows = self.shows.iter().flatten().map(|waits| waits.areas.len());
        let more = self.regions.iter().map(|pending| pending.more.len());
        self.regions.len() <= FEW && self.regions.len() + more.chain(shows).sum::<usize>() <= FEW
    }

    fn len(&self) -> usize {
        self.regions.len()
    }

    fn push(&mut self, pending: Pending) {
        let more = pending.queued();
        self.regions.push(pending);
        self.changed(more, 0);
    }

    /// The last region is a stencil.
    fn stencil(&mut self) {
        if let Some(pending) = self.regions.last_mut() {
            pending.stencil = true;
        }
    }

    /// The last region drawn with the pattern `pattern` by a stroke or a fill.
    fn take(&mut self, stroke: bool, pattern: Option<ObjId>) -> Option<Pending> {
        let wanted = |p: &Pending| p.stroke == stroke && p.pattern == pattern;
        let at = self.regions.iter().rposition(wanted)?;
        let pending = self.regions.remove(at);
        self.changed(0, pending.queued());
        Some(pending)
    }

    /// Drops the regions after the first `len`.
    fn truncate(&mut self, len: usize) {
        if len < self.regions.len() {
            let dropped = self.regions.drain(len..).map(|pending| pending.queued());
            let less = dropped.fold(0, u64::saturating_add);
            self.changed(0, less);
        }
    }

    /// Puts in the areas of a show at the depth `depth` of cells, where no show is.
    fn show(&mut self, depth: usize, waits: Waits) {
        let more = waits.memory();
        self.shows.resize_with(depth, || None);
        self.shows.push(Some(waits));
        self.changed(more, 0);
    }

    /// Drops what shows left at the depth `depth` of cells and deeper.
    fn end_shows(&mut self, depth: usize) {
        if depth < self.shows.len() {
            let dropped = self.shows.drain(depth..).flatten();
            let less = (dropped.map(|waits| waits.memory())).fold(0, u64::saturating_add);
            self.changed(0, less);
        }
    }

    /// The next area of the show at the depth `depth` of cells, and its pattern.
    fn next(&mut self, depth: usize) -> Option<(Arc<TilingOwned>, Pending)> {
        let waits = self.shows.get_mut(depth)?.as_mut()?;
        let Some(pending) = waits.areas.pop_front() else {
            self.end_shows(depth);
            return None;
        };
        let tiling = Arc::clone(&waits.tiling);
        self.changed(0, pending.waiting());
        Some((tiling, pending))
    }
}

#[cfg(test)]
thread_local! {
    /// The steps of [`passed`] on this thread.
    static PASSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A step of the memory of the waiting areas: a check of the page's memory asks for it, or the bytes of
/// one area are read; only the tests count it.
#[inline]
fn passed() {
    #[cfg(test)]
    PASSED.with(|n| n.set(n.get() + 1));
}

/// The areas that a tiling pattern paints one after another: of a show whose glyphs compose with
/// each other each glyph that holds a pixel has its own area of it, otherwise the first alone.
///
pub(crate) struct Areas {
    pub(crate) first: Built,
    more: Vec<Built>,
    /// A pixel is in two of them, of those built; asked only where a record hangs on it.
    meets: bool,
}

impl Default for Areas {
    fn default() -> Areas {
        (Area::Runs(Runs::default()), None).into()
    }
}

impl From<Built> for Areas {
    fn from(first: Built) -> Areas {
        Areas {
            first,
            more: Vec::new(),
            meets: false,
        }
    }
}

/// A glyph of a show by a tiling pattern: its pixels, for a tall font in the rows its tiles read,
/// the box of them all, and what it is built from with its bytes ([`Gather`]).
pub(crate) struct Own {
    runs: Runs,
    outer: PixelRect,
    pieces: (Vec<Piece>, u64),
}

/// Makes the pixels of a glyph `G`; `None`: it has none.
type OwnOf<'o, D, G> = dyn FnMut(&mut D, &G) -> Result<Option<Own>, Error> + 'o;

impl Own {
    /// The glyph of the pixels `runs`, gathered by `gathered`; `None`: it has none.
    pub(crate) fn of(runs: Runs, gathered: Option<Gather>) -> Option<Own> {
        let (outer, pieces) = match gathered {
            Some(gather) => (gather.outer, gather.pieces),
            None => (runs.bounds(), None),
        };
        outer.map(|outer| Own {
            runs,
            outer,
            pieces: pieces.unwrap_or_default(),
        })
    }
}

/// Glyphs of a tall show of which no two boxes meet.
#[derive(Default)]
struct Group {
    boxes: Vec<PixelRect>,
    parts: Vec<Runs>,
    pieces: (Vec<Piece>, u64),
}

/// The area of the pixels `runs`, a rectangle where they are one.
fn settled(area: Area) -> Area {
    match area {
        Area::Runs(runs) => match runs.as_rect() {
            Some(rect) => Area::Rect(rect),
            None => Area::Runs(runs),
        },
        area => area,
    }
}

/// The rows of the area that a tiling pattern paints ([`Device::tiling_rows`]).
#[derive(Clone, Copy)]
pub(crate) struct Wide {
    pub(crate) rows: (i32, i32),
    /// H's rows alone, for a tile of more rows than a block and than H: each tile finds the box of
    /// its part of the area by a walk of what the area is built from ([`Source`]).
    pub(crate) tall: bool,
    /// The box of the whole area is asked for beside it ([`Device::region`]).
    pub(crate) boxed: bool,
}

/// What the area under a tall tile, or under a shading with a `/BBox`, is built from: a path under
/// a clip.
pub(crate) struct Source {
    path: ifpdf_raster::Path,
    clip: Arc<Clip>,
    by: By,
}

/// How [`Source`]'s path is drawn.
enum By {
    /// A fill: the rule, the variant, the flatness.
    Fill(ifpdf_raster::Rule, ifpdf_raster::Variant, f64),
    /// A stroke by its pen and the recognizer memory before it; the frame of its thin lines under a
    /// soft mask, which cuts it.
    Stroke(Box<(Scalars, ifpdf_raster::Gradient)>, Option<PixelRect>),
    /// The glyphs of a show, each drawn alone, and their bytes; the path is empty.
    Show(Vec<Piece>, u64),
    /// The pixels of a stencil: under its clip already for [`Clip::Page`]; the path is empty.
    Stencil(Bands),
    /// The strokes of the glyphs of a show, painted as one; the path is empty.
    Each(Vec<Source>),
}

/// The pixels of a stencil by bands of equal rows: an upright one has as many bands at any zoom as
/// it has rows of samples. They are in the order of the samples, and those of a turned one share
/// rows.
#[derive(Default)]
pub(crate) struct Bands {
    /// The rows of each band, and where its segments end in `spans`.
    bands: Vec<(i32, i32, usize)>,
    spans: Vec<[i32; 2]>,
    /// The segments of the row at hand.
    row: (i32, Vec<[i32; 2]>),
}

impl Bands {
    fn memory(&self) -> u64 {
        let bands = self.bands.capacity() * size_of::<(i32, i32, usize)>();
        let spans = (self.spans.capacity() + self.row.1.capacity()) * size_of::<[i32; 2]>();
        (bands + spans) as u64
    }

    /// The bytes that the next segment may take beside [`Bands::memory`]: a list that grows is
    /// copied into one twice as long.
    fn growth(&self) -> u64 {
        let grown = |len: usize, capacity: usize, more: usize| match len + more > capacity {
            true => (2 * capacity).max(len + more).max(4),
            false => 0,
        };
        let bands = grown(self.bands.len(), self.bands.capacity(), 1);
        let row = &self.row.1;
        let spans = grown(self.spans.len(), self.spans.capacity(), row.len());
        let row = grown(row.len(), row.capacity(), 1);
        (bands * size_of::<(i32, i32, usize)>() + (spans + row) * size_of::<[i32; 2]>()) as u64
    }

    /// The segment [x0, x1) of the row `y`; the next one to its right joins its band.
    fn add(&mut self, y: i32, x0: i32, x1: i32) {
        if y != self.row.0 || self.row.1.last().is_some_and(|last| last[1] > x0) {
            self.row_done();
            self.row.0 = y;
        }
        match self.row.1.last_mut() {
            Some(last) if last[1] == x0 => last[1] = x1,
            _ => self.row.1.push([x0, x1]),
        }
    }

    fn row_done(&mut self) {
        let (y, row) = (self.row.0, &mut self.row.1);
        if row.is_empty() {
            return;
        }
        let from = (self.bands.iter().rev().nth(1)).map_or(0, |&(.., end)| end);
        let last = self.spans.get(from..).unwrap_or_default();
        match self.bands.last_mut() {
            Some((_, end, _)) if *end == y && last == row.as_slice() => *end = y + 1,
            _ => {
                self.spans.extend_from_slice(row);
                self.bands.push((y, y + 1, self.spans.len()));
            }
        }
        row.clear();
    }

    /// The bands with their segments.
    fn each(&self) -> impl Iterator<Item = ((i32, i32), &[[i32; 2]])> {
        let mut from = 0;
        self.bands.iter().map(move |&(y0, y1, end)| {
            let spans = self.spans.get(from..end).unwrap_or_default();
            from = end;
            ((y0, y1), spans)
        })
    }
}

impl Source {
    pub(crate) fn fill(
        path: ifpdf_raster::Path,
        clip: Arc<Clip>,
        (rule, variant, flatness): (ifpdf_raster::Rule, ifpdf_raster::Variant, f64),
    ) -> Source {
        let by = By::Fill(rule, variant, flatness);
        Source { path, clip, by }
    }

    /// The sources `each` of parts painted as one under the clip `clip`.
    pub(super) fn each(each: Vec<Source>, clip: Arc<Clip>) -> Source {
        Source {
            path: ifpdf_raster::Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            clip,
            by: By::Each(each),
        }
    }

    /// Its walk gives the pixels in the order of the rows.
    pub(crate) fn ordered(&self) -> bool {
        matches!(self.by, By::Fill(..))
    }

    pub(super) fn stroke(
        path: ifpdf_raster::Path,
        clip: Arc<Clip>,
        pen: (Scalars, ifpdf_raster::Gradient),
        frame: Option<PixelRect>,
    ) -> Source {
        let by = By::Stroke(Box::new(pen), frame);
        Source { path, clip, by }
    }

    fn show((pieces, bytes): (Vec<Piece>, u64), clip: Arc<Clip>) -> Source {
        let path = ifpdf_raster::Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let by = By::Show(pieces, bytes);
        Source { path, clip, by }
    }

    fn stencil(bands: Bands, clip: Option<Arc<Clip>>) -> Source {
        Source {
            path: ifpdf_raster::Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            clip: clip.unwrap_or_else(|| Arc::new(Clip::Page)),
            by: By::Stencil(bands),
        }
    }

    /// Its bytes; the clip, the numbers of a dash and the recognizer's lines are the page's own.
    pub(crate) fn memory(&self) -> u64 {
        let own = ifpdf_raster::path_memory(&self.path).saturating_add(size_of::<Source>() as u64);
        match &self.by {
            By::Stroke(pen, _) => {
                let bytes = size_of::<(Scalars, ifpdf_raster::Gradient)>() as u64;
                own.saturating_add(bytes)
                    .saturating_add(pen.0.dash_memory())
            }
            By::Show(_, bytes) => own.saturating_add(*bytes),
            By::Stencil(bands) => own.saturating_add(bands.memory()),
            By::Each(sources) => {
                let spare = (sources.capacity() - sources.len()) * size_of::<Source>();
                let own = own.saturating_add(spare as u64);
                (sources.iter().map(Source::memory)).fold(own, u64::saturating_add)
            }
            By::Fill(..) => own,
        }
    }
}

/// A part for [`Device::joined_runs`] and the bytes kept beside it; `None`: no part.
type Made = Result<Option<(Runs, u64)>, Error>;

/// A glyph of a show that a tiling pattern paints.
pub(crate) enum Piece {
    /// Its device path, filled by the centre rule with the variant and the flatness.
    Outline(ifpdf_raster::Path, ifpdf_raster::Variant, f64),
    /// The pixels of a bitmap, without the clip.
    Bitmap(Runs),
    /// The stroke of its outline.
    Stroke(Box<Source>),
}

impl Piece {
    fn memory(&self) -> u64 {
        let own = match self {
            Piece::Outline(path, ..) => ifpdf_raster::path_memory(path),
            Piece::Bitmap(runs) => runs.memory(),
            Piece::Stroke(source) => source.memory(),
        };
        own.saturating_add(size_of::<Piece>() as u64)
    }
}

/// The pixels known of the area `built` for the readers of a part of a fill with a stroke, and the
/// area itself where they are not all of it.
pub(super) fn known(built: Built) -> (Runs, Option<Built>) {
    match built {
        (Area::Runs(runs), None) => (runs, None),
        built => (area_runs(&built.0), Some(built)),
    }
}

/// The area that a shading pattern paints, with its source where it is cut to H's rows: a `/BBox`
/// clips a whole one itself.
pub(super) fn shaded((area, source): Built) -> Built {
    let source = source.filter(|_| matches!(area, Area::Cut { .. }));
    (area, source)
}

/// The box of the pixels known of the area `built`.
pub(super) fn known_box((area, _): &Built) -> Option<PixelRect> {
    match area {
        Area::Rect(rect) => (!rect.is_empty()).then_some(*rect),
        Area::Runs(runs) | Area::Cut { runs, .. } => runs.bounds(),
    }
}

/// The pixels known of `area`.
pub(super) fn area_runs(area: &Area) -> Runs {
    match area {
        Area::Rect(rect) => Runs::from_rect(rect),
        Area::Runs(runs) | Area::Cut { runs, .. } => runs.clone(),
    }
}

/// The work of one pass over `runs`: its rows and its segments.
fn pass_work(runs: &Runs) -> u64 {
    let bounds = runs.bounds().unwrap_or(NOTHING);
    let rows = (i64::from(bounds.y1) - i64::from(bounds.y0)) as u64;
    rows.saturating_add(runs.spans() as u64)
}

/// The work of cutting `runs` by `area`: a pass over the segments of both in the rows of `runs`.
fn cut_work(area: &Area, runs: &Runs) -> u64 {
    let own = pass_work(runs);
    match area {
        Area::Rect(_) => own,
        Area::Runs(area) | Area::Cut { runs: area, .. } => (runs.rows())
            .fold(own, |sum, (row, _)| {
                sum.saturating_add(area.row(row).len() as u64)
            }),
    }
}

/// The region of text or a stencil collected in the rows `rows` and the columns `cols` alone,
/// beside the box of it all.
pub(crate) struct Gather {
    pub(super) rows: (i32, i32),
    cols: (i32, i32),
    outer: Option<PixelRect>,
    /// The pixels of a stencil's spans, no pixel twice: whether they fill the box.
    pixels: u64,
    /// The glyphs, and their bytes.
    pieces: Option<(Vec<Piece>, u64)>,
    /// The pixels of a stencil, for a tall tile or a shading with a `/BBox`.
    bands: Option<Bands>,
    /// The clip known in H's rows alone that `bands` do not take: it tells the box at the end.
    clip: Option<Arc<Clip>>,
    /// The segments of a stencil past the rows and the columns that no work counts yet.
    passed: u64,
}

impl Gather {
    /// For a shading pattern: H; `boxed`: with what the region is built from, for a `/BBox`.
    pub(crate) fn shaded(rows: (i32, i32), cols: (i32, i32), boxed: bool) -> Gather {
        Gather {
            rows,
            cols,
            outer: None,
            pixels: 0,
            pieces: boxed.then(|| (Vec::new(), 0)),
            bands: boxed.then(Bands::default),
            clip: None,
            passed: 0,
        }
    }

    /// For a tiling pattern: the rows its tiles read and every column.
    pub(crate) fn tiled(wide: Wide) -> Gather {
        Gather {
            pieces: Some((Vec::new(), 0)),
            ..Gather::shaded(wide.rows, (i32::MIN, i32::MAX), wide.tall)
        }
    }

    /// With the spans of a stencil gathered before their clip `clip`.
    pub(crate) fn under(self, clip: &Arc<Clip>) -> Gather {
        Gather {
            bands: Some(Bands::default()),
            clip: Some(Arc::clone(clip)),
            ..self
        }
    }

    /// The rectangle that the pixels gathered may lie in.
    fn window(&self) -> PixelRect {
        PixelRect {
            x0: self.cols.0,
            y0: self.rows.0,
            x1: self.cols.1,
            y1: self.rows.1,
        }
    }
}

/// What takes the blocks of a walk, within the limits left beside the block: the box that a block
/// adds, and the work of taking it.
pub(super) type Seen<'s> =
    dyn FnMut(&Runs, &ifpdf_raster::Limits) -> Result<Seeing, ifpdf_raster::Error> + 's;

/// The answer of [`Seen`].
pub(super) type Seeing = (Option<PixelRect>, ifpdf_raster::Work);

/// The answer of a [`Seen`] that reads `read` rows and segments of its block.
fn read(outer: Option<PixelRect>, read: u64) -> Result<Seeing, ifpdf_raster::Error> {
    let work = ifpdf_raster::Work {
        records: read,
        ..ifpdf_raster::Work::default()
    };
    Ok((outer, work))
}

/// The [`Seen`] of a walk that looks for the box of its pixels.
pub(super) fn box_seen(
    runs: &Runs,
    _: &ifpdf_raster::Limits,
) -> Result<Seeing, ifpdf_raster::Error> {
    read(runs.bounds(), 0)
}

/// What a [`Seen`] made of the blocks of one raster walk under the limits `limits`.
pub(super) struct Taken<'s, 'f> {
    seen: &'s mut Seen<'f>,
    limits: ifpdf_raster::Limits,
    outer: Option<PixelRect>,
    /// The largest of each count, the need and the bytes beside the walk's own.
    peak: ifpdf_raster::Work,
    total: u64,
    error: Option<ifpdf_raster::Error>,
}

impl<'s, 'f> Taken<'s, 'f> {
    pub(super) fn new(seen: &'s mut Seen<'f>, limits: &ifpdf_raster::Limits) -> Taken<'s, 'f> {
        Taken {
            seen,
            limits: *limits,
            outer: None,
            peak: ifpdf_raster::Work::default(),
            total: 0,
            error: None,
        }
    }

    /// One block; its work, without end once the block is refused, so that the walk stops there.
    pub(super) fn block(&mut self, runs: &Runs) -> u64 {
        if self.error.is_some() {
            return u64::MAX;
        }
        let held = runs.memory();
        let mut limits = self.limits;
        limits.work = limits.work.saturating_sub(self.total);
        limits.memory = limits.memory.saturating_sub(held);
        match (self.seen)(runs, &limits) {
            Ok((outer, mut work)) => {
                self.outer = super::joined(self.outer, outer);
                work.need.work = work.need.work.saturating_add(self.total);
                if work.memory > 0 {
                    work.memory = work.memory.saturating_add(held);
                }
                self.peak = self.peak.max(work);
                self.total = self.total.saturating_add(work.total());
                work.total()
            }
            Err(error) => {
                self.error = Some(error);
                u64::MAX
            }
        }
    }

    /// The box of the blocks, and the work `walk` of the walk that gave them with theirs, which it
    /// counts among its records.
    pub(super) fn done(
        self,
        walk: Result<ifpdf_raster::Work, ifpdf_raster::Error>,
    ) -> Result<Seeing, ifpdf_raster::Error> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let mut work = walk?;
        let before = work.total().saturating_sub(self.total);
        let need = before.saturating_add(self.peak.need.work);
        work.need.work = work.need.work.max(need);
        if self.peak.memory > 0 {
            // The walk's own bytes, which a block's limits do not know of.
            work.memory = work.memory.saturating_add(self.peak.memory);
            work.need.memory = work.need.memory.max(work.memory);
            if work.memory > self.limits.memory {
                return Err(ifpdf_raster::Error::Limit {
                    what: "memory",
                    need: work.memory,
                    limit: self.limits.memory,
                });
            }
        }
        Ok((self.outer, work))
    }
}

/// The box of the pixels of `runs` inside `rect`, and the work of finding it: two searches a row.
fn box_in(runs: &Runs, rect: &PixelRect) -> (Option<PixelRect>, u64) {
    let bounds = runs.bounds().unwrap_or(NOTHING).intersect(rect);
    if bounds.is_empty() {
        return (None, 1);
    }
    let mut outer: Option<PixelRect> = None;
    for y0 in bounds.y0..bounds.y1 {
        let spans = runs.row(y0);
        let first = spans.partition_point(|&[_, end]| end <= rect.x0);
        let last = spans.partition_point(|&[start, _]| start < rect.x1);
        if let Some(met @ [[start, _], ..]) = spans.get(first..last)
            && let Some([_, end]) = met.last()
        {
            let own = PixelRect {
                x0: (*start).max(rect.x0),
                y0,
                x1: (*end).min(rect.x1),
                y1: y0 + 1,
            };
            outer = super::joined(outer, Some(own));
        }
    }
    let rows = (i64::from(bounds.y1) - i64::from(bounds.y0)) as u64;
    (outer, rows.saturating_mul(2).saturating_add(1))
}

/// Frames of tiles with the boxes of their parts of an area.
type Frames = Vec<(PixelRect, Option<PixelRect>)>;

/// An area that a tiling pattern paints, with what it is built from for a tall tile
/// ([`Wide::tall`]).
pub(crate) type Built = (Area, Option<Box<Source>>);

/// The most tiles in H whose parts of an area are looked for one by one; under more of them the area
/// is built whole. A tile taller than H keeps its shape at any zoom, so their number does not grow.
const FRAMES: usize = 64;

/// The most rows of a band of a stencil that a walk takes at a time: a block's.
const BAND_ROWS: i32 = 256;

/// The most bytes of those rows, unless one row takes more: half a block.
const BAND_BYTES: u64 = 1 << 19;

/// The most ranges of full rows that [`Device::source_rect`] keeps.
const FULL_ROWS: usize = 4096;

/// The implicit group of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events: the
/// fill cell, the late stroke (`late_stroke` of `ifpdf-content`) and the stroke cell paint
/// inside it. The interpreter sends a part's events in this order: the paint, the path
/// operator's own `operator` event, the fill cell (`tiles` with `then_stroke`), the late
/// stroke's paint, the stroke cell. Any other event at the operator's depth of tiling
/// cells (`operator`, `paint`, `tiles`, `enter`, `leave`), the end of the last part's
/// cell, or the end of the page closes it.
pub(crate) struct FsOpen {
    group: FsGroup,
    /// Depth of tiling cells of the operator.
    depth: usize,
    /// The path operator's own `operator` event is still to come.
    own_op: bool,
    /// The late stroke's paint is still to come.
    late: bool,
    /// The paint that opened it runs: its objects paint inside it.
    filling: bool,
    /// The late stroke's paint runs.
    stroking: bool,
    /// Areas of the group queued for their cells, cells not begun.
    cells: usize,
    /// A cell of the group runs its tiles.
    tiles: bool,
    /// The fill's area under a mask, to check with the stroke's against the glyphs of the
    /// show ([`Device::fill_stroke_overlap`]).
    overlap: Option<Runs>,
    /// The fill's area of a late stroke's group: the glyph's fill for the overlap watch of
    /// the show (R4).
    fill: Option<Runs>,
    /// The group under it is a knockout group (the show's `TK` group): the overlap watch of
    /// the solid show (R4).
    knockout: bool,
}

/// The pattern whose tiles are executed (a stack: a pattern in a pattern cell).
pub(super) struct Active {
    pattern: Value,
    /// What is open around the cell ([`Device::compose_open`]).
    around: (usize, usize),
    masks: Masks,
    region: Arc<Area>,
    /// What `region` is built from where it holds H's rows alone ([`Pending::source`]).
    source: Option<Box<Source>>,
    /// The frames of the tiles that meet H with the boxes of their parts of such a region, once a
    /// tile asked for one.
    frames: Option<Frames>,
    grid: Grid,
    count: usize,
    /// The shift of the pattern drawing frame: for a pattern in a cell — the shift of the tile of
    /// the outer one.
    frame: (i64, i64),
    /// The length of the region queue at the start: the cell regions not taken by tiles are
    /// dropped.
    queue: usize,
    /// The base and shift before the pattern — restored after the last tile.
    base: Arc<Area>,
    offset: (i32, i32),
    /// The base and shift of a tile from [`Device::tile_at`] — for entering it.
    current: Option<(Arc<Area>, (i32, i32))>,
    /// The frame of the current tile (and of the sample) on the device — the gs cell raster (a
    /// shading in a cell is built in it, not in the region).
    cell: Option<PixelRect>,
    /// The frame on the device that holds all the current tile paints ([`Device::tile_bound`]).
    bound: Option<PixelRect>,
    /// The pixels in x and y that the current tile of an axis-aligned lattice loses
    /// ([`Axis::joint`]), in its frame; of the sample, which has no number, those that some tile may
    /// lose, without a place.
    joints: [Option<(i64, f64)>; 2],
    /// The group of rule 2 for the whole region (under the compositor).
    group: Option<TilesGroup>,
    /// The gs mode rule (record `tiling_overlap_alpha`, rollback `tiling_group_per_tile`): a group
    /// per tile with these parameters; the open one — `tile_group`.
    per_tile: Option<TilesPaint>,
    tile_group: Option<TilesGroup>,
    /// The initial `ca`, `CA` of the cell (the gs mode rule; otherwise 1).
    cell_alpha: Option<(f64, f64)>,
    /// The acceleration sample (rule 7): the only 'tile' — the cell in the tile frame.
    probe: Option<Probe>,
    /// Tiles one by one after a sample that did not fit ([`Device::tiles_again`]).
    again: Option<usize>,
}

/// The soft masks around a pattern.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Masks {
    /// Of the state that painted it.
    pub(crate) state: bool,
    /// Any: of the state, of a group it lies in, around the outer cell, or it paints into the mask.
    pub(crate) any: bool,
}

/// What an element that the walk of a cell reads costs in units of [`crate::Limits::work`], so that
/// the limit ends a page of endless walks in about the time it ends any other. Measured: an element
/// takes 50 to 650 ns, the longer dictionaries the less (13 ns in one of 60 keys); a unit of fills,
/// rectangles and image samples 15 to 90 ns.
pub(super) const WALK_WORK: u64 = 8;

/// The transparency signs of the cells an image was drawn in ([`Device::cell_as_page`]).
pub(super) struct CellSigns {
    /// The limits of one walk; `None`: transparency is off (`Force::opaque`), no cell has a sign.
    limits: Option<ifpdf_content::Limits>,
    /// By what the walk starts from and whether it looks for a blend mode.
    known: BTreeMap<(Holder, bool), bool>,
    /// Whether what the holder holds may turn overprint on ([`Device::cell_overprints`]).
    overprints: BTreeMap<Holder, bool>,
    /// Whether what the holder holds can be repeated ([`Device::may_repeat`]).
    repeats: BTreeMap<Holder, bool>,
}

/// The object a walk of a cell starts from: its `/Resources`, which other patterns can share, or
/// the pattern with them direct.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Holder {
    Resources(ObjId),
    Pattern(ObjId),
}

impl CellSigns {
    pub(super) fn new(options: &crate::Options) -> CellSigns {
        CellSigns {
            limits: (!options.keys.force.opaque).then_some(options.content),
            known: BTreeMap::new(),
            overprints: BTreeMap::new(),
            repeats: BTreeMap::new(),
        }
    }

    /// The bytes of the answers of [`Device::cell_overprints`] and [`Device::may_repeat`].
    pub(super) fn memory(&self) -> u64 {
        ((self.overprints.len() + self.repeats.len()) as u64)
            .saturating_mul(2 * size_of::<(Holder, bool)>() as u64)
    }
}

impl Holder {
    /// Of the pattern `pattern`; `None`: a pattern with no object of its own.
    fn of(pattern: &Value) -> Option<Holder> {
        let shared = pattern
            .dict()
            .and_then(|dict| dict.get(b"Resources"))
            .and_then(Object::as_ref_id);
        shared
            .map(Holder::Resources)
            .or_else(|| pattern.id().map(Holder::Pattern))
    }
}

/// The cell sample: the cell is executed once in the tile frame — [0, `x.clip`) × [0, `y.clip`),
/// shift 0, — its record goes into [`Record`], not into the list. If it fits — one 'periodic fill'
/// command; if not — tiles one by one.
pub(super) struct Probe {
    /// The number of tiles one by one, and whether it is beyond the remainder of `Limits::tiles`.
    count: usize,
    over: bool,
    /// Under the compositor: what it remembered before the cell.
    before: Option<compose::CellBefore>,
    /// The device record target for the time of the sample.
    saved: Option<Target>,
}

enum Grid {
    /// Axis-aligned M: along the device x axis — columns, along the y axis — the tiles in a column.
    /// `swap` — a 90° rotation (xx = yy = 0): the device x axis is the pattern `YStep`, the y axis
    /// is `XStep`.
    Axial {
        x: Axis,
        y: Axis,
        ks: Line,
        ls: Line,
        swap: bool,
    },
    /// Rotation and skew: the tiles are one raster of the cell at whole pixels ([`Slant`]).
    Free { slant: Slant, walk: Walk },
    /// The cell draws nothing.
    Empty,
}

impl Grid {
    /// Pixels of the tile frame on the device: the raster of the cell.
    fn tile_pixels(&self) -> u64 {
        match self {
            Grid::Axial { x, y, .. } => u64::try_from(x.clip.max(0))
                .unwrap_or(0)
                .saturating_mul(u64::try_from(y.clip.max(0)).unwrap_or(0)),
            Grid::Free { slant, .. } => slant.pixels(),
            Grid::Empty => 0,
        }
    }
}

/// A `pdf.by_standard` record of the kind `tiling_tt1_spacing` (the rollback flag of the same
/// name).
pub(crate) const TILING_TT1_SPACING: &str = "tiling pattern TilingType 1 or 3 with a step or a cell that is not a whole number of pixels, on a turned or skewed lattice or with a BBox that differs from the step by more than 0.5 pixel: by the standard (ISO 32000-2, 8.7.3.1, Table 74: the spacing is constant, a multiple of a pixel) tiles stand whole pixels apart and are painted whole";

/// A `pdf.by_standard` record of the kind `tiling_overlap_alpha`: pattern resources without
/// transparency (class A) or only with `/BM` (class C); the blend mode of the painting is not
/// Normal — measurement of step 10.
pub(crate) const TILING_OVERLAP_ALPHA: &str = "tiling pattern under transparency, pattern resources without ca, CA and /SMask: by the standard (ISO 32000-2 §11.6.7, §8.7.3.1) all tiles are one implicit group with ca or CA and the painting blend mode";

/// A `pdf.by_standard` record of the kind `tiling_inherit_alpha`: the pattern resources contain
/// transparency (class B); the blend mode of the painting is not Normal — measurement of step 10.
///
pub(crate) const TILING_INHERIT_ALPHA: &str = "tiling pattern under transparency, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7) a cell starts with ca = CA = 1, tiles are composed with the painting blend mode";

/// A `pdf.by_standard` record without a gs mode rule: a PaintType 2 pattern with transparency in
/// the resources (class B). ISO 32000-2 §11.6.7 (last paragraph) does not forbid transparency
/// parameters in the cell state of an uncoloured pattern; gs 10.08 without the compositor does not
/// draw such a fill, under the compositor it draws it differently (measurement of step 10).
///
pub(crate) const TILING_UNCOLORED_ALPHA: &str = "tiling pattern PaintType 2, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7, §8.7.3.3) a cell of an uncoloured pattern is drawn with this transparency";

/// A `pdf.by_standard` record without a gs mode rule: a stencil mask (`ImageMask`) painted with a
/// tiling pattern with transparency in the resources (class B), at 16 bits. The composition
/// formulas (ISO 32000-2 §11.3, §11.6.7) do not depend on the bit depth; gs 10.08 at 8 bits
/// (`tiffsep`) follows them, and at 16 bits (`psdcmyk16`) gives something else — |Δ| up to 0.5 of
/// the scale (measurement of step 10).
///
pub(crate) const TILING_STENCIL16_ALPHA: &str = "stencil mask painted with a tiling pattern with ca, CA or /SMask in the pattern resources, 16 bits: by the standard (ISO 32000-2 §11.3, §11.6.7) the same formulas as on 8 bits";

/// What gs does with tiles under the compositor where the standard orders one group with the cell
/// at `ca` = `CA` = 1.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GsTiles {
    /// As the standard (or the result is indistinguishable).
    Same,
    /// Class A with overlapping tiles: a group per tile.
    PerTile,
    /// Class B: the cell with (`ca`, `CA`) of the first drawing, then one group.
    Inherit((f64, f64)),
    /// Class B, the blend mode of the painting is not Normal: as [`GsTiles::Inherit`], and the tile
    /// group is composed in the Normal mode.
    InheritNormal((f64, f64)),
    /// Class C: the cell with the `ca` of the first drawing, the tiles — without a group.
    Baked((f64, f64)),
}

/// The answer about the number of tiles: how many, or the limit exceeded (the lattice is on the
/// heap: the cursor of a non-axis-aligned lattice is large next to `Over`).
enum Count {
    Tiles(Box<Grid>, usize),
    Over,
}

/// The most rows a tile of `pattern` takes on the device, with those that rounding adds, and whether
/// its lattice is parallel to the axes; `None`: the pattern does not say.
fn tile_rows(doc: &Document, pattern: &PatternRef<'_>) -> Option<(i32, bool)> {
    let value = &pattern.pattern;
    let bbox = numbers(doc, value, b"BBox").ok()??.ok()?;
    let &[a, b, c, d] = bbox.as_slice() else {
        return None;
    };
    let step = |key: &[u8]| {
        let step = resolve(doc, value.key(key)).ok()??;
        crate::shading::gs_number(step.object()?).map(|n| n.0.abs())
    };
    // The numbers of the device: `exact` stays in the page's units.
    let m = pattern_matrix(doc, value).ok()?.then(&pattern.base).gs;
    let [b_row, d_row] = [m[1], m[3]].map(f64::from);
    let rows = |width: f64, height: f64| (width * b_row).abs() + (height * d_row).abs();
    let rows = rows(c.0 - a.0, d.0 - b.0).max(rows(step(b"XStep")?, step(b"YStep")?));
    let axial = m[1] == 0.0 && m[2] == 0.0 || m[0] == 0.0 && m[3] == 0.0;
    // Rounding out (2), the place of the raster at a whole pixel (1) and the distortion of a cell
    // that follows whole steps (1).
    (rows < f64::from(i32::MAX / 4)).then(|| (rows.ceil() as i32 + 4, axial))
}

/// Whether the resources of the cell `cell` may turn overprint on: by a graphics state among them,
/// or by what else they hold with resources of its own; and the entries read, of which the walk
/// takes no more than `most`.
fn overprints(doc: &Document, cell: &Value, most: u64) -> (bool, u64) {
    let mut entries = Entries { doc, most, read: 1 };
    let Ok(Some(resources)) = resolve(doc, cell.key(b"Resources")) else {
        return (true, entries.read);
    };
    let found = entries.any(&resources, b"ExtGState", |entry| {
        entry.key(b"OP").is_some() || entry.key(b"op").is_some()
    }) || entries.any(&resources, b"XObject", |entry| {
        !named(doc, entry, b"Subtype", b"Image")
    }) || entries.any(&resources, b"Font", |entry| {
        named(doc, entry, b"Subtype", b"Type3")
    }) || entries.any(&resources, b"Pattern", |_| true);
    (found, entries.read)
}

/// Whether the resources of the cell `cell` name nothing that opens a group or paints other than by
/// marks: no soft mask, no `XObject`, shading or pattern, no Type 3 font; and the entries read, of
/// which the walk takes no more than `most`.
fn repeats(doc: &Document, cell: &Value, most: u64) -> (bool, u64) {
    let mut entries = Entries { doc, most, read: 1 };
    let resources = match resolve(doc, cell.key(b"Resources")) {
        Ok(Some(resources)) => resources,
        // Without its own the cell takes others, which are not looked for.
        _ => return (false, entries.read),
    };
    let found = [&b"XObject"[..], b"Shading", b"Pattern"]
        .into_iter()
        .any(|kind| entries.any(&resources, kind, |_| true))
        || entries.any(&resources, b"ExtGState", |entry| {
            entry.key(b"SMask").is_some() && !named(doc, entry, b"SMask", b"None")
        })
        || entries.any(&resources, b"Font", |entry| {
            named(doc, entry, b"Subtype", b"Type3")
        });
    (!found, entries.read)
}

/// Whether the entry `key` of `value` is the name `name`.
fn named(doc: &Document, value: &Value, key: &[u8], name: &[u8]) -> bool {
    matches!(resolve(doc, value.key(key)), Ok(Some(found))
        if matches!(found.object(), Some(Object::Name(n)) if n.as_bytes() == name))
}

/// A walk over the entries of resources: how many it has read, and the most it reads.
struct Entries<'d> {
    doc: &'d Document,
    most: u64,
    read: u64,
}

impl Entries<'_> {
    /// Whether `test` holds for an entry of the category `kind`, or cannot be told.
    fn any(&mut self, resources: &Value, kind: &[u8], test: impl Fn(&Value) -> bool) -> bool {
        let entries = match resolve(self.doc, resources.key(kind)) {
            Ok(None) => return false,
            Ok(Some(entries)) => entries,
            Err(_) => return true,
        };
        entries.dict().is_none_or(|dict| {
            dict.iter().any(|(name, _)| {
                self.read = self.read.saturating_add(1);
                if self.read > self.most {
                    return true;
                }
                match resolve(self.doc, entries.key(name.as_bytes())) {
                    Ok(Some(entry)) => test(&entry),
                    Ok(None) => false,
                    Err(_) => true,
                }
            })
        })
    }
}

/// Whether the rows `runs` of an area of the box `outer` may be those of one rectangle: the whole
/// area then tells, since the tiles of a rectangle start from rectangles.
pub(super) fn tiling_whole(runs: &Runs, outer: &PixelRect) -> bool {
    (runs.as_rect())
        .is_some_and(|rect| rect != *outer && (rect.x0, rect.x1) == (outer.x0, outer.x1))
}

/// The pixels of a region.
fn area_pixels(region: &Area) -> u64 {
    match region {
        Area::Rect(r) => {
            u64::try_from(i64::from(r.x1 - r.x0).max(0) * i64::from(r.y1 - r.y0).max(0))
                .unwrap_or(u64::MAX)
        }
        Area::Runs(runs) | Area::Cut { runs, .. } => runs.count(),
    }
}

/// Where the count of a turned lattice stops.
struct Stop {
    /// The remainder of `Limits::tiles`.
    tiles: u64,
    /// The cell may be sampled, if its raster fits.
    sample: Option<Room>,
}

/// The room of a sampled fill.
struct Room {
    /// The most pixels of the raster of the cell.
    raster: u64,
    /// The remainder of `Limits::work`.
    work: u64,
}

/// The charge of a cell that is repeated, of `units` in all: a sixteenth of them, rounded up. One
/// is a pixel of a plane copied or one looked at, 1.1 to 2.0 ns, where a unit of
/// [`crate::Limits::work`] is tens of nanoseconds.
fn light(units: u64) -> u64 {
    units.div_ceil(LIGHT)
}

/// The units of a repeated cell in one of [`crate::Limits::work`].
const LIGHT: u64 = 16;

/// The charge of `count` tiles drawn one by one: a tile writes up to its frame on the device, of
/// which the page shows no more than the box of `region`.
fn tiles_work(count: usize, grid: &Grid, region: &Area) -> u64 {
    let shown = area_pixels(&Area::Rect(region.outer()));
    light((count as u64).saturating_mul(grid.tile_pixels().min(shown)))
}

/// The units of a fill of `tiles` tiles on `columns` columns of a turned lattice, a tile of
/// `pixels` pixels: 8 more for finding it, 256 a column, which every band walks again, tiles in it
/// or not. The number of bands is not in the charge.
fn slanted_work(tiles: u64, pixels: u64, columns: i64) -> u64 {
    tiles
        .saturating_mul(pixels.saturating_add(8))
        .saturating_add(u64::try_from(columns).unwrap_or(0).saturating_mul(256))
}

/// The units of walking `lines` columns and rows of a lattice ([`Lattice::lines`]).
fn walk_units(lattice: &Lattice, lines: u64) -> u64 {
    match lattice {
        Lattice::Axial { .. } => lines,
        Lattice::Slanted(_) => slanted_work(0, 0, i64::try_from(lines).unwrap_or(i64::MAX)),
    }
}

/// The threads whose rows of a band a periodic fill charges: a number of its own, so that `Spent`
/// does not depend on that of the run.
const ROW_THREADS: u64 = 18;

/// What the rows of all threads but one may take uncharged, bytes: 1/64 of the default
/// `Limits::memory`. A region passes it from some 146,000 px of width on; the longest row and cell
/// row of the limits, 8.3 and 2.1 million px, would else hold 4.2 GB that nothing counts.
const ROWS_FREE: u64 = 64 << 20;

/// The bytes charged for the rows of the bands of a periodic fill, `row` for one thread.
fn rows_memory(row: u64) -> u64 {
    let more = row.saturating_mul(ROW_THREADS - 1);
    row.saturating_add(more.saturating_sub(ROWS_FREE))
}

/// The units of building a [`Sample`]: the pixels of its marks × planes.
fn sample_work(record: &Record, planes: u64) -> u64 {
    let pixels = |sum: u64, (runs, _): &(Runs, _)| sum.saturating_add(runs.count());
    (record.cells.iter().fold(0, pixels)).saturating_mul(planes)
}

impl Device<'_> {
    /// The shift of the current tile, whole pixels: for all paths and image placements.
    pub(crate) fn offset(&self) -> (i32, i32) {
        self.offset
    }

    /// The nesting depth of tiling pattern cells.
    pub(crate) fn tilings_depth(&self) -> usize {
        self.tilings.len()
    }

    /// A tiling pattern cell is running (images in it — by the rule of the pattern accumulator).
    pub(crate) fn in_tile(&self) -> bool {
        !self.tilings.is_empty()
    }

    /// What is open around the cell running, nothing outside a cell.
    pub(super) fn tile_around(&self) -> (usize, usize) {
        self.tilings.last().map_or((0, 0), |a| a.around)
    }

    /// The soft masks around the cell running; `None` outside a cell.
    pub(crate) fn tile_masks(&self) -> Option<Masks> {
        self.tilings.last().map(|a| a.masks)
    }

    /// The cell running (the innermost one) places its images as the page does: gs takes it for a
    /// transparent one by the sign of the page ([`crate::gs_compositor`]) in its own resources.
    /// Without a compositor (`-dNOTRANSPARENCY` too) no cell does. `blend`: a blend mode is among
    /// its signs. What a walk read is work of the page ([`WALK_WORK`]).
    pub(crate) fn cell_as_page(&mut self, blend: bool) -> Result<bool, Error> {
        if !self.composing() {
            return Ok(false);
        }
        let (Some(active), Some(limits)) = (self.tilings.last(), self.cell_signs.limits) else {
            return Ok(false);
        };
        let pattern = &active.pattern;
        let holder = Holder::of(pattern);
        if let Some(found) = holder.and_then(|h| self.cell_signs.known.get(&(h, blend))) {
            return Ok(*found);
        }
        let (found, items) = crate::gs_compositor::cell(self.doc, pattern, blend, &limits);
        if let Some(holder) = holder {
            self.cell_signs.known.insert((holder, blend), found);
        }
        crate::image::charge(self, (items as u64).saturating_mul(WALK_WORK))?;
        Ok(found)
    }

    /// The frame of the current tile on the device (the cell raster: the origin —
    /// [`Device::offset`]); outside a cell — `None`.
    pub(crate) fn tile_cell(&self) -> Option<PixelRect> {
        self.tilings.last().and_then(|a| a.cell)
    }

    /// The frame on the device that holds all the current tile paints: the region ∩ the tile's
    /// frame; outside a cell — `None`. A group opened in the cell needs no larger one.
    pub(crate) fn tile_bound(&self) -> Option<PixelRect> {
        self.tilings.last().and_then(|a| a.bound)
    }

    /// The pixels in x and y that the tile running loses at its greater ends, on the device, for the
    /// images in it ([`Placement::with_joints`]): none in the sample of a cell.
    pub(crate) fn tile_joints(&self) -> [Option<Joint>; 2] {
        let Some(active) = self.tilings.last().filter(|a| a.probe.is_none()) else {
            return [None; 2];
        };
        let [x, y] = active.joints;
        let on_device = |joint: Option<(i64, f64)>, offset: i32| {
            joint.map(|(pixel, centre)| Joint {
                pixel: pixel.saturating_add(i64::from(offset)),
                centre: centre + f64::from(offset),
            })
        };
        [on_device(x, self.offset.0), on_device(y, self.offset.1)]
    }

    /// The sample of a cell does not fit where the image `placement` in it may paint a pixel that
    /// only some tiles lose, also when it paints nothing in the sample; under the compositor the
    /// marks of such a cell are not repeated.
    /// `interp`: the filter that draws the image.
    pub(crate) fn tile_sampled(&mut self, placement: &Placement, interp: Option<&Interpolation>) {
        if let Some(active) = self.tilings.last()
            && active.probe.is_some()
            && let [x, y] = active.joints.map(|joint| joint.map(|(pixel, _)| pixel))
            // By the greatest tint there is no overhang along an axis with several samples in a
            // pixel.
            && let [fine_x, fine_y] = match self.image_filter {
                crate::ImageFilter::Greatest => placement.fine_sides(),
                _ => [false; 2],
            }
            && placement.may_overhang(interp, x.filter(|_| !fine_x), y.filter(|_| !fine_y))
        {
            if let Target::Record(record) = &mut self.target {
                record.give_way(None);
            } else if let Some(compose) = self.compose.as_mut() {
                compose.left_out();
            }
        }
    }

    /// The 'by the standard, gs differently' record of tiling patterns — once per page.
    fn tiling_note(&mut self, text: &str) {
        if !self.tiling_standard.iter().any(|t| t == text) {
            self.tiling_standard.push(text.into());
        }
    }

    /// The region `region` of drawing with a tiling pattern (of a fill or a stroke) in the state
    /// `state` — into the queue before the tiles. An empty one too: the interpreter will ask for
    /// tiles and get 0.
    pub(super) fn tiling_region(
        &mut self,
        stroke: bool,
        pattern: Option<ObjId>,
        region: Runs,
        state: &GState<'_>,
    ) {
        self.tiling_area(stroke, pattern, (Area::Runs(region), None), state);
    }

    /// [`Device::tiling_region`] of an area with what it is built from. Of one cut by
    /// [`Device::tiling_rows`] the group of a fill and a stroke takes the pixels in its rows: its
    /// frame and the overlaps it notes need no others.
    pub(crate) fn tiling_area(
        &mut self,
        stroke: bool,
        pattern: Option<ObjId>,
        area: Built,
        state: &GState<'_>,
    ) {
        self.tiling_areas(stroke, pattern, area.into(), state);
    }

    /// [`Device::tiling_area`] of the areas `areas`, painted one after another.
    pub(super) fn tiling_areas(
        &mut self,
        stroke: bool,
        pattern: Option<ObjId>,
        Areas { first, more, meets }: Areas,
        state: &GState<'_>,
    ) {
        let (area, source) = first;
        let mut paint = None;
        if self.composing() {
            let grouped = match self.fill_stroke_grouped(state) {
                Ok(grouped) => grouped,
                Err(error) => {
                    self.error.get_or_insert(error);
                    false
                }
            };
            paint = Some(TilesPaint::of(state, stroke, grouped));
        }
        let next = self.fs_next.take();
        let mut fs = None;
        let mut overlap = None;
        let depth = self.tilings_depth();
        match self.fs_open.last_mut() {
            // A part of an open implicit group: its inner look.
            Some(open) if open.depth == depth && (open.filling || open.stroking) => {
                let look = if stroke {
                    &open.group.stroke
                } else {
                    &open.group.fill
                };
                paint = paint.map(|p| p.inner(look, stroke));
                open.cells += 1;
                if stroke && open.stroking {
                    overlap = open.overlap.take();
                }
            }
            _ => {
                if let Some(spec) = next.filter(|_| !stroke && paint.is_some()) {
                    let region = area_runs(&area);
                    let spec = spec.with_drawn(&compose::rect_of(&region));
                    fs = Some(Box::new((spec, Some(region))));
                }
            }
        }
        if let Some(fill) = overlap
            && let Err(error) = self.fill_stroke_overlap(&[&fill, &area_runs(&area)])
        {
            self.error.get_or_insert(error);
        }
        self.tiling_queue.push(Pending {
            stroke,
            pattern,
            region: Arc::new(settled(area)),
            paint,
            stencil: false,
            source,
            masked: state.soft_mask.is_some(),
            fs,
            more,
            meets,
            repeats: compose::text_repeat_changes(state, !stroke, stroke),
        });
    }

    /// The areas of the glyphs `glyphs` of a show, which compose with each other, that `own` makes one
    /// by one. Of a tall font (`tall`) they go by groups, else by depth: first the pixels under at
    /// least one glyph, then those under at least two, and so on. The paint and the tiles are the same
    /// for all, so a pixel under k glyphs takes them k times either way. The glyphs of an ordinary
    /// font are built whole in any window; those of a tall one may be built in the rows of `wide`
    /// alone, where their pixels do not tell the depth, but their boxes are known.
    pub(super) fn glyph_areas<G>(
        &mut self,
        (tall, wide): (bool, Option<Wide>),
        glyphs: &[G],
        state: &GState<'_>,
        own: &mut OwnOf<'_, Self, G>,
    ) -> Result<Areas, Error> {
        let (areas, meets) = self.beside(0, |dev| match tall {
            true => dev.glyph_groups(wide, glyphs, state, own),
            false => {
                let sets = dev.glyph_depths(glyphs, own)?;
                let meets = sets.len() > 1;
                Ok((sets, meets))
            }
        })?;
        let mut areas = VecDeque::from(areas);
        Ok(match areas.pop_front() {
            Some(first) => Areas {
                first,
                more: areas.into(),
                meets,
            },
            None => Areas::default(),
        })
    }

    /// The glyphs by depth. After [`MERGE`] of them that have as many segments as the sets made so
    /// far, those go on as parts beside the next ones: so no segment is joined more often than the
    /// glyphs double.
    fn glyph_depths<G>(
        &mut self,
        glyphs: &[G],
        own: &mut OwnOf<'_, Self, G>,
    ) -> Result<Vec<Built>, Error> {
        let kept = self.aside;
        let (mut parts, mut sets, mut old, mut fresh) = (Vec::new(), 0, 0, 0);
        for glyph in glyphs {
            let Some(Own { runs, .. }) = own(self, glyph)? else {
                continue;
            };
            self.hold_aside(runs.memory())?;
            fresh += runs.spans();
            parts.push(runs);
            if parts.len() - sets >= MERGE && fresh >= old {
                parts = self.depths_counted(&parts)?;
                (sets, fresh) = (parts.len(), 0);
                old = parts.iter().map(Runs::spans).sum();
                self.aside = kept;
                self.hold_aside(parts.iter().map(Runs::memory).sum())?;
            }
        }
        let sets = self.depths_counted(&parts)?;
        Ok(sets
            .into_iter()
            .map(|set| (Area::Runs(set), None))
            .collect())
    }

    /// The glyphs of a tall show by groups: each joins the first one where its box meets no other. The
    /// boxes are facts of the page, so a window has the groups of the page. And whether two of them
    /// share a pixel of those built.
    fn glyph_groups<G>(
        &mut self,
        wide: Option<Wide>,
        glyphs: &[G],
        state: &GState<'_>,
        own: &mut OwnOf<'_, Self, G>,
    ) -> Result<(Vec<Built>, bool), Error> {
        let mut groups: Vec<Group> = Vec::new();
        for glyph in glyphs {
            let Some(Own {
                runs,
                outer,
                pieces: (pieces, bytes),
            }) = own(self, glyph)?
            else {
                continue;
            };
            let more = (size_of::<Group>() + size_of::<PixelRect>()) as u64;
            let more = more.saturating_add(bytes).saturating_add(runs.memory());
            self.hold_aside(more)?;
            let mut looked = 0u64;
            let apart = |group: &Group| {
                group.boxes.iter().all(|other| {
                    looked += 1;
                    other.intersect(&outer).is_empty()
                })
            };
            let at = groups.iter().position(apart).unwrap_or(groups.len());
            crate::image::charge(self, looked)?;
            if at == groups.len() {
                groups.push(Group::default());
            }
            let Some(group) = groups.get_mut(at) else {
                continue;
            };
            group.boxes.push(outer);
            group.pieces.0.extend(pieces);
            group.pieces.1 = group.pieces.1.saturating_add(bytes);
            group.parts.push(runs);
            if group.parts.len() >= MERGE {
                let parts = std::mem::take(&mut group.parts);
                let merged = self.union_counted(&parts)?;
                let freed = parts.iter().map(Runs::memory).sum();
                self.aside = self.aside.saturating_sub(freed);
                self.hold_aside(merged.memory())?;
                if let Some(group) = groups.get_mut(at) {
                    group.parts.push(merged);
                }
            }
        }
        let mut joined = Vec::new();
        for group in &mut groups {
            let runs = self.union_counted(&group.parts)?;
            group.parts = Vec::new();
            self.hold_aside(runs.memory())?;
            joined.push(runs);
        }
        let count = |runs: &[Runs]| runs.iter().map(Runs::count).sum::<u64>();
        let noted = state.soft_mask.is_some() || matches!(state.text.render, 1 | 5);
        let meets = joined.len() > 1
            && noted
            && !self.gs_mode()
            && count(&joined) > self.union_counted(&joined)?.count();
        let mut areas = Vec::new();
        for (group, runs) in groups.into_iter().zip(joined) {
            let outer = (group.boxes.iter().copied())
                .fold(None, |outer, own| super::joined(outer, Some(own)));
            areas.push(match wide {
                Some(wide) => {
                    let gather = Gather {
                        outer,
                        pieces: Some(group.pieces),
                        ..Gather::tiled(wide)
                    };
                    self.gathered_area((gather, wide), runs, state)?
                }
                None => (Area::Runs(runs), None),
            });
        }
        Ok((areas, meets))
    }

    /// Asks the limit of memory for `more` bytes that stay beside what is made until the end of
    /// [`Device::beside`].
    fn hold_aside(&mut self, more: u64) -> Result<(), Error> {
        self.room(more)?;
        self.aside = self.aside.saturating_add(more);
        Ok(())
    }

    /// The rows of the area that the tiling pattern of `state` paints, which its tiles in H read: H's
    /// and those of a tile on each side, for a cell of no more rows than a block or H, and H's alone
    /// for a taller one ([`Wide::tall`]) of a lattice parallel to the axes, but for `framed`, the
    /// stroke part of `B` under a soft mask. `None`: the area is built whole, as a tile past the
    /// window decides a pixel in it ([`Device::cell_reads`]).
    pub(crate) fn tiling_rows(
        &mut self,
        state: &GState<'_>,
        stroke: bool,
        framed: bool,
    ) -> Result<Option<Wide>, Error> {
        let color = if stroke { &state.stroke } else { &state.fill };
        let Some(pattern) = color.pattern.as_deref() else {
            return Ok(None);
        };
        if !self.exact_road(Some(&state.clip)) || !self.on_page() || self.in_glyph_frame() {
            return Ok(None);
        }
        // The box is looked for in such a window alone, so the counters depend on its side.
        self.image_cut.unbuilt |= self.image_cut.window;
        let Some(rows) = self.image_cut.path_window(true) else {
            return Ok(None);
        };
        let Some((tile, axial)) = tile_rows(self.doc, pattern) else {
            return Ok(None);
        };
        // The rows of a tile on each side of H serve a lattice not parallel to the axes, whose tiles
        // the `/BBox` cuts, and a stroke whose thin lines a mask's frame cuts, which no walk repeats.
        let tall = tile > self.tile_whole() && axial && !framed;
        let whole = match self.cell_reads(state.soft_mask.is_some()) {
            Some(reads) => reads,
            None => self.cell_overprints(pattern)?,
        };
        if whole {
            return Ok(None);
        }
        let around = if tall { 0 } else { tile };
        let rows = (rows.0.saturating_sub(around), rows.1.saturating_add(around));
        Ok(Some(Wide {
            rows,
            tall,
            boxed: true,
        }))
    }

    /// Whether the cell of `pattern` may paint with overprint on: by the state it starts from or by
    /// its resources, walked once for a holder of them; what the walk read is work of the page
    /// ([`WALK_WORK`]).
    fn cell_overprints(&mut self, pattern: &PatternRef<'_>) -> Result<bool, Error> {
        let start = pattern.start.overprint;
        if start.fill || start.stroke {
            return Ok(true);
        }
        let cell = &pattern.pattern;
        let holder = Holder::of(cell);
        if let Some(found) = holder.and_then(|h| self.cell_signs.overprints.get(&h)) {
            return Ok(*found);
        }
        let most = self.limits.work.saturating_sub(self.spent.work) / WALK_WORK;
        let (found, read) = overprints(self.doc, cell, most);
        crate::image::charge(self, read.saturating_mul(WALK_WORK))?;
        if let Some(holder) = holder {
            self.cell_signs.overprints.insert(holder, found);
        }
        Ok(found)
    }

    /// The bytes of the sources of the areas that hold H's rows alone, and of the areas of a show
    /// that wait for the one before them.
    pub(super) fn sources_memory(&self) -> u64 {
        passed();
        // A sum: there are as many as cells are open in each other.
        let running = (self.tilings.iter()).map(|a| source_memory(a.source.as_deref()));
        let pieces = self.gather.as_ref().and_then(|g| g.pieces.as_ref());
        let bands = self.gather.as_ref().and_then(|g| g.bands.as_ref());
        let gathered = (pieces.map_or(0, |(_, bytes)| *bytes))
            .saturating_add(bands.map_or(0, Bands::memory))
            .saturating_add(self.gathered_parts())
            .saturating_add(self.tiling_queue.memory())
            .saturating_add(self.aside);
        running.fold(gathered, u64::saturating_add)
    }

    /// The bytes of the parts, at most [`MERGE`], of a region gathered in some rows.
    fn gathered_parts(&self) -> u64 {
        let parts = (self.gather.as_ref()).and(self.tiling_parts.as_deref());
        (parts.unwrap_or_default().iter()).fold(0, |sum, part| sum.saturating_add(part.memory()))
    }

    /// `make` beside `bytes` that it holds: they are in the page's memory until it ends.
    pub(crate) fn beside<T>(&mut self, bytes: u64, make: impl FnOnce(&mut Self) -> T) -> T {
        let before = self.aside;
        self.aside = before.saturating_add(bytes);
        let made = make(self);
        self.aside = before;
        made
    }

    /// Asks the limit of memory for `more` bytes and counts them.
    pub(super) fn room(&mut self, more: u64) -> Result<(), Error> {
        let need = self.memory_now().saturating_add(more);
        if need > self.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(need);
        Ok(())
    }

    /// `ask` with the base and the shift that the pattern running was painted with.
    fn outside<T>(&mut self, ask: impl FnOnce(&mut Self) -> T) -> T {
        let Some(mut active) = self.tilings.pop() else {
            return ask(self);
        };
        let base = std::mem::replace(&mut self.base, Arc::clone(&active.base));
        let offset = std::mem::replace(&mut self.offset, active.offset);
        let answer = ask(self);
        // An outer tile's area may have been built whole.
        active.base = std::mem::replace(&mut self.base, base);
        self.offset = offset;
        self.tilings.push(active);
        answer
    }

    /// A reader needs rows of a tall tile's area past H: the area is built in the rows of this tile,
    /// once for it, and what it is built from stays for the next.
    pub(super) fn whole_base(&mut self) -> Result<(), Error> {
        if !matches!(*self.base, Area::Cut { .. }) {
            return Ok(());
        }
        let Some(active) = self.tilings.last_mut() else {
            return Ok(());
        };
        let Some((rect, source)) = active.cell.zip(active.source.take()) else {
            return Ok(());
        };
        let rows = (rect.y0, rect.y1);
        let runs = self.beside(source.memory(), |dev| {
            dev.outside(|dev| dev.source_rows(&source, rows))
        });
        let base = runs.map(|runs| Arc::new(Area::Runs(runs.clip_rect(&rect))));
        if let Some(active) = self.tilings.last_mut() {
            active.source = Some(source);
            if let (Ok(built), Some((base, _))) = (&base, &mut active.current) {
                *base = Arc::clone(built);
            }
        }
        self.base = base?;
        self.spent.memory = self.spent.memory.max(self.memory_now());
        Ok(())
    }

    /// The pixels of `source` in the rows `rows` alone.
    fn source_rows(
        &mut self,
        Source { path, clip, by }: &Source,
        rows: (i32, i32),
    ) -> Result<Runs, Error> {
        let area = self.wide_clip(clip, rows)?;
        self.source_runs((path, by), &area, Some(rows))
    }

    /// The region of the pattern running, whole where it held H's rows alone.
    fn whole_region(&mut self) -> Result<(), Error> {
        let Some(source) = self.tilings.last_mut().and_then(|a| a.source.take()) else {
            return Ok(());
        };
        let region = self.outside(|dev| dev.source_area(*source))?;
        if let Some(active) = self.tilings.last_mut() {
            (active.region, active.frames) = (Arc::new(region), None);
        }
        self.spent.memory = self.spent.memory.max(self.memory_now());
        Ok(())
    }

    /// The whole area of `source`.
    fn source_area(&mut self, source: Source) -> Result<Area, Error> {
        self.beside(source.memory(), |dev| dev.source_built(&source))
    }

    fn source_built(&mut self, Source { path, clip, by }: &Source) -> Result<Area, Error> {
        let area = self.area(clip)?;
        let runs = self.source_runs((path, by), &area, None)?;
        Ok(match runs.as_rect() {
            Some(rect) => Area::Rect(rect),
            None => Area::Runs(runs),
        })
    }

    /// The pixels in the rows `rows` (`None`: in all) of the path `path` drawn by `by` under `area`,
    /// which holds those rows.
    fn source_runs(
        &mut self,
        (path, by): (&ifpdf_raster::Path, &By),
        area: &Area,
        rows: ifpdf_raster::Rows,
    ) -> Result<Runs, Error> {
        let (runs, work) = match by {
            By::Show(pieces, _) => {
                return self.beside(0, |dev| dev.pieces_area(pieces, area, rows));
            }
            By::Stencil(bands) => {
                let runs = self.bands_area(bands, rows)?;
                if let Area::Rect(rect) = area {
                    return Ok(runs.clip_rect(rect));
                }
                return self.beside(runs.memory(), |dev| {
                    crate::image::charge(dev, cut_work(area, &runs))?;
                    Ok(area.cut(&runs))
                });
            }
            By::Each(sources) => {
                let mut each = |dev: &mut Self, Source { path, by, .. }: &Source| {
                    let runs = dev.source_runs((path, by), area, rows)?;
                    Ok(Some((runs, 0)))
                };
                return self.beside(0, |dev| dev.joined_runs(sources, &mut each));
            }
            By::Fill(rule, variant, flatness) => {
                let limits = self.raster_limits();
                let fill = ifpdf_raster::Fill {
                    rule: *rule,
                    coverage: self.path_coverage(),
                    variant: *variant,
                    flatness: *flatness,
                    clip: area,
                    frame: &self.frame,
                    limits: &limits,
                };
                let (runs, work, _) =
                    ifpdf_raster::fill_rows(path, &fill, rows).map_err(|e| self.raster_error(e))?;
                (runs, work)
            }
            By::Stroke(pen, frame) => {
                let drawn =
                    self.stroke_on_copy(path, area, (&pen.0, &pen.1), 0, |path, s, memory| {
                        let mut spent = ifpdf_raster::StrokeWork::default();
                        let held = rows.map(|rows| (rows, (i32::MIN, i32::MAX)));
                        let runs = ifpdf_raster::stroke_area_rows(
                            path,
                            s,
                            &mut memory.clone(),
                            &mut spent,
                            (held, &mut ifpdf_raster::RowCut::default()),
                        )?;
                        let mut work = spent.fill;
                        work.memory = work.memory.saturating_add(spent.memory);
                        let generated = spent.segments.saturating_add(spent.edges);
                        work.records = work.records.saturating_add(generated);
                        Ok((runs, work))
                    });
                let (runs, work) = drawn?;
                match frame {
                    Some(frame) => (runs.clip_rect(frame), work),
                    None => (runs, work),
                }
            }
        };
        self.account(&work)?;
        Ok(runs)
    }

    /// The box that `seen` gives of the blocks of the rows `within` of a stencil, cut by `area`.
    fn bands_walk(
        &mut self,
        bands: &Bands,
        within: (i32, i32),
        area: Option<&Area>,
        seen: &mut Seen<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        let mut outer = None;
        for ((y0, y1), spans) in bands.each() {
            let (mut y0, y1) = (y0.max(within.0), y1.min(within.1));
            let row = (size_of_val(spans) + size_of::<u32>()) as u64;
            let most = (BAND_BYTES / row).clamp(1, BAND_ROWS as u64) as i32;
            while y0 < y1 {
                let end = y1.min(y0.saturating_add(most));
                let rows = (i64::from(end) - i64::from(y0)) as u64;
                // The rows, and the segments of one while it is built, twice as wide.
                self.room(row.saturating_mul(rows + 2))?;
                crate::image::charge(self, rows.saturating_mul(spans.len() as u64 + 1))?;
                let mut runs = Runs::from_bands(&mut [((y0, end), spans)]);
                y0 = end;
                let mut held = row.saturating_mul(rows + 2);
                if let Some(area) = area {
                    crate::image::charge(self, cut_work(area, &runs))?;
                    runs = area.cut(&runs);
                    held = held.saturating_add(runs.memory());
                    self.room(held)?;
                }
                let limits = self.limits_beside(held);
                let (own, work) = seen(&runs, &limits).map_err(|e| self.raster_error(e))?;
                outer = super::joined(outer, own);
                self.room(held.saturating_add(work.memory))?;
                crate::image::charge(self, work.total())?;
            }
        }
        // The bands passed over.
        crate::image::charge(self, area.map_or(0, |_| bands.bands.len() as u64))?;
        Ok(outer)
    }

    /// The box that `seen` gives of the blocks of the pixels of `source`.
    fn source_walk(
        &mut self,
        Source { path, clip, by }: &Source,
        seen: &mut Seen<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        match by {
            By::Show(pieces, _) => {
                let mut outer = None;
                for piece in pieces {
                    outer = super::joined(outer, self.piece_walk(piece, clip, seen)?);
                }
                Ok(outer)
            }
            By::Each(sources) => {
                let mut outer = None;
                for source in sources {
                    outer = super::joined(outer, self.source_walk(source, seen)?);
                }
                Ok(outer)
            }
            By::Stencil(bands) if matches!(**clip, Clip::Page) => {
                self.bands_walk(bands, (i32::MIN, i32::MAX), None, seen)
            }
            By::Stencil(bands) => {
                let found = self.region_box(clip, &mut |dev, area, (within, held)| {
                    let rows = within.unwrap_or((i32::MIN, i32::MAX));
                    let outer =
                        dev.beside(held, |dev| dev.bands_walk(bands, rows, Some(area), seen))?;
                    Ok((outer, ifpdf_raster::Work::default()))
                });
                found.map(|(outer, _)| outer)
            }
            By::Fill(rule, variant, flatness) => {
                let how = (*rule, self.path_coverage(), *variant, *flatness);
                (self.fill_walk_uncut(path, clip, how, seen)).map(|(outer, _)| outer)
            }
            By::Stroke(pen, frame) => {
                let pen = (&pen.0, &pen.1);
                let frame = frame.map(Area::Rect);
                self.stroke_walk_uncut(path, (clip, frame), pen, seen)
            }
        }
    }

    /// The box that `seen` gives of the blocks of what `source` holds, for a shading with a `/BBox`,
    /// and the work of a fill's walk, the one that a record keeps. `rows`: past them the `/BBox`
    /// leaves nothing.
    pub(crate) fn source_box(
        &mut self,
        source: &Source,
        rows: (i32, i32),
        seen: &mut Seen<'_>,
    ) -> Result<(Option<PixelRect>, super::areas::Tally), Error> {
        match &source.by {
            By::Fill(rule, variant, flatness) => {
                let how = (*rule, self.path_coverage(), *variant, *flatness);
                self.fill_walk_rows(&source.path, &source.clip, how, Some(rows), seen)
            }
            _ => Ok((
                self.source_walk(source, seen)?,
                super::areas::Tally::default(),
            )),
        }
    }

    /// The fill `source` of the box `outer` with its pixels in the rows `rows` alone, which one past
    /// the window does without: it costs its box alone, as the record of a served call says.
    pub(crate) fn fill_held(
        &mut self,
        Source { path, clip, by }: &Source,
        outer: PixelRect,
        rows: (i32, i32),
    ) -> Result<Area, Error> {
        let mut runs = Runs::default();
        if let By::Fill(rule, variant, flatness) = by
            && !self.image_cut.misses(&outer)
        {
            let area = self.held_clip(clip)?;
            let area = self.glyph_cut(area)?;
            let limits = self.raster_limits();
            let fill = ifpdf_raster::Fill {
                rule: *rule,
                coverage: self.path_coverage(),
                variant: *variant,
                flatness: *flatness,
                clip: &area,
                frame: &self.frame,
                limits: &limits,
            };
            let (own, work, _) = ifpdf_raster::fill_rows(path, &fill, Some(rows))
                .map_err(|e| self.raster_error(e))?;
            self.account(&work)?;
            runs = own;
        }
        Ok(self.region_area(runs, outer, rows))
    }

    /// Whether the pixels of `source`, whose box is `outer`, are one rectangle, told by a walk:
    /// they are where each row is full in some piece, and are not where the pieces have fewer
    /// pixels than the box. `None`: only the union of the pieces tells.
    pub(super) fn source_rect(
        &mut self,
        source: &Source,
        outer: &PixelRect,
    ) -> Result<Option<bool>, Error> {
        // The rows full so far, as ranges in order, none touching the next; past [`FULL_ROWS`] of
        // them a row that touches none is left out, and the rows do not tell a rectangle.
        let mut full: Vec<(i32, i32)> = Vec::new();
        let mut sum = 0u64;
        let mut seen = |runs: &Runs, _: &ifpdf_raster::Limits| {
            for (y, spans) in runs.rows() {
                let own = spans
                    .iter()
                    .map(|s| (i64::from(s[1]) - i64::from(s[0])) as u64);
                sum = sum.saturating_add(own.sum());
                if spans != [[outer.x0, outer.x1]] {
                    continue;
                }
                let at = full.partition_point(|&(_, end)| end < y);
                let after = full.get(at + 1).copied();
                let room = full.len() < FULL_ROWS;
                match full.get_mut(at) {
                    Some((start, end)) if *start <= y + 1 => {
                        (*start, *end) = ((*start).min(y), (*end).max(y + 1));
                        if let Some((next, last)) = after
                            && next <= *end
                        {
                            *end = last;
                            full.remove(at + 1);
                        }
                    }
                    _ if room => full.insert(at, (y, y + 1)),
                    _ => {}
                }
            }
            read(None, pass_work(runs))
        };
        self.beside(source.memory(), |dev| dev.source_walk(source, &mut seen))?;
        if full == [(outer.y0, outer.y1)] {
            return Ok(Some(true));
        }
        Ok((sum < pixels(outer)).then_some(false))
    }

    /// The frames of the tiles that meet H, each with the box of the area met with it, found by one
    /// walk of the area; `None`: they are too many ([`FRAMES`]), and the area is built whole.
    fn tile_frames(&mut self) -> Result<Option<Frames>, Error> {
        let held = self.image_cut.held;
        let Some(active) = self.tilings.last_mut() else {
            return Ok(None);
        };
        let Grid::Axial { x, y, ks, ls, .. } = &active.grid else {
            return Ok(None);
        };
        let frame = active.frame;
        let lines = |axis: &Axis, line: &Line, (lo, hi): (i32, i32), by: i64| {
            let met = axis.tiles(i64::from(lo) - by, i64::from(hi) - by);
            met.map_or(0..0, |(a, z)| a.max(line.first)..z.min(line.last) + 1)
        };
        let across = lines(x, ks, (held.x0, held.x1), frame.0);
        let down = lines(y, ls, (held.y0, held.y1), frame.1);
        if (across.clone().count()).saturating_mul(down.clone().count()) > FRAMES {
            return Ok(None);
        }
        let mut frames: Frames = (across.clone())
            .flat_map(|k| down.clone().map(move |l| (k, l)))
            .map(|(k, l)| (tile_rect(x, y, (k, l), frame), None))
            .collect();
        let Some(source) = active.source.take() else {
            return Ok(None);
        };
        let mut seen = |runs: &Runs, _: &ifpdf_raster::Limits| {
            let mut sum = 0u64;
            for (rect, outer) in &mut frames {
                let (own, work) = box_in(runs, rect);
                *outer = super::joined(*outer, own);
                sum = sum.saturating_add(work);
            }
            read(None, sum)
        };
        let walk = |dev: &mut Self| dev.source_walk(&source, &mut seen);
        let found = self.beside(source.memory(), |dev| dev.outside(walk));
        if let Some(active) = self.tilings.last_mut() {
            active.source = Some(source);
        }
        found?;
        Ok(Some(frames))
    }

    /// The part of an area that holds H's rows alone in the frame `rect` of a tile: nothing for a
    /// tile past H.
    fn tall_part(&mut self, rect: &PixelRect) -> Result<Area, Error> {
        let empty = Area::Runs(Runs::default());
        if rect.intersect(&self.image_cut.held).is_empty() {
            return Ok(empty);
        }
        if self.tilings.last().is_some_and(|a| a.frames.is_none()) {
            let frames = self.tile_frames()?;
            if frames.is_none() {
                self.whole_region()?;
            }
            if let Some(active) = self.tilings.last_mut() {
                active.frames = frames;
            }
        }
        let Some(active) = self.tilings.last() else {
            return Ok(empty);
        };
        let Area::Cut { held, runs, .. } = &*active.region else {
            return Ok(part(&active.region, rect));
        };
        let known = active.frames.iter().flatten().find(|(at, _)| at == rect);
        let Some(outer) = known.and_then(|(_, outer)| *outer) else {
            return Ok(empty);
        };
        let y0 = held.y0.clamp(outer.y0, outer.y1);
        let held = PixelRect {
            y0,
            y1: held.y1.clamp(y0, outer.y1),
            ..outer
        };
        let runs = runs.clip_rect(rect);
        Ok(match runs.bounds() == Some(outer) {
            true => Area::Runs(runs),
            false => Area::Cut { outer, held, runs },
        })
    }

    /// The most rows of a tile whose cell paints whole paths: a block's or H's.
    fn tile_whole(&self) -> i32 {
        let held = self.image_cut.held;
        ifpdf_raster::FIRST_BLOCK.max(held.y1.saturating_sub(held.y0))
    }

    /// A tile runs, one by one on the page and not into a sample, and takes more rows than
    /// [`Device::tile_whole`]: the paths and clips of its cell are cut to H.
    pub(super) fn tall_tile(&self) -> bool {
        let rows = match self.tilings.last() {
            Some(active) => (active.cell).map_or(0, |c| i64::from(c.y1) - i64::from(c.y0)),
            None => 0,
        };
        let cut = self.tilings.last().is_some_and(|a| a.source.is_some());
        (cut || rows > i64::from(self.tile_whole()))
            && self.tilings.iter().all(|active| active.probe.is_none())
    }

    /// The open implicit group at this depth of tiling cells. An implicit group of a `B`,
    /// `b`, `Tr` 2, 6 with a tiling part is open: its close waits for the next paint
    /// ([`Device::fs_paint`]), so no paint is culled.
    pub(crate) fn fs_pending(&self) -> bool {
        !self.fs_open.is_empty()
    }

    fn fs_here(&mut self) -> Option<&mut FsOpen> {
        let depth = self.tilings_depth();
        self.fs_open.last_mut().filter(|o| o.depth == depth)
    }

    /// The group the running paint opened: its objects paint inside it.
    pub(crate) fn fs_painting(&mut self) -> Option<&FsGroup> {
        self.fs_here().filter(|o| o.filling).map(|o| &o.group)
    }

    /// The open group while its late stroke paints.
    pub(crate) fn fs_stroking(&mut self) -> Option<&FsGroup> {
        self.fs_here().filter(|o| o.stroking).map(|o| &o.group)
    }

    /// The group of the running paint, opened (`own_op` — at a path's paint, its own
    /// `operator` event still to come; `filling` — the paint's objects paint inside it).
    pub(crate) fn fs_push(&mut self, group: FsGroup, own_op: bool, filling: bool) {
        self.fs_open.push(FsOpen {
            group,
            depth: self.tilings_depth(),
            own_op,
            late: false,
            filling,
            stroking: false,
            cells: 0,
            tiles: false,
            overlap: None,
            fill: None,
            knockout: false,
        });
    }

    /// The fill's area of the open group whose late stroke paints.
    pub(crate) fn fs_stroking_fill(&mut self) -> Option<Runs> {
        self.fs_here()
            .filter(|o| o.stroking)
            .and_then(|o| o.fill.clone())
    }

    /// The group whose late stroke paints lies in a knockout group.
    pub(crate) fn fs_stroking_knockout(&mut self) -> bool {
        self.fs_here()
            .filter(|o| o.stroking)
            .is_some_and(|o| o.knockout)
    }

    /// The stroke part `runs` of the open group's late stroke: checked with the fill's area
    /// against the glyphs of the show under a mask.
    pub(crate) fn fs_stroke_part(&mut self, runs: &Runs) -> Result<(), Error> {
        let Some(fill) = self
            .fs_here()
            .filter(|o| o.stroking)
            .and_then(|o| o.overlap.take())
        else {
            return Ok(());
        };
        self.fill_stroke_overlap(&[&fill, runs])
    }

    /// Close the group on top. After an error the run stops: nothing more is composed.
    pub(crate) fn fs_close(&mut self) {
        let Some(open) = self.fs_open.pop() else {
            return;
        };
        if self.error.is_some() {
            return;
        }
        let result = match &open.overlap {
            Some(fill) => self.fill_stroke_overlap(&[fill]),
            None => Ok(()),
        };
        if let Err(error) = result.and_then(|()| self.fill_stroke_close(open.group)) {
            self.error = Some(error);
        }
    }

    /// Close every open group (the end of the page).
    pub(crate) fn fs_close_all(&mut self) {
        while !self.fs_open.is_empty() {
            self.fs_close();
        }
    }

    /// An event at the group's depth that is none of its parts (`enter`, `leave`): an empty
    /// region or a cell the interpreter did not send — the group closes.
    pub(crate) fn fs_event(&mut self) {
        if self.fs_here().is_some() {
            self.fs_close();
        }
    }

    /// The `operator` event: a path's own one belongs to its group.
    pub(crate) fn fs_operator(&mut self) {
        match self.fs_here() {
            Some(open) if open.own_op => open.own_op = false,
            Some(_) => self.fs_close(),
            None => {}
        }
    }

    /// The `paint` event: `true` — the late stroke of the open group, painted inside it
    /// (ended by [`Device::fs_paint_done`]).
    pub(crate) fn fs_paint(&mut self) -> bool {
        match self.fs_here() {
            Some(open) if open.late => {
                open.late = false;
                open.stroking = true;
                true
            }
            Some(_) => {
                self.fs_close();
                false
            }
            None => false,
        }
    }

    /// The end of a paint: the group closes when no part of it is to come.
    pub(crate) fn fs_paint_done(&mut self) {
        let Some(open) = self.fs_here() else {
            return;
        };
        open.filling = false;
        open.stroking = false;
        if !open.late && open.cells == 0 && !open.tiles {
            self.fs_close();
        }
    }

    /// The `tiles` event: `true` — a cell of the open group; any other closes it.
    pub(crate) fn fs_tiles(&mut self) -> bool {
        match self.fs_here() {
            Some(open) if open.cells > 0 => {
                open.cells -= 1;
                true
            }
            Some(_) => {
                self.fs_close();
                false
            }
            None => false,
        }
    }

    /// The group's cell began at depth `depth`: its tiles run (the group closes at their
    /// end, [`Device::tile_done`]), or there are none.
    pub(crate) fn fs_tiles_begun(&mut self, depth: usize) {
        if self.tilings_depth() > depth {
            if let Some(open) = self.fs_open.last_mut().filter(|o| o.depth == depth) {
                open.tiles = true;
            }
            return;
        }
        if let Some(open) = self.fs_here()
            && !open.late
            && open.cells == 0
            && !open.tiles
        {
            self.fs_close();
        }
    }

    /// The last region of the queue is a stencil (`ImageMask`, painted with a tiling pattern).
    pub(crate) fn tiling_region_stencil(&mut self) {
        self.tiling_queue.stencil();
    }

    /// The start of collecting the region of text or a stencil by a tiling pattern (rule 1: the
    /// region is what an ordinary fill would paint): the painting of parts
    /// ([`Device::tiling_part`]) goes into the collection, the end —
    /// [`Device::tiling_collect_end`].
    pub(crate) fn tiling_collect_begin(&mut self) {
        self.tiling_parts = Some(Vec::new());
    }

    /// The collection of a tiling pattern region is in progress.
    pub(crate) fn tiling_collecting(&self) -> bool {
        self.tiling_parts.is_some()
    }

    /// A region part into the collection; after [`MERGE`] parts — a merge with a count.
    pub(crate) fn tiling_part(&mut self, runs: Runs) -> Result<(), Error> {
        let Some(parts) = self.tiling_parts.as_mut() else {
            return Ok(());
        };
        if runs.is_empty() {
            return Ok(());
        }
        parts.push(runs);
        if parts.len() < MERGE {
            return Ok(());
        }
        let held = self.gathered_parts();
        let full = (self.tiling_parts.as_mut()).map_or(Vec::new(), std::mem::take);
        let merged = self.beside(held, |dev| dev.union_counted(&full))?;
        if let Some(parts) = self.tiling_parts.as_mut() {
            parts.push(merged);
        }
        Ok(())
    }

    /// A segment of a stencil before its clip, for one known in H's rows ([`Gather::under`]).
    pub(crate) fn tiling_uncut(&mut self, y: i32, x0: i32, x1: i32) -> Result<(), Error> {
        let bands = self.gather.as_ref().filter(|g| g.clip.is_some());
        let growth = bands.and_then(|g| g.bands.as_ref()).map(Bands::growth);
        let Some(growth) = growth.filter(|_| x0 < x1) else {
            return Ok(());
        };
        if growth > 0 {
            self.room(growth)?;
        }
        let Some(gather) = self.gather.as_mut() else {
            return Ok(());
        };
        if let Some(bands) = &mut gather.bands {
            bands.add(y, x0, x1);
        }
        gather.passed += 1;
        match gather.passed >= SPANS as u64 {
            true => self.charge_passed(),
            false => Ok(()),
        }
    }

    /// The box of a stencil gathered before its clip ([`Gather::under`]): that of its bands under the
    /// blocks of the clip.
    fn gathered_box(&mut self, gather: &mut Gather) -> Result<(), Error> {
        let Some(clip) = gather.clip.clone() else {
            return Ok(());
        };
        let Some(mut bands) = gather.bands.take() else {
            return Ok(());
        };
        self.room(bands.memory().saturating_add(bands.growth()))?;
        bands.row_done();
        let source = Source::stencil(bands, Some(clip));
        gather.outer = self.beside(source.memory(), |dev| {
            dev.source_walk(&source, &mut box_seen)
        })?;
        if let By::Stencil(bands) = source.by {
            gather.bands = Some(bands);
        }
        Ok(())
    }

    /// A segment [x0, x1) of row `y` into the collection (a stencil): they are accumulated by
    /// [`SPANS`], then — a region part through the bitmap of their frame.
    pub(crate) fn tiling_span(&mut self, y: i32, x0: i32, x1: i32) -> Result<(), Error> {
        if x0 >= x1 || self.tiling_parts.is_none() {
            return Ok(());
        }
        let (mut x0, mut x1) = (x0, x1);
        let bands = self.gather.as_ref().and_then(|g| g.bands.as_ref());
        let growth = bands.map_or(0, Bands::growth);
        if growth > 0 {
            self.room(growth)?;
        }
        if let Some(gather) = self.gather.as_mut() {
            let own = PixelRect {
                x0,
                y0: y,
                x1,
                y1: y.saturating_add(1),
            };
            if gather.clip.is_none() {
                gather.outer = super::joined(gather.outer, Some(own));
                gather.pixels = gather.pixels.saturating_add(pixels(&own));
                if let Some(bands) = &mut gather.bands {
                    bands.add(y, x0, x1);
                }
            }
            (x0, x1) = (x0.max(gather.cols.0), x1.min(gather.cols.1));
            let past = !(gather.rows.0..gather.rows.1).contains(&y) || x0 >= x1;
            gather.passed += u64::from(past);
            let full = gather.passed >= SPANS as u64;
            if past {
                return match full {
                    true => self.charge_passed(),
                    false => Ok(()),
                };
            }
        }
        self.tiling_spans.push([y, x0, x1]);
        if self.tiling_spans.len() < SPANS {
            return Ok(());
        }
        self.tiling_spans_flush()
    }

    /// The segments met past the rows gathered: work of the page.
    fn charge_passed(&mut self) -> Result<(), Error> {
        let passed = (self.gather.as_mut()).map_or(0, |gather| std::mem::take(&mut gather.passed));
        crate::image::charge(self, passed)
    }

    /// The accumulated segments — as a region part.
    fn tiling_spans_flush(&mut self) -> Result<(), Error> {
        let spans = std::mem::take(&mut self.tiling_spans);
        let Some(bounds) = spans_bounds(&spans) else {
            return Ok(());
        };
        let width = (i64::from(bounds.x1) - i64::from(bounds.x0)) as u64;
        let rows = (i64::from(bounds.y1) - i64::from(bounds.y0)) as u64;
        let pitch = width.div_ceil(8);
        let bytes = pitch.saturating_mul(rows);
        let memory = self.memory_now().saturating_add(bytes);
        if memory > self.limits.memory {
            return Err(Error::Limit {
                what: "memory",
                need: memory,
                limit: self.limits.memory,
            });
        }
        self.spent.memory = self.spent.memory.max(memory);
        let covered: u64 = spans
            .iter()
            .map(|[_, a, b]| (i64::from(*b) - i64::from(*a)) as u64)
            .sum();
        self.spent.work = self
            .spent
            .work
            .saturating_add(width.saturating_mul(rows))
            .saturating_add(covered);
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        let Ok(len) = usize::try_from(bytes) else {
            return Err(Error::Limit {
                what: "memory",
                need: bytes,
                limit: self.limits.memory,
            });
        };
        let mut bits = vec![0u8; len];
        for [y, a, b] in spans {
            let r = (i64::from(y) - i64::from(bounds.y0)) as u64;
            for c in (i64::from(a) - i64::from(bounds.x0))..(i64::from(b) - i64::from(bounds.x0)) {
                let c = c as u64;
                if let Some(byte) = bits.get_mut((r * pitch + c / 8) as usize) {
                    *byte |= 0x80 >> (c % 8);
                }
            }
        }
        let runs = Runs::from_bitmap(
            bounds.x0,
            bounds.y0,
            width as u32,
            rows as u32,
            pitch as u32,
            &bits,
        );
        self.tiling_part(runs)
    }

    /// The end of the collection: the region — into the queue before the tiles (an empty one too:
    /// the interpreter will ask for tiles and get 0).
    pub(crate) fn tiling_collect_end(
        &mut self,
        pattern: Option<ObjId>,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let region = self.tiling_collect_take()?;
        self.tiling_region(false, pattern, region, state);
        Ok(())
    }

    /// The box that `seen` gives of the blocks of the pixels of a glyph under the clip `clip`.
    ///
    fn piece_walk(
        &mut self,
        piece: &Piece,
        clip: &Arc<Clip>,
        seen: &mut Seen<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        let found = match piece {
            Piece::Stroke(source) => return self.source_walk(source, seen),
            Piece::Outline(path, variant, flatness) => {
                let (rule, centre) = (ifpdf_raster::Rule::NonZero, ifpdf_raster::Coverage::Center);
                let how = (rule, centre, *variant, *flatness);
                self.fill_walk_uncut(path, clip, how, seen)
            }
            Piece::Bitmap(runs) => {
                let bounds = runs.bounds().unwrap_or(NOTHING);
                self.region_box(clip, &mut |dev, area, (within, held)| {
                    let (y0, y1) = within.unwrap_or((bounds.y0, bounds.y1));
                    let block = PixelRect { y0, y1, ..bounds }.intersect(&bounds);
                    if block.is_empty() {
                        let work = ifpdf_raster::Work {
                            records: 1,
                            ..ifpdf_raster::Work::default()
                        };
                        return Ok((None, work));
                    }
                    let part = runs.clip_rect(&block);
                    let cut = pass_work(runs).saturating_add(cut_work(area, &part));
                    let limits = dev.limits_beside(held);
                    let mut taken = Taken::new(seen, &limits);
                    let own = taken.block(&area.cut(&part));
                    let work = ifpdf_raster::Work {
                        records: cut.saturating_add(own),
                        ..ifpdf_raster::Work::default()
                    };
                    taken.done(Ok(work)).map_err(|e| dev.raster_error(e))
                })
            }
        };
        found.map(|(outer, _)| outer)
    }

    /// The union of the pixels that `make` gives of each of `items`, joined [`MERGE`] at a time.
    /// The parts not joined yet and the bytes that `make` keeps beside them ask for room and stay
    /// in [`Device::aside`], which [`Device::beside`] takes back.
    pub(super) fn joined_runs<T>(
        &mut self,
        items: impl IntoIterator<Item = T>,
        make: &mut dyn FnMut(&mut Self, T) -> Made,
    ) -> Result<Runs, Error> {
        let mut kept = self.aside;
        let mut parts = Vec::new();
        for item in items {
            let Some((runs, bytes)) = make(self, item)? else {
                continue;
            };
            let more = bytes.saturating_add(runs.memory());
            self.room(more)?;
            self.aside = self.aside.saturating_add(more);
            kept = kept.saturating_add(bytes);
            parts.push(runs);
            if parts.len() >= MERGE {
                let merged = self.union_counted(&parts)?;
                self.aside = kept.saturating_add(merged.memory());
                parts = vec![merged];
            }
        }
        self.union_counted(&parts)
    }

    /// The pixels of the glyphs `pieces` in the rows `rows` under the clip `area`, which holds
    /// them (`None`: all, under a whole clip), by [`Device::joined_runs`].
    fn pieces_area(
        &mut self,
        pieces: &[Piece],
        area: &Area,
        rows: ifpdf_raster::Rows,
    ) -> Result<Runs, Error> {
        self.joined_runs(pieces, &mut |dev, piece| {
            let runs = match piece {
                Piece::Outline(path, variant, flatness) => {
                    let limits = dev.raster_limits();
                    let fill = ifpdf_raster::Fill {
                        rule: ifpdf_raster::Rule::NonZero,
                        coverage: ifpdf_raster::Coverage::Center,
                        variant: *variant,
                        flatness: *flatness,
                        clip: area,
                        frame: &dev.frame,
                        limits: &limits,
                    };
                    let (runs, work, _) = ifpdf_raster::fill_rows(path, &fill, rows)
                        .map_err(|e| dev.raster_error(e))?;
                    dev.account(&work)?;
                    runs
                }
                Piece::Bitmap(runs) => {
                    let part = rows.map(|(y0, y1)| {
                        let bounds = runs.bounds().unwrap_or(NOTHING);
                        runs.clip_rect(&PixelRect { y0, y1, ..bounds })
                    });
                    let runs = part.as_ref().unwrap_or(runs);
                    crate::image::charge(dev, cut_work(area, runs))?;
                    area.cut(runs)
                }
                Piece::Stroke(source) => dev.source_runs((&source.path, &source.by), area, rows)?,
            };
            Ok(Some((runs, 0)))
        })
    }

    /// The pixels of a stencil in the rows `rows`, `None`: in all.
    fn bands_area(&mut self, bands: &Bands, rows: ifpdf_raster::Rows) -> Result<Runs, Error> {
        let (from, to) = rows.unwrap_or((i32::MIN, i32::MAX));
        let mut all: Vec<_> = (bands.each())
            .map(|((y0, y1), spans)| ((y0.max(from), y1.min(to)), spans))
            .filter(|((y0, y1), _)| y0 < y1)
            .collect();
        let mut work = 0u64;
        for ((y0, y1), spans) in &all {
            let rows = (i64::from(*y1) - i64::from(*y0)) as u64;
            work = work.saturating_add(rows.saturating_mul(spans.len() as u64 + 1));
        }
        let own = size_of_val(all.as_slice()) as u64;
        self.room(own.saturating_add(Runs::bands_memory(&all)))?;
        crate::image::charge(self, work)?;
        Ok(Runs::from_bands(&mut all))
    }

    /// The bitmap glyph `runs` of the region being gathered.
    pub(super) fn gather_bitmap(&mut self, runs: Runs, state: &GState<'_>) -> Result<(), Error> {
        let Some(rows) = self.gather.as_ref().map(|gather| gather.rows) else {
            return Ok(());
        };
        let area = self.wide_clip(&state.clip, rows)?;
        let part = PixelRect {
            y0: rows.0,
            y1: rows.1,
            ..runs.bounds().unwrap_or(NOTHING)
        };
        let part = runs.clip_rect(&part);
        let work = pass_work(&runs).saturating_add(cut_work(&area, &part));
        crate::image::charge(self, work)?;
        let part = area.cut(&part);
        self.gather_piece(Piece::Bitmap(runs), part, state)
    }

    /// The glyph of the device path `path` of the region being gathered, whose pixels in its
    /// rows are `runs`, or all of them for `whole`.
    pub(super) fn gather_outline(
        &mut self,
        path: &ifpdf_raster::Path,
        (variant, flatness): (ifpdf_raster::Variant, f64),
        (runs, whole): (&Runs, bool),
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let runs = match (whole, &self.gather) {
            (true, Some(gather)) => runs.clip_rect(&PixelRect {
                y0: gather.rows.0,
                y1: gather.rows.1,
                ..runs.bounds().unwrap_or(NOTHING)
            }),
            _ => runs.clone(),
        };
        self.room((ifpdf_raster::path_memory(path)).saturating_add(runs.memory()))?;
        self.gather_piece(Piece::Outline(path.clone(), variant, flatness), runs, state)
    }

    /// The glyph `piece` with the pixels `runs` in the rows gathered: they join the region, and its
    /// box joins the region's.
    fn gather_piece(&mut self, piece: Piece, runs: Runs, state: &GState<'_>) -> Result<(), Error> {
        let reach = match &piece {
            Piece::Outline(path, ..) => ifpdf_raster::reach_rows(path, 0.0),
            Piece::Bitmap(runs) => runs.bounds().map(|bounds| (bounds.y0, bounds.y1)),
            // Its walk tells its box.
            Piece::Stroke(_) => None,
        };
        let bytes = piece.memory();
        let held = bytes.saturating_add(runs.memory());
        self.room(held)?;
        let within = |rows: (i32, i32)| reach.is_some_and(|(a, z)| rows.0 <= a && z <= rows.1);
        let outer = match self.gather.as_ref().is_some_and(|g| within(g.rows)) {
            true => runs.bounds(),
            false => self.beside(held, |dev| {
                dev.piece_walk(&piece, &state.clip, &mut box_seen)
            })?,
        };
        let Some(gather) = self.gather.as_mut() else {
            return Ok(());
        };
        gather.outer = super::joined(gather.outer, outer);
        let window = gather.window();
        if outer.is_some()
            && let Some((pieces, sum)) = &mut gather.pieces
        {
            pieces.push(piece);
            *sum = sum.saturating_add(bytes);
        }
        self.tiling_part(runs.clip_rect(&window))
    }

    /// What the region gathered by `gather` under the clip of `state` is built from.
    fn gathered_source(
        &mut self,
        gather: Gather,
        state: &GState<'_>,
    ) -> Result<Option<Box<Source>>, Error> {
        let some = gather.pixels > 0 || gather.clip.is_some() && gather.outer.is_some();
        if let Some(mut bands) = gather.bands.filter(|_| some) {
            self.room(bands.memory().saturating_add(bands.growth()))?;
            bands.row_done();
            return Ok(Some(Box::new(Source::stencil(bands, gather.clip))));
        }
        let pieces = gather.pieces.filter(|(pieces, _)| !pieces.is_empty());
        Ok(pieces.map(|pieces| Box::new(Source::show(pieces, Arc::clone(&state.clip)))))
    }

    /// The box of the region gathered for a shading pattern and what it is built from go to
    /// [`Device::region`] and [`Device::source`].
    pub(crate) fn gathered_shaded(&mut self, state: &GState<'_>) -> Result<(), Error> {
        (self.region, self.source) = (None, None);
        if let Some(mut gather) = self.gather.take() {
            let boxed = gather.clip.is_none() || gather.pieces.is_some();
            self.gathered_box(&mut gather)?;
            self.region = gather.outer.map(|outer| (outer, gather.rows));
            self.source = match boxed {
                true => self.gathered_source(gather, state)?,
                false => None,
            };
        }
        Ok(())
    }

    /// The region gathered by `gather` for a tiling pattern under the clip of `state`, whose pixels
    /// in its rows are `runs`.
    pub(crate) fn gathered_area(
        &mut self,
        (mut gather, wide): (Gather, Wide),
        runs: Runs,
        state: &GState<'_>,
    ) -> Result<Built, Error> {
        self.beside(runs.memory(), |dev| dev.gathered_box(&mut gather))?;
        let Some(outer) = gather.outer else {
            return Ok((Area::Runs(Runs::default()), None));
        };
        let own = gather.pixels;
        let source = self.gathered_source(gather, state)?;
        // The count of a stencil's pixels tells whether they fill their box.
        let told = source.as_deref().filter(|_| own == 0);
        let area = match (tiling_whole(&runs, &outer), told) {
            // The rows of a rectangle, of a region that may be one.
            (true, Some(built)) => match self.source_rect(built, &outer)? {
                Some(true) => Area::Rect(outer),
                Some(false) => self.region_area(runs, outer, wide.rows),
                None => {
                    drop(runs);
                    let area = source.map_or(Ok(Area::Rect(outer)), |s| self.source_area(*s))?;
                    return Ok((area, None));
                }
            },
            (true, None) if own == pixels(&outer) => Area::Rect(outer),
            _ => self.region_area(runs, outer, wide.rows),
        };
        let source = source.filter(|_| wide.tall && matches!(area, Area::Cut { .. }));
        Ok((area, source))
    }

    /// The area under a tiling pattern of the strokes that `stroke` makes of the outlines `glyphs`,
    /// each with its box in [`Device::region`] and its source in [`Device::source`], in the rows of
    /// `wide`.
    pub(super) fn strokes_gathered<G>(
        &mut self,
        wide: Wide,
        glyphs: &[G],
        state: &GState<'_>,
        stroke: &mut dyn FnMut(&mut Self, &G) -> Result<Runs, Error>,
    ) -> Result<Built, Error> {
        let mut gather = Gather::tiled(wide);
        let mut pieces = Vec::new();
        let mut bytes = 0u64;
        let mut part = |dev: &mut Self, glyph: &G| {
            let Some(own) = dev.stroke_own(wide, glyph, stroke)? else {
                return Ok(None);
            };
            gather.outer = super::joined(gather.outer, Some(own.outer));
            bytes = bytes.saturating_add(own.pieces.1);
            pieces.extend(own.pieces.0);
            Ok(Some((own.runs, own.pieces.1)))
        };
        let made = self.beside(0, |dev| dev.joined_runs(glyphs, &mut part))?;
        gather.pieces = Some((pieces, bytes));
        self.gathered_area((gather, wide), made, state)
    }

    /// The stroke that `stroke` makes of the outline `glyph` in the rows of `wide`; `None`: it has no
    /// pixel.
    pub(super) fn stroke_own<G>(
        &mut self,
        wide: Wide,
        glyph: &G,
        stroke: &mut dyn FnMut(&mut Self, &G) -> Result<Runs, Error>,
    ) -> Result<Option<Own>, Error> {
        (self.region, self.source) = (None, None);
        // Its source is kept for any tile: the region may be a rectangle.
        self.wide = Some(Wide { tall: true, ..wide });
        let runs = stroke(self, glyph)?;
        self.wide = None;
        let (outer, source) = (self.region.take(), self.source.take());
        let (Some((outer, _)), Some(source)) = (outer, source) else {
            return Ok(None);
        };
        let piece = Piece::Stroke(source);
        let bytes = piece.memory();
        Ok(Some(Own {
            runs,
            outer,
            pieces: (vec![piece], bytes),
        }))
    }

    /// The end of the collection without the tile queue: the union of the parts — the region of a
    /// text fill by a shading pattern.
    pub(crate) fn tiling_collect_take(&mut self) -> Result<Runs, Error> {
        let flushed = self
            .charge_passed()
            .and_then(|()| self.tiling_spans_flush());
        let held = self.gathered_parts();
        let parts = self.tiling_parts.take().unwrap_or_default();
        flushed?;
        match parts.as_slice() {
            [] => Ok(Runs::default()),
            _ => self.beside(held, |dev| dev.union_counted(&parts)),
        }
    }

    /// The number of tiles of drawing with the pattern `tiling` in the order of rule 4 (also in a
    /// 'draft': it draws the ready tiles). Beyond the remainder of `Limits::tiles` — the refusal
    /// `render.limit` (`tiles`) before the execution of tiles and without building the lattice: a
    /// device error, 0 tiles, the run stops at the next event.
    ///
    pub(super) fn tiles_begin(&mut self, tiling: &Tiling<'_>) -> Option<usize> {
        let id = tiling.pattern.id();
        // What an earlier show left at this depth of cells is not of this one.
        let depth = self.tilings_depth();
        self.tiling_queue.end_shows(depth);
        let Some(mut pending) = self.tiling_queue.take(tiling.stroke, id) else {
            return Some(0);
        };
        // `B`, `b`, `Tr` 2, 6 under transparency with a tiling-pattern fill: the fill and the
        // stroke are one implicit group (ISO 32000-2 §11.7.4.4). It opens before the fill's
        // tiles (also for an empty region or no tiles: the stroke is to come) and stays open
        // until the late stroke and its cell.
        if tiling.then_stroke
            && !tiling.stroke
            && pending.paint.as_ref().is_some_and(|p| p.grouped)
            && let Some(fs) = pending.fs.take()
        {
            let (spec, fill) = *fs;
            if let Err(error) = self.compose_text_late(&spec) {
                self.error.get_or_insert(error);
                return Some(0);
            }
            let knockout = self
                .compose
                .as_ref()
                .is_some_and(compose::Compose::top_knockout);
            match self.fill_stroke_open(&spec, None) {
                Ok(Some(group)) => {
                    pending.paint = pending.paint.map(|p| p.inner(&group.fill, false));
                    self.fs_push(group, false, false);
                    if let Some(open) = self.fs_open.last_mut() {
                        open.late = true;
                        open.knockout = knockout;
                        if open.group.masked() {
                            open.overlap = fill.clone();
                        }
                        open.fill = fill;
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    self.error.get_or_insert(error);
                    return Some(0);
                }
            }
        }
        if pending.meets && !self.gs_mode() {
            let changes = pending.repeats || tiling.transparency != CellTransparency::None;
            self.text_builds_up(pending.masked, tiling.stroke && changes);
        }
        let more = std::mem::take(&mut pending.more);
        if !more.is_empty() {
            let next = |(area, source): Built| Pending {
                stroke: pending.stroke,
                pattern: pending.pattern,
                region: Arc::new(settled(area)),
                paint: pending.paint.clone(),
                stencil: false,
                source,
                masked: pending.masked,
                fs: None,
                more: Vec::new(),
                meets: false,
                repeats: false,
            };
            let waits = Waits {
                tiling: Arc::new(tiling.owned()),
                areas: more.into_iter().map(next).collect(),
            };
            self.tiling_queue.show(depth, waits);
        }
        self.area_begin(tiling, pending)
    }

    /// The tiles of the area `pending` ([`Device::tiles_begin`]).
    fn area_begin(&mut self, tiling: &Tiling<'_>, pending: Pending) -> Option<usize> {
        let region = pending.region;
        if region.is_empty() {
            return Some(0);
        }
        let outer = self.tile_masks().is_some_and(|masks| masks.any);
        let masks = Masks {
            state: pending.masked,
            any: pending.masked || outer || self.compose_fits_images(true),
        };
        let frame = self
            .tilings
            .last()
            .and_then(|a| a.current.as_ref())
            .map_or((0, 0), |(_, o)| (i64::from(o.0), i64::from(o.1)));
        let outer = region.outer();
        let bounds = PixelRect {
            x0: outer.x0.saturating_sub(frame.0 as i32),
            y0: outer.y0.saturating_sub(frame.1 as i32),
            x1: outer.x1.saturating_sub(frame.0 as i32),
            y1: outer.y1.saturating_sub(frame.1 as i32),
        };
        let remaining = self.limits.tiles.saturating_sub(self.spent.tiles);
        // The gs mode and the rollback `tiling_tt1_spacing` — ⌊k·s⌋ of gs for TT 1/3 outside the
        // constant spacing mode.
        let floor = self.rollback.tiling_tt1_spacing || self.gs_mode();
        let nested = !self.tilings.is_empty();
        // First the acceleration flag (rule 8, Zh1): the number of tiles of an axis-aligned lattice
        // — without a limit, the sample is counted as one execution; the limit — only for tiles one
        // by one. A turned lattice is counted up to the remainder, or up to the work of a sample
        // where that is more ([`free`]).
        // Under the compositor the cell's marks are repeated.
        let composed = pending.paint.is_some();
        let sampled = match composed {
            false => self.may_sample(tiling, nested),
            // The region of a tall tile may be cut to H's rows here: the answer does not ask, as a
            // prepared page replays it in windows of other rows.
            true => self.may_repeat(tiling, nested),
        };
        let stop = Stop {
            tiles: remaining,
            sample: sampled.then(|| Room {
                raster: self.limits.tile_raster / self.sample_pixel(),
                work: self.limits.work.saturating_sub(self.spent.work),
            }),
        };
        let (grid, count) = match grid(tiling, &bounds, &stop, floor, nested) {
            Count::Tiles(grid, count) => (*grid, count),
            // Beyond the limit without a full count: at least the remainder + 1 is needed.
            Count::Over => {
                self.tiles_over(remaining.saturating_add(1));
                return Some(0);
            }
        };
        let over = count as u64 > remaining;
        let probe = count > usize::from(composed) && sampled && self.sample_fits(&grid, composed);
        if over && !probe {
            self.tiles_over(count as u64);
            return Some(0);
        }
        // The record `tiling_tt1_spacing`: TT 1/3 outside the constant spacing mode with a
        // fractional step on the device — the constant step by the standard where gs places ⌊k·s⌋;
        // on a turned lattice too, but for vectors too short to be whole.
        let adjusted = match &grid {
            Grid::Axial { x, y, .. } => {
                [x, y]
                    .iter()
                    .any(|a| matches!(a.step, tiling::Step::Period(_)) && a.fractional)
                    && tiling.tiling_type != 2
                    && !floor
                    && !x.constant
            }
            Grid::Free { slant, .. } => slant.adjusted(),
            Grid::Empty => false,
        };
        if count > 0 && adjusted {
            self.tiling_note(TILING_TT1_SPACING);
        }
        if probe && !composed {
            self.spent.tiles = self.spent.tiles.saturating_add(1);
            self.tilings.push(Active {
                pattern: tiling.pattern.clone(),
                around: self.compose_open(),
                masks,
                region,
                source: pending.source,
                frames: None,
                grid,
                count: 1,
                frame,
                queue: self.tiling_queue.len(),
                base: Arc::clone(&self.base),
                offset: self.offset,
                current: None,
                cell: None,
                bound: None,
                joints: [None; 2],
                group: None,
                per_tile: None,
                tile_group: None,
                cell_alpha: None,
                probe: Some(Probe {
                    count,
                    over,
                    before: None,
                    saved: None,
                }),
                again: None,
            });
            return Some(1);
        }
        if count == 0 {
            return Some(0);
        }
        // The cell runs once: the tiles one by one are charged where it does not fit.
        let runs = if probe { 1 } else { count };
        self.spent.tiles = self.spent.tiles.saturating_add(runs as u64);
        // The pixels of tiles one by one — into the page work before execution: an overlap (`BBox`
        // larger than the step) multiplies the writing; beyond `Limits::work` — `render.limit`
        // (`work`).
        let work = match probe {
            true => 0,
            false => tiles_work(count, &grid, &region),
        };
        self.spent.work = self.spent.work.saturating_add(work);
        if self.spent.work > self.limits.work {
            self.error.get_or_insert(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
            return Some(0);
        }
        if tiling.uncolored && tiling.transparency == CellTransparency::Alpha {
            self.tiling_note(TILING_UNCOLORED_ALPHA);
        }
        if pending.stencil
            && self.bits == Bits::Sixteen
            && tiling.transparency == CellTransparency::Alpha
        {
            self.tiling_note(TILING_STENCIL16_ALPHA);
        }
        // Under the compositor (rule 2): one implicit group per region; the gs mode rules and
        // rollbacks — the records `tiling_overlap_alpha`, `tiling_inherit_alpha`.
        let (mut group, mut per_tile, mut cell_alpha) = (None, None, None);
        if let Some(paint) = pending.paint {
            let gs = self.gs_tiles(tiling, &grid, &paint);
            // The kind of the record; a cell of class C inherits under a state mask only, and the
            // text of `tiling_overlap_alpha` names its resources.
            let kind = match gs {
                GsTiles::Same => None,
                GsTiles::Inherit(_) | GsTiles::InheritNormal(_)
                    if tiling.transparency == CellTransparency::Alpha =>
                {
                    Some((TILING_INHERIT_ALPHA, self.rollback.tiling_inherit_alpha))
                }
                _ => Some((TILING_OVERLAP_ALPHA, self.rollback.tiling_overlap_alpha)),
            };
            let gs_rule = self.gs_mode() || kind.is_some_and(|(_, rolled_back)| rolled_back);
            let rule = if gs_rule { gs } else { GsTiles::Same };
            if let Some((text, _)) = kind
                && !gs_rule
            {
                self.tiling_note(text);
            }
            match rule {
                _ if self.rollback.tiling_group_per_tile => per_tile = Some(paint),
                GsTiles::PerTile => per_tile = Some(paint),
                GsTiles::Baked(first) => cell_alpha = Some(first),
                GsTiles::Same | GsTiles::Inherit(_) | GsTiles::InheritNormal(_) => {
                    if let GsTiles::Inherit(first) | GsTiles::InheritNormal(first) = rule {
                        cell_alpha = Some(first);
                    }
                    let paint = match rule {
                        GsTiles::InheritNormal(_) => paint.normal_mode(),
                        _ => paint,
                    };
                    match self.tiles_group_open(&region.outer(), &paint) {
                        Ok(open) => group = open,
                        Err(error) => {
                            self.error = Some(error);
                            return Some(0);
                        }
                    }
                }
            }
        }
        let probe = probe.then_some(Probe {
            count,
            over,
            before: None,
            saved: None,
        });
        self.tilings.push(Active {
            pattern: tiling.pattern.clone(),
            around: self.compose_open(),
            masks,
            region,
            source: pending.source,
            frames: None,
            grid,
            count: runs,
            frame,
            queue: self.tiling_queue.len(),
            base: Arc::clone(&self.base),
            offset: self.offset,
            current: None,
            cell: None,
            bound: None,
            joints: [None; 2],
            group,
            per_tile,
            tile_group: None,
            cell_alpha,
            probe,
            again: None,
        });
        Some(runs)
    }

    /// The cell may be drawn once and repeated (rule 7): the top pattern without a compositor, the
    /// cell resources without transparency, so that the tiles are the same raster with a shift; not
    /// the rollback `tiling_raster_off` and not the gs mode. The raster is for
    /// [`Device::sample_fits`]; whether the cell record fits — after the sample
    /// ([`Device::tile_leave`]).
    fn may_sample(&self, tiling: &Tiling<'_>, nested: bool) -> bool {
        !(nested
            || self.rollback.tiling_raster_off
            || self.gs_mode()
            || self.composing()
            || tiling.transparency != CellTransparency::None
            || matches!(self.target, Target::Record(_)))
    }

    /// The marks of the cell may be recorded once and repeated under the compositor: one rule for
    /// all tiles, and resources that name nothing but plain painting. What they do not show, an
    /// inline image or a group of text, the record itself does.
    fn may_repeat(&mut self, tiling: &Tiling<'_>, nested: bool) -> bool {
        if nested
            || self.rollback.tiling_raster_off
            || self.rollback.tiling_group_per_tile
            || self.rollback.tiling_overlap_alpha
            || self.rollback.tiling_inherit_alpha
            || self.gs_mode()
            || tiling.transparency == CellTransparency::Blend
            || matches!(self.target, Target::Record(_))
        {
            return false;
        }
        let holder = Holder::of(tiling.pattern);
        if let Some(plain) = holder.and_then(|h| self.cell_signs.repeats.get(&h)) {
            return *plain;
        }
        let most = self.limits.work.saturating_sub(self.spent.work) / WALK_WORK;
        let (plain, read) = repeats(self.doc, tiling.pattern, most);
        self.spent.work = (self.spent.work).saturating_add(read.saturating_mul(WALK_WORK));
        if let Some(holder) = holder {
            self.cell_signs.repeats.insert(holder, plain);
        }
        plain
    }

    /// The bytes of a pixel of the cell as a raster: the value (2 bytes) and 'written' per plane,
    /// the coverage.
    fn sample_pixel(&self) -> u64 {
        (self.target.planes() as u64).saturating_mul(3) + 1
    }

    /// The lattice has a raster of the cell, within the limit; one cut by the lattice cell is not
    /// the same in every tile, which the marks (`composed`) allow.
    fn sample_fits(&self, grid: &Grid, composed: bool) -> bool {
        if let Grid::Axial { x, y, .. } = grid
            && ((x.cell || y.cell) && !composed || x.clip <= 0 || y.clip <= 0)
        {
            return false;
        }
        grid.tile_pixels() > 0
            && grid.tile_pixels().saturating_mul(self.sample_pixel()) <= self.limits.tile_raster
    }

    /// A refusal of the page tile limit: `more` more tiles are needed beyond those spent.
    fn tiles_over(&mut self, more: u64) {
        self.error.get_or_insert(Error::Limit {
            what: "tiles",
            need: self.spent.tiles.saturating_add(more),
            limit: self.limits.tiles,
        });
    }

    /// More cell tiles after a sample that did not fit; then those of the next area of the show that
    /// has any.
    pub(super) fn tiles_again_answer(&mut self) -> Option<usize> {
        self.tiling_next = false;
        if let Some(own) = self.tilings.last_mut().and_then(|a| a.again.take()) {
            return Some(own);
        }
        let depth = self.tilings_depth();
        while let Some((tiling, pending)) = self.tiling_queue.next(depth) {
            let count = self.area_begin(&tiling.tiling(), pending);
            if self.stopped() {
                return None;
            }
            if count.is_some_and(|count| count > 0) {
                self.tiling_next = true;
                return count;
            }
        }
        None
    }

    /// The last answer of [`Device::tiles_again_answer`] is of the next area.
    pub(crate) fn tiles_next(&self) -> bool {
        self.tiling_next
    }

    /// What gs would do with the tiles of this region under the compositor (step 0, item 4) — and
    /// remembering the `ca`, `CA` of the first pattern drawing by key (pattern, M on the device).
    fn gs_tiles(&mut self, tiling: &Tiling<'_>, grid: &Grid, paint: &TilesPaint) -> GsTiles {
        let key = (tiling.pattern.id(), tiling.matrix.gs.map(f32::to_bits));
        let first = *self.tiling_first.entry(key).or_insert(paint.state_alpha);
        // State mask: gs — one group (C127 in all classes), in Normal mode the cell of classes B and
        // C also starts with the `ca`, `CA` of the first drawing, so they apply twice. Another mode
        // under a mask is not measured.
        if paint.mask.is_some() {
            return if paint.normal
                && tiling.transparency != CellTransparency::None
                && first != (1.0, 1.0)
            {
                GsTiles::Inherit(first)
            } else {
                GsTiles::Same
            };
        }
        // The blend mode is not Normal (measurement of step 10: Multiply, Screen, Multiply with `ca
        // 0.5`): class A with overlap — each tile separately in the drawing mode (also at `ca` 1);
        // class B — the cell with the `ca`, `CA` of the first drawing, the tile group — in Normal
        // mode; class C — not measured (no gs rule).
        if !paint.normal {
            return match tiling.transparency {
                CellTransparency::None if overlaps(grid, tiling) => GsTiles::PerTile,
                CellTransparency::Alpha => GsTiles::InheritNormal(first),
                _ => GsTiles::Same,
            };
        }
        match tiling.transparency {
            CellTransparency::None => {
                if paint.alpha != 1.0 && overlaps(grid, tiling) {
                    GsTiles::PerTile
                } else {
                    GsTiles::Same
                }
            }
            CellTransparency::Alpha => {
                if first == (1.0, 1.0) {
                    GsTiles::Same
                } else {
                    GsTiles::Inherit(first)
                }
            }
            CellTransparency::Blend => {
                let cell = (first.0, first.1);
                // The cell with the `ca` of the first drawing without a group: = one group with the
                // `ca` of the drawing, if the tiles do not overlap, it is a fill and the `ca` is
                // the same.
                let same = first.0 == 1.0 && paint.alpha == 1.0
                    || (!tiling.stroke
                        && unit32(first.0) == paint.alpha
                        && !overlaps(grid, tiling));
                if same {
                    GsTiles::Same
                } else {
                    GsTiles::Baked(cell)
                }
            }
        }
    }

    /// The tile `index` of the top pattern: the cell CTM and the shift; the tile base — for
    /// entering.
    pub(super) fn tile_at(&mut self, index: usize) -> Option<Tile> {
        let active = self.tilings.last_mut()?;
        let tile = tile_of(active, index);
        if tile.is_some()
            && let Err(error) = self.tall_base()
        {
            self.error.get_or_insert(error);
        }
        let active = self.tilings.last_mut()?;
        if tile.is_none() && index + 1 >= active.count {
            // The last tile is not executed: there will be no exit from it.
            self.tile_done();
        }
        tile
    }

    /// The base of the tile found where its region holds H's rows alone.
    fn tall_base(&mut self) -> Result<(), Error> {
        let Some(active) = self.tilings.last() else {
            return Ok(());
        };
        if active.source.is_none() || active.probe.is_some() {
            return Ok(());
        }
        let Some(rect) = active.cell else {
            return Ok(());
        };
        let base = self.tall_part(&rect)?;
        if let Some(active) = self.tilings.last_mut()
            && let Some((slot, _)) = &mut active.current
        {
            active.bound = Some(base.outer());
            *slot = Arc::new(base);
        }
        Ok(())
    }

    /// Entry into a tile: the base 'region ∩ tile frame', the shift; the cell regions of the
    /// previous tile not taken by the interpreter are dropped from the queue.
    pub(super) fn tile_enter(&mut self) {
        let Some(active) = self.tilings.last() else {
            return;
        };
        let queue = active.queue;
        let per_tile = active.per_tile.clone();
        let current = active.current.clone();
        let bound = active.bound;
        let probing = active.probe.is_some();
        if probing && self.composing() {
            let before = self.cell_begin(self.limits.tile_raster);
            if let Some(probe) = self.tilings.last_mut().and_then(|a| a.probe.as_mut()) {
                probe.before = before;
            }
        } else if probing {
            let room = (self.memory_now(), self.limits.memory);
            let record = Record::new(self.target.planes(), self.target.bits(), room);
            let record = Target::Record(record);
            let saved = std::mem::replace(&mut self.target, record);
            if let Some(Probe { saved: slot, .. }) =
                self.tilings.last_mut().and_then(|a| a.probe.as_mut())
            {
                *slot = Some(saved);
            }
        }
        // The gs mode rule: a group per tile — in the tile frame (before its base).
        if let Some(paint) = per_tile
            && let Some(frame) = bound
        {
            match self.tiles_group_open(&frame, &paint) {
                Ok(open) => {
                    if let Some(active) = self.tilings.last_mut() {
                        active.tile_group = open;
                    }
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some((base, offset)) = current {
            self.base = base;
            self.offset = offset;
        }
        self.tiling_queue.truncate(queue);
    }

    /// Exit from the tile `index` of `count`: after the last — the base and the shift before the
    /// pattern.
    pub(super) fn tile_leave(&mut self, index: usize, count: usize) {
        if self.tilings.last().is_some_and(|a| a.probe.is_some()) {
            self.probe_leave();
            return;
        }
        let mut close = None;
        // A tile of rows that the region cut to H does not hold paints there on the page alone.
        if let Some(active) = self.tilings.last()
            && let Some(rect) = active.cell
            && !active.region.holds((rect.y0, rect.y1))
        {
            self.last_left();
        }
        if let Some(active) = self.tilings.last_mut() {
            close = active.tile_group.take();
            let queue = active.queue;
            self.tiling_queue.truncate(queue);
        }
        if let Some(group) = close
            && let Err(error) = self.tiles_group_close(group)
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        if index + 1 >= count {
            self.tile_done();
        }
    }

    /// The end of the sample: the record fits (only the sets `put`), its fill is within the
    /// remainder of `Limits::memory` and its work within that of `Limits::work` — the command
    /// 'periodic fill' instead of tiles; if not — tiles one by one with the answer
    /// [`Device::tiles_again`].
    fn probe_leave(&mut self) {
        // The refusal of the last paint may be one that the record answers.
        self.stopped();
        // What the marks came to: a glyph of the cache is marked without asking for memory.
        self.spent.memory = self.spent.memory.max(self.memory_now());
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        let Some(probe) = active.probe.take() else {
            return;
        };
        let queue = active.queue;
        self.tiling_queue.truncate(queue);
        if let Some(mut before) = probe.before {
            let cell = self.cell_end(&mut before);
            self.repeat(cell, before, (probe.count, probe.over));
            return;
        }
        let record = match probe.saved {
            Some(saved) => std::mem::replace(&mut self.target, saved),
            None => return,
        };
        let Target::Record(record) = record else {
            return;
        };
        if record.other {
            self.probe_fallback(probe.count, probe.over, record.short);
            return;
        }
        let Some(active) = self.tilings.last() else {
            return;
        };
        let (x, y, ks, ls) = match &active.grid {
            Grid::Axial { x, y, ks, ls, .. } => (x, y, ks, ls),
            Grid::Free { slant, walk } => {
                let (slant, columns) = (*slant, walk.columns());
                self.slanted(record, slant, columns, (probe.count, probe.over));
                return;
            }
            Grid::Empty => {
                self.tile_done();
                return;
            }
        };
        let (x, y, ks, ls) = (*x, *y, *ks, *ls);
        let (frame, region) = (active.frame, Arc::clone(&active.region));
        let pixels = area_pixels(&region);
        let planes = self.target.planes() as u64;
        // The work of the periodic fill — before the build and before the command: a pass over the
        // tiles along the axes for the origins, then the pixels of the region × planes × sample
        // offsets in x × in y (the search for the tile drawn last). Beyond the remainder of
        // `Limits::work` — tiles one by one, where the limit `Limits::tiles` applies.
        //
        let left = self.limits.work.saturating_sub(self.spent.work);
        let walk = u64::try_from(ks.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::try_from(ls.len()).unwrap_or(u64::MAX));
        if light(walk) > left {
            self.probe_fallback(probe.count, probe.over, None);
            return;
        }
        // Memory: the tile origins — one set per command, no more than the tiles of an axis and the
        // pixels of the region frame with the tile clip — before the build.
        let outer = region.outer();
        let most = |len: i64, extent: i32, clip: i64| {
            u64::try_from(
                len.min(
                    i64::from(extent)
                        .max(0)
                        .saturating_add(clip)
                        .saturating_add(1),
                ),
            )
            .unwrap_or(u64::MAX)
            .saturating_mul(std::mem::size_of::<i64>() as u64)
        };
        // A band row (`band.rs`, `periodic`), not times the threads of the run
        // ([`rows_memory`]): the window of origins (24 bytes), the sample (2) and 'found' (1)
        // per region row pixel; the values, the flags and the parts of the row of the sample.
        let row = u64::try_from(i64::from(outer.x1) - i64::from(outer.x0))
            .unwrap_or(0)
            .saturating_mul(std::mem::size_of::<(i64, &[i64])>() as u64 + 3)
            .saturating_add((x.clip as u64).saturating_mul(planes.saturating_mul(3) + 9));
        let sample = rows_memory(row)
            .saturating_add(most(ks.len(), outer.x1 - outer.x0, x.clip))
            .saturating_add(most(ls.len(), outer.y1 - outer.y0, y.clip));
        let held = self.sample_memory;
        if sample > held {
            self.sample_memory = sample;
            let now = self.memory_now();
            if now > self.limits.memory {
                self.sample_memory = held;
                self.probe_fallback(probe.count, probe.over, Some(now));
                return;
            }
        }
        let starts = match (
            tiling::Starts::new(&x, ks.first, ks.last),
            tiling::Starts::new(&y, ls.first, ls.last),
        ) {
            (Some(sx), Some(sy)) => (sx, sy),
            _ => {
                self.tile_done();
                self.error.get_or_insert(Error::Limit {
                    what: "memory",
                    need: self.memory_now(),
                    limit: self.limits.memory,
                });
                return;
            }
        };
        let units = pixels
            .saturating_mul(planes)
            .saturating_mul(starts.0.widest(x.clip))
            .saturating_mul(starts.1.widest(y.clip))
            .saturating_add(walk)
            .saturating_add(sample_work(&record, planes));
        let work = light(units);
        if work > left {
            self.sample_memory = held;
            self.probe_fallback(probe.count, probe.over, None);
            return;
        }
        let cell = match self.sample_build(&record, (x.clip, y.clip), sample) {
            Ok(cell) => cell,
            Err(short) => {
                drop(record);
                self.sample_memory = held;
                if let Some(short) = short {
                    self.probe_fallback(probe.count, probe.over, Some(short));
                }
                return;
            }
        };
        drop(record);
        self.spent.work = self.spent.work.saturating_add(work);
        self.tile_done();
        let pixels = self.spent.pixels.saturating_add(pixels);
        if pixels > self.limits.pixels {
            self.error.get_or_insert(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limits.pixels,
            });
            return;
        }
        self.spent.pixels = pixels;
        let periodic = Periodic {
            sample: cell,
            x,
            y,
            frame,
            region,
            starts,
        };
        if let Err(error) = self.target.periodic(periodic) {
            self.error.get_or_insert(error);
        }
    }

    /// What a window pays for the rows of the tiles of `lattice` it shows, in the units of
    /// [`light`]: of a repeated cell of `rows` rows over the box of `region`, `full` the units of all
    /// of it; some number past `most` once it is past that. `full` where the charge does not follow
    /// the window: one that holds the box, a window of half the page's rows or the page, whose
    /// records serve one another, and a rough one, which may paint the whole page. And where it is
    /// past `most` after a count that was lost ([`Device::walk_lost`]): what such a count went over
    /// is charged to nobody, so there is one.
    fn shown_units(
        &mut self,
        cell: &compose::CellMarks,
        (lattice, frame, region): (&Lattice, (i64, i64), &Area),
        rows: i64,
        (full, most): (u64, u64),
    ) -> Result<u64, Error> {
        let outer = region.outer();
        let small = self.image_cut.rows_cut() && !self.image_cut.rough();
        if !small || self.image_cut.contains(&outer) {
            return Ok(full);
        }
        if full > most && self.walk_lost() {
            return Ok(full);
        }
        let shown = outer.intersect(&self.image_cut.held());
        if shown.is_empty() {
            return Ok(0);
        }
        let bounds = [
            i64::from(shown.x0) - frame.0,
            i64::from(shown.y0) - frame.1,
            i64::from(shown.x1) - frame.0,
            i64::from(shown.y1) - frame.1,
        ];
        let walk = walk_units(lattice, lattice.lines(bounds));
        // No tile of an empty cell is visited, neither here nor by the paint.
        if cell.is_empty() {
            return Ok(walk.min(full));
        }
        // The sums of the rows live beside the cell; where they do not fit, the full charge. They are
        // built for every row of the cell, seen or not, hence a unit for each.
        let held = self.sample_memory;
        let beside = cell.bytes().saturating_add(RowSums::bytes(rows));
        self.sample_memory = held.max(beside);
        let now = self.memory_now();
        self.sample_memory = held;
        if now > self.limits.memory {
            return Ok(full);
        }
        self.spent.memory = self.spent.memory.max(now);
        let units = lattice.units(bounds, &cell.row_sums(rows), most.min(full), &self.cancel)?;
        let built = u64::try_from(rows).unwrap_or(0);
        let units = units.saturating_add(walk).saturating_add(built).min(full);
        if units > most {
            self.sum_lost();
        }
        Ok(units)
    }

    /// The marks of a cell under the compositor on all its tiles as one command; `None`, too many
    /// bytes or work past the rest of `Limits::work`: `tiles` one by one, `over` the tile limit or
    /// not, after what the cell left behind is taken back to `before`. The work is that of all its
    /// tiles, in a small window that of the rows it shows and of what else is walked
    /// ([`Device::shown_units`]).
    fn repeat(
        &mut self,
        cell: Option<compose::CellMarks>,
        before: compose::CellBefore,
        tiles: (usize, bool),
    ) {
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        let (frame, region) = (active.frame, Arc::clone(&active.region));
        // The lattice, how many of its rows and columns are walked, the rows of a tile.
        let (lattice, lines, rows) = match &active.grid {
            &Grid::Axial { x, y, ks, ls, .. } => {
                let lattice = Lattice::Axial {
                    x,
                    y,
                    columns: ks,
                    rows: ls,
                };
                let lines = |line: Line| u64::try_from(line.len()).unwrap_or(0);
                (lattice, lines(ks).saturating_add(lines(ls)), y.clip)
            }
            Grid::Free { slant, walk } => {
                let columns = u64::try_from(walk.columns()).unwrap_or(0);
                (Lattice::Slanted(*slant), columns, slant.clip.1)
            }
            Grid::Empty => {
                self.tile_done();
                return;
            }
        };
        let left = self.limits.work.saturating_sub(self.spent.work);
        let most = left.saturating_mul(LIGHT);
        let mut fits = None;
        if let Some(cell) = cell.filter(|cell| cell.bytes() <= self.limits.tile_raster) {
            let tile = cell.work(rows);
            let full = (tiles.0 as u64)
                .saturating_mul(tile)
                .saturating_add(walk_units(&lattice, lines));
            match self.shown_units(&cell, (&lattice, frame, &region), rows, (full, most)) {
                Ok(units) if light(units) <= left => fits = Some((cell, units, full, tile)),
                Ok(_) => {}
                Err(error) => {
                    self.tile_done();
                    self.error.get_or_insert(error);
                    return;
                }
            }
        }
        let Some((cell, units, full, tile)) = fits else {
            self.cell_undo(before);
            self.probe_fallback(tiles.0, tiles.1, None);
            return;
        };
        let work = light(units);
        // What goes back where the cell is not repeated after all.
        let held = (self.spent.work, self.spent.pixels, self.sample_memory);
        // A cell without a mark gives no command and counts one tile, however many there are, as
        // without the compositor.
        let empty = cell.is_empty();
        self.sample_memory = self.sample_memory.max(cell.bytes());
        let now = self.memory_now();
        if now > self.limits.memory {
            self.tile_done();
            self.error.get_or_insert(Error::Limit {
                what: "memory",
                need: now,
                limit: self.limits.memory,
            });
            return;
        }
        self.spent.memory = self.spent.memory.max(now);
        self.spent.work = self.spent.work.saturating_add(work);
        let pixels = if empty { 0 } else { area_pixels(&region) };
        let pixels = self.spent.pixels.saturating_add(pixels);
        if pixels > self.limits.pixels {
            self.tile_done();
            self.error.get_or_insert(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limits.pixels,
            });
            return;
        }
        self.spent.pixels = pixels;
        // What the last tile leaves behind, as one by one ([`Device::tile_leave`]).
        if let Some(active) = self.tilings.last_mut() {
            let last = match &mut active.grid {
                Grid::Axial { x, y, ks, ls, .. } => {
                    let last = |line: &Line| line.at(line.len() - 1);
                    Some(tile_rect(x, y, (last(ks), last(ls)), frame))
                }
                Grid::Free { slant, walk } => walk.at(tiles.0.saturating_sub(1)).map(|numbers| {
                    let (x, y) = slant.place(numbers);
                    clamped([
                        frame.0.saturating_add(x),
                        frame.1.saturating_add(y),
                        frame.0.saturating_add(x).saturating_add(slant.clip.0),
                        frame.1.saturating_add(y).saturating_add(slant.clip.1),
                    ])
                }),
                Grid::Empty => None,
            };
            if last.is_some_and(|rect| !region.holds((rect.y0, rect.y1))) {
                self.last_left();
            }
        }
        // What is walked outside a small window for the facts of the page is charged up to the charge
        // of the whole page. Where that is more than is left, the walk ends once it has spent the
        // rest; nothing is painted by then, and the tiles go one by one, as on the page.
        let rest = match full <= most {
            true => u64::MAX,
            false => most.saturating_sub(units),
        };
        let mut walked = compose::Walked::new(tile, rest);
        match self.cell_tiles(cell, lattice, frame, region, &mut walked) {
            Ok(false) => {
                (self.spent.work, self.spent.pixels, self.sample_memory) = held;
                self.cell_undo(before);
                self.probe_fallback(tiles.0, tiles.1, None);
                return;
            }
            Ok(true) => {
                // A record with less than the full charge tells no other window what it spends.
                if work < light(full) {
                    self.image_cut.mark_cut();
                }
                let all = light(units.saturating_add(walked.units).min(full));
                self.spent.work = self.spent.work.saturating_add(all - work);
                if self.spent.work > self.limits.work {
                    self.error.get_or_insert(Error::Limit {
                        what: "work",
                        need: self.spent.work,
                        limit: self.limits.work,
                    });
                }
            }
            Err(error) => {
                self.error.get_or_insert(error);
            }
        }
        self.tile_done();
    }

    /// The sample of a cell of `size` pixels, `beside` bytes of its fill held with it, within the
    /// rest of `Limits::memory`: the bytes are counted while it is built, for its paints are known
    /// then alone and may be many times those a span names in the end. Else the bytes it came to
    /// past them, or none at a cancel: then the tiling is closed and the error is set.
    fn sample_build(
        &mut self,
        record: &Record,
        size: (i64, i64),
        beside: u64,
    ) -> Result<Sample, Option<u64>> {
        // The estimate without the largest sample so far: it does not live beside this one. The
        // marks of the cell do.
        let held = std::mem::replace(&mut self.sample_memory, 0);
        let others = (self.memory_now().saturating_add(beside)).saturating_add(record.marks());
        self.sample_memory = held;
        let side = |v: i64| usize::try_from(v).unwrap_or(0);
        let room = self.limits.memory.saturating_sub(others);
        let size = (side(size.0), side(size.1));
        let halt = match Sample::new(&record.cells, size, room, &self.cancel) {
            Ok((sample, peak)) => {
                self.sample_memory = held.max(beside.saturating_add(sample.bytes()));
                let most = others.saturating_add(peak).max(self.memory_now());
                self.spent.memory = self.spent.memory.max(most);
                return Ok(sample);
            }
            Err(halt) => halt,
        };
        if let Halt::Memory(bytes) = halt {
            return Err(Some(others.saturating_add(bytes)));
        }
        self.tile_done();
        self.error.get_or_insert(Error::Cancelled);
        Err(None)
    }

    /// The command of a fill on a turned lattice from its sample, on `columns` columns; past the
    /// rest of `Limits::work` or `Limits::memory`: `tiles` one by one, `over` the tile limit or
    /// not.
    fn slanted(&mut self, record: Record, slant: Slant, columns: i64, tiles: (usize, bool)) {
        let Some(active) = self.tilings.last() else {
            return;
        };
        let (frame, region) = (active.frame, Arc::clone(&active.region));
        let units = slanted_work(tiles.0 as u64, slant.pixels(), columns)
            .saturating_add(sample_work(&record, self.target.planes() as u64));
        let work = light(units);
        if work > self.limits.work.saturating_sub(self.spent.work) {
            self.probe_fallback(tiles.0, tiles.1, None);
            return;
        }
        let sample = match self.sample_build(&record, slant.clip, 0) {
            Ok(sample) => sample,
            Err(short) => {
                drop(record);
                if let Some(short) = short {
                    self.probe_fallback(tiles.0, tiles.1, Some(short));
                }
                return;
            }
        };
        drop(record);
        self.tile_done();
        self.spent.work = self.spent.work.saturating_add(work);
        let pixels = self.spent.pixels.saturating_add(area_pixels(&region));
        if pixels > self.limits.pixels {
            self.error.get_or_insert(Error::Limit {
                what: "pixels",
                need: pixels,
                limit: self.limits.pixels,
            });
            return;
        }
        self.spent.pixels = pixels;
        let fill = Slanted {
            sample,
            slant,
            frame,
            region,
        };
        if let Err(error) = self.target.slanted(fill) {
            self.error.get_or_insert(error);
        }
    }

    /// The sample did not fit: tiles one by one with the answer [`Device::tiles_again`] — the
    /// lattice is the same, their number `n` within the remainder of `Limits::tiles`, or `over` it:
    /// the refusal `render.limit`. `short`: the bytes the page came to where the marks of the cell
    /// gave way to them; then a refusal is one of memory, for that is what fell short.
    fn probe_fallback(&mut self, n: usize, over: bool, short: Option<u64>) {
        let short = short.map(|need| Error::Limit {
            what: "memory",
            need,
            limit: self.limits.memory,
        });
        if over {
            self.tile_done();
            match short {
                Some(error) => _ = self.error.get_or_insert(error),
                None => self.tiles_over(n as u64),
            }
            return;
        }
        // The pixels of tiles one by one — into the page work.
        let Some(work) = self
            .tilings
            .last()
            .map(|a| tiles_work(n, &a.grid, &a.region))
        else {
            return;
        };
        let need = self.spent.work.saturating_add(work);
        if need > self.limits.work {
            self.tile_done();
            self.error.get_or_insert(short.unwrap_or(Error::Limit {
                what: "work",
                need,
                limit: self.limits.work,
            }));
            return;
        }
        self.spent.work = need;
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        active.count = n;
        active.again = Some(n);
        active.current = None;
        active.cell = None;
        active.bound = None;
        self.base = Arc::clone(&active.base);
        self.offset = active.offset;
        self.spent.tiles = self.spent.tiles.saturating_add(n as u64);
    }

    fn tile_done(&mut self) {
        if let Some(mut active) = self.tilings.pop() {
            self.base = active.base;
            self.offset = active.offset;
            self.tiling_queue.truncate(active.queue);
            for group in [active.tile_group.take(), active.group.take()]
                .into_iter()
                .flatten()
            {
                if let Err(error) = self.tiles_group_close(group)
                    && self.error.is_none()
                {
                    self.error = Some(error);
                }
            }
        }
        // The last tiles of an open implicit group's cell.
        if let Some(open) = self.fs_here().filter(|o| o.tiles) {
            open.tiles = false;
            if !open.late && open.cells == 0 {
                self.fs_close();
            }
        }
    }
}

/// The tile `index` and its base: the region ∩ tile frame, the frame shift; for a non-axis-aligned
/// one the `BBox` clip is set by the interpreter.
fn tile_of(active: &mut Active, index: usize) -> Option<Tile> {
    if index >= active.count {
        return None;
    }
    let frame = active.frame;
    if active.probe.is_some()
        && let Grid::Axial { x, y, swap, .. } = &active.grid
    {
        // The sample: the tile frame [0, clip) along the axes, shift 0.
        let ctm = if *swap {
            [0.0, y.scale, x.scale, 0.0, x.origin, y.origin]
        } else {
            [x.scale, 0.0, 0.0, y.scale, x.origin, y.origin]
        };
        let rect = PixelRect {
            x0: 0,
            y0: 0,
            x1: i32::try_from(x.clip).ok()?,
            y1: i32::try_from(y.clip).ok()?,
        };
        let tile = Tile {
            ctm: Matrix::new(ctm),
            offset: (0, 0),
            bbox_clip: false,
            alpha: active.cell_alpha,
        };
        active.current = Some((Arc::new(Area::Rect(rect)), (0, 0)));
        active.cell = Some(rect);
        active.bound = Some(rect);
        active.joints = [x, y].map(|axis| axis.may_lose().map(|pixel| (pixel, 0.0)));
        return Some(tile);
    }
    if active.probe.is_some()
        && let Grid::Free { slant, .. } = &active.grid
    {
        let rect = clamped([0, 0, slant.clip.0, slant.clip.1]);
        let tile = Tile {
            ctm: Matrix::new(slant.matrix),
            offset: (0, 0),
            bbox_clip: true,
            alpha: active.cell_alpha,
        };
        active.current = Some((Arc::new(Area::Rect(rect)), (0, 0)));
        active.cell = Some(rect);
        active.bound = Some(rect);
        return Some(tile);
    }
    let (tile, base) = match &mut active.grid {
        Grid::Axial { x, y, ks, ls, swap } => {
            let per = ls.len();
            let n = i64::try_from(index).ok()?;
            let (k, l) = (ks.at(n / per), ls.at(n % per));
            let ox = frame.0.checked_add(x.start)?.checked_add(x.offset(k))?;
            let oy = frame.1.checked_add(y.start)?.checked_add(y.offset(l))?;
            let offset = (i32::try_from(ox).ok()?, i32::try_from(oy).ok()?);
            let rect = tile_rect(x, y, (k, l), frame);
            let base = part(&active.region, &rect);
            let ctm = if *swap {
                [0.0, y.scale, x.scale, 0.0, x.origin, y.origin]
            } else {
                [x.scale, 0.0, 0.0, y.scale, x.origin, y.origin]
            };
            let tile = Tile {
                ctm: Matrix::new(ctm),
                offset,
                bbox_clip: false,
                alpha: active.cell_alpha,
            };
            active.joints = [x.joint(k), y.joint(l)];
            active.cell = Some(rect);
            active.bound = Some(base.outer());
            (tile, Arc::new(base))
        }
        Grid::Free { slant, walk } => {
            let (x, y) = slant.place(walk.at(index)?);
            let (x, y) = (frame.0.checked_add(x)?, frame.1.checked_add(y)?);
            let offset = (i32::try_from(x).ok()?, i32::try_from(y).ok()?);
            let rect = clamped([
                x,
                y,
                x.saturating_add(slant.clip.0),
                y.saturating_add(slant.clip.1),
            ]);
            // `BBox` alone cuts the tile (ISO 32000-2, 8.7.3.1): with transparency in the cell a
            // pixel that two touching tiles both touch is composed twice, as in gs (10.7.4 paints
            // it for both). gs cuts such a cell by the lattice on an axis-aligned one alone.
            let tile = Tile {
                ctm: Matrix::new(slant.matrix),
                offset,
                bbox_clip: true,
                alpha: active.cell_alpha,
            };
            active.joints = [None; 2];
            // A cut region holds the rows of every tile that meets H (`Device::tiling_rows`).
            let base = match active.region.holds((rect.y0, rect.y1)) {
                true => part(&active.region, &rect),
                false => Area::Runs(Runs::default()),
            };
            active.cell = Some(rect);
            active.bound = Some(base.outer());
            (tile, Arc::new(base))
        }
        Grid::Empty => return None,
    };
    active.current = Some((base, tile.offset));
    Some(tile)
}

/// The frame of the tile of the numbers `k`, `l` on the device.
fn tile_rect(x: &Axis, y: &Axis, (k, l): (i64, i64), frame: (i64, i64)) -> PixelRect {
    let ((x0, x1), (y0, y1)) = (x.span(k), y.span(l));
    clamped([
        frame.0.saturating_add(x0),
        frame.1.saturating_add(y0),
        frame.0.saturating_add(x1),
        frame.1.saturating_add(y1),
    ])
}

/// The rectangle [x0, y0, x1, y1] in the numbers of the device.
fn clamped(rect: [i64; 4]) -> PixelRect {
    let [x0, y0, x1, y1] = rect.map(|v| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
    PixelRect { x0, y0, x1, y1 }
}

/// The part of the region `region` in the frame `rect` of a tile.
fn part(region: &Area, rect: &PixelRect) -> Area {
    match region {
        Area::Rect(r) => Area::Rect(r.intersect(rect)),
        Area::Runs(runs) | Area::Cut { runs, .. } => Area::Runs(runs.clip_rect(rect)),
    }
}

/// `ca` as the compositor sees it (`f32`).
fn unit32(value: f64) -> f32 {
    value.clamp(0.0, 1.0) as f32
}

/// The tiles overlap on the device: for an axis-aligned lattice — the tile clip is longer than the
/// smallest step along at least one axis where there is more than one tile (a lattice cell does not
/// overlap); for a non-axis-aligned one — `BBox` larger than the step in pattern space.
fn overlaps(grid: &Grid, tiling: &Tiling<'_>) -> bool {
    match grid {
        Grid::Axial { x, y, ks, ls, .. } => [(x, ks), (y, ls)].iter().any(|(axis, line)| {
            let least = match axis.step {
                tiling::Step::Period(p) => p,
                tiling::Step::Floor(s) => s.abs().floor() as i64,
            };
            line.len() > 1 && !axis.cell && axis.clip > least
        }),
        Grid::Empty => false,
        Grid::Free { .. } => {
            let b = &tiling.bbox;
            (b.right - b.left) > tiling.xstep.abs() || (b.top - b.bottom) > tiling.ystep.abs()
        }
    }
}

/// The pattern lattice over the region frame `bounds` (in the pattern drawing frame) and the number
/// of tiles. A non-axis-aligned one beyond `stop` — [`Count::Over`]; an axis-aligned one —
/// without a limit (the acceleration flag, rule 8), beyond [`MAX_LINES`] lines — [`Count::Over`].
fn grid(tiling: &Tiling<'_>, bounds: &PixelRect, stop: &Stop, floor: bool, nested: bool) -> Count {
    let empty = Count::Tiles(Box::new(Grid::Empty), 0);
    if bounds.is_empty() {
        return empty;
    }
    let m = tiling.matrix.gs;
    if m[1] == 0.0 && m[2] == 0.0 {
        return axial(tiling, bounds, u64::MAX, floor, nested, false).unwrap_or(empty);
    }
    if m[0] == 0.0 && m[3] == 0.0 {
        return axial(tiling, bounds, u64::MAX, floor, nested, true).unwrap_or(empty);
    }
    free(tiling, bounds, stop, floor).unwrap_or(empty)
}

/// Axis-aligned M: the x and y axes by the step 0 model (`crate::tiling`); `None` — the cell draws
/// nothing (a zero `BBox` or step).
fn axial(
    tiling: &Tiling<'_>,
    bounds: &PixelRect,
    remaining: u64,
    floor: bool,
    nested: bool,
    swap: bool,
) -> Option<Count> {
    let m = tiling.matrix.gs;
    let b = &tiling.bbox;
    // The pattern axis u (`XStep`, the width of `BBox`) and v (`YStep`, the height) — onto the
    // device axes x and y; at a 90° rotation — the other way round.
    let u = |xx: f32, tx: f32| AxisIn {
        xx,
        tx,
        step: tiling.xstep,
        b0: b.left,
        b1: b.right,
    };
    let v = |xx: f32, tx: f32| AxisIn {
        xx,
        tx,
        step: tiling.ystep,
        b0: b.bottom,
        b1: b.top,
    };
    let (xin, yin) = if swap {
        (v(m[2], m[4]), u(m[1], m[5]))
    } else {
        (u(m[0], m[4]), v(m[3], m[5]))
    };
    let mode = Mode {
        tiling_type: tiling.tiling_type,
        transparent: tiling.transparency == CellTransparency::Alpha,
        // The engine by the standard (Table 75): a constant step of TT 1/3 outside the mode; the
        // rollback and the gs mode — ⌊k·s⌋ of gs.
        by_standard: !floor,
        nested,
    };
    let constant = tiling::constant(tiling.tiling_type, &xin, &yin);
    // An empty axis — the cell draws nothing; a lattice beyond 2³¹ px — a limit without
    // enumeration. Both — before the integer origins of the axes: in the constant spacing mode
    // they overflowed `i64`.
    if tiling::empty(&xin) || tiling::empty(&yin) {
        return None;
    }
    if tiling::far(&xin) || tiling::far(&yin) {
        return Some(Count::Over);
    }
    let x = tiling::axis(&xin, mode, constant)?;
    let y = tiling::axis(&yin, mode, constant)?;
    // The lattice lines over the frame: roughly by the step; beyond [`MAX_LINES`] — a limit without
    // enumeration.
    for (axis, lo, hi) in [(&x, bounds.x0, bounds.x1), (&y, bounds.y0, bounds.y1)] {
        let per = match axis.step {
            tiling::Step::Period(p) => p as f64,
            tiling::Step::Floor(s) => s.abs(),
        };
        let lines = (f64::from(hi) - f64::from(lo) + axis.clip as f64) / per;
        if !tiling::below(lines, MAX_LINES as f64) {
            return Some(Count::Over);
        }
    }
    let (k0, k1) = x.tiles(i64::from(bounds.x0), i64::from(bounds.x1))?;
    let (l0, l1) = y.tiles(i64::from(bounds.y0), i64::from(bounds.y1))?;
    let rising = |axis: &Axis| match axis.step {
        tiling::Step::Period(_) => true,
        tiling::Step::Floor(s) => s > 0.0,
    };
    let ks = Line {
        first: k0,
        last: k1,
        ascending: rising(&x),
    };
    let ls = Line {
        first: l0,
        last: l1,
        ascending: rising(&y),
    };
    let count = u64::try_from(ks.len())
        .ok()?
        .checked_mul(u64::try_from(ls.len()).ok()?)?;
    if count > remaining {
        return Some(Count::Over);
    }
    let count = usize::try_from(count).ok()?;
    Some(Count::Tiles(
        Box::new(Grid::Axial { x, y, ks, ls, swap }),
        count,
    ))
}

/// Rotation and skew: the tiles whose raster (with a margin of a pixel) touches the region frame,
/// in the order of [`Walk`].
///
/// The lattice, the count and the order are in device space (in the pattern drawing frame): the
/// matrix pattern → device is the gs chain (`Matrix::gs`, started from the device matrix; the tile
/// cell is drawn with it too), not the exact `Matrix::exact` — that one is started from the user
/// space of the page, and the tile count would grow as ppi².
fn free(tiling: &Tiling<'_>, bounds: &PixelRect, stop: &Stop, floor: bool) -> Option<Count> {
    let b = &tiling.bbox;
    let lay = match (tiling.tiling_type, floor) {
        (2, _) => Lay::Floor,
        (_, false) => Lay::Whole,
        (_, true) => Lay::Cut,
    };
    let steps = (tiling.xstep, tiling.ystep);
    let slant = match Slant::new(
        tiling.matrix.gs,
        [b.left, b.bottom, b.right, b.top],
        steps,
        lay,
    )? {
        Ok(slant) => slant,
        Err(Over) => return Some(Count::Over),
    };
    let bounds = [bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(i64::from);
    let walk = match Walk::new(&slant, bounds)? {
        Ok(walk) => walk,
        Err(Over) => return Some(Count::Over),
    };
    // The tile count — by a pass over the columns without storing. It stops past the remainder of
    // the tile limit; where the cell may be sampled, past the work of one command too: past both
    // either path refuses.
    let most = match &stop.sample {
        Some(room) if slant.pixels() <= room.raster => {
            let columns = slanted_work(0, 0, walk.columns());
            let tile = slanted_work(1, slant.pixels(), 0);
            let units = room.work.saturating_mul(LIGHT);
            stop.tiles.max(units.saturating_sub(columns) / tile)
        }
        _ => stop.tiles,
    };
    let mut count: u64 = 0;
    for n in 0..walk.columns() {
        let Some((_, inner)) = (match walk.column(n) {
            Ok(found) => found,
            Err(Over) => return Some(Count::Over),
        }) else {
            continue;
        };
        count = count.checked_add(u64::try_from(inner.len()).ok()?)?;
        if count > most {
            return Some(Count::Over);
        }
    }
    let count = usize::try_from(count).ok()?;
    Some(Count::Tiles(Box::new(Grid::Free { slant, walk }), count))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The memory of the areas of a show that wait for their tiles is a total: `n` glyphs on one
    /// another at `/TK false` are `n` areas, each with its checks of memory, and twice as many take
    /// twice the steps, not four times.
    #[test]
    fn waiting_areas_are_not_summed_at_each_check() {
        let steps = |n: usize| {
            let show = format!("BT /F 44 Tf 5 20 Td [{}] TJ ET", "(H) 722 ".repeat(n));
            let content = format!("/G gs /Pattern cs /P scn {show}");
            let cell = "1 0 0 0 k 0 0 90 60 re f";
            let objects = [
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 60] /Contents 4 0 R /Resources << \
                 /Font << /F << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
                 /ExtGState << /G << /ca 0.5 /TK false >> >> /Pattern << /P 5 0 R >> >> >>"
                    .to_owned(),
                format!(
                    "<< /Length {} >>\nstream\n{content}\nendstream",
                    content.len()
                ),
                format!(
                    "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 90 60] /XStep 90 \
                     /YStep 60 /Resources << >> /Length {} >>\nstream\n{cell}\nendstream",
                    cell.len()
                ),
            ];
            let mut pdf = String::from("%PDF-1.7\n");
            let mut table = String::from("xref\n0 6\n0000000000 65535 f \n");
            for (k, body) in objects.iter().enumerate() {
                table.push_str(&format!("{:010} 00000 n \n", pdf.len()));
                pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", k + 1));
            }
            let start = pdf.len();
            pdf.push_str(&format!(
                "{table}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
            ));
            let bytes = ifpdf_model::Bytes::from(pdf.into_bytes());
            let doc = Document::open(bytes, &ifpdf_model::Limits::default()).unwrap();
            let doc = Arc::new(doc);
            let page = doc.page(1).unwrap().unwrap();
            PASSED.with(|steps| steps.set(0));
            let rendered = crate::render(&doc, &page, &crate::Options::new(72)).unwrap();
            assert_eq!(rendered.spent.tiles, n as u64, "an area for each glyph");
            PASSED.with(std::cell::Cell::get)
        };
        let (once, twice) = (steps(100), steps(200));
        eprintln!("steps: {once} for 100 areas, {twice} for 200");
        assert!(once >= 100, "{once}");
        assert!(twice * 2 <= once * 5, "{once}, then {twice}");
    }

    /// A lattice of 201 by 201 cells of 10 by 12 pixels, `steps` apart.
    fn upright(steps: (f64, f64)) -> Lattice {
        let axis = |step, b1| {
            let input = AxisIn {
                xx: 1.0,
                tx: 0.0,
                step,
                b0: 0.0,
                b1,
            };
            let mode = Mode {
                tiling_type: 2,
                transparent: false,
                by_standard: true,
                nested: false,
            };
            tiling::axis(&input, mode, false).unwrap()
        };
        let all = Line {
            first: -100,
            last: 100,
            ascending: true,
        };
        Lattice::Axial {
            x: axis(steps.0, 10.0),
            y: axis(steps.1, 12.0),
            columns: all,
            rows: all,
        }
    }

    /// The tiles that the walk of a turned lattice visits over the pixels `bounds`.
    fn visited(lattice: &Lattice, bounds: [i64; 4]) -> u64 {
        let mut tiles = 0;
        if let Lattice::Slanted(_) = lattice {
            let cancel = ifpdf_host::Cancel::default();
            let count = |_, _| {
                tiles += 1;
                Ok(())
            };
            lattice.over(bounds, &cancel, count).unwrap();
        }
        tiles
    }

    /// The part of a box split at rows that are no tile edges is the sum of the parts of its pieces,
    /// under overlap and on a turned lattice too; of whole upright tiles side by side it is the full
    /// charge, without the walk.
    #[test]
    fn shown_units_add_up() {
        let rect = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
        let marks = [
            rect(1, 0, 3, 12),
            rect(4, 2, 9, 5),
            rect(0, 7, 10, 8),
            rect(5, 7, 6, 11),
        ];
        let cell = compose::CellMarks::of_rects(&marks);
        let (sin, cos) = 30f32.to_radians().sin_cos();
        let matrix = [cos, sin, -sin, cos, 0.25, 0.75];
        let turned = Slant::new(matrix, [0.0, 0.0, 9.0, 8.0], (7.0, 6.5), Lay::Floor)
            .unwrap()
            .unwrap();
        assert!(turned.clip.1 >= 12, "{turned:?}");
        let cancel = ifpdf_host::Cancel::default();
        // On a turned lattice without the unit of each tile visited: a tile at a cut is visited from
        // both sides.
        let units = |lattice: &Lattice, rows, bounds| {
            let sums = cell.row_sums(rows);
            let units = lattice.units(bounds, &sums, u64::MAX, &cancel).unwrap();
            units - visited(lattice, bounds)
        };
        for (lattice, rows) in [
            (upright((7.0, 5.5)), 12),
            (Lattice::Slanted(turned), turned.clip.1),
        ] {
            let whole = units(&lattice, rows, [-13, -20, 61, 97]);
            let parts: u64 = [-20, -19, -3, 4, 5, 33, 70, 97]
                .windows(2)
                .map(|cut| units(&lattice, rows, [-13, cut[0], 61, cut[1]]))
                .sum();
            assert!(whole > cell.work(rows), "{lattice:?}");
            assert_eq!(parts, whole, "{lattice:?}");
        }
        // Tiles whose rows cost nothing cost their visit, so the walk ends past the most here too.
        let (lattice, bounds) = (Lattice::Slanted(turned), [-13, -20, 61, 97]);
        let nothing = RowSums::new(turned.clip.1, 0, |_| {});
        let units = |most| lattice.units(bounds, &nothing, most, &cancel).unwrap();
        assert_eq!(units(u64::MAX), visited(&lattice, bounds));
        assert_eq!(units(10), 11);
        let units = |lattice: &Lattice, rows, bounds| {
            let sums = cell.row_sums(rows);
            lattice.units(bounds, &sums, u64::MAX, &cancel).unwrap()
        };
        let side_by_side = upright((10.0, 12.0));
        assert_eq!(
            units(&side_by_side, 12, [-20, 12, 30, 48]),
            5 * 3 * cell.work(12)
        );
    }

    /// A fill for each of `mosts` of one page, a strip of 100 tiles whose cell has the mark `mark`:
    /// [`compose::CellMarks::first_event`], and the units of a tile that is read.
    fn first_events<const N: usize>(
        mark: PixelRect,
        mosts: [u64; N],
    ) -> ([(bool, Option<bool>, u64); N], u64) {
        let cell = compose::CellMarks::of_rects(&[mark]);
        let tile = cell.work(12);
        let area = PixelRect {
            x0: 3,
            y0: 0,
            x1: 5,
            y1: 1200,
        };
        let fills = cell.first_event(upright((10.0, 12.0)), area, 1200, (tile, mosts));
        (fills, 8 + tile)
    }

    /// The walk for the first event of the page ends at the first mark, and without one once it
    /// has spent what it may.
    #[test]
    fn first_event_walk_ends() {
        let rect = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
        let fill = |mark, most| {
            let (fills, one) = first_events(mark, [most]);
            (fills[0].1, fills[0].2, one)
        };
        // A mark in the first tile.
        let (event, units, one) = fill(rect(0, 0, 10, 12), u64::MAX);
        assert_eq!((event, units), (Some(true), one));
        // Marks that all miss the area: 100 tiles are read, or as many as `most` holds and one.
        let (event, units, one) = fill(rect(6, 0, 10, 12), u64::MAX);
        assert_eq!((event, units), (None, 100 * one));
        let most = 10 * one;
        let (event, units, one) = fill(rect(6, 0, 10, 12), most);
        assert!(
            event.is_none() && units > most && units <= most + one,
            "{units}"
        );
    }

    /// Of the walks that end by their most, charged to nobody, a list has one: the next fill that
    /// may end so is not walked, and one that may not is.
    #[test]
    fn one_walk_is_lost() {
        let mark = PixelRect {
            x0: 6,
            y0: 0,
            x1: 10,
            y1: 12,
        };
        let (fills, one) = first_events(mark, [100, 100, u64::MAX]);
        let [lost, next, whole] = fills;
        assert!(!lost.0 && lost.2 > 100, "{lost:?}");
        assert_eq!((next.0, next.2), (false, 0));
        assert_eq!((whole.0, whole.2), (true, 100 * one));
    }
}
