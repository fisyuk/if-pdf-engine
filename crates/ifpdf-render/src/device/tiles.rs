//! Tiling patterns on the device. Drawing with a pattern puts its region (path ∩ clip, the stroke
//! area) into the queue; the interpreter, executing the cell, asks for the number of tiles
//! ([`Device::tiles_begin`]) and then for each ([`Device::tile_at`]). The lattice —
//! [`crate::tiling`] (axis-aligned M) or exact shifts through M (rotation and skew). A tile is
//! executed with the base region 'region ∩ tile frame' and an integer shift of paths and images
//! ([`Device::offset`]); a nested pattern is the next stack level, its frame is the tile frame of
//! the outer one.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{CellTransparency, Clip, GState, Matrix, PatternRef, Tile, Tiling};
use ifpdf_model::{Document, ObjId, Object, Value};
use ifpdf_raster::image::{Joint, Placement};
use ifpdf_raster::{Area, PixelRect, Runs};

use super::Device;
use super::compose::{self, FsGroup, FsSpec, TilesGroup, TilesPaint};
use super::stroke::{DashOf, Scalars};
use crate::list::{Periodic, Record, Target};
use crate::shading::{numbers, pattern_matrix, resolve};
use crate::tiling::{self, Axis, AxisIn, MAX_LINES, Mode};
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
pub(super) struct Pending {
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
    /// A stroke by its pen, the recognizer memory before it, and the dash; the frame of its thin
    /// lines under a soft mask, which cuts it.
    Stroke(
        Box<(Scalars, ifpdf_raster::Gradient)>,
        Option<DashOf>,
        Option<PixelRect>,
    ),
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
        (dash, frame): (Option<DashOf>, Option<PixelRect>),
    ) -> Source {
        let by = By::Stroke(Box::new(pen), dash, frame);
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
            By::Stroke(_, dash, _) => {
                let dash = dash.as_ref().map_or(0, |(.., array)| array.capacity());
                let pen = size_of::<(Scalars, ifpdf_raster::Gradient)>();
                own.saturating_add((pen + dash * size_of::<f32>()) as u64)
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
    /// The frame of the current tile of an axis-aligned lattice (and of the sample) on the device —
    /// the gs cell raster (a shading in a cell is built in it, not in the region).
    ///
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
const WALK_WORK: u64 = 8;

/// The transparency signs of the cells an image was drawn in ([`Device::cell_as_page`]).
pub(super) struct CellSigns {
    /// The limits of one walk; `None`: transparency is off (`Force::opaque`), no cell has a sign.
    limits: Option<ifpdf_content::Limits>,
    /// By what the walk starts from and whether it looks for a blend mode.
    known: BTreeMap<(Holder, bool), bool>,
    /// Whether what the holder holds may turn overprint on ([`Device::cell_overprints`]).
    overprints: BTreeMap<Holder, bool>,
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
        }
    }

    /// The bytes of the answers of [`Device::cell_overprints`].
    pub(super) fn memory(&self) -> u64 {
        (self.overprints.len() as u64).saturating_mul(2 * size_of::<(Holder, bool)>() as u64)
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
    /// The number of tiles one by one; `None` — beyond the remainder of `Limits::tiles`.
    fallback: Option<usize>,
    /// The device record target for the time of the sample.
    saved: Option<Target>,
}

/// The numbers along one axis in drawing order.
#[derive(Clone, Copy, Debug)]
struct Line {
    first: i64,
    last: i64,
    ascending: bool,
}

impl Line {
    fn len(&self) -> i64 {
        self.last - self.first + 1
    }

    fn at(&self, n: i64) -> i64 {
        if self.ascending {
            self.first + n
        } else {
            self.last - n
        }
    }
}

/// A column of a non-axis-aligned lattice: the outer number and the inner ones in drawing order.
#[derive(Clone, Copy, Debug)]
struct Column {
    outer: i64,
    inner: Line,
    /// The number of the first tile of the column.
    start: usize,
}

/// The columns of a non-axis-aligned lattice — one at a time, without storing (the column list
/// grew to 2²⁶ × 40 bytes outside `Limits::memory`): a tile by number — by a cursor from the
/// current column forward (tiles are executed in order), a number below the start of the column
/// — from the first column.
struct Walk {
    /// The outer numbers [lo, hi]; the column n is lo + n or hi − n (`outer_rising`).
    lo: i64,
    hi: i64,
    outer_rising: bool,
    inner_rising: bool,
    /// The step of the outer and inner number on the device, the rectangle of shifts (`free`).
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
    /// The current column and the number n of the next after it.
    current: Option<Column>,
    next: i64,
}

impl Walk {
    /// An empty lattice.
    fn empty() -> Walk {
        Walk {
            lo: 0,
            hi: -1,
            outer_rising: true,
            inner_rising: true,
            o: (1.0, 0.0),
            w: (0.0, 1.0),
            q: (0.0, 0.0, 0.0, 0.0),
            current: None,
            next: 0,
        }
    }

    /// The column n: the outer number and the inner ones; empty — `Ok(None)`.
    fn column(&self, n: i64) -> Result<Option<(i64, Line)>, Over> {
        let outer = if self.outer_rising {
            self.lo + n
        } else {
            self.hi - n
        };
        Ok(
            inner_range(outer as f64, self.o, self.w, self.q)?.map(|(first, last)| {
                (
                    outer,
                    Line {
                        first,
                        last,
                        ascending: self.inner_rising,
                    },
                )
            }),
        )
    }

    /// The tile `index`: the numbers (outer, inner).
    fn at(&mut self, index: usize) -> Option<(i64, i64)> {
        if self.current.is_some_and(|c| index < c.start) {
            self.current = None;
            self.next = 0;
        }
        loop {
            let start = match self.current {
                Some(c) => {
                    let len = usize::try_from(c.inner.len()).ok()?;
                    if index < c.start.checked_add(len)? {
                        let n = i64::try_from(index - c.start).ok()?;
                        return Some((c.outer, c.inner.at(n)));
                    }
                    c.start.checked_add(len)?
                }
                None => 0,
            };
            let found = loop {
                if self.next > self.hi - self.lo {
                    return None;
                }
                let n = self.next;
                self.next += 1;
                if let Some(found) = self.column(n).ok()? {
                    break found;
                }
            };
            self.current = Some(Column {
                outer: found.0,
                inner: found.1,
                start,
            });
        }
    }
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
    /// Rotation and skew: the tile (i, j) — the exact shift i·`XStep`, j·`YStep` through M.
    Free {
        matrix: Matrix,
        xstep: f64,
        ystep: f64,
        /// The outer loop is over i (`XStep`), otherwise over j.
        by_i: bool,
        walk: Walk,
        /// Pixels of the cell frame on the device (with a margin of a pixel).
        pixels: u64,
        /// The cell frame on the device (x0, y0, x1, y1) from the origin of the tile.
        frame: [f64; 4],
    },
}

impl Grid {
    /// Pixels of the tile frame on the device: the tile clip for an axis-aligned one, the `BBox`
    /// frame for a non-axis-aligned one.
    fn tile_pixels(&self) -> u64 {
        match self {
            Grid::Axial { x, y, .. } => u64::try_from(x.clip.max(0))
                .unwrap_or(0)
                .saturating_mul(u64::try_from(y.clip.max(0)).unwrap_or(0)),
            Grid::Free { pixels, .. } => *pixels,
        }
    }
}

/// A `pdf.by_standard` record of the kind `tiling_tt1_spacing` (the rollback flag of the same
/// name).
pub(crate) const TILING_TT1_SPACING: &str = "tiling pattern TilingType 1 or 3 with a BBox that differs from the step by more than 0.5 pixel: by the standard (ISO 32000-1 §8.7.3.1, Table 75: the step is constant and a multiple of a pixel) tiles are placed at round(step) pixels";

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
    // Rounding out and the margin of a pixel on each side.
    (rows < f64::from(i32::MAX / 4)).then(|| (rows.ceil() as i32 + 4, axial))
}

/// Whether the resources of the cell `cell` may turn overprint on: by a graphics state among them,
/// or by what else they hold with resources of its own; and the entries read, of which the walk
/// takes no more than `most`.
fn overprints(doc: &Document, cell: &Value, most: u64) -> (bool, u64) {
    let read = std::cell::Cell::new(1u64);
    let Ok(Some(resources)) = resolve(doc, cell.key(b"Resources")) else {
        return (true, read.get());
    };
    let any = |kind: &[u8], test: &dyn Fn(&Value) -> bool| match resolve(doc, resources.key(kind)) {
        Ok(None) => false,
        Ok(Some(entries)) => entries.dict().is_none_or(|dict| {
            dict.iter().any(|(name, _)| {
                read.set(read.get().saturating_add(1));
                if read.get() > most {
                    return true;
                }
                match resolve(doc, entries.key(name.as_bytes())) {
                    Ok(Some(entry)) => test(&entry),
                    Ok(None) => false,
                    Err(_) => true,
                }
            })
        }),
        Err(_) => true,
    };
    let is = |entry: &Value, key: &[u8], name: &[u8]| {
        matches!(resolve(doc, entry.key(key)), Ok(Some(found))
            if matches!(found.object(), Some(Object::Name(n)) if n.as_bytes() == name))
    };
    let found = any(b"ExtGState", &|entry| {
        entry.key(b"OP").is_some() || entry.key(b"op").is_some()
    }) || any(b"XObject", &|entry| !is(entry, b"Subtype", b"Image"))
        || any(b"Font", &|entry| is(entry, b"Subtype", b"Type3"))
        || any(b"Pattern", &|_| true);
    (found, read.get())
}

/// Whether the rows `runs` of an area of the box `outer` may be those of one rectangle: the whole
/// area then tells, since the tiles of a rectangle start from rectangles.
pub(super) fn tiling_whole(runs: &Runs, outer: &PixelRect) -> bool {
    (runs.as_rect())
        .is_some_and(|rect| rect != *outer && (rect.x0, rect.x1) == (outer.x0, outer.x1))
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

    /// The frame of the current tile of an axis-aligned lattice on the device (the cell raster: the
    /// origin — [`Device::offset`]); for a non-axis-aligned one and outside a cell — `None`.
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
    /// only some tiles lose, also when it paints nothing in the sample.
    pub(crate) fn tile_sampled(&mut self, placement: &Placement) {
        if let Some(active) = self.tilings.last()
            && active.probe.is_some()
            && let [x, y] = active.joints.map(|joint| joint.map(|(pixel, _)| pixel))
            && placement.may_overhang(x, y)
            && let Target::Record(record) = &mut self.target
        {
            record.other = true;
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
        (area, source): Built,
        state: &GState<'_>,
    ) {
        let mut paint = self.composing().then(|| TilesPaint::of(state, stroke));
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
        let region = match area {
            Area::Runs(runs) => match runs.as_rect() {
                Some(rect) => Area::Rect(rect),
                None => Area::Runs(runs),
            },
            area => area,
        };
        self.tiling_queue.push(Pending {
            stroke,
            pattern,
            region: Arc::new(region),
            paint,
            stencil: false,
            source,
            masked: state.soft_mask.is_some(),
            fs,
        });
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

    /// The bytes of the sources of the areas that hold H's rows alone.
    pub(super) fn sources_memory(&self) -> u64 {
        let queued = self.tiling_queue.iter().filter_map(|p| p.source.as_ref());
        let running = self.tilings.iter().filter_map(|a| a.source.as_ref());
        let pieces = self.gather.as_ref().and_then(|g| g.pieces.as_ref());
        let bands = self.gather.as_ref().and_then(|g| g.bands.as_ref());
        let gathered = (pieces.map_or(0, |(_, bytes)| *bytes))
            .saturating_add(bands.map_or(0, Bands::memory))
            .saturating_add(self.gathered_parts())
            .saturating_add(self.aside);
        (queued.chain(running)).fold(gathered, |sum, source| sum.saturating_add(source.memory()))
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
        // The area of a tile of a lattice not parallel to the axes holds the tile's rows.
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
                    coverage: ifpdf_raster::Coverage::AnyPart,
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
            By::Stroke(pen, dash, frame) => {
                let dash = std::mem::replace(&mut self.strokes.dash, dash.clone());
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
                self.strokes.dash = dash;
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
                let any = ifpdf_raster::Coverage::AnyPart;
                let how = (*rule, any, *variant, *flatness);
                (self.fill_walk_uncut(path, clip, how, seen)).map(|(outer, _)| outer)
            }
            By::Stroke(pen, dash, frame) => {
                let dash = std::mem::replace(&mut self.strokes.dash, dash.clone());
                let pen = (&pen.0, &pen.1);
                let frame = frame.map(Area::Rect);
                let found = self.stroke_walk_uncut(path, (clip, frame), pen, seen);
                self.strokes.dash = dash;
                found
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
                let any = ifpdf_raster::Coverage::AnyPart;
                let how = (*rule, any, *variant, *flatness);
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
            let area = self.glyph_cut(area);
            let limits = self.raster_limits();
            let fill = ifpdf_raster::Fill {
                rule: *rule,
                coverage: ifpdf_raster::Coverage::AnyPart,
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
            Some(active) => match (&active.cell, &active.grid) {
                (Some(cell), _) => i64::from(cell.y1) - i64::from(cell.y0),
                (None, Grid::Free { frame, .. }) => (frame[3] - frame[1]) as i64,
                (None, _) => 0,
            },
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
        if let Some(pending) = self.tiling_queue.last_mut() {
            pending.stencil = true;
        }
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
            (dev.region, dev.source) = (None, None);
            // Its source is kept for any tile: the region may be a rectangle.
            dev.wide = Some(Wide { tall: true, ..wide });
            let runs = stroke(dev, glyph)?;
            dev.wide = None;
            let (outer, source) = (dev.region.take(), dev.source.take());
            let (Some((outer, _)), Some(source)) = (outer, source) else {
                return Ok(None);
            };
            gather.outer = super::joined(gather.outer, Some(outer));
            let piece = Piece::Stroke(source);
            let own = piece.memory();
            bytes = bytes.saturating_add(own);
            pieces.push(piece);
            Ok(Some((runs, own)))
        };
        let made = self.beside(0, |dev| dev.joined_runs(glyphs, &mut part))?;
        gather.pieces = Some((pieces, bytes));
        self.gathered_area((gather, wide), made, state)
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
        let Some(at) = self
            .tiling_queue
            .iter()
            .rposition(|p| p.stroke == tiling.stroke && p.pattern == id)
        else {
            return Some(0);
        };
        let mut pending = self.tiling_queue.remove(at);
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
        // by one. A non-axis-aligned lattice does not fit the sample — it is counted up to the
        // remainder.
        let (grid, count) = match grid(tiling, &bounds, remaining, floor, nested) {
            Count::Tiles(grid, count) => (*grid, count),
            // Beyond the limit without a full count: at least the remainder + 1 is needed.
            Count::Over => {
                self.tiles_over(remaining.saturating_add(1));
                return Some(0);
            }
        };
        let over = count as u64 > remaining;
        let probe = count > 0 && pending.paint.is_none() && self.sample_fits(tiling, &grid, nested);
        if over && !probe {
            self.tiles_over(count as u64);
            return Some(0);
        }
        // The record `tiling_tt1_spacing`: TT 1/3 outside the constant spacing mode with a
        // fractional step on the device — the constant step by the standard where gs places ⌊k·s⌋.
        if count > 0
            && let Grid::Axial { x, y, .. } = &grid
            && [x, y]
                .iter()
                .any(|a| matches!(a.step, tiling::Step::Period(_)) && a.fractional)
            && tiling.tiling_type != 2
            && !floor
            && !x.constant
        {
            self.tiling_note(TILING_TT1_SPACING);
        }
        if probe {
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
                    fallback: (!over).then_some(count),
                    saved: None,
                }),
                again: None,
            });
            return Some(1);
        }
        self.spent.tiles = self.spent.tiles.saturating_add(count as u64);
        if count == 0 {
            return Some(0);
        }
        // The pixels of tiles one by one — into the page work before execution: a tile writes up to
        // its frame on the device, an overlap (`BBox` larger than the step) multiplies the writing;
        // beyond `Limits::work` — `render.limit` (`work`).
        let work = (count as u64).saturating_mul(grid.tile_pixels());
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
        self.tilings.push(Active {
            pattern: tiling.pattern.clone(),
            around: self.compose_open(),
            masks,
            region,
            source: pending.source,
            frames: None,
            grid,
            count,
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
            probe: None,
            again: None,
        });
        Some(count)
    }

    /// The acceleration by the sample raster fits the lattice (rule 7): the top pattern without a
    /// compositor, the cell resources without transparency, axis-aligned M, the tiles — the same
    /// raster with a shift (the clip — without the lattice cell), the sample raster within the
    /// limit `Limits::tile_raster`; not the rollback `tiling_raster_off` and not the gs mode.
    /// Whether the cell record fits — after the sample ([`Device::tile_leave`]).
    fn sample_fits(&self, tiling: &Tiling<'_>, grid: &Grid, nested: bool) -> bool {
        if nested
            || self.rollback.tiling_raster_off
            || self.gs_mode()
            || self.composing()
            || tiling.transparency != CellTransparency::None
            || matches!(self.target, Target::Record(_))
        {
            return false;
        }
        let Grid::Axial { x, y, .. } = grid else {
            return false;
        };
        if x.cell || y.cell || x.clip <= 0 || y.clip <= 0 {
            return false;
        }
        let planes = self.target.planes() as u64;
        // The value (2 bytes) and 'written' per plane, the coverage — per sample pixel.
        let bytes = (x.clip as u64)
            .saturating_mul(y.clip as u64)
            .saturating_mul(planes.saturating_mul(3).saturating_add(1));
        bytes <= self.limits.tile_raster
    }

    /// A refusal of the page tile limit: `more` more tiles are needed beyond those spent.
    fn tiles_over(&mut self, more: u64) {
        self.error.get_or_insert(Error::Limit {
            what: "tiles",
            need: self.spent.tiles.saturating_add(more),
            limit: self.limits.tiles,
        });
    }

    /// More cell tiles after a sample that did not fit.
    pub(super) fn tiles_again_answer(&mut self) -> Option<usize> {
        self.tilings.last_mut().and_then(|a| a.again.take())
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
        let base = match active.cell {
            Some(rect) => self.tall_part(&rect)?,
            // Not met: such a lattice keeps no source.
            None => {
                self.whole_region()?;
                let active = self.tilings.last();
                active.map_or(Area::Runs(Runs::default()), |a| (*a.region).clone())
            }
        };
        if let Some(active) = self.tilings.last_mut()
            && let Some((slot, _)) = &mut active.current
        {
            if active.cell.is_some() {
                active.bound = Some(base.outer());
            }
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
        if probing {
            let record = Target::Record(Record::new(self.target.planes(), self.target.bits()));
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
            && let Some(rect) = active.cell.or(active.bound)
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

    /// The end of the sample: the record fits (only the sets `put`) and the work of the periodic
    /// fill — within the remainder of `Limits::work` — the command 'periodic fill' instead of
    /// tiles; if not — tiles one by one with the answer [`Device::tiles_again`].
    fn probe_leave(&mut self) {
        let Some(active) = self.tilings.last_mut() else {
            return;
        };
        let Some(probe) = active.probe.take() else {
            return;
        };
        let queue = active.queue;
        self.tiling_queue.truncate(queue);
        let record = match probe.saved {
            Some(saved) => std::mem::replace(&mut self.target, saved),
            None => return,
        };
        let Target::Record(record) = record else {
            return;
        };
        if record.other {
            self.probe_fallback(probe.fallback);
            return;
        }
        let Some(active) = self.tilings.last() else {
            return;
        };
        let Grid::Axial { x, y, ks, ls, .. } = &active.grid else {
            self.tile_done();
            return;
        };
        let (x, y, ks, ls) = (*x, *y, *ks, *ls);
        let (frame, region) = (active.frame, Arc::clone(&active.region));
        let pixels = match &*region {
            Area::Rect(r) => {
                u64::try_from(i64::from(r.x1 - r.x0).max(0) * i64::from(r.y1 - r.y0).max(0))
                    .unwrap_or(u64::MAX)
            }
            Area::Runs(runs) | Area::Cut { runs, .. } => runs.count(),
        };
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
        if walk > left {
            self.probe_fallback(probe.fallback);
            return;
        }
        // Memory: the sample raster is built by each band — the raster × threads (rule 7); the tile
        // origins — one set per command, no more than the tiles of an axis and the pixels of the
        // region frame with the tile clip. In the phase B estimate — before the build.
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
        // A band row (`band.rs`, `periodic`): the window of origins (24 bytes), the sample (2) and
        // 'found' (1) per region row pixel — per thread.
        let row = u64::try_from(i64::from(outer.x1) - i64::from(outer.x0))
            .unwrap_or(0)
            .saturating_mul(std::mem::size_of::<(i64, &[i64])>() as u64 + 3);
        let sample = (x.clip as u64)
            .saturating_mul(y.clip as u64)
            .saturating_mul(planes.saturating_mul(3).saturating_add(1))
            .saturating_add(row)
            .saturating_mul(self.list.threads.max(1) as u64)
            .saturating_add(most(ks.len(), outer.x1 - outer.x0, x.clip))
            .saturating_add(most(ls.len(), outer.y1 - outer.y0, y.clip));
        let held = self.sample_memory;
        if sample > held {
            self.sample_memory = sample;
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
        let work = pixels
            .saturating_mul(planes)
            .saturating_mul(starts.0.widest(x.clip))
            .saturating_mul(starts.1.widest(y.clip))
            .saturating_add(walk);
        if work > left {
            self.sample_memory = held;
            self.probe_fallback(probe.fallback);
            return;
        }
        // The sample is kept whole at any zoom.
        self.spent.memory = self.spent.memory.max(self.memory_now());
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
            cells: record.cells,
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

    /// The sample did not fit: tiles one by one with the answer [`Device::tiles_again`] — the
    /// lattice is the same, the number `fallback` is already in the remainder of `Limits::tiles`;
    /// `None` — beyond it: the refusal `render.limit`.
    fn probe_fallback(&mut self, fallback: Option<usize>) {
        let Some(n) = fallback else {
            let count = match self.tilings.last().map(|a| &a.grid) {
                Some(Grid::Axial { ks, ls, .. }) => u64::try_from(ks.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(u64::try_from(ls.len()).unwrap_or(u64::MAX)),
                _ => u64::MAX,
            };
            self.tile_done();
            self.tiles_over(count);
            return;
        };
        // The pixels of tiles one by one — into the page work.
        let Some(work) = self
            .tilings
            .last()
            .map(|a| (n as u64).saturating_mul(a.grid.tile_pixels()))
        else {
            return;
        };
        let need = self.spent.work.saturating_add(work);
        if need > self.limits.work {
            self.tile_done();
            self.error.get_or_insert(Error::Limit {
                what: "work",
                need,
                limit: self.limits.work,
            });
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

/// The tile `index` and its base: for an axis-aligned one — the region ∩ tile frame, the frame
/// shift; for a non-axis-aligned one — the region, the shift of the pattern frame (the `BBox` clip
/// is set by the interpreter).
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
            alpha: None,
        };
        active.current = Some((Arc::new(Area::Rect(rect)), (0, 0)));
        active.cell = Some(rect);
        active.bound = Some(rect);
        active.joints = [x, y].map(|axis| axis.may_lose().map(|pixel| (pixel, 0.0)));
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
        Grid::Free {
            matrix,
            xstep,
            ystep,
            by_i,
            walk,
            frame: cell,
            ..
        } => {
            let (outer, inner) = walk.at(index)?;
            let (i, j) = if *by_i {
                (outer, inner)
            } else {
                (inner, outer)
            };
            let shift = Matrix::new([1.0, 0.0, 0.0, 1.0, i as f64 * *xstep, j as f64 * *ystep]);
            let offset = (i32::try_from(frame.0).ok()?, i32::try_from(frame.1).ok()?);
            let tile = Tile {
                ctm: shift.then(matrix),
                offset,
                bbox_clip: true,
                alpha: active.cell_alpha,
            };
            active.joints = [None; 2];
            active.cell = None;
            // The `BBox` clip of the interpreter lies in the cell frame; a pixel of margin for the
            // rounding of the origin.
            let [.., e, f] = tile.ctm.gs.map(f64::from);
            let [x0, y0, x1, y1] = *cell;
            let low = |v: f64, by: i32| (v.floor() as i32).saturating_add(by).saturating_sub(1);
            let high = |v: f64, by: i32| (v.ceil() as i32).saturating_add(by).saturating_add(1);
            let rect = PixelRect {
                x0: low(x0 + e, offset.0),
                y0: low(y0 + f, offset.1),
                x1: high(x1 + e, offset.0),
                y1: high(y1 + f, offset.1),
            };
            active.bound = Some(active.region.outer().intersect(&rect));
            // A cut region holds the rows of every tile that meets H (`Device::tiling_rows`).
            let base = match active.region.holds((rect.y0, rect.y1)) {
                true => Arc::clone(&active.region),
                false => Arc::new(Area::Runs(Runs::default())),
            };
            (tile, base)
        }
    };
    active.current = Some((base, tile.offset));
    Some(tile)
}

/// The frame of the tile of the numbers `k`, `l` on the device.
fn tile_rect(x: &Axis, y: &Axis, (k, l): (i64, i64), frame: (i64, i64)) -> PixelRect {
    let ((x0, x1), (y0, y1)) = (x.span(k), y.span(l));
    let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    PixelRect {
        x0: clamp(frame.0.saturating_add(x0)),
        y0: clamp(frame.1.saturating_add(y0)),
        x1: clamp(frame.0.saturating_add(x1)),
        y1: clamp(frame.1.saturating_add(y1)),
    }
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
        Grid::Free { .. } => {
            let b = &tiling.bbox;
            (b.right - b.left) > tiling.xstep.abs() || (b.top - b.bottom) > tiling.ystep.abs()
        }
    }
}

/// The pattern lattice over the region frame `bounds` (in the pattern drawing frame) and the number
/// of tiles. A non-axis-aligned one beyond `remaining` — [`Count::Over`]; an axis-aligned one —
/// without a limit (the acceleration flag, rule 8), beyond [`MAX_LINES`] lines — [`Count::Over`].
fn grid(
    tiling: &Tiling<'_>,
    bounds: &PixelRect,
    remaining: u64,
    floor: bool,
    nested: bool,
) -> Count {
    let empty = Count::Tiles(
        Box::new(Grid::Free {
            matrix: tiling.matrix,
            xstep: tiling.xstep,
            ystep: tiling.ystep,
            by_i: true,
            walk: Walk::empty(),
            pixels: 0,
            frame: [0.0; 4],
        }),
        0,
    );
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
    free(tiling, bounds, remaining).unwrap_or(empty)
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
        if !below(lines, MAX_LINES as f64) {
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

/// Rotation and skew (rule 3, the last item; the order — step 0, item 3): the tiles whose frame on
/// the device (with a margin of a pixel) touches the region frame; the outer loop — over i, if xx ≠
/// 0 and yy ≠ 0 in M, otherwise over j; the outer one — in the direction of growth of the x of the
/// tile on the device, the inner one — of the growth of y.
///
/// The lattice, the count and the order are in device space (in the pattern drawing frame): the
/// matrix pattern → device is the gs chain (`Matrix::gs`, started from the device matrix; the tile
/// cell is drawn with it too), not the exact `Matrix::exact` — that one is started from the user
/// space of the page, and the tile count would grow as ppi².
fn free(tiling: &Tiling<'_>, bounds: &PixelRect, remaining: u64) -> Option<Count> {
    let [a, b, c, d, e, f] = tiling.matrix.gs.map(f64::from);
    let bb = &tiling.bbox;
    let corners = [
        (bb.left, bb.bottom),
        (bb.right, bb.bottom),
        (bb.right, bb.top),
        (bb.left, bb.top),
    ]
    .map(|(u, v)| (a * u + c * v + e, b * u + d * v + f));
    let (mut bx0, mut bx1, mut by0, mut by1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for (x, y) in corners {
        bx0 = bx0.min(x);
        bx1 = bx1.max(x);
        by0 = by0.min(y);
        by1 = by1.max(y);
    }
    if !(bx1 > bx0 && by1 > by0) || !(bx0.is_finite() && by0.is_finite()) {
        return None;
    }
    let side = |lo: f64, hi: f64| (hi.ceil() - lo.floor() + 1.0).min(u64::MAX as f64) as u64;
    let pixels = side(bx0, bx1).saturating_mul(side(by0, by1));
    // The shift of the tile (i, j) on the device — i·u + j·v; the tile touches the frame if the
    // shift is in the open rectangle q.
    let u = (tiling.xstep * a, tiling.xstep * b);
    let v = (tiling.ystep * c, tiling.ystep * d);
    let q = (
        f64::from(bounds.x0) - 1.0 - bx1,
        f64::from(bounds.x1) + 1.0 - bx0,
        f64::from(bounds.y0) - 1.0 - by1,
        f64::from(bounds.y1) + 1.0 - by0,
    );
    let by_i = tiling.matrix.gs[0] != 0.0 && tiling.matrix.gs[3] != 0.0;
    let (o, w) = if by_i { (u, v) } else { (v, u) };
    let det = o.0 * w.1 - o.1 * w.0;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let outer_of = |dx: f64, dy: f64| (w.1 * dx - w.0 * dy) / det;
    let outs = [(q.0, q.2), (q.1, q.2), (q.1, q.3), (q.0, q.3)].map(|(x, y)| outer_of(x, y));
    let lo = outs.iter().copied().fold(f64::MAX, f64::min).floor();
    let hi = outs.iter().copied().fold(f64::MIN, f64::max).ceil();
    if !below(hi - lo, MAX_LINES as f64) {
        return Some(Count::Over);
    }
    let walk = Walk {
        lo: lo as i64,
        hi: hi as i64,
        outer_rising: o.0 > 0.0 || (o.0 == 0.0 && o.1 >= 0.0),
        inner_rising: w.1 > 0.0 || (w.1 == 0.0 && w.0 >= 0.0),
        o,
        w,
        q,
        current: None,
        next: 0,
    };
    // The tile count — by a pass over the columns without storing; beyond `remaining` — a limit.
    let mut count: u64 = 0;
    for n in 0..=(walk.hi - walk.lo) {
        let Some((_, inner)) = (match walk.column(n) {
            Ok(found) => found,
            Err(Over) => return Some(Count::Over),
        }) else {
            continue;
        };
        count = count.checked_add(u64::try_from(inner.len()).ok()?)?;
        if count > remaining {
            return Some(Count::Over);
        }
    }
    let count = usize::try_from(count).ok()?;
    Some(Count::Tiles(
        Box::new(Grid::Free {
            matrix: tiling.matrix,
            xstep: tiling.xstep,
            ystep: tiling.ystep,
            by_i,
            walk,
            pixels,
            frame: [bx0 - e, by0 - f, bx1 - e, by1 - f],
        }),
        count,
    ))
}

/// A column longer than [`MAX_LINES`]: a limit without enumeration.
struct Over;

/// The inner numbers w of the column `outer`: outer·o + w·w' — in the open rectangle q.
fn inner_range(
    outer: f64,
    o: (f64, f64),
    w: (f64, f64),
    q: (f64, f64, f64, f64),
) -> Result<Option<(i64, i64)>, Over> {
    let mut lo = f64::MIN;
    let mut hi = f64::MAX;
    for (base, step, from, to) in [(outer * o.0, w.0, q.0, q.1), (outer * o.1, w.1, q.2, q.3)] {
        if step == 0.0 {
            if !(base > from && base < to) {
                return Ok(None);
            }
            continue;
        }
        let (p, r) = ((from - base) / step, (to - base) / step);
        lo = lo.max(p.min(r));
        hi = hi.min(p.max(r));
    }
    let first = lo.floor() + 1.0;
    let last = hi.ceil() - 1.0;
    if !matches!(
        first.partial_cmp(&last),
        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
    ) {
        return Ok(None);
    }
    if !below(last - first, MAX_LINES as f64) {
        return Err(Over);
    }
    Ok(Some((first as i64, last as i64)))
}

/// `value < limit`; `NaN` — no (a lattice without finite numbers — a limit or empty).
fn below(value: f64, limit: f64) -> bool {
    value.partial_cmp(&limit) == Some(std::cmp::Ordering::Less)
}
