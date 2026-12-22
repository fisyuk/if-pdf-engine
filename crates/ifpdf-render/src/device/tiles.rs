//! Tiling patterns on the device (brief S1-49, part 3, rules 1, 3, 4, 8). Drawing with a pattern
//! puts its region (path ∩ clip, the stroke area) into the queue; the interpreter, executing the
//! cell, asks for the number of tiles ([`Device::tiles_begin`]) and then for each
//! ([`Device::tile_at`]). The lattice — [`crate::tiling`] (axis-aligned M) or exact shifts through
//! M (rotation and skew). A tile is executed with the base region 'region ∩ tile frame' and an
//! integer shift of paths and images ([`Device::offset`]); a nested pattern is the next stack
//! level, its frame is the tile frame of the outer one.

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_content::{CellTransparency, GState, Matrix, Tile, Tiling};
use ifpdf_model::{ObjId, Object, Value};
use ifpdf_raster::{Area, PixelRect, Runs};

use super::Device;
use super::compose::{self, FsGroup, FsSpec, TilesGroup, TilesPaint};
use crate::list::{Periodic, Record, Target};
use crate::tiling::{self, Axis, AxisIn, MAX_LINES, Mode};
use crate::{Bits, Error};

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
    /// The drawing state has a soft mask.
    masked: bool,
    /// A fill under transparency: the implicit group it opens if a late stroke follows
    /// (`Tiling::then_stroke`; brief S1-85, R3), and the fill's area under a mask.
    fs: Option<Box<(FsSpec, Option<Runs>)>>,
}

/// The implicit group of `B`, `b`, `Tr` 2, 6 with a tiling part, open across events (brief
/// S1-85, R3): the fill cell, the late stroke (`late_stroke` of `ifpdf-content`) and the
/// stroke cell paint inside it. The interpreter sends a part's events in this order: the
/// paint, the path operator's own `operator` event, the fill cell (`tiles` with
/// `then_stroke`), the late stroke's paint, the stroke cell. Any other event at the
/// operator's depth of tiling cells (`operator`, `paint`, `tiles`, `enter`, `leave`), the
/// end of the last part's cell, or the end of the page closes it.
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
    /// the gs cell raster (S3 of the diff review of part 3: a shading in a cell is built in it, not
    /// in the region).
    cell: Option<PixelRect>,
    /// The frame on the device that holds all the current tile paints ([`Device::tile_bound`]).
    bound: Option<PixelRect>,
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
/// the limit ends a page of endless walks in about the time it ends any other. Measured (S1-243,
/// release build): an element takes 50 to 650 ns, the longer dictionaries the less (13 ns in one of
/// 60 keys); a unit of fills, rectangles and image samples 15 to 90 ns.
const WALK_WORK: u64 = 8;

/// The transparency signs of the cells an image was drawn in ([`Device::cell_as_page`]).
pub(super) struct CellSigns {
    /// The limits of one walk; `None`: transparency is off (`Force::opaque`), no cell has a sign.
    limits: Option<ifpdf_content::Limits>,
    /// By what the walk starts from and whether it looks for a blend mode.
    known: BTreeMap<(Holder, bool), bool>,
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
        }
    }
}

/// The cell sample (brief S1-49, part 3, rule 7): the cell is executed once in the tile frame — [0,
/// `x.clip`) × [0, `y.clip`), shift 0, — its record goes into [`Record`], not into the list. If it
/// fits — one 'periodic fill' command; if not — tiles one by one.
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

/// The columns of a non-axis-aligned lattice — one at a time, without storing (S2 of the diff
/// review of part 3: the column list grew to 2²⁶ × 40 bytes outside `Limits::memory`): a tile by
/// number — by a cursor from the current column forward (tiles are executed in order), a number
/// below the start of the column — from the first column.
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

/// A `pdf.by_standard` record of the kind `tiling_tt1_spacing` (brief S1-49, part 3; the rollback
/// flag of the same name).
pub(crate) const TILING_TT1_SPACING: &str = "tiling pattern TilingType 1 or 3 with a BBox that differs from the step by more than 0.5 pixel: by the standard (ISO 32000-1 §8.7.3.1, Table 75: the step is constant and a multiple of a pixel) tiles are placed at round(step) pixels";

/// A `pdf.by_standard` record of the kind `tiling_overlap_alpha` (brief S1-49, part 3; coordinator
/// decision V2): pattern resources without transparency (class A) or only with `/BM` (class C); the
/// blend mode of the painting is not Normal — measurement of step 10 (`measurements.md`).
pub(crate) const TILING_OVERLAP_ALPHA: &str = "tiling pattern under transparency, pattern resources without ca, CA and /SMask: by the standard (ISO 32000-2 §11.6.7, §8.7.3.1) all tiles are one implicit group with ca or CA and the painting blend mode";

/// A `pdf.by_standard` record of the kind `tiling_inherit_alpha` (brief S1-49, part 3): the pattern
/// resources contain transparency (class B); the blend mode of the painting is not Normal —
/// measurement of step 10 (`measurements.md`).
pub(crate) const TILING_INHERIT_ALPHA: &str = "tiling pattern under transparency, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7) a cell starts with ca = CA = 1, tiles are composed with the painting blend mode";

/// A `pdf.by_standard` record without a gs mode rule (brief S1-49, part 3, step 10; coordinator
/// decision at step 9, item 2): a PaintType 2 pattern with transparency in the resources (class B).
/// ISO 32000-2 §11.6.7 (last paragraph) does not forbid transparency parameters in the cell state
/// of an uncoloured pattern; gs 10.08 without the compositor does not draw such a fill, under the
/// compositor it draws it differently (measurement of step 10, `measurements.md`).
pub(crate) const TILING_UNCOLORED_ALPHA: &str = "tiling pattern PaintType 2, ca, CA or /SMask in the pattern resources: by the standard (ISO 32000-2 §11.6.7, §8.7.3.3) a cell of an uncoloured pattern is drawn with this transparency";

/// A `pdf.by_standard` record without a gs mode rule (brief S1-49, part 3, step 10; coordinator
/// decision at step 9, item 2): a stencil mask (`ImageMask`) painted with a tiling pattern with
/// transparency in the resources (class B), at 16 bits. The composition formulas (ISO 32000-2
/// §11.3, §11.6.7) do not depend on the bit depth; gs 10.08 at 8 bits (`tiffsep`) follows them, and
/// at 16 bits (`psdcmyk16`) gives something else — |Δ| up to 0.5 of the scale (measurement of step
/// 10, `measurements.md`).
pub(crate) const TILING_STENCIL16_ALPHA: &str = "stencil mask painted with a tiling pattern with ca, CA or /SMask in the pattern resources, 16 bits: by the standard (ISO 32000-2 §11.3, §11.6.7) the same formulas as on 8 bits";

/// What gs does with tiles under the compositor where the standard orders one group with the cell
/// at `ca` = `CA` = 1 (step 0, item 4: `measurements.md`, 'Predicate').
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
    /// transparent one by the sign of the page ([`crate::gs_compositor`]) in its own resources
    /// (S1-243, `s243_img`). Without a compositor (`-dNOTRANSPARENCY` too) no cell does. `blend`:
    /// a blend mode is among its signs. What a walk read is work of the page ([`WALK_WORK`]).
    pub(crate) fn cell_as_page(&mut self, blend: bool) -> Result<bool, Error> {
        if !self.composing() {
            return Ok(false);
        }
        let (Some(active), Some(limits)) = (self.tilings.last(), self.cell_signs.limits) else {
            return Ok(false);
        };
        let pattern = &active.pattern;
        let shared = pattern
            .dict()
            .and_then(|dict| dict.get(b"Resources"))
            .and_then(Object::as_ref_id);
        let holder = shared
            .map(Holder::Resources)
            .or_else(|| pattern.id().map(Holder::Pattern));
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
        let mut paint = self.composing().then(|| TilesPaint::of(state, stroke));
        let next = self.fs_next.take();
        let mut fs = None;
        let mut overlap = None;
        let depth = self.tilings_depth();
        match self.fs_open.last_mut() {
            // A part of an open implicit group (brief S1-85, R2): its inner look.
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
                    let spec = spec.with_drawn(&compose::rect_of(&region));
                    fs = Some(Box::new((spec, Some(region.clone()))));
                }
            }
        }
        if let Some(fill) = overlap
            && let Err(error) = self.fill_stroke_overlap(&[&fill, &region])
        {
            self.error.get_or_insert(error);
        }
        let region = match region.as_rect() {
            Some(rect) => Area::Rect(rect),
            None => Area::Runs(region),
        };
        self.tiling_queue.push(Pending {
            stroke,
            pattern,
            region: Arc::new(region),
            paint,
            stencil: false,
            masked: state.soft_mask.is_some(),
            fs,
        });
    }

    /// The open implicit group at this depth of tiling cells (brief S1-85, R3).
    /// S1-276 D1: an implicit group of a `B`, `b`, `Tr` 2, 6 with a tiling part is open: its
    /// close waits for the next paint ([`Device::fs_paint`]), so no paint is culled.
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
    /// region is what an ordinary fill would paint; brief S1-49, part 3): the painting of parts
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
        let full = std::mem::take(parts);
        let merged = self.union_counted(&full)?;
        if let Some(parts) = self.tiling_parts.as_mut() {
            parts.push(merged);
        }
        Ok(())
    }

    /// A segment [x0, x1) of row `y` into the collection (a stencil): they are accumulated by
    /// [`SPANS`], then — a region part through the bitmap of their frame.
    pub(crate) fn tiling_span(&mut self, y: i32, x0: i32, x1: i32) -> Result<(), Error> {
        if x0 >= x1 || self.tiling_parts.is_none() {
            return Ok(());
        }
        self.tiling_spans.push([y, x0, x1]);
        if self.tiling_spans.len() < SPANS {
            return Ok(());
        }
        self.tiling_spans_flush()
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

    /// The end of the collection without the tile queue: the union of the parts — the region of a
    /// text fill by a shading pattern (brief S1-73 P2, T1).
    pub(crate) fn tiling_collect_take(&mut self) -> Result<Runs, Error> {
        let flushed = self.tiling_spans_flush();
        let parts = self.tiling_parts.take().unwrap_or_default();
        flushed?;
        match parts.as_slice() {
            [] => Ok(Runs::default()),
            _ => self.union_counted(&parts),
        }
    }

    /// The number of tiles of drawing with the pattern `tiling` in the order of rule 4 (also in a
    /// 'draft': it draws the ready tiles). Beyond the remainder of `Limits::tiles` — the refusal
    /// `render.limit` (`tiles`) before the execution of tiles and without building the lattice: a
    /// device error, 0 tiles, the run stops at the next event (coordinator decision at step 8, item
    /// 2).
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
        // stroke are one implicit group (ISO 32000-2 §11.7.4.4; brief S1-85, R1–R3). It opens
        // before the fill's tiles (also for an empty region or no tiles: the stroke is to come)
        // and stays open until the late stroke and its cell.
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
        // remainder (S2 of the diff review of part 3).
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
                grid,
                count: 1,
                frame,
                queue: self.tiling_queue.len(),
                base: Arc::clone(&self.base),
                offset: self.offset,
                current: None,
                cell: None,
                bound: None,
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
        // The pixels of tiles one by one — into the page work before execution (Sr3 of the diff
        // review of part 3): a tile writes up to its frame on the device, an overlap (`BBox` larger
        // than the step) multiplies the writing; beyond `Limits::work` — `render.limit` (`work`).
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
            // text of `tiling_overlap_alpha` names its resources (S1-280 P3 M6.1).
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
            grid,
            count,
            frame,
            queue: self.tiling_queue.len(),
            base: Arc::clone(&self.base),
            offset: self.offset,
            current: None,
            cell: None,
            bound: None,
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
        // C also starts with the `ca`, `CA` of the first drawing, so they apply twice (S1-280 P3
        // M6.1, measure `m6_tile`: `c_m`, `b_m`). Another mode under a mask is not measured.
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
        if tile.is_none() && index + 1 >= active.count {
            // The last tile is not executed: there will be no exit from it.
            self.tile_done();
        }
        tile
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
            Area::Runs(runs) => runs.count(),
        };
        let planes = self.target.planes() as u64;
        // The work of the periodic fill (coordinator decision on the security check, item 1) —
        // before the build and before the command: a pass over the tiles along the axes for the
        // origins, then the pixels of the region × planes × sample offsets in x × in y (the search
        // for the tile drawn last). Beyond the remainder of `Limits::work` — tiles one by one,
        // where the limit `Limits::tiles` applies.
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
        // The pixels of tiles one by one — into the page work (Sr3 of the diff review of part 3).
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
        // The last tiles of an open implicit group's cell (brief S1-85, R3).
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
        return Some(tile);
    }
    let (tile, base) = match &mut active.grid {
        Grid::Axial { x, y, ks, ls, swap } => {
            let per = ls.len();
            let n = i64::try_from(index).ok()?;
            let (k, l) = (ks.at(n / per), ls.at(n % per));
            let (x0, x1) = x.span(k);
            let (y0, y1) = y.span(l);
            let ox = frame.0.checked_add(x.start)?.checked_add(x.offset(k))?;
            let oy = frame.1.checked_add(y.start)?.checked_add(y.offset(l))?;
            let offset = (i32::try_from(ox).ok()?, i32::try_from(oy).ok()?);
            let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            let rect = PixelRect {
                x0: clamp(frame.0.saturating_add(x0)),
                y0: clamp(frame.1.saturating_add(y0)),
                x1: clamp(frame.0.saturating_add(x1)),
                y1: clamp(frame.1.saturating_add(y1)),
            };
            let base = match &*active.region {
                Area::Rect(r) => Area::Rect(r.intersect(&rect)),
                Area::Runs(runs) => Area::Runs(runs.clip_rect(&rect)),
            };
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
            active.cell = None;
            // The `BBox` clip of the interpreter lies in the cell frame; a pixel of margin for the
            // rounding of the origin.
            let [.., e, f] = tile.ctm.gs.map(f64::from);
            let [x0, y0, x1, y1] = *cell;
            let low = |v: f64, by: i32| (v.floor() as i32).saturating_add(by).saturating_sub(1);
            let high = |v: f64, by: i32| (v.ceil() as i32).saturating_add(by).saturating_add(1);
            active.bound = Some(active.region.outer().intersect(&PixelRect {
                x0: low(x0 + e, offset.0),
                y0: low(y0 + f, offset.1),
                x1: high(x1 + e, offset.0),
                y1: high(y1 + f, offset.1),
            }));
            (tile, Arc::clone(&active.region))
        }
    };
    active.current = Some((base, tile.offset));
    Some(tile)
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
    // An empty axis — the cell draws nothing; a lattice beyond 2³¹ px (S1 of the diff review of
    // part 3) — a limit without enumeration. Both — before the integer origins of the axes: in the
    // constant spacing mode they overflowed `i64` (N1 of the repeat review).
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
