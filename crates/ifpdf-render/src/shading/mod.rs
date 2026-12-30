//! Shadings: dictionary parsing (§2), the region and the fill rectangle (§3), the colour (§4.1,
//! R5), patch division (§6), axial (§7) and radial (§8) shading; `sh` and a fill with a shading
//! pattern; gs complaints — a refusal (R8).

mod axial;
mod batch;
mod color;
mod cover;
mod fill;
mod func;
mod mesh;
mod num;
mod patch;
mod quiet;
mod radial;
mod record;

use std::collections::BTreeMap;
use std::sync::Arc;

use ifpdf_color::function::Function;
use ifpdf_color::{Painted, intent_of};
use ifpdf_content::{Clip, ColorSpace, FillRule, GState, Paint, PatternRef, Segment, Src};
use ifpdf_model::{Chain, Document, Object, Value};
use ifpdf_raster::clip::{Chains, Shape, Start, clip, start};
use ifpdf_raster::{Area, Coverage, Fill, Path, PixelRect, Rule};

pub use patch::SHADE_DEPTH;
pub(crate) use quiet::quiet;

use crate::Error;
use crate::census::Refused;
use crate::device::Device;
use crate::device::areas::Tally;
use crate::device::tiles::{Built, Source};
use color::{Colors, Funcs};
use fill::Canvas;
pub(crate) use num::Ramp;
use patch::Filler;
pub(crate) use record::Kept;
use record::{Facts, Left, Run};

/// The shadings of the page: the `sh` spaces by address, refusals and warnings.
pub(crate) struct Page {
    /// The device matrix of the page (`Geometry::device`, `f32` values): the exact chain of a type
    /// 1 shading ends with it (`ctm.exact` starts at the default user space).
    pub(crate) device: [f64; 6],
    /// The space of an `sh` event — by the address of its `ColorSpace` in the run cache (lives the
    /// whole run): the colour conversion cache by the `Arc` address.
    spaces: BTreeMap<usize, Arc<ColorSpace>>,
    /// The gs complaints (R8): kinds for the refusal and `pdf.gs_repair`.
    pub(crate) repairs: Vec<String>,
    /// The R11 branches in the ordinary mode.
    pub(crate) refused: Vec<Refused>,
    /// Warnings: code and text.
    pub(crate) warnings: Vec<(&'static str, String)>,
    /// Pieces per page (`shade_pieces`).
    pub(crate) pieces: u64,
    /// The decompressed meshes of the page (R13).
    meshes: Meshes,
    /// The draw in hand, whose record is kept.
    put: Option<record::Put>,
    /// Whether a span of the draw answered from its record leaves the frame of its group.
    leaves: bool,
    /// The record of the paint in hand (`sh` or a shading pattern's), its note aside; set and
    /// taken by the device around the paint.
    pub(crate) at: Option<ifpdf_model::Omitted>,
    /// The paint in hand reached the shading's draw or its checks: the device runs the checks
    /// at the paint's end otherwise.
    pub(crate) reached: bool,
    /// The paint's record, the first site's: one per paint.
    pub(crate) born: Option<ifpdf_model::Omitted>,
    /// The notes, (code, text), of the repairs the paint in hand is drawn with ([`Page::mend`],
    /// [`Page::mend_as`]).
    pub(crate) mended: Vec<(&'static str, String)>,
}

impl Page {
    /// The shadings of a page drawn with the device matrix `device`.
    pub(crate) fn new(device: [f64; 6]) -> Page {
        Page {
            device,
            spaces: BTreeMap::new(),
            repairs: Vec::new(),
            refused: Vec::new(),
            warnings: Vec::new(),
            pieces: 0,
            meshes: Meshes::default(),
            put: None,
            leaves: false,
            at: None,
            born: None,
            mended: Vec::new(),
            reached: false,
        }
    }

    /// The paint in hand left out, `reason` `shading`, with the note (`code`, `text`).
    fn omit(&mut self, code: &'static str, text: &str) {
        if self.born.is_none()
            && let Some(at) = &self.at
        {
            self.born = Some(ifpdf_model::Omitted {
                reason: "shading",
                code,
                clause: ifpdf_content::clause_of(text),
                text: text.to_string(),
                ..at.clone()
            });
        }
    }

    /// The paint in hand left out for `reason` with the note (`code`, `text`).
    pub(crate) fn omit_as(&mut self, reason: &'static str, code: &'static str, text: String) {
        if self.born.is_none()
            && let Some(at) = &self.at
        {
            self.born = Some(ifpdf_model::Omitted {
                reason,
                code,
                clause: ifpdf_content::clause_of(&text),
                text,
                ..at.clone()
            });
        }
    }

    /// A note that leaves the shading out, with its record.
    fn refuse(&mut self, code: &'static str, text: String) {
        self.omit(code, &text);
        self.warn(code, text);
    }

    /// A gs complaint that leaves the shading out, with its record (the note names the clause of
    /// the shading dictionaries, ISO 32000-2 8.7.4.3, where it names none); the page is refused
    /// only under the stop variant (`render_page`).
    fn refuse_repair(&mut self, kind: String) {
        let kind = match ifpdf_content::clause_of(&kind) {
            Some(_) => kind,
            None => format!("{kind} (ISO 32000-2 8.7.4.3)"),
        };
        self.omit("pdf.gs_repair", &kind);
        self.repair(kind);
    }
}

/// The records of the page mesh cache and their bytes (R13; a record larger than the budget is not
/// cached).
const MESH_ENTRIES: usize = 16;
const MESH_BYTES: u64 = 64 << 20;

/// The cache of decompressed mesh streams of the page (R13): the key — the range of the stream data
/// in the file (each stream has its own), the eviction — of the long unneeded ones by the access
/// counter (deterministic), the memory — in the page estimate ([`Page::memory`]).
#[derive(Default)]
struct Meshes {
    entries: Vec<(std::ops::Range<usize>, Arc<Vec<u8>>, u64)>,
    tick: u64,
    memory: u64,
}

impl Meshes {
    fn get(&mut self, key: &std::ops::Range<usize>) -> Option<Arc<Vec<u8>>> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.iter_mut().find(|e| e.0 == *key)?;
        entry.2 = tick;
        Some(Arc::clone(&entry.1))
    }

    fn insert(&mut self, key: std::ops::Range<usize>, data: Arc<Vec<u8>>) {
        let size = data.len() as u64;
        if size > MESH_BYTES {
            return;
        }
        self.tick += 1;
        self.memory += size;
        self.entries.push((key, data, self.tick));
        while self.entries.len() > MESH_ENTRIES || self.memory > MESH_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.2)
                .map(|(i, _)| i)
            else {
                break;
            };
            let old = self.entries.swap_remove(oldest);
            self.memory -= old.1.len() as u64;
        }
    }
}

impl Page {
    /// The memory of the page shadings: the cache of decompressed meshes (R13).
    pub(crate) fn memory(&self) -> u64 {
        self.meshes.memory
    }

    fn space(&mut self, space: &ColorSpace) -> Arc<ColorSpace> {
        let key = std::ptr::from_ref(space) as usize;
        Arc::clone(
            self.spaces
                .entry(key)
                .or_insert_with(|| Arc::new(space.clone())),
        )
    }

    /// A gs complaint on a shading drawn as far as its data go: the paint's repair, which the
    /// device takes at the paint's end.
    fn mend(&mut self, kind: String) {
        self.mended_with(crate::GS_REPAIR, &kind);
        self.repair(kind);
    }

    /// A broken value of the dictionary read by its rule: the note (`code`, `text`) and the repair
    /// of the paint in hand, whether or not the page already has the note. No refusal under the
    /// stop variant ([`Page::repairs`]).
    fn mend_as(&mut self, code: &'static str, text: String) {
        self.mended_with(code, &text);
        self.warn(code, text);
    }

    /// The repair (`code`, `text`) of the paint in hand, once.
    fn mended_with(&mut self, code: &'static str, text: &str) {
        if self.at.is_some() && !self.mended.iter().any(|(c, t)| *c == code && t == text) {
            self.mended.push((code, text.to_string()));
        }
    }

    fn repair(&mut self, kind: String) {
        if !self.repairs.contains(&kind) {
            self.repairs.push(kind);
        }
    }

    /// A note of the page, once per code and text.
    pub(crate) fn warn(&mut self, code: &'static str, text: String) {
        if !self.warnings.iter().any(|(c, t)| *c == code && *t == text) {
            self.warnings.push((code, text));
        }
    }

    /// The page's repairs and warnings so far, taken off it.
    pub(crate) fn lift_notes(&mut self) -> Lifted {
        Lifted {
            repairs: std::mem::take(&mut self.repairs),
            warnings: std::mem::take(&mut self.warnings),
        }
    }

    /// Adds the notes of `more` as their objects would.
    pub(crate) fn join_notes(&mut self, more: &Lifted) {
        for kind in &more.repairs {
            self.repair(kind.clone());
        }
        for (code, text) in &more.warnings {
            self.warn(code, text.clone());
        }
    }

    /// The warnings to issue.
    pub(crate) fn take_warnings(&mut self) -> Vec<(&'static str, String)> {
        std::mem::take(&mut self.warnings)
    }
}

/// The notes of shadings lifted off a page ([`Page::lift_notes`]).
#[derive(Default)]
pub(crate) struct Lifted {
    pub(crate) repairs: Vec<String>,
    pub(crate) warnings: Vec<(&'static str, String)>,
}

/// What is drawn and where.
struct Target<'s> {
    region: Region,
    /// What a region that holds H's rows alone is built from, for the clip by the `/BBox`.
    from: Option<BuiltFrom>,
    /// The shading space → the device (`f32`, the gs chain).
    matrix: [f32; 6],
    /// The same matrix as a whole: type 1 prepends its own `/Matrix` to it (§9 item 1).
    full: ifpdf_content::Matrix,
    background: bool,
    smoothness: Option<f64>,
    flatness: f64,
    overprint: bool,
    state: &'s GState<'s>,
    /// The basis of the shading state — the source of the intent: for `sh` — the current state, for
    /// a shading pattern — the start of the frame where the pattern is set as a colour
    /// ([`PatternRef::start`]; ISO 32000-2 §8.7.4.1 Table 75, §11.6.7).
    ///
    base: &'s GState<'s>,
    /// A fill with a shading pattern (for `sh` — no): a 'by the standard' record in the compositor
    /// shading group, if gs draws differently there — loses overprint or clips by the group frame
    /// `frame` what the shading itself draws.
    pattern: bool,
    frame: Option<PixelRect>,
    /// `sh` in a cell of a tiling pattern of an axis-aligned lattice — the cell raster.
    ///
    cell: Option<Cell>,
    /// The layout frame `R` (§3.2) instead of the outer frame of the region: for a text stroke with
    /// a shading pattern — the region of the whole showing, although it is painted per glyph.
    ///
    layout: Option<PixelRect>,
    /// The pattern paints a stroke: under the compositor alpha `CA` and the flag `OP`.
    ///
    stroke: bool,
}

/// What the region is built from.
enum BuiltFrom {
    /// For `sh`: the clip.
    Clip(Arc<Clip>),
    /// For a pattern: what it paints, and H's rows of a fill whose pixels are not built yet.
    Source(Box<Source>, ifpdf_raster::Rows),
}

/// The area a shading draws in.
enum Region {
    Area(Arc<Area>),
    /// The draw misses the window and is answered from its record.
    Kept(Arc<Kept>),
}

/// The tiling pattern cell raster for `sh`: gs draws the cell once in its raster and lays it out by
/// tiles — a shading in a cell is built in the raster coordinates (a matrix without a shift, `R` —
/// the cell clip ∩ the tile frame, not the pattern drawing region), the pixels are written by a
/// whole-tile shift with the region mask. So all tiles have one shading layout, and a tile cut by
/// the edge of the region does not build it anew by its remainder.
///
struct Cell {
    /// The cell clip ∩ the tile frame — on the device.
    area: Arc<Area>,
    /// The origin of the cell raster on the device ([`Device::offset`]).
    shift: (i32, i32),
}

/// The shading matrix with the pattern tile shift by a whole number of pixels: the addition to the
/// translation — exact in `f64`, in `f32` — with rounding at |X| ≥ 2¹⁵ px. So — a fill with a
/// shading pattern in a cell and `sh` in a cell of a non-axis-aligned lattice; `sh` in a cell of an
/// axis-aligned one — by the cell raster ([`Cell`]).
fn shifted(matrix: &ifpdf_content::Matrix, offset: (i32, i32)) -> ifpdf_content::Matrix {
    if offset == (0, 0) {
        return *matrix;
    }
    let (dx, dy) = (f64::from(offset.0), f64::from(offset.1));
    let mut out = *matrix;
    out.exact[4] += dx;
    out.exact[5] += dy;
    out.gs[4] = (f64::from(out.gs[4]) + dx) as f32;
    out.gs[5] = (f64::from(out.gs[5]) + dy) as f32;
    out
}

/// `sh` (§3.1): the region — the current clip, the matrix — CTM, `Background` is not drawn.
pub(crate) fn sh(
    dev: &mut Device<'_>,
    paint: &Paint<'_>,
    shading: &Value,
    space: &ColorSpace,
) -> Result<(), Error> {
    let state = paint.state;
    // A fact reader of the clip (its emptiness, the layout rectangle).
    let area = dev.clip_of(&state.clip)?;
    let area = dev.glyph_cut(area);
    if area.is_empty() {
        // The checks that leave the shading out run before this return.
        return check(dev, shading, Arc::new(space.clone()));
    }
    let region = match record::begin(dev, state) {
        Some(kept) => Region::Kept(kept),
        None => Region::Area(area),
    };
    let space = dev.shading.space(space);
    let cell = match dev.tile_cell() {
        Some(rect) => {
            let over = dev.area_over(&state.clip, Arc::new(Area::Rect(rect)))?;
            Some(Cell {
                area: dev.glyph_cut(over),
                shift: dev.offset(),
            })
        }
        None => None,
    };
    let full = if cell.is_some() {
        state.ctm
    } else {
        shifted(&state.ctm, dev.offset())
    };
    let target = Target {
        region,
        from: Some(BuiltFrom::Clip(Arc::clone(&state.clip))),
        matrix: full.gs,
        full,
        background: false,
        smoothness: state.smoothness,
        flatness: state.flatness,
        overprint: state.overprint.fill,
        state,
        base: state,
        pattern: false,
        frame: None,
        cell,
        layout: None,
        stroke: false,
    };
    let drawn = draw(dev, &target, shading, space);
    dev.shading.put = None;
    drawn
}

/// A fill of a path with a type 2 pattern colour (§3.4): the region — the path (coverage as for a
/// solid fill) ∩ the clip; the matrix — the pattern `/Matrix` × `base`.
pub(crate) fn pattern_fill(
    dev: &mut Device<'_>,
    path: &ifpdf_content::Path,
    rule: FillRule,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
) -> Result<(), Error> {
    if pattern.shading.is_none() {
        return Ok(());
    }
    // A fill in a `d1` glyph the cache collects (ISO 32000-2 9.6.4: the glyph description
    // determines the shape only, painted once with the show's fill): its shape joins the glyph's
    // union, which the shading paints at the glyph's end.
    if dev.glyph_collecting() {
        return match pattern_fill_area(dev, path, rule, state)? {
            Some((runs, _)) => dev.collect_shaded(runs, state).map(|_| ()),
            None => Ok(()),
        };
    }
    let kept = record::begin(dev, state);
    let rows = dev.region_rows(None);
    let late = rows.is_some() && boxed(dev.doc, pattern);
    let mut built_from = None;
    let filled = match kept {
        Some(kept) => kept_fill(dev, state, kept),
        None => pattern_fill_region(dev, path, rule, state, rows, late).map(|filled| {
            filled.map(|((area, source), frame)| {
                let source = source.filter(|_| late);
                built_from = source.map(|source| BuiltFrom::Source(source, rows));
                (Region::Area(Arc::new(area)), frame)
            })
        }),
    };
    let drawn = match filled {
        Ok(Some((region, frame))) => pattern_framed(
            dev,
            (region, built_from),
            state,
            pattern,
            false,
            (frame, None),
        ),
        // Nothing to paint: the checks that leave the shading out still run.
        Ok(None) => match (
            pattern.shading.as_ref(),
            resolve(dev.doc, pattern.pattern.key(b"Shading"))?,
        ) {
            (Some((space, _)), Some(value)) => check(dev, &value, Arc::clone(space)),
            _ => Ok(()),
        },
        Err(error) => Err(error),
    };
    dev.shading.put = None;
    drawn
}

/// The checks of [`draw`] that leave a shading out, for a paint that paints no pixel or runs
/// for records only: the notes and the record as a drawn paint gives them.
pub(crate) fn check(
    dev: &mut Device<'_>,
    value: &Value,
    space: Arc<ColorSpace>,
) -> Result<(), Error> {
    dev.shading.reached = true;
    let doc = dev.doc;
    let Some(kind) = number_key(doc, value, b"ShadingType")?.map(|k| k as u8) else {
        return Ok(());
    };
    if !(1..=7).contains(&kind) || dev.converter.is_none() {
        return Ok(());
    }
    let mut n = space.components();
    let mut index = false;
    if let ColorSpace::Indexed { base, .. } = &*space {
        if let Some(text) = indexed_forbidden(doc, value, kind)? {
            dev.shading.refuse("pdf.content", text);
            return Ok(());
        }
        n = base.components();
        index = true;
    }
    match parse(dev, value, kind, n, index)? {
        Ok(parsed) if parsed.background.is_err() => {
            dev.shading.refuse("pdf.content", BACKGROUND_INVALID.into());
        }
        Ok(_) => {}
        Err(kind) => dev.shading.refuse_repair(format!("shading: {kind}")),
    }
    Ok(())
}

/// The note of an invalid `/Background`: the shading is not drawn.
const BACKGROUND_INVALID: &str =
    "invalid /Background of a shading (ISO 32000-1 Table 78): the shading is not drawn";

/// The note of an Indexed space a shading of type `kind` may not use (ISO 32000-2 §8.7.4.4).
fn indexed_forbidden(doc: &Document, value: &Value, kind: u8) -> Result<Option<String>, Error> {
    if kind > 3 && resolve(doc, value.key(b"Function"))?.is_none() {
        return Ok(None);
    }
    let (with, clause) = match kind {
        1..=3 => ("", format!("§8.7.4.5.{}", kind + 1)),
        4 => (" with a /Function", "Table 81 /Function".to_string()),
        5 => (" with a /Function", "Table 82 /Function".to_string()),
        _ => (" with a /Function", "Table 83 /Function".to_string()),
    };
    Ok(Some(format!(
        "shading: Indexed for type {kind}{with} (ISO 32000-2 §8.7.4.4, {clause}: it \
         shall not be used): the shading is not drawn"
    )))
}

/// [`pattern_fill_area`] of a draw answered from its record `kept`: the clip is read, the fill's
/// answer is the put's.
fn kept_fill(
    dev: &mut Device<'_>,
    state: &GState<'_>,
    kept: Arc<Kept>,
) -> Result<Option<(Region, Option<PixelRect>)>, Error> {
    let area = dev.held_clip(&state.clip)?;
    if dev.glyph_cut(area).is_empty() {
        return Ok(None);
    }
    if let Some((work, far)) = &kept.fill {
        if *far {
            dev.mark_far();
        }
        record::charge_blocks(dev, work)?;
    }
    if matches!(kept.left, Left::Nothing) {
        return Ok(None);
    }
    let frame = kept.frame;
    Ok(Some((Region::Kept(kept), frame)))
}

/// The `/Matrix` of the pattern `value`.
pub(crate) fn pattern_matrix(
    doc: &Document,
    value: &Value,
) -> Result<ifpdf_content::Matrix, Error> {
    Ok(match numbers(doc, value, b"Matrix")? {
        Some(Ok(m)) if m.len() == 6 => {
            let exact: Vec<f64> = m.iter().map(|n| n.0).collect();
            let gs: Vec<f64> = m.iter().map(|n| n.1).collect();
            ifpdf_content::Matrix::read(
                <[f64; 6]>::try_from(exact.as_slice()).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
                <[f64; 6]>::try_from(gs.as_slice()).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            )
        }
        _ => ifpdf_content::Matrix::IDENTITY,
    })
}

/// The shading of `pattern` has a `/BBox`.
pub(crate) fn boxed(doc: &Document, pattern: &PatternRef<'_>) -> bool {
    match resolve(doc, pattern.pattern.key(b"Shading")) {
        Ok(Some(shading)) => !matches!(resolve(doc, shading.key(b"BBox")), Ok(None)),
        _ => false,
    }
}

/// [`pattern_fill_area`] with the pixels of the rows `cut` alone, the box of all of them and what
/// they are built from; `None`: the whole area. `late`: the pixels are left to be built
/// ([`Device::fill_held`]) by [`draw`], which knows what a `/BBox` leaves of the box.
pub(crate) fn pattern_fill_region(
    dev: &mut Device<'_>,
    path: &ifpdf_content::Path,
    rule: FillRule,
    state: &GState<'_>,
    cut: ifpdf_raster::Rows,
    late: bool,
) -> Result<Option<(Built, Option<PixelRect>)>, Error> {
    let raster = cut.map(|rows| {
        let path = crate::device::raster_path(&path.segments, state.ctm.gs, dev.offset());
        (path, rows)
    });
    let Some((raster, rows)) = raster.filter(|(raster, _)| !raster.beyond_fixed()) else {
        let whole = pattern_fill_area(dev, path, rule, state)?;
        return Ok(whole.map(|(runs, frame)| ((Area::Runs(runs), None), frame)));
    };
    let area = dev.held_clip(&state.clip)?;
    let area = dev.glyph_cut(area);
    if area.is_empty() {
        return Ok(None);
    }
    let (outer, work) = dev.fill_box_uncut(&raster, state, rule, ifpdf_raster::Variant::Opaque)?;
    if let Some(put) = &mut dev.shading.put {
        put.fill = Some((work, false));
    }
    let Some(outer) = outer else {
        record::end(dev, Left::Nothing);
        return Ok(None);
    };
    let frame = gs_frame(&path.segments, state.ctm.gs, dev.offset(), &area);
    if let Some(put) = &mut dev.shading.put {
        put.frame = frame;
    }
    let how = (
        crate::device::raster_rule(rule),
        ifpdf_raster::Variant::Opaque,
        state.flatness,
    );
    let source = Box::new(Source::fill(raster, Arc::clone(&state.clip), how));
    let area = match late {
        true => Area::Cut {
            outer,
            held: PixelRect {
                y1: outer.y0,
                ..outer
            },
            runs: ifpdf_raster::Runs::default(),
        },
        false => dev.fill_held(&source, outer, rows)?,
    };
    Ok(Some(((area, Some(source)), frame)))
}

/// Area of [`pattern_fill`]: the pixels of the path ∩ the clip and the gs shading group
/// frame; `None` — nothing to paint. The fill part of `B` by a shading pattern under
/// transparency takes it too.
pub(crate) fn pattern_fill_area(
    dev: &mut Device<'_>,
    path: &ifpdf_content::Path,
    rule: FillRule,
    state: &GState<'_>,
) -> Result<Option<(ifpdf_raster::Runs, Option<PixelRect>)>, Error> {
    let area = dev.draw_area(&state.clip)?;
    let area = dev.glyph_cut(area);
    if area.is_empty() {
        return Ok(None);
    }
    let raster = crate::device::raster_path(&path.segments, state.ctm.gs, dev.offset());
    let far = raster.beyond_fixed();
    if far {
        dev.mark_far();
    }
    let limits = dev.raster_limits();
    let fill = Fill {
        rule: match rule {
            FillRule::NonZero => Rule::NonZero,
            FillRule::EvenOdd => Rule::EvenOdd,
        },
        coverage: Coverage::AnyPart,
        variant: ifpdf_raster::Variant::Opaque,
        flatness: state.flatness,
        clip: &area,
        frame: dev.frame(),
        limits: &limits,
    };
    // A rough render builds the rows of its window alone.
    let rows = dev
        .image_cut
        .path_window(dev.image_cut.rough() && dev.cuttable() && !far);
    let (runs, work, _) =
        ifpdf_raster::fill_rows(&raster, &fill, rows).map_err(|e| dev.raster_error(e))?;
    dev.account(&work)?;
    if let Some(put) = &mut dev.shading.put {
        put.fill = Some((work.into(), far));
    }
    if runs.is_empty() {
        record::end(dev, Left::Nothing);
        return Ok(None);
    }
    // The frame of the gs shading group for a pattern fill — by the path and the clip.
    //
    let frame = gs_frame(&path.segments, state.ctm.gs, dev.offset(), &area);
    if let Some(put) = &mut dev.shading.put {
        put.frame = frame;
    }
    Ok(Some((runs, frame)))
}

/// The fill part of `B` by a shading pattern on its area `runs` with the shading group
/// frame `frame` ([`pattern_fill_area`]).
pub(crate) fn pattern_fill_on(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    frame: Option<PixelRect>,
) -> Result<(), Error> {
    pattern_runs(dev, runs, state, pattern, false, frame)
}

/// A shading pattern over the ready region `runs` (the pixels of a fill or stroke, already ∩ the
/// clip): §3.4 — the pattern matrix, its `/ExtGState`, `Background`; `overprint` — the drawing flag
/// (`op` for a fill, `OP` for a stroke; OPM 0, §10.3).
pub(crate) fn pattern_area(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
) -> Result<(), Error> {
    pattern_runs(dev, runs, state, pattern, stroke, None)
}

/// [`pattern_framed`] over the pixels `runs`, with the frame.
fn pattern_runs(
    dev: &mut Device<'_>,
    runs: ifpdf_raster::Runs,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
    frame: Option<PixelRect>,
) -> Result<(), Error> {
    let source = dev.source.take();
    let area = match dev.region.take() {
        Some((outer, rows)) => (dev.region_area(runs, outer, rows), source),
        None => (Area::Runs(runs), None),
    };
    pattern_on(dev, area, state, pattern, stroke, (frame, None))
}

/// [`pattern_framed`] over the area `area` with what it is built from, with the frame and the layout frame (`R`, §3.2) in
/// place of the area's own: a text's `R` is the whole showing's.
pub(crate) fn pattern_on(
    dev: &mut Device<'_>,
    (area, source): Built,
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
    (frame, layout): (Option<PixelRect>, Option<PixelRect>),
) -> Result<(), Error> {
    if area.is_empty() {
        return Ok(());
    }
    let region = Region::Area(Arc::new(area));
    // No record is kept of this draw, so its source counts until the end of it.
    let own = source.as_ref().map_or(0, |source| source.memory());
    let from = source.map(|source| BuiltFrom::Source(source, None));
    dev.beside(own, |dev| {
        pattern_framed(dev, (region, from), state, pattern, stroke, (frame, layout))
    })
}

/// [`pattern_area`] with the frame of the gs shading group `frame` for a fill with a pattern under
/// the compositor; for a stroke the frame is by the points with an overhang, it does not clip
/// segments: `None`. `stroke` — the pattern paints a stroke: the flag `OP` instead of `op`, under
/// the compositor alpha `CA`.
fn pattern_framed(
    dev: &mut Device<'_>,
    (region, from): (Region, Option<BuiltFrom>),
    state: &GState<'_>,
    pattern: &PatternRef<'_>,
    stroke: bool,
    (frame, layout): (Option<PixelRect>, Option<PixelRect>),
) -> Result<(), Error> {
    let overprint = if stroke {
        state.overprint.stroke
    } else {
        state.overprint.fill
    };
    let Some((space, _)) = pattern.shading.clone() else {
        return Ok(());
    };
    let doc = dev.doc;
    let value = &pattern.pattern;
    let Some(shading) = resolve(doc, value.key(b"Shading"))? else {
        return Ok(());
    };
    let matrix = pattern_matrix(doc, value)?;
    let matrix = shifted(&matrix.then(&pattern.base), dev.offset());
    // The basis — the start of the frame where the pattern is set as a colour; on top of it — the
    // `/ExtGState` of the pattern (ISO 32000-2 §8.7.4.1 Table 75, §11.6.7): only the parameters
    // that affect `sh` are used. `/SM`, `/FL` from it, otherwise from the start; `/RI` onto a
    // copy of the start (the shading converts under its intent) and `/UseBlackPtComp` onto the
    // converter for the shading's draw; `/TR`, `/TR2` read as the page reads them; the path,
    // text, device, overprint and unknown keys and `/AIS` are not used. No key refuses.
    //
    let ext = resolve(doc, value.key(b"ExtGState"))?;
    let read = match &ext {
        Some(ext) => pattern_ext_read(doc, ext)?,
        None => PatternExt::default(),
    };
    for (code, text) in read.notes {
        dev.shading.warn(code, text.into());
    }
    let started;
    let base: &GState<'_> = match read.intent {
        Some(intent) => {
            let mut copy = GState::clone(&pattern.start);
            copy.intent = intent;
            started = copy;
            &started
        }
        None => &pattern.start,
    };
    let own = match &ext {
        Some(ext) => number_key(doc, ext, b"SM")?,
        None => None,
    };
    // As `/SM` in `gs` (R7): outside [0, 1] the standard is violated, gs is silent — the number as
    // is. A number of the page's state has its note from its own `gs`.
    if own.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
        dev.shading.warn(
            "pdf.content",
            "/SM in the /ExtGState of a pattern is outside [0, 1] (ISO 32000-1 §10.6.3): the number as it is; the effective value is at least 1/255"
                .into(),
        );
    }
    let smoothness = own.or(base.smoothness);
    // ISO 32000-2 11.6.7 leaves out the parameters of path painting; `/FL` also sets how `sh`
    // divides the curves of a mesh, and gs applies the pattern's key there, so it is used.
    //
    let flatness = match &ext {
        Some(ext) => number_key(doc, ext, b"FL")?,
        None => None,
    }
    .unwrap_or(base.flatness);
    let target = Target {
        region,
        from,
        matrix: matrix.gs,
        full: matrix,
        background: true,
        smoothness,
        flatness,
        overprint,
        state,
        base,
        pattern: true,
        frame,
        cell: None,
        layout,
        stroke,
    };
    // The converter's black point is the fill's (`Device::paint`): the pattern's key replaces it
    // for the shading's draw only.
    let black_point = read.black_point;
    if let Some(key) = black_point
        && let Some(conv) = dev.converter.as_mut()
    {
        conv.set_black_point(key);
    }
    let drawn = draw(dev, &target, &shading, space);
    if black_point.is_some()
        && let Some(conv) = dev.converter.as_mut()
    {
        conv.set_black_point(state.black_point);
    }
    drawn
}

/// The frame of the gs shading group for a fill with a pattern: (the clip frame `area`, whole) ∩
/// (the frame of all path points, with the control ones, in 1/256 pixel after CTM), each side — to
/// the nearest whole, a half down (`⌊(X + 127)/256⌋`); what the shading (and the `/Background`
/// background) draws outside it, gs does not draw. The standard does not know the frame.
///
fn gs_frame(
    segments: &[Segment],
    ctm: [f32; 6],
    offset: (i32, i32),
    area: &Area,
) -> Option<PixelRect> {
    let mut points: Vec<(f64, f64)> = Vec::new();
    for segment in segments {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => points.push((x, y)),
            Segment::Curve(x1, y1, x2, y2, x3, y3) => {
                points.extend([(x1, y1), (x2, y2), (x3, y3)]);
            }
            Segment::Rect(x, y, w, h) => {
                points.extend([(x, y), (x + w, y), (x + w, y + h), (x, y + h)]);
            }
            Segment::Close => {}
        }
    }
    let mut fixed = points.iter().map(|&(x, y)| {
        let (dx, dy) = ifpdf_raster::device_point(&ctm, x, y);
        let (dx, dy) = (dx + f64::from(offset.0), dy + f64::from(offset.1));
        (
            i64::from(ifpdf_raster::to_fixed(dx)),
            i64::from(ifpdf_raster::to_fixed(dy)),
        )
    });
    let first = fixed.next()?;
    let [mut x0, mut y0, mut x1, mut y1] = [first.0, first.1, first.0, first.1];
    for (x, y) in fixed {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    let clip = area.outer();
    let x0 = x0.max(i64::from(clip.x0) * 256);
    let y0 = y0.max(i64::from(clip.y0) * 256);
    let x1 = x1.min(i64::from(clip.x1) * 256);
    let y1 = y1.min(i64::from(clip.y1) * 256);
    let round = |v: i64| {
        (v + 127)
            .div_euclid(256)
            .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    };
    Some(PixelRect {
        x0: round(x0),
        y0: round(y0),
        x1: round(x1),
        y1: round(y1),
    })
}

/// The `pdf.content` text: `/TR /Default` in the `/ExtGState` of the pattern.
const TR_DEFAULT: &str = "/TR /Default in the /ExtGState of a pattern: Default is allowed only for /TR2 (ISO 32000-1 Table 58); as without the key";

/// What the `/ExtGState` of a shading pattern gives the shading: the intent of `/RI`, the black
/// point of `/UseBlackPtComp` and the notes (code, text).
#[derive(Default)]
struct PatternExt {
    intent: Option<ifpdf_model::Name>,
    black_point: Option<ifpdf_content::BlackPoint>,
    notes: Vec<(&'static str, &'static str)>,
}

/// Every other key is not used and says nothing; `/SM`, `/FL` and the compositor keys are read by
/// their own readers.
///
///
///
fn pattern_ext_read(doc: &Document, ext: &Value) -> Result<PatternExt, Error> {
    let mut out = PatternExt::default();
    let Some(dict) = ext.dict() else {
        return Ok(out);
    };
    for (key, raw) in dict.iter() {
        let key = key.as_bytes();
        if !matches!(key, b"TR" | b"TR2" | b"RI" | b"UseBlackPtComp") {
            continue;
        }
        let value = resolve(doc, ext.key(key))?;
        let looped = raw
            .as_ref_id()
            .is_some_and(|id| !matches!(doc.follow(id), Ok(Chain::End(_))));
        let object = value.as_ref().and_then(Value::object);
        let name = match object {
            Some(Object::Name(n)) => Some(n),
            // Null or an undefined object: an absent key (ISO 32000-2 §7.3.7, §7.3.10).
            Some(Object::Null) => continue,
            None if value.is_none() && !looped => continue,
            _ => None,
        };
        match key {
            b"TR" | b"TR2" => match name.map(|n| n.as_bytes()) {
                Some(b"Identity") => {}
                Some(b"Default") if key == b"TR2" => {}
                Some(b"Default") => out.notes.push(("pdf.content", TR_DEFAULT)),
                _ => out
                    .notes
                    .push((ifpdf_content::BY_STANDARD, crate::TRANSFER_BY_STANDARD)),
            },
            b"RI" => {
                if let Some(name) = name {
                    let (intent, unknown) = ifpdf_content::intent_read(name);
                    out.intent = Some(intent);
                    if unknown {
                        out.notes
                            .push(("pdf.content", ifpdf_content::INTENT_UNKNOWN));
                    }
                }
            }
            _ => {
                let (black_point, unknown) =
                    ifpdf_content::black_point_read(name.map(|n| n.as_bytes()));
                out.black_point = Some(black_point);
                if unknown {
                    out.notes
                        .push(("pdf.content", ifpdf_content::BLACK_POINT_UNKNOWN));
                }
            }
        }
    }
    Ok(out)
}

/// The box with the corners `corners` in `fixed`, moved by `shift` pixels, has sides parallel to the
/// axes and holds `outer` with a pixel to spare on every side: a clip by it leaves `outer` as it is.
fn encloses(corners: [(i64, i64); 4], shift: (i32, i32), outer: &PixelRect) -> bool {
    let [a, b, c, d] = corners;
    let upright = (a.1 == b.1 && b.0 == c.0 && c.1 == d.1 && d.0 == a.0)
        || (a.0 == b.0 && b.1 == c.1 && c.0 == d.0 && d.1 == a.1);
    let within = |from: i64, to: i64, shift: i32, low: i32, high: i32| {
        let shift = i64::from(shift) * 256;
        from.min(to) + shift <= (i64::from(low) - 1) * 256
            && from.max(to) + shift >= (i64::from(high) + 1) * 256
    };
    upright
        && within(a.0, c.0, shift.0, outer.x0, outer.x1)
        && within(a.1, c.1, shift.1, outer.y0, outer.y1)
}

/// What the box `path` of the shading leaves of `region`, known in H's rows alone, beside `held`
/// bytes: the blocks of rows of what the region is built from, each clipped by the box, give the
/// outer rectangle and the emptiness, the region itself the pixels in H.
///
fn box_blocks(
    dev: &mut Device<'_>,
    region: &Area,
    from: &BuiltFrom,
    (path, flatness): (&Path, f64),
    held: u64,
) -> Result<Area, Error> {
    let limits = dev.limits_beside(held);
    let any = Coverage::AnyPart;
    let started = start(
        region,
        path,
        Rule::NonZero,
        any,
        flatness,
        dev.frame(),
        &limits,
    );
    let shape = match started.map_err(|e| dev.raster_error(e))? {
        Start::Same => return Ok(region.clone()),
        Start::Area(area, mut work) => {
            put_clip(dev, work.into());
            work.memory = work.memory.saturating_add(held);
            dev.account(&work)?;
            return Ok(area);
        }
        Start::Shape(shape) => shape,
    };
    let own = match from {
        // The source of an area drawn already is counted by [`pattern_on`].
        BuiltFrom::Clip(_) | BuiltFrom::Source(_, None) => 0,
        BuiltFrom::Source(source, Some(_)) => source.memory(),
    }
    .saturating_add(shape.memory());
    let (outer, mut tally) = dev.beside(held.saturating_add(own), |dev| {
        box_outer(dev, (region.outer(), from), &shape)
    })?;
    // H's part is no part of the record: a served draw needs none.
    tally.peak.memory = tally.peak.memory.saturating_add(own);
    tally.peak.need.memory = tally.peak.need.memory.saturating_add(own);
    put_clip(dev, tally);
    let Some(outer) = outer else {
        return Ok(Area::Runs(ifpdf_raster::Runs::default()));
    };
    let missed = dev.image_cut.misses(&outer);
    let built;
    let (region, rows) = match (from, region) {
        (BuiltFrom::Source(source, Some(rows)), _) if !missed => {
            built = dev.beside(own, |dev| dev.fill_held(source, region.outer(), *rows))?;
            (&built, *rows)
        }
        (BuiltFrom::Source(_, Some(rows)), _) => (region, *rows),
        (_, Area::Cut { held, .. }) => (region, (held.y0, held.y1)),
        (_, whole) => (region, (whole.outer().y0, whole.outer().y1)),
    };
    let held = match from {
        BuiltFrom::Clip(_) => held,
        BuiltFrom::Source(..) => region.memory(),
    };
    let mut runs = ifpdf_raster::Runs::default();
    // Past the window the box alone is paid for, as the record of a served call says.
    if rows.0 < rows.1 && !missed {
        let held = held.saturating_add(own);
        let limits = dev.limits_beside(held);
        let part = shape.part(region, dev.frame(), &limits, rows, &mut Chains::default());
        let (part, mut work) = part.map_err(|e| dev.raster_error(e))?;
        work.memory = work.memory.saturating_add(held);
        dev.account(&work)?;
        runs = part;
    }
    Ok(dev.region_area(runs, outer, rows))
}

/// The box of what `shape` leaves of the blocks that `from` gives of a region of the outer rectangle
/// `whole`, and the work.
fn box_outer(
    dev: &mut Device<'_>,
    (whole, from): (PixelRect, &BuiltFrom),
    shape: &Shape,
) -> Result<(Option<PixelRect>, Tally), Error> {
    let frame = *dev.frame();
    let reach = shape.rows(&whole);
    // The chains go on from block to block down the rows alone.
    let ordered = match from {
        BuiltFrom::Clip(_) => true,
        BuiltFrom::Source(source, _) => source.ordered(),
    };
    let mut chains = Chains::default();
    let mut part = |area: &Area, rows, limits: &ifpdf_raster::Limits| {
        if !ordered {
            chains = Chains::default();
        }
        let (runs, work) = shape.part(area, &frame, limits, rows, &mut chains)?;
        Ok((runs.bounds(), work))
    };
    match from {
        BuiltFrom::Clip(node) => dev.region_box(node, &mut |dev, area, (within, held)| {
            let rows = within.unwrap_or(reach);
            if rows.0 >= reach.1 || rows.1 <= reach.0 {
                return Ok((None, ifpdf_raster::Work::default()));
            }
            let limits = dev.limits_beside(held);
            part(area, rows, &limits).map_err(|e| dev.raster_error(e))
        }),
        BuiltFrom::Source(source, _) => dev.source_box(source, reach, &mut |runs, limits| {
            let own = runs
                .bounds()
                .filter(|own| own.y0 < reach.1 && own.y1 > reach.0);
            let Some(own) = own else {
                return Ok((None, ifpdf_raster::Work::default()));
            };
            let held = PixelRect {
                y0: own.y0,
                y1: own.y1,
                ..whole
            };
            // A copy of the block.
            let mut limits = *limits;
            limits.memory = limits.memory.saturating_sub(runs.memory());
            let block = Area::Cut {
                outer: whole,
                held,
                runs: runs.clone(),
            };
            let (outer, mut work) = part(&block, (own.y0, own.y1), &limits)?;
            work.memory = work.memory.saturating_add(runs.memory());
            work.need.memory = work.need.memory.saturating_add(runs.memory());
            Ok((outer, work))
        }),
    }
}

/// The clip by the box of the draw in hand, for its record.
fn put_clip(dev: &mut Device<'_>, tally: Tally) {
    if let Some(put) = &mut dev.shading.put {
        put.clip = Some(tally);
    }
}

/// What a shading draws: the type and its parsed numbers.
enum Geometry {
    Functional(func::Functional),
    Axial(axial::Axial),
    Radial(radial::Radial),
    Mesh(mesh::Mesh),
}

/// The parsed dictionary (§2).
struct Parsed {
    kind: u8,
    geometry: Geometry,
    funcs: Funcs,
    bbox: Option<[f64; 4]>,
    /// `Background` (for Indexed — the index); `Err` — invalid: the shading is not drawn
    /// ([`background`]).
    background: Result<Option<Vec<f32>>, ()>,
}

fn draw(
    dev: &mut Device<'_>,
    t: &Target<'_>,
    value: &Value,
    space: Arc<ColorSpace>,
) -> Result<(), Error> {
    dev.shading.reached = true;
    let doc = dev.doc;
    let Some(kind) = number_key(doc, value, b"ShadingType")?.map(|k| k as u8) else {
        return Ok(());
    };
    if !(1..=7).contains(&kind) {
        return Ok(());
    }
    if dev.converter.is_none() {
        return Ok(());
    }
    // Read as DeviceCMYK where [`crate::Options::icc_cmyk`] says so.
    let space = dev.read_space(space)?;
    // Indexed for types 1–3, and for types 4–7 with a `/Function` (ISO 32000-2 §8.7.4.4, last
    // paragraph; §8.7.4.5.2–§8.7.4.5.4 and the `/Function` entry of Tables 81–83: 'shall not be
    // used') — broken input: the shading is not drawn, the rest of the page is, with a
    // `pdf.content` note. For meshes 4–7 without a function — the index in the data, the vertex
    // colour — from the base table (§10.2); further the shading goes in the base.
    //
    let mut palette = None;
    let mut short = false;
    let mut space = space;
    if let ColorSpace::Indexed {
        base,
        hival,
        lookup,
    } = &*space
    {
        if let Some(text) = indexed_forbidden(doc, value, kind)? {
            dev.shading.refuse("pdf.content", text);
            return Ok(());
        }
        let Some(conv) = dev.converter.as_mut() else {
            return Ok(());
        };
        // A short table: the missing bytes are zeros, as gs reads them; the repair is noted
        // below, once nothing leaves the shading out.
        let table;
        (table, short) = conv.indexed_table_filled(base, *hival, lookup)?;
        palette = Some(mesh::Palette {
            table,
            width: base.components(),
            hival: *hival,
            raw: false,
        });
        space = Arc::new((**base).clone());
    }
    let n = space.components();
    let index = palette.is_some();
    let parsed = match parse(dev, value, kind, n, index)? {
        Ok(parsed) => parsed,
        Err(kind) => {
            dev.shading.refuse_repair(format!("shading: {kind}"));
            return Ok(());
        }
    };
    // An invalid `Background` — the shading is not drawn, as gs (silently; R7: an invalid file —
    // `pdf.content`).
    let Ok(background) = parsed.background.clone() else {
        dev.shading.refuse("pdf.content", BACKGROUND_INVALID.into());
        return Ok(());
    };
    // Before the region: a draw answered from its kept record or clipped away returns below.
    if short {
        dev.shading
            .mend(format!("shading: {}", ifpdf_color::SHORT_TABLE));
    }

    // The region ∩ `BBox` (§3.3, §19.5): the corners — in `fixed` by the shading point rule of §1.1
    // (truncation of each term, not rounding of path points), the path from them — in the identity
    // device matrix; the 'any part' clip; a `fixed` overflow — without `BBox`.
    // In a tiling pattern cell ([`Cell`]) the matrix is in the cell raster, the region — on the
    // device: the `BBox` path — with the raster shift (whole, exact in `fixed`).
    let shift = t.cell.as_ref().map_or((0, 0), |c| c.shift);
    let (mut region, kept) = match &t.region {
        Region::Area(area) => (Arc::clone(area), None),
        // Read by nothing: its emptiness and its outer rectangle are the record's.
        Region::Kept(kept) => {
            let none = PixelRect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            };
            (Arc::new(Area::Rect(none)), Some(&**kept))
        }
    };
    let mut cell = t.cell.as_ref().map(|c| Arc::clone(&c.area));
    // The pixels in H of a fill, still to be built.
    let mut late = match &t.from {
        Some(BuiltFrom::Source(source, Some(rows))) => Some((source, *rows)),
        _ => None,
    };
    if let Some(work) = kept.and_then(|kept| kept.clip.as_ref()) {
        record::charge_blocks(dev, work)?;
    }
    if let (Some([x0, y0, x1, y1]), None) = (parsed.bbox, kept) {
        let corners =
            [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| num::to_fixed(&t.matrix, x, y));
        if let [Some(a), Some(b), Some(c), Some(d)] = corners {
            let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            let px = |v: i64| v as f64 / 256.0 + f64::from(shift.0);
            let py = |v: i64| v as f64 / 256.0 + f64::from(shift.1);
            path.move_to(px(a.x), py(a.y));
            path.line_to(px(b.x), py(b.y));
            path.line_to(px(c.x), py(c.y));
            path.line_to(px(d.x), py(d.y));
            path.close();
            // The area a pattern paints is held beside what the box leaves of it.
            let held = match late {
                None if t.pattern => region.memory(),
                _ => 0,
            };
            // A region known in H's rows alone; that of a pattern may have all its rows there, but
            // the record of its draw is not to depend on H.
            let blocks = t.from.as_ref().filter(|from| match from {
                BuiltFrom::Clip(_) => matches!(*region, Area::Cut { .. }),
                BuiltFrom::Source(..) => true,
            });
            let slot = match blocks {
                Some(from) => {
                    let corners = [a, b, c, d].map(|p| (p.x, p.y));
                    if !encloses(corners, shift, &region.outer()) {
                        late = None;
                        region =
                            Arc::new(box_blocks(dev, &region, from, (&path, t.flatness), held)?);
                    }
                    None
                }
                None => Some(&mut region),
            };
            for slot in [slot, cell.as_mut()].into_iter().flatten() {
                let limits = dev.limits_beside(held);
                let result = clip(slot, &path, Rule::NonZero, t.flatness, dev.frame(), &limits)
                    .map_err(|e| dev.raster_error(e))?;
                if let Some((area, mut work)) = result {
                    work.memory = work.memory.saturating_add(held);
                    dev.account(&work)?;
                    if let Some(put) = &mut dev.shading.put {
                        put.clip = Some(work.into());
                    }
                    *slot = Arc::new(area);
                }
            }
        }
    }
    if let Some((source, rows)) = late {
        region = Arc::new(dev.fill_held(source, region.outer(), rows)?);
    }
    let run = match kept.map(|kept| &kept.left) {
        Some(Left::Drawn(run)) => Some(run),
        Some(Left::Nothing | Left::Clipped) => return Ok(()),
        None => None,
    };
    if run.is_none() && region.is_empty() {
        record::end(dev, Left::Clipped);
        return Ok(());
    }
    // `R` (§3.2): the outer frame of the region ∩ the page. In a tiling pattern cell the shading
    // layout — by the `R` of the cell raster (the cell clip frame ∩ the tile frame, without the
    // page), the rows of the region are drawn — both in raster coordinates. `laid` is the layout
    // rectangle, `r` the drawing rectangle before the window's cut.
    let outer = run.map_or_else(
        || t.layout.unwrap_or_else(|| region.outer()),
        |run| run.facts.page,
    );
    let page = PixelRect {
        x0: outer.x0.max(0),
        y0: outer.y0.max(0),
        x1: outer.x1.min(dev.width as i32),
        y1: outer.y1.min(dev.height as i32),
    };
    if page.is_empty() {
        record::end(dev, Left::Clipped);
        return Ok(());
    }
    let back = |p: PixelRect| PixelRect {
        x0: p.x0.saturating_sub(shift.0),
        y0: p.y0.saturating_sub(shift.1),
        x1: p.x1.saturating_sub(shift.0),
        y1: p.y1.saturating_sub(shift.1),
    };
    let (laid, r) = match &cell {
        Some(cell) => (back(cell.outer()), back(page)),
        None => (page, page),
    };
    let Some(inverse) = num::Inverse::of(&t.matrix) else {
        return Ok(());
    };
    let rect_user = inverse.rect(
        f64::from(laid.x0),
        f64::from(laid.y0),
        f64::from(laid.x1),
        f64::from(laid.y1),
    );
    let intent = intent_of(&t.base.intent);
    let planes = dev.ink_planes();
    let Some(conv) = dev.converter.as_mut() else {
        return Ok(());
    };
    // The mask of drawn plates (OPM 0, §10.3; the flag `op`).
    let first = vec![0f32; n];
    let before = conv.last_note().map(|note| note.0);
    let painted = conv.image(&space, &first, intent, t.overprint, 0, false, &mut dev.ink)?;
    match painted {
        Painted::Ink => {}
        Painted::Unready => {
            dev.unready.insert(crate::device::space_feature(&space));
            colour_left(dev, painted, before, &space);
            return Ok(());
        }
        Painted::Nothing => {
            // A broken space with its note: the shading paints nothing.
            if dev.noted_since(before) && crate::device::nothing_here(&space) {
                colour_left(dev, painted, before, &space);
            }
            return Ok(());
        }
        Painted::Refused | Painted::Cancelled => {
            colour_left(dev, painted, before, &space);
            return Ok(());
        }
    }
    let drawn: Vec<bool> = (0..planes).map(|k| dev.ink.is_drawn(k)).collect();
    let shade = conv.shade_space(&space)?;
    let limits = limits(doc, &space, n, shade.lab_profile())?;
    // An ICCBased not on Lab with a `/Range` beyond [0, 1] (the input is broken, ISO 32000-2
    // 8.6.5.5) is read as gs reads it, in a soft mask as outside one: restricted into [0, 1] with
    // `pdf.gs_limit`. An Indexed mesh over an ICCBased Lab base is drawn: a table byte goes into
    // the Lab range of the profile ([`limits`]), whatever the base's `/Range` (R2).
    //
    let icc = matches!(*space, ColorSpace::IccBased { .. }) && !shade.lab_profile();
    let icc_range = icc && limits.standard.iter().any(|&r| r != (0.0, 1.0));
    // Indexed for meshes: gs takes a table byte as the value of a base component, b/255, for any
    // base.
    //
    //
    //
    //
    if let Some(p) = palette.as_mut() {
        if matches!(*space, ColorSpace::Lab(_)) {
            dev.shading
                .warn(ifpdf_color::BY_STANDARD, INDEXED_LAB.into());
        } else if icc_range {
            p.raw = true;
            dev.shading.warn("pdf.content", INDEXED_ICC.into());
        }
    }
    // Indexed: the background — the table colour by the index of the first number; its note only
    // where it is painted.
    let background = match (background, &palette) {
        (Some(b), Some(p)) => {
            let first = b.first().copied().unwrap_or(0.0);
            let (color, adjusted) = mesh::palette_entry(p, first, &limits.standard);
            if adjusted && t.background {
                dev.shading
                    .warn(ifpdf_color::BY_STANDARD, mesh::INDEX_BY_STANDARD.into());
            }
            Some(color)
        }
        // The converter takes a shading value inside [0, 1] as it is, so an ICCBased
        // `Background` is clamped into `/Range` here, as before.
        (Some(b), None) if icc => Some(
            b.iter()
                .enumerate()
                .map(|(k, &x)| match limits.standard.get(k) {
                    Some(&(lo, _)) if x < lo => lo,
                    Some(&(_, hi)) if x > hi => hi,
                    _ => x,
                })
                .collect(),
        ),
        (b, _) => b,
    };
    // Compositor: a shading — an object of the top buffer; the group (if needed) — on `R`.
    //
    let composed = dev.composing();
    if composed {
        let any_drawn = drawn.iter().any(|&d| d);
        if !dev.compose_shading_begin(
            t.state, &space, page, t.pattern, t.frame, any_drawn, t.stroke,
        )? {
            return Ok(());
        }
    }
    // The rows of a type 5 lattice (§11.4) and the batch of types 4 and 5 — into the memory peak
    // before reading (with the compositor temporary group, if it is open), beyond the remainder —
    // `Limit`. Of a served draw too.
    if let Geometry::Mesh(m) = &parsed.geometry {
        let batch = if matches!(m.kind, 4 | 5) {
            batch::BATCH
        } else {
            0
        };
        let held = mesh::lattice_memory(m).saturating_add(batch);
        if held > 0 {
            let need = dev.memory_now().saturating_add(held);
            dev.spent.memory = dev.spent.memory.max(need);
            if need > dev.limits.memory {
                return close(
                    dev,
                    composed,
                    Err(Error::Limit {
                        what: "memory",
                        need,
                        limit: dev.limits.memory,
                    }),
                );
            }
        }
    }
    if let Some(run) = run {
        return kept_run(dev, run, &parsed.funcs, (&space, intent), composed);
    }
    // A draw that paints page device pixels draws only inside the window's held area. A group that
    // notes spans leaving its frame does not keep the draw uncut: the cut draw's probe gives the
    // note (`edge`).
    let eligible = dev.cuttable();
    let edge = composed && t.frame.is_some() && dev.compose_shading_edge();
    let offset = dev.offset();
    // The CTM already ends on the raster in the cell raster of a lattice (the tile CTM is in raster
    // pixels) and wherever the tile shift is non-zero (only inside such a cell,
    // where [`shifted`] adds it in raster pixels): there the exact chain of type 1 adds no device
    // matrix.
    let device = if dev.tile_cell().is_some() || offset != (0, 0) {
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
    } else {
        dev.shading.device
    };
    // The screen input (a gray device or the `tiffsep1` plates) keeps the 8-bit full level.
    //
    let full = match dev.target.bits() {
        crate::Bits::Sixteen if !dev.screen_input() => 65535.0,
        _ => 255.0,
    };
    // The workers of a mesh, taken before its drawing holds the device.
    let workers = match parsed.kind {
        4 | 5 => crate::ahead::colors::hands(dev, batch::measure(planes)),
        _ => 0,
    };
    let Some(conv) = dev.converter.as_mut() else {
        return close(dev, composed, Ok(()));
    };
    let s = t.smoothness.unwrap_or(0.02).max(1.0 / 255.0);
    // §6.8: for axial the non-monotonicity of the single argument divides by v; for radial the
    // shift is set by the drawing itself (nested circles); for 1, 6, 7 — 0.
    let mono_shift = if parsed.kind == 2 { 1 } else { 0 };
    let funcs = parsed.funcs.clone();
    let mut colors = Colors::new(
        conv,
        Arc::clone(&space),
        shade,
        funcs,
        limits,
        s,
        intent,
        planes,
        mono_shift,
        full,
    );
    // A draw by a cubic table keeps no record: the function's first evaluation alone is charged
    // the scan of its nodes, so a draw's sum depends on which draw evaluates it first. Nor does one
    // of type 1, whose pieces and function calls depend on the window.
    let cubic = parsed.funcs.cubic(parsed.kind);
    colors.log = (eligible && parsed.kind >= 2 && !cubic && dev.shading.put.is_some())
        .then(record::Log::default);
    let left = dev.limits.pixels.saturating_sub(dev.spent.pixels);
    let (smooth, compose) = if composed {
        (false, dev.compose.as_mut())
    } else {
        (true, None)
    };
    // The drawing rectangle of an eligible draw is `page` ∩ H, and `page` joins the store's
    // extent E; the layout rectangle `laid` stays.
    let drawing = if eligible {
        dev.image_cut.take(page)
    } else {
        r
    };
    // The frame of a cut draw's probe, which looks for the spans of the uncut draw leaving the
    // frame of its group; none where the uncut drawing rectangle lies inside the frame (the spans
    // lie in the region, the region in it).
    let probe = t
        .frame
        .filter(|f| edge && !(r.x0 >= f.x0 && r.y0 >= f.y0 && r.x1 <= f.x1 && r.y1 <= f.y1));
    let (watched, whole) = (probe.is_some(), !matches!(*region, Area::Cut { .. }));
    let probe = probe.filter(|_| drawing != r);
    let canvas = Canvas {
        target: &mut dev.target,
        region: &region,
        r: drawing,
        uncut: r,
        whole: 0,
        uncut_drew: false,
        drawn,
        pixels: 0,
        left,
        smooth,
        // The 'smooth colour' source (R12): types 1–5 — the shading (their cubic kinds and ICC
        // masks are compared by the class), 6, 7 — the patches.
        source: match parsed.kind {
            6 | 7 => Some(crate::Smooth::Patch),
            _ => Some(crate::Smooth::Shade),
        },
        error: None,
        limit: dev.limits.pixels,
        before: dev.spent.pixels,
        compose,
        row: Vec::new(),
        spans: Vec::new(),
        frame: None,
        outside: false,
        shift,
        cancel: &dev.cancel,
        coverage: None,
        flat: None,
        probe: false,
    };
    // The exact chain of type 1 to the raster of the geometry.
    let to_raster = func::chain(&t.full.exact, &device);
    let fl = ifpdf_raster::flat_tolerance(t.flatness);
    let layout = [laid.x0, laid.y0, laid.x1, laid.y1].map(|v| i64::from(v) * 256);
    let mut filler = Filler {
        canvas,
        colors,
        r: layout,
        cull: layout,
        fl,
        pieces: 0,
        piece_limit: dev.limits.shade_pieces.saturating_sub(dev.shading.pieces),
        pieces_before: dev.shading.pieces,
        error: None,
        far: false,
        gs_reading: None,
        by_standard: None,
        read: mesh::Read::default(),
        before: None,
        hands: matches!(parsed.kind, 4 | 5).then_some(crate::ahead::colors::Hands {
            call: &mut dev.ahead,
            workers,
        }),
        lists: patch::Lists::default(),
        nesting: Default::default(),
        inside: false,
        len_div: if parsed.kind == 1 {
            patch::len_div_function(s)
        } else {
            256
        },
        overlap: matches!(parsed.kind, 6 | 7),
    };
    // The frame of the gs shading group for a pattern also clips the background (A3
    // `Sh-uzor-fon-ca`).
    filler.canvas.frame = t.frame;
    // The converter's accounting before the draw's first piece, for its probe.
    let start = probe.map(|_| filler.colors.conv.checkpoint());
    let painting = Painting {
        parsed: &parsed,
        t,
        background: background.as_deref(),
        palette: palette.as_ref(),
        to_raster: &to_raster,
        rect_user,
    };
    let broken = painting.paint(&mut filler);
    let pixels = filler.canvas.pixels;
    let pieces = filler.pieces;
    let far = filler.far;
    let gs_reading = filler.gs_reading;
    let by_standard = filler.by_standard;
    let read = filler.read;
    let told = filler.before.take();
    let canvas_error = filler.canvas.error.take();
    let error = filler.error.take();
    let color_error = filler.colors.error.take();
    let fault = filler.colors.fault;
    let refused = filler.colors.painted;
    let mut outside = filler.canvas.outside;
    let limited = filler.colors.limited;
    let log = filler.colors.log.take();
    let uncut_drew = filler.canvas.uncut_drew;
    // The probe of a cut draw that saw no error and no span leaving the frame. A draw stopped by
    // a function fault or a conversion refusal (a repair, still `Ok`) is probed too: its probe
    // stops where it stopped.
    let mut probe_error = None;
    match (probe, start) {
        (Some(frame), Some(start))
            if canvas_error.is_none() && error.is_none() && color_error.is_none() && !outside =>
        {
            let Filler {
                canvas,
                mut colors,
                fl,
                piece_limit,
                pieces_before,
                len_div,
                overlap,
                ..
            } = filler;
            let Canvas {
                drawn,
                source,
                row,
                spans,
                ..
            } = canvas;
            colors.fault = None;
            colors.painted = None;
            // The probe spends from the remainder the draw had; the page's accounting is the
            // draw's.
            let end = colors.conv.checkpoint();
            colors.conv.rewind(start);
            let mut prober = Filler {
                canvas: Canvas {
                    target: &mut dev.target,
                    region: &region,
                    r,
                    uncut: r,
                    whole: 0,
                    uncut_drew: false,
                    drawn,
                    pixels: 0,
                    left,
                    smooth: false,
                    source,
                    error: None,
                    limit: dev.limits.pixels,
                    before: dev.spent.pixels,
                    compose: None,
                    row,
                    spans,
                    frame: Some(frame),
                    outside: false,
                    shift,
                    cancel: &dev.cancel,
                    coverage: None,
                    flat: None,
                    probe: true,
                },
                colors,
                r: layout,
                cull: layout,
                fl,
                pieces: 0,
                piece_limit,
                pieces_before,
                error: None,
                far: false,
                gs_reading: None,
                by_standard: None,
                read: mesh::Read::default(),
                before: None,
                hands: None,
                lists: patch::Lists::default(),
                nesting: Default::default(),
                inside: false,
                len_div,
                overlap,
            };
            painting.paint(&mut prober);
            // Kept: only `outside`; a cancel the probe sees is the draw's error. Any other probe
            // error is dropped: a window is never refused where the page renders (D3). A limit
            // can reach the probe only after the draw's device cache was cleared, when the probe
            // misses keys the draw hit.
            outside = prober.canvas.outside;
            probe_error = prober
                .canvas
                .error
                .take()
                .or(prober.error.take())
                .or(prober.colors.error.take())
                .filter(|error| matches!(error, Error::Cancelled));
            prober.colors.conv.rewind(end);
        }
        _ => drop(filler),
    }
    if composed && outside {
        dev.compose_shading_cut();
    }
    close(dev, composed, Ok(()))?;
    dev.spent.pixels = dev.spent.pixels.saturating_add(pixels);
    dev.shading.pieces = dev.shading.pieces.saturating_add(pieces);
    dev.spent.shade_pieces = dev.shading.pieces;
    if far {
        dev.mark_far();
    }
    if let Some(text) = gs_reading {
        dev.shading.warn("pdf.gs_reading", text.into());
    }
    if let Some(text) = by_standard {
        dev.shading.warn(ifpdf_color::BY_STANDARD, text.into());
    }
    for text in read.notes() {
        dev.shading.warn(ifpdf_color::BY_STANDARD, text.into());
    }
    if let Some(text) = limited {
        dev.shading.warn("pdf.gs_limit", text.into());
    }
    if let Some(error) = canvas_error.or(error).or(color_error).or(probe_error) {
        return Err(error);
    }
    // A put keeps what the draw did beside its pixels; a record has no place for the notes of a
    // mesh's reading.
    if broken.is_none() && fault.is_none() && refused.is_none() && !read.any() && !uncut_drew {
        // Of types 4 and 5 what their elements left belongs to the pixels of this window.
        let Told {
            pieces,
            gs_reading,
            by_standard,
            limited,
        } = told.unwrap_or(Told {
            pieces,
            gs_reading,
            by_standard,
            limited,
        });
        let facts = Facts {
            page,
            far,
            leaves: match (watched, outside, whole) {
                (false, ..) => record::Leaves::Unasked,
                (_, true, _) => record::Leaves::Some,
                (_, _, true) => record::Leaves::None,
                _ => record::Leaves::Unknown,
            },
            pieces,
            gs_reading,
            by_standard,
            limited,
        };
        if let Some(run) = log.and_then(|log| log.run(facts)) {
            record::end(dev, Left::Drawn(run));
        }
    }
    // The mesh stream is violated (R8): a gs complaint; what was drawn before the violation — as
    // gs. A first item that is not a start (a first flag ≠ 0) draws nothing: the shading is left
    // out with its record. gs draws type 4 with a picture that changes from run to run, and
    // nothing for types 6 and 7.
    if let Some(kind) = broken {
        if FIRST_NOT_START.contains(&kind) {
            dev.shading.refuse_repair(format!("shading: {kind}"));
        } else {
            dev.shading.mend(format!("shading: {kind}"));
        }
    }
    if let Some(fault) = fault {
        dev.shading
            .mend(format!("shading: function evaluation error: {fault}"));
    }
    if let Some(Painted::Unready) = refused {
        dev.unready.insert(crate::device::space_feature(&space));
    }
    Ok(())
}

/// The evaluation of a draw answered from its record: the window holds none of its pixels, the
/// rest is as [`draw`] leaves it. The function calls are charged already ([`record::begin`]).
///
fn kept_run(
    dev: &mut Device<'_>,
    run: &Run,
    funcs: &Funcs,
    (space, intent): (&Arc<ColorSpace>, ifpdf_color::Intent),
    composed: bool,
) -> Result<(), Error> {
    let facts = &run.facts;
    let planes = dev.ink_planes();
    dev.image_cut.take(facts.page);
    if let Some(conv) = dev.converter.as_mut() {
        run.ask(conv, funcs, space, intent, planes)?;
    }
    if composed && dev.shading.leaves {
        dev.compose_shading_cut();
    }
    close(dev, composed, Ok(()))?;
    dev.shading.pieces = dev.shading.pieces.saturating_add(facts.pieces);
    dev.spent.shade_pieces = dev.shading.pieces;
    if facts.far {
        dev.mark_far();
    }
    for (code, text) in [
        ("pdf.gs_reading", facts.gs_reading),
        (ifpdf_color::BY_STANDARD, facts.by_standard),
        ("pdf.gs_limit", facts.limited),
    ] {
        if let Some(text) = text {
            dev.shading.warn(code, text.into());
        }
    }
    Ok(())
}

/// The notes and pieces of a draw so far ([`Facts`]).
pub(crate) struct Told {
    pieces: u64,
    gs_reading: Option<&'static str>,
    by_standard: Option<&'static str>,
    limited: Option<&'static str>,
}

/// What a draw paints once its canvas and colours are set; the probe of a cut draw repeats it.
///
struct Painting<'p, 's> {
    parsed: &'p Parsed,
    t: &'p Target<'s>,
    background: Option<&'p [f32]>,
    palette: Option<&'p mesh::Palette>,
    to_raster: &'p [f64; 6],
    rect_user: [f64; 4],
}

impl Painting<'_, '_> {
    /// The pattern `Background` (§3.4) over the drawing rectangle, then the geometry; the kind of a
    /// violated mesh stream.
    fn paint(&self, filler: &mut Filler<'_, '_, '_>) -> Option<&'static str> {
        let t = self.t;
        // The pattern `Background` (§3.4): the whole region with the background colour before the
        // shading.
        if t.background
            && let Some(background) = self.background
        {
            let cv = {
                let col = color::Col::direct(background.to_vec());
                filler.colors.solid(&col)
            };
            if !filler.stopped() {
                let r = filler.canvas.r;
                for row in r.y0..r.y1 {
                    if filler.canvas.stopped() {
                        break;
                    }
                    filler.canvas.solid_row(row, r.x0, r.x1, &cv);
                }
            }
        }
        let standard = false;
        let rect_user = self.rect_user;
        match &self.parsed.geometry {
            Geometry::Functional(fs) => {
                func::draw(filler, fs, &t.full, self.to_raster, rect_user);
                None
            }
            Geometry::Axial(a) => {
                axial::draw(filler, a, &t.matrix, rect_user, standard);
                None
            }
            Geometry::Radial(rd) => {
                radial::draw(filler, rd, &t.matrix, rect_user, standard);
                None
            }
            Geometry::Mesh(m) => {
                // A window without pixels of types 4 and 5 is left what stands here, the background
                // and its conversion in the log.
                let mut log = None;
                if matches!(m.kind, 4 | 5) {
                    log = filler.colors.log.take();
                    filler.before = Some(Told {
                        pieces: filler.pieces,
                        gs_reading: filler.gs_reading,
                        by_standard: filler.by_standard,
                        limited: filler.colors.limited,
                    });
                }
                let broken = mesh::draw(filler, m, &t.matrix, self.to_raster, self.palette);
                filler.colors.log = log.or(filler.colors.log.take());
                broken
            }
        }
    }
}

/// The end of a shading in the compositor: close its temporary group; the result — `result`, if the
/// closing went through.
fn close(dev: &mut Device<'_>, composed: bool, result: Result<(), Error>) -> Result<(), Error> {
    if composed {
        dev.compose_image_end(true)?;
    }
    result
}

/// The `pdf.by_standard` text: Indexed with a Lab base for a mesh.
const INDEXED_LAB: &str = "by the standard (ISO 32000-1 §8.6.6.3): Indexed with a Lab base for a mesh: the table byte goes into the /Range of the base";

//
//
const INDEXED_ICC: &str = "Indexed with an ICCBased base for a mesh (its own or /DefaultRGB in place of DeviceRGB, ISO 32000-1 §8.6.5.6): /Range of the ICCBased is not by the profile (the standard requires them to match, §8.6.5.5): the entry is b/255";

/// The `pdf.gs_limit` text: Lab with a `Range` of a or b wider than [−128, 127].
const LAB_LIMIT: &str =
    "shading: Lab: a or b outside [−128, 127] are clamped to [−128, 127], as for a solid colour";

/// The `pdf.gs_limit` text: ICCBased not on Lab with a `Range` wider than [0, 1].
const ICC_LIMIT: &str = "shading: ICCBased: a value outside [0, 1] is clamped to [0, 1], as for a solid colour (a `Range` wider than [0, 1] contradicts the profile, ISO 32000-1 §8.6.5.5)";

/// The shading component domains.
pub(crate) struct Limits {
    /// The clamp (§4.1 item 1): the `Range` of the space; for Lab — in the intersection with [−128,
    /// 127], for ICCBased not on Lab — with [0, 1].
    pub(crate) clamp: Vec<(f32, f32)>,
    /// Normalization (§6.2): the `Range` of the dictionary, as gs.
    pub(crate) norm: Vec<(f32, f32)>,
    /// The `Range` by the standard (ISO 32000-1 §8.6.5.4, §8.6.5.5).
    pub(crate) standard: Vec<(f32, f32)>,
    /// The `pdf.gs_limit` text, if the clamp of the standard has already acted.
    pub(crate) text: &'static str,
}

/// The component domains: ICCBased with a profile on Lab — always [0, 100], [−128, 127], [−128,
/// 127] (the `Range` of the dictionary does not apply).
fn limits(
    doc: &Document,
    space: &ColorSpace,
    n: usize,
    lab_profile: bool,
) -> Result<Limits, Error> {
    let lab = [(0.0, 100.0), (-128.0, 127.0), (-128.0, 127.0)];
    if lab_profile && n == 3 {
        return Ok(Limits {
            clamp: lab.to_vec(),
            norm: lab.to_vec(),
            standard: lab.to_vec(),
            text: ICC_LIMIT,
        });
    }
    let standard = ranges(doc, space, n)?;
    let (bound, text) = match space {
        ColorSpace::Lab(_) => ((-128.0, 127.0), LAB_LIMIT),
        ColorSpace::IccBased { .. } => ((0.0, 1.0), ICC_LIMIT),
        _ => {
            return Ok(Limits {
                clamp: standard.clone(),
                norm: standard.clone(),
                standard,
                text: ICC_LIMIT,
            });
        }
    };
    let inside = |x: f32| x.clamp(bound.0, bound.1);
    let clamp = standard
        .iter()
        .enumerate()
        .map(|(k, &(lo, hi))| {
            // L of Lab — always [0, 100].
            if matches!(space, ColorSpace::Lab(_)) && k == 0 {
                (lo, hi)
            } else {
                (inside(lo), inside(hi))
            }
        })
        .collect();
    Ok(Limits {
        clamp,
        norm: standard.clone(),
        standard,
        text,
    })
}

/// The component domain by the `Range` of the space (§4.1 item 1).
fn ranges(doc: &Document, space: &ColorSpace, n: usize) -> Result<Vec<(f32, f32)>, Error> {
    let from = |src: &Src, key: &[u8]| -> Result<Option<Vec<f64>>, Error> {
        let Src::Value(value) = src else {
            return Ok(None);
        };
        let dict = match value.object() {
            Some(Object::Array(_)) => resolve(doc, value.item(1))?,
            _ => Some(value.clone()),
        };
        Ok(match dict {
            Some(dict) => match numbers(doc, &dict, key)? {
                Some(Ok(list)) => Some(list.iter().map(|x| x.1).collect()),
                _ => None,
            },
            None => None,
        })
    };
    let mut out = vec![(0f32, 1f32); n];
    match space {
        ColorSpace::Lab(src) => {
            //
            //
            //
            let r = match from(src, b"Range")? {
                Some(r) if r.len() == 4 => r,
                _ => vec![-100.0, 100.0, -100.0, 100.0],
            };
            if let ([a0, a1, b0, b1], 3) = (r.as_slice(), n) {
                out = vec![
                    (0.0, 100.0),
                    (*a0 as f32, *a1 as f32),
                    (*b0 as f32, *b1 as f32),
                ];
            }
        }
        ColorSpace::IccBased { profile, .. } => {
            // The first 2·n numbers, as the converter reads them.
            if let Some(r) = from(profile, b"Range")?
                && r.len() >= 2 * n
            {
                out = r
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .take(n)
                    .map(|[a, b]| (*a as f32, *b as f32))
                    .collect();
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Dereferencing a value (a reference chain no longer than 32).
pub(crate) fn resolve(doc: &Document, value: Option<Value>) -> Result<Option<Value>, Error> {
    let mut value = value;
    for _ in 0..32 {
        match value.as_ref().and_then(Value::object) {
            Some(Object::Ref(id)) => value = doc.value(*id)?,
            _ => return Ok(value),
        }
    }
    Ok(None)
}

/// A number by the gs reading: `(exact, gs)`.
pub(crate) fn gs_number(object: &Object) -> Option<(f64, f64)> {
    match object {
        Object::Int(v) => Some((*v as f64, *v as f64)),
        Object::Real(real) => {
            let (gs, beyond) = real.gs();
            let exact = real.value();
            Some((exact, if beyond { exact } else { f64::from(gs) }))
        }
        _ => None,
    }
}

fn number_key(doc: &Document, value: &Value, key: &[u8]) -> Result<Option<f64>, Error> {
    Ok(resolve(doc, value.key(key))?
        .as_ref()
        .and_then(Value::object)
        .and_then(gs_number)
        .map(|n| n.1))
}

/// The `/BBox` of the shading `value` (ISO 32000-2 8.7.4.3, the first four numbers) as a
/// rectangle of its space, read without a record; `None` where it is absent, invalid or
/// unreadable (the cull then takes the whole page).
pub(crate) fn bbox_of(doc: &Document, value: &Value) -> Option<ifpdf_model::Rect> {
    match numbers(doc, value, b"BBox").ok()??.ok()?.as_slice() {
        [x0, y0, x1, y1, ..] => Some(ifpdf_model::Rect {
            left: x0.1.min(x1.1),
            bottom: y0.1.min(y1.1),
            right: x0.1.max(x1.1),
            top: y0.1.max(y1.1),
        }),
        _ => None,
    }
}

/// A number array of a key: no key — `None`, not a number array — `Some(Err)`.
#[allow(clippy::type_complexity)]
pub(crate) fn numbers(
    doc: &Document,
    value: &Value,
    key: &[u8],
) -> Result<Option<Result<Vec<(f64, f64)>, ()>>, Error> {
    let Some(found) = resolve(doc, value.key(key))? else {
        return Ok(None);
    };
    let Some(Object::Array(items)) = found.object() else {
        return Ok(Some(Err(())));
    };
    let mut out = Vec::with_capacity(items.len().min(64));
    for index in 0..items.len().min(1024) {
        match resolve(doc, found.item(index))?
            .as_ref()
            .and_then(Value::object)
            .and_then(gs_number)
        {
            Some(n) if n.0.is_finite() => out.push(n),
            _ => return Ok(Some(Err(()))),
        }
    }
    Ok(Some(Ok(out)))
}

/// `/Background` (ISO 32000-1 Table 78) — the first `n` numbers of the array, anything after
/// (measurement); not an array, shorter than `n` or a non-number among the first `n` — `Err`: gs
/// does not draw the shading (neither `sh` nor a pattern) and is silent.
///
fn background(
    doc: &Document,
    value: &Value,
    n: usize,
) -> Result<Result<Option<Vec<f32>>, ()>, Error> {
    let Some(found) = resolve(doc, value.key(b"Background"))? else {
        return Ok(Ok(None));
    };
    let Some(Object::Array(items)) = found.object() else {
        return Ok(Err(()));
    };
    if items.len() < n {
        return Ok(Err(()));
    }
    let mut out = Vec::with_capacity(n);
    for index in 0..n {
        match resolve(doc, found.item(index))?
            .as_ref()
            .and_then(Value::object)
            .and_then(gs_number)
        {
            Some(v) if v.0.is_finite() => out.push(v.1 as f32),
            _ => return Ok(Err(())),
        }
    }
    Ok(Ok(Some(out)))
}

/// Dictionary parsing (§2); `Err` — a gs complaint kind (R8). `index` — an Indexed space (for
/// meshes a vertex has one component — the index, §10.2).
fn parse(
    dev: &mut Device<'_>,
    value: &Value,
    kind: u8,
    n: usize,
    index: bool,
) -> Result<Result<Parsed, String>, Error> {
    let doc = dev.doc;
    let bbox = match numbers(doc, value, b"BBox")? {
        None => None,
        Some(Ok(b)) if b.len() >= 4 => {
            if b.len() > 4 {
                dev.shading.mend_as(
                    "pdf.content",
                    "/BBox of a shading longer than 4 numbers (ISO 32000-1 §8.7.4.3): the first four are taken"
                        .into(),
                );
            }
            match b.as_slice() {
                [x0, y0, x1, y1, ..] => Some([
                    x0.1.min(x1.1),
                    y0.1.min(y1.1),
                    x0.1.max(x1.1),
                    y0.1.max(y1.1),
                ]),
                _ => None,
            }
        }
        Some(_) => return Ok(Err("invalid /BBox".into())),
    };
    // `Background` (ISO 32000-1 Table 78): the components of the shading space, for Indexed — one,
    // the index.
    let background = background(doc, value, if index { 1 } else { n })?;
    let common = |geometry: Geometry, funcs: Funcs| Parsed {
        kind,
        geometry,
        funcs,
        bbox,
        background: background.clone(),
    };
    match kind {
        1 => {
            return Ok(parse_functional(dev, value, n)?.map(|(g, f)| common(g, f)));
        }
        4..=7 => {
            return Ok(parse_mesh(dev, value, kind, n, index)?.map(|(g, f)| common(g, f)));
        }
        _ => {}
    }
    let domain = match numbers(doc, value, b"Domain")? {
        None => [0.0, 1.0],
        Some(Ok(d)) if d.len() == 2 || (kind == 3 && d.len() == 4) => {
            if d.len() == 4 {
                dev.shading.mend_as(
                    "pdf.content",
                    "/Domain of a radial shading of 4 numbers (ISO 32000-1 §8.7.4.5.4): the first two are taken"
                        .into(),
                );
            }
            match d.as_slice() {
                [a, b, ..] => [a.1 as f32, b.1 as f32],
                _ => [0.0, 1.0],
            }
        }
        Some(_) => return Ok(Err("invalid /Domain".into())),
    };
    if kind == 3 && domain[0] == domain[1] {
        return Ok(Err("equal ends of the /Domain of a radial shading".into()));
    }
    let extend = match resolve(doc, value.key(b"Extend"))? {
        None => [false, false],
        Some(found) => match found.object() {
            Some(Object::Array(items)) if items.len() <= 2 => {
                if items.len() < 2 {
                    dev.shading.mend_as(
                        "pdf.content",
                        "/Extend of a shading shorter than 2 values (ISO 32000-1 §8.7.4.5.3): the missing ones are false"
                            .into(),
                    );
                }
                let mut out = [false; 2];
                for (k, slot) in out.iter_mut().enumerate().take(items.len()) {
                    match resolve(doc, found.item(k))?
                        .as_ref()
                        .and_then(Value::object)
                    {
                        Some(Object::Bool(b)) => *slot = *b,
                        _ => return Ok(Err("invalid /Extend".into())),
                    }
                }
                out
            }
            _ => return Ok(Err("invalid /Extend".into())),
        },
    };
    let want = if kind == 2 { 4 } else { 6 };
    let mut coords: Vec<f64> = match numbers(doc, value, b"Coords")? {
        Some(Ok(c)) if c.len() <= want => c.iter().map(|x| x.1).collect(),
        _ => return Ok(Err("invalid /Coords".into())),
    };
    if coords.len() < want {
        dev.shading.mend_as(
            "pdf.content",
            "/Coords of a shading shorter than needed (ISO 32000-1 §8.7.4.5.3, §8.7.4.5.4): the missing numbers are 0"
                .into(),
        );
        coords.resize(want, 0.0);
    }
    let num = |k: usize| coords.get(k).copied().unwrap_or(0.0) as f32;
    let funcs = match functions(dev, value, n, &[domain[0]], &[domain[1]])? {
        Ok(funcs) => funcs,
        Err(kind) => return Ok(Err(kind)),
    };
    let (axial, radial) = if kind == 2 {
        (
            Some(axial::Axial {
                coords: [num(0), num(1), num(2), num(3)],
                domain,
                extend,
            }),
            None,
        )
    } else {
        // Type 3: [x0 y0 r0 x1 y1 r1].
        let (r0, r1) = (f64::from(num(2)), f64::from(num(5)));
        if r0 < 0.0 || r1 < 0.0 {
            return Ok(Err("negative radius".into()));
        }
        (
            None,
            Some(radial::Radial {
                c0: [num(0), num(1)],
                r0,
                c1: [num(3), num(4)],
                r1,
                domain,
                extend,
            }),
        )
    };
    let geometry = match (axial, radial) {
        (Some(a), _) => Geometry::Axial(a),
        (_, Some(r)) => Geometry::Radial(r),
        _ => return Ok(Err("invalid shading type".into())),
    };
    Ok(Ok(common(geometry, funcs)))
}

/// Type 1 (§2, §9): `/Domain` of 4 numbers (default `[0 1 0 1]`), `/Matrix` of 6 (default
/// identity), a function with two inputs, its domain covers `/Domain`.
fn parse_functional(
    dev: &mut Device<'_>,
    value: &Value,
    n: usize,
) -> Result<Result<(Geometry, Funcs), String>, Error> {
    let doc = dev.doc;
    let domain = match numbers(doc, value, b"Domain")? {
        None => [0.0, 1.0, 0.0, 1.0],
        Some(Ok(d)) if d.len() == 4 => {
            std::array::from_fn(|k| d.get(k).map_or(0.0, |v| v.1 as f32))
        }
        Some(_) => return Ok(Err("invalid /Domain".into())),
    };
    let matrix = match numbers(doc, value, b"Matrix")? {
        None => ifpdf_content::Matrix::IDENTITY,
        Some(Ok(m)) if m.len() == 6 => {
            let exact: [f64; 6] = std::array::from_fn(|k| m.get(k).map_or(0.0, |v| v.0));
            let gs: [f64; 6] = std::array::from_fn(|k| m.get(k).map_or(0.0, |v| v.1));
            ifpdf_content::Matrix::read(exact, gs)
        }
        Some(_) => return Ok(Err("invalid /Matrix".into())),
    };
    let (lo, hi) = ([domain[0], domain[2]], [domain[1], domain[3]]);
    let funcs = match functions(dev, value, n, &lo, &hi)? {
        Ok(funcs) => funcs,
        Err(kind) => return Ok(Err(kind)),
    };
    Ok(Ok((
        Geometry::Functional(func::Functional { domain, matrix }),
        funcs,
    )))
}

/// An integer of a key: no — `None`, not an integer — `Some(Err)`.
fn integer_key(
    doc: &Document,
    value: &Value,
    key: &[u8],
) -> Result<Option<Result<i64, ()>>, Error> {
    Ok(
        match resolve(doc, value.key(key))?
            .as_ref()
            .and_then(Value::object)
        {
            None => None,
            Some(Object::Int(v)) => Some(Ok(*v)),
            Some(_) => Some(Err(())),
        },
    )
}

/// Meshes 4–7 (§2, §11.1–11.2, §12.1): bit depths, `VerticesPerRow`, `Decode` of 4 + 2·n numbers
/// (n = 1 with `Function` and for Indexed; the missing ones of a shorter array are 0), a function
/// with one input (the domain is not checked: `t` is clamped into it at reading); the stream — by
/// decompression under `Limits::shade_bytes` (R13).
fn parse_mesh(
    dev: &mut Device<'_>,
    value: &Value,
    kind: u8,
    n: usize,
    index: bool,
) -> Result<Result<(Geometry, Funcs), String>, Error> {
    let doc = dev.doc;
    let bits = |key: &str, allowed: &[i64]| -> Result<Result<u8, String>, Error> {
        Ok(match integer_key(doc, value, key.as_bytes())? {
            Some(Ok(v)) if allowed.contains(&v) => Ok(v as u8),
            _ => Err(format!("invalid or missing /{key}")),
        })
    };
    let coord = match bits("BitsPerCoordinate", &[1, 2, 4, 8, 12, 16, 24, 32])? {
        Ok(v) => v,
        Err(kind) => return Ok(Err(kind)),
    };
    let comp = match bits("BitsPerComponent", &[1, 2, 4, 8, 12, 16])? {
        Ok(v) => v,
        Err(kind) => return Ok(Err(kind)),
    };
    let flag = if kind == 5 {
        0
    } else {
        match bits("BitsPerFlag", &[2, 4, 8])? {
            Ok(v) => v,
            Err(kind) => return Ok(Err(kind)),
        }
    };
    let row_vertices = if kind == 5 {
        match integer_key(doc, value, b"VerticesPerRow")? {
            Some(Ok(v)) if v >= 2 => usize::try_from(v).unwrap_or(usize::MAX),
            _ => return Ok(Err("invalid or missing /VerticesPerRow".into())),
        }
    } else {
        0
    };
    let has_function = resolve(doc, value.key(b"Function"))?.is_some();
    // A mesh with Indexed and a `/Function` is not drawn before the parse ([`draw`]).
    let funcs = if has_function {
        match functions(dev, value, n, &[], &[])? {
            Ok(funcs) => funcs,
            Err(kind) => return Ok(Err(kind)),
        }
    } else {
        Funcs::None
    };
    let comps = if has_function || index { 1 } else { n };
    // `Decode` (§2; measurement Z2): exactly 4 + 2·n; longer — a gs error (M36, Zh28). Shorter is
    // broken input (ISO 32000-1 §8.7.4.5.5, Table 83), rule (2): gs reads each missing number as
    // 0, half a pair and the pair of a function's `t` too (M35), with `pdf.content` and the
    // paint's repair. Only coordinates without a function — not reproducible in gs (M37) — a
    // refusal.
    let want = 4 + 2 * comps;
    let decode: Vec<f64> = match numbers(doc, value, b"Decode")? {
        Some(Ok(d)) if d.len() == want => d.iter().map(|x| x.1).collect(),
        Some(Ok(d)) if d.len() < want && d.len() >= 4 => {
            if d.len() == 4 && !has_function {
                return Ok(Err("/Decode of a mesh of coordinates only".into()));
            }
            dev.shading.mend_as(
                "pdf.content",
                "/Decode of a mesh shorter than 4 + 2·n numbers (ISO 32000-1 §8.7.4.5.5): the missing numbers are 0"
                    .into(),
            );
            let mut decode: Vec<f64> = d.iter().map(|x| x.1).collect();
            decode.resize(want, 0.0);
            decode
        }
        _ => return Ok(Err("invalid or missing /Decode".into())),
    };
    let layout = mesh::Layout {
        coord,
        comp,
        flag,
        decode,
        n: comps,
    };
    let Some(stream) = value.stream() else {
        return Ok(Err("the mesh is not a stream".into()));
    };
    let data = match mesh_data(dev, stream)? {
        Ok(data) => data,
        Err(kind) => return Ok(Err(kind)),
    };
    Ok(Ok((
        Geometry::Mesh(mesh::Mesh {
            kind,
            layout,
            row_vertices,
            data,
        }),
        funcs,
    )))
}

/// Decompression of a mesh stream under the remainder of the page `Limits::shade_bytes` (R13),
/// through the page mesh cache; the bytes are counted on a repeat from the cache too (with
/// repeats). Beyond — `render.limit` `shade_bytes`; no more than the limit + 1 byte is
/// decompressed.
fn mesh_data(
    dev: &mut Device<'_>,
    stream: &ifpdf_model::Stream,
) -> Result<Result<Arc<Vec<u8>>, String>, Error> {
    let limit = dev.limits.shade_bytes;
    let key = stream.data.range();
    if let Some(data) = dev.shading.meshes.get(&key) {
        dev.spent.shade_bytes = dev.spent.shade_bytes.saturating_add(data.len() as u64);
        if dev.spent.shade_bytes > limit {
            return Err(Error::Limit {
                what: "shade_bytes",
                need: dev.spent.shade_bytes,
                limit,
            });
        }
        return Ok(Ok(data));
    }
    let left = limit.saturating_sub(dev.spent.shade_bytes);
    let budget = usize::try_from(left.saturating_add(1)).unwrap_or(usize::MAX);
    let mut work = ifpdf_model::filter::Work::new(budget);
    let mut data = Vec::new();
    let result = dev.doc.decode(stream, budget, &mut work, |block| {
        let room = budget.saturating_sub(data.len());
        data.extend_from_slice(block.get(..room.min(block.len())).unwrap_or_default());
    });
    // The page memory peak: a decompressed mesh (by the buffer capacity) lives while it is drawn or
    // until a refusal (R13).
    let now = dev.memory_now().saturating_add(data.capacity() as u64);
    dev.spent.memory = dev.spent.memory.max(now);
    dev.spent.shade_bytes = dev.spent.shade_bytes.saturating_add(data.len() as u64);
    if dev.spent.shade_bytes > limit {
        return Err(Error::Limit {
            what: "shade_bytes",
            need: dev.spent.shade_bytes,
            limit,
        });
    }
    match result {
        Ok(decoded) if decoded.image.is_some() => Ok(Err("image filter in a mesh stream".into())),
        Ok(_) => {
            let data = Arc::new(data);
            dev.shading.meshes.insert(key, Arc::clone(&data));
            Ok(Ok(data))
        }
        Err(error) if error.kind == ifpdf_model::ErrorKind::Limit => Err(Error::Limit {
            what: "shade_bytes",
            need: limit.saturating_add(1),
            limit,
        }),
        Err(error) => Err(Error::Pdf(error)),
    }
}

/// `/Function` (§2): one with n outputs or n with one; the inputs — by the length of `lo` (empty —
/// one input, the domain is not checked: meshes); the function domain covers the shading `/Domain`
/// (`lo`, `hi`), for a stitching one — the subfunctions have their own `Encode` pairs.
fn functions(
    dev: &mut Device<'_>,
    value: &Value,
    n: usize,
    lo: &[f32],
    hi: &[f32],
) -> Result<Result<Funcs, String>, Error> {
    let inputs = lo.len().max(1);
    let doc = dev.doc;
    let Some(found) = resolve(doc, value.key(b"Function"))? else {
        return Ok(Err("no /Function".into()));
    };
    let Some(conv) = dev.converter.as_mut() else {
        return Ok(Err("no colour conversion".into()));
    };
    let one = |conv: &mut ifpdf_color::Converter<'_>,
               v: &Value,
               outputs: usize|
     -> Result<Result<Arc<Function>, String>, Error> {
        let f = match conv.shading_function(v)? {
            Ok(f) => f,
            Err(broken) => return Ok(Err(format!("function: {}", broken.0))),
        };
        if f.inputs() != inputs || f.outputs() != outputs {
            return Ok(Err(
                "the number of function inputs or outputs does not match the space".into(),
            ));
        }
        if !lo.is_empty() && !f.covers(lo, hi) {
            return Ok(Err(
                "the function domain does not cover the /Domain of the shading".into(),
            ));
        }
        Ok(Ok(f))
    };
    match found.object() {
        Some(Object::Array(items)) => {
            if items.len() != n {
                return Ok(Err(
                    "the number of functions does not match the number of components".into(),
                ));
            }
            let mut list = Vec::with_capacity(n);
            for k in 0..n {
                let Some(item) = resolve(doc, found.item(k))? else {
                    return Ok(Err("no function".into()));
                };
                match one(conv, &item, 1)? {
                    Ok(f) => list.push(f),
                    Err(kind) => return Ok(Err(kind)),
                }
            }
            Ok(Ok(Funcs::Many(list)))
        }
        _ => Ok(one(conv, &found, n)?.map(Funcs::One)),
    }
}

/// The mesh violations at the first item, before anything is drawn (the kinds of `mesh.rs`).
const FIRST_NOT_START: [&str; 2] = [
    "type 4: the first flag is not 0",
    "the first patch has a flag other than 0",
];

/// The shading's colour left out by the converter (`Painted::Refused`, `Cancelled`, `Unready`,
/// `Nothing` with a note):
/// the record of the paint in hand, as [`crate::device::Device::colour_left`] takes its note.
fn colour_left(dev: &mut Device<'_>, painted: Painted, before: Option<u64>, space: &ColorSpace) {
    dev.colour_left(0, painted, before, space);
    if let Some((reason, code, text)) = dev.colour_out_take() {
        dev.shading.omit_as(reason, code, text);
    }
}
