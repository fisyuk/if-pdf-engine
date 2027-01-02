//! Stroking by the rules of Ghostscript 10.08.0: geometry with no knowledge of PDF.
//!
//!
//! The order of one stroke is §2: the decision 'the whole stroke is thin' (§4.1), flattening of
//! curves (§9), dash (§10), then a pass over the segments of each subpath: width vectors (§3),
//! stroke adjust and the recognizer (§5), the piece of a segment with start and end (§6–§8, §11). A
//! thin segment is drawn by its own drawer (§4.2), a thick piece is painted at once by the fill
//! of the crate (§12). Segments and pieces are generated as a stream: the path of the strokes is not
//! accumulated (R2). Everything that grows with data is counted before generation (R14).
//!
//!

mod adjust;
mod dash;
mod geom;
mod grid;
mod piece;
/// The marks of [`stroke_marks`] and the test machinery of the gs-equivalent input:
/// `record::recorded`, hidden, is not a working API.
pub mod record;
mod source;
mod thin;
mod walk;

pub use grid::Grid;
pub use source::{stroke_depths, stroke_reaches};

use crate::fill::{Held, RowCut, Rows};
use crate::guard::Frame;
use crate::limits::{Error, Limits, Need, Work, check, check_need};
use crate::path::Path;
use crate::region::{Area, Builder, Runs};

/// A line cap (`J`, `/LC`; §1, §6). `Triangle` is code 3, a gs extension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cap {
    Butt,
    Round,
    Square,
    Triangle,
}

/// A join (`j`, `/LJ`; §1, §7). `None` is code 3 ('no join'), `Triangle` is code 4; both are gs
/// extensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
    None,
    Triangle,
}

/// A dash as gs reads it (§1, §10.1): elements in `f32`, the phase in `double`. An empty array is a
/// solid line (`None` in [`Stroke::dash`]).
#[derive(Clone, Copy, Debug)]
pub struct Dash<'a> {
    pub array: &'a [f32],
    pub phase: f64,
}

/// Stroke limits per page, inclusive. The count is kept by the caller in
/// [`StrokeWork`]: the limit is checked against the accumulated count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StrokeLimits {
    /// Stroke segments after flattening and dash, with zero ones, and the elements of the dash
    /// array — once per stroke.
    pub segments: u64,
    /// Piece edges: polygons, arcs, contours 'under the join'.
    pub edges: u64,
    /// Pixels of thin segments inside the clip box — an estimate before the enumeration. The
    /// steps along the segment are counted, not the pixels across: a step paints at most
    /// [`Stroke::output_pixel`] of them, a factor that is not charged.
    pub thin_pixels: u64,
}

impl Default for StrokeLimits {
    fn default() -> Self {
        StrokeLimits {
            segments: 1 << 26,
            edges: 1 << 30,
            thin_pixels: 1 << 32,
        }
    }
}

/// The largest half-width of a stroke and the reach of a sharp join in pixels; a constant.
///
pub const STROKE_WIDTH: f64 = 1_099_511_627_776.0;

/// Parameters of one stroke.
#[derive(Clone, Copy, Debug)]
pub struct Stroke<'a> {
    /// |w| as gs reads it; half-width `hw = f32(|w|/2)` (§1).
    pub width: f32,
    pub cap: Cap,
    pub join: Join,
    /// `M` as gs reads it; less than 1 means 1 (§1).
    pub miter: f32,
    pub dash: Option<Dash<'a>>,
    /// Stroke adjust: `/SA`, `false` by default (ISO 32000-1, Table 52: 'Initial value: false', the
    /// parameter is device independent). With the adjustment, a non-zero width that is thin for gs
    /// is a one-pixel line (§10.6.5), a gs thin path.
    pub adjust: bool,
    /// The gs stroke adjust: when `/SA` is not set, gs turns the adjustment on below 150 ppi.
    /// Only for counting [`StrokeWork::gs_differs`]: where it differs from `adjust` and the
    /// adjustment is applicable to the segment (§5.1) — a known divergence.
    pub gs_adjust: bool,
    /// The gs mode — only for comparison (the test stand, tests): where the ISO 32000-1 rule
    /// replaced the gs rule ([`StrokeWork::gs_differs`]), the gs rule applies: a non-zero width
    /// that is thin for gs goes by the thin path at any `adjust`, a dash finer than the gs
    /// threshold is solid, after a gap `a[0]` at a vertex it is `a[0]`. The caller puts the gs
    /// adjustment ([`Stroke::gs_adjust`]) into `adjust` itself. The divergence count in the gs mode
    /// is 0.
    pub gs: bool,
    /// A stroke in a Type 3 glyph: ISO 32000-1 does not specify glyph rasterization (§10.6.4, last
    /// paragraph) — a non-zero width that is thin for gs goes by the thin path, as in gs.
    pub glyph: bool,
    /// The side of one pixel of the finished picture in pixels of this raster (1 to 16), for a
    /// caller that averages the raster afterwards; 1: the raster is the picture. A stroke of width 0
    /// (ISO 32000-2 8.4.3.2) and, with [`Stroke::adjust`], one under a pixel of the picture (10.7.5)
    /// is that wide ([`thin_side`]).
    pub output_pixel: u8,
    /// Where the pixels of the finished picture stand, for a stroke whose straight lines are placed
    /// on them ([`Grid`]; 10.7.5); `None`: a line stays where its path is. Read where [`thin_side`]
    /// is over 1, and where it is 1 for a stroke of a pixel and wider with [`Stroke::adjust`],
    /// outside the gs mode: there `None` places each line by itself, in the outer box of
    /// [`Stroke::clip`].
    pub grid: Option<Grid>,
    /// The flatness of the graphics state, before the clamp.
    pub flatness: f64,
    /// The painting variant of pieces and of a thin line ([`crate::Variant`]).
    pub variant: crate::Variant,
    /// R₀ is the reflection flag of the default device matrix (§3).
    pub reflected: bool,
    /// The clip at the moment of drawing.
    pub clip: &'a Area,
    pub frame: &'a Frame,
    /// The fill limits of pieces. `work` is the remainder of the page work limit that the caller
    /// puts: the pieces of this stroke spend it together, each next one gets the remainder minus
    /// the work of the previous ones (`Limits::work`, `Work::total`); after the call the caller
    /// adds the increment [`StrokeWork::fill`] to the page count. `memory` is per piece.
    pub fill_limits: &'a Limits,
    pub limits: &'a StrokeLimits,
}

/// How many pixels of the raster a thin segment of a stroke is across: `output_pixel`
/// ([`Stroke::output_pixel`]) where the width is 0 or the stroke adjusts (ISO 32000-2 8.4.3.2,
/// 10.7.5), otherwise, and always in the gs mode, 1.
pub fn thin_side(width: f32, adjust: bool, gs: bool, output_pixel: u8) -> u8 {
    if !gs && (adjust || source::half(width) == 0.0) {
        output_pixel.max(1)
    } else {
        1
    }
}

/// The memory of the 'gradient from strokes' recognizer (§5.4): lives with the page device and
/// outlives strokes.
#[derive(Clone, Debug, Default)]
pub struct Gradient {
    memory: Option<adjust::Memory>,
    /// The same for lines on the pixels of the finished picture ([`Stroke::grid`]).
    bands: grid::Bands,
}

impl Gradient {
    /// Erase the memory: a fill, the start of an image or of text on a page with transparency
    /// (§5.4).
    pub fn forget(&mut self) {
        self.memory = None;
        self.bands = grid::Bands::default();
    }

    /// A fill, image or text on a page without transparency: the memory stays, its trigger is
    /// counted in [`StrokeWork::gradient_after`].
    pub fn event(&mut self) {
        if let Some(memory) = &mut self.memory {
            memory.before_event = true;
        }
        self.bands.event();
    }
}

/// The kinds of rules of ISO 32000-2 that replaced a gs rule in strokes
/// ([`StrokeWork::gs_differs`]): the page note names each kind that occurred, with its clause and
/// what gs does.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StrokeKinds {
    /// No stroke adjustment where `/SA` is not set (ISO 32000-2 table 51 and 10.7.5); gs adjusts
    /// below 150 ppi ([`Stroke::gs_adjust`]).
    pub adjust: bool,
    /// A non-zero width that is thin for gs marks every pixel it touches (ISO 32000-2 10.7.4); gs
    /// draws one pixel per row (§4.1, §4.2).
    pub thin: bool,
    /// Dashes at any length and the array in order (ISO 32000-2 8.4.3.6); gs strokes solid under
    /// half a pixel (§10.2) and takes the first element again after an odd gap ending at a vertex
    /// (§10.3 item 4).
    pub dash: bool,
    /// With `/SA true` a line of a pixel and wider along an axis is as many whole pixels thick as
    /// is nearest to its width (ISO 32000-2 10.7.5), and a dot of a round cap is not lost; gs paints
    /// a pixel more (§5.2) and loses a thin dot on the middle of a row (§4.3). Not counted where a
    /// pixel of the picture is several of the raster ([`Stroke::output_pixel`]).
    pub width: bool,
}

/// One kind of [`StrokeKinds`], set at its mark site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// [`StrokeKinds::adjust`].
    Adjust,
    /// [`StrokeKinds::thin`].
    Thin,
    /// [`StrokeKinds::dash`].
    Dash,
    /// [`StrokeKinds::width`].
    Width,
}

impl StrokeKinds {
    /// The set with `kind` added.
    #[must_use]
    pub(crate) fn with(mut self, kind: Kind) -> Self {
        match kind {
            Kind::Adjust => self.adjust = true,
            Kind::Thin => self.thin = true,
            Kind::Dash => self.dash = true,
            Kind::Width => self.width = true,
        }
        self
    }

    /// No kind.
    pub fn is_empty(self) -> bool {
        !(self.adjust || self.thin || self.dash || self.width)
    }

    /// The kinds of both sets.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            adjust: self.adjust || other.adjust,
            thin: self.thin || other.thin,
            dash: self.dash || other.dash,
            width: self.width || other.width,
        }
    }
}

/// The stroke count of a page: accumulated over all strokes, the limits are checked against it.
///
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StrokeWork {
    /// Segments after flattening and dash, with zero ones (an estimate before generation), plus the
    /// length of the dash array for each stroke with a dash: the array is walked whole when parsing
    /// (§10.1, §10.2).
    pub segments: u64,
    /// Piece edges (an estimate before the fill).
    pub edges: u64,
    /// The points made to look for the depths of an outline's curves past the renderer's
    /// ([`stroke_marks`]); counted where the stroke ends in an error too.
    pub depths: u64,
    /// Painted pieces.
    pub pieces: u64,
    /// Pixels of thin segments inside the clip box (before drawing).
    pub thin_pixels: u64,
    /// The box of the contour of the last stroke (pieces, contours 'under the join' and polygons of
    /// thin segments §17.4 — 1 px across, ends by `J`, adjustment) in `fixed`: `[x0, y0, x1, y1]`.
    /// In gs under a soft mask this is the box of the temporary group: pixels of the thin line
    /// outside it are lost, it does not cut pieces. `None` — the stroke had no thin line without a
    /// flag (nothing to cut).
    pub thin_frame: Option<[i64; 4]>,
    /// The work of piece fills: `edges`, `records` are sums, `memory` is the largest per piece.
    pub fill: Work,
    /// The largest memory of the union of pieces ([`stroke_area`]) in bytes.
    pub memory: u64,
    /// Recognizer triggers by the memory written before a fill, image or text.
    pub gradient_after: u64,
    /// The need of the last stroke run with these counters against its [`Stroke::fill_limits`]:
    /// its piece fills' under the room less the earlier pieces' work, the combined path's bytes
    /// and its fill under the room less them, the union's memory.
    pub need: Need,
    /// The stroke went beyond the gs working range: its own rule R13 (`pdf.gs_limit`).
    pub beyond_gs: bool,
    /// Strokes where the standard's rule replaced the gs rule — a known divergence from the
    /// reference: the gap `a[0]` of an odd array ended at a vertex (ISO 32000-1 §8.4.3.6), a dash
    /// finer than the gs threshold (§10.2; §8.4.3.6), a non-zero width that is thin for gs, without
    /// the adjustment outside a Type 3 glyph (§4.1, §3 item 6: in gs a thin path, by ISO 32000-1
    /// §10.6.4 every touched pixel), the gs adjustment when `/SA` is not set
    /// ([`Stroke::gs_adjust`]; Table 52), the thickness of a line along an axis with `/SA true`
    /// ([`StrokeKinds::width`]). In the gs mode ([`Stroke::gs`]) it is 0.
    ///
    ///
    pub gs_differs: u64,
    /// The kinds of the rules counted in [`StrokeWork::gs_differs`], over all strokes.
    pub kinds: StrokeKinds,
}

/// A stroke of the path `path`: every piece and thin segment goes to `out` in the order of §2,
/// already clipped. An opaque colour paints each at once: the result is the union (§12).
pub fn stroke(
    path: &Path,
    s: &Stroke<'_>,
    memory: &mut Gradient,
    spent: &mut StrokeWork,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    stroke_rows(path, s, memory, spent, (None, &mut RowCut::default()), out)
}

/// [`stroke`] in the window `window`: its piece fills and union under transparency build only its
/// rows ([`crate::fill_rows`]), a piece or a thin segment whose box misses its rows or columns
/// builds nothing, and a thin segment lists its pixels in its rows alone. The pixels inside the
/// window are the whole stroke's. `cut` accumulates what the window left out and what another
/// window has to reach to leave the same. The counts of segments, edges, pieces and thin pixels,
/// the recognizer memory, the stroke's bounds and `reaches_clip` stay uncut.
///
pub fn stroke_rows(
    path: &Path,
    s: &Stroke<'_>,
    memory: &mut Gradient,
    spent: &mut StrokeWork,
    window: (Held, &mut RowCut),
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<(), Error> {
    source::run(path, s, memory, spent, window, None, None, None, out)
}

/// Whether the uncut [`stroke_area`] of `path` holds a span, for a stroke known to hold none in
/// `rows`: a call with a window ([`stroke_area_rows`]) that built none tells it of the window's
/// rows only where no piece was left out by columns. The stroker runs again on a copy of the
/// recognizer memory `memory` as it stood before that call, with counts of its own (the call
/// already charged the stroke to the page): each piece fill and the union under transparency are
/// searched outside `rows` ([`crate::fill_search`]), a thin segment's pixels are read whole, and no
/// search runs after the first span. The work: the searches' fill work and, as records, the
/// segments and piece edges generated. `within`: only these rows are searched and read (a clip
/// built a block of rows at a time, each a generation of its own).
pub fn stroke_search(
    path: &Path,
    s: &Stroke<'_>,
    memory: &Gradient,
    rows: Rows,
    within: Rows,
) -> Result<(bool, Work), Error> {
    let found = std::cell::Cell::new(false);
    let ask = walk::Search {
        found: &found,
        within,
        seen: None,
    };
    let work = search(path, s, memory, rows, ask, &mut |runs| {
        if !runs.is_empty() {
            found.set(true);
        }
        Ok(())
    })?;
    Ok((found.get(), work))
}

/// The pixels of the uncut [`stroke_area`] of `path` in the rows `within` (`None`: in all of
/// them) given to `seen` piece by piece, generated, searched and counted as by [`stroke_search`];
/// `seen` answers with its own work, as for [`crate::fill_walk`].
pub fn stroke_walk(
    path: &Path,
    s: &Stroke<'_>,
    memory: &Gradient,
    within: Rows,
    seen: &mut dyn FnMut(&Runs) -> u64,
) -> Result<Work, Error> {
    let found = std::cell::Cell::new(false);
    let seen = std::cell::RefCell::new(seen);
    let own = std::cell::Cell::new(0u64);
    let tell = |runs: &Runs| {
        let work = (seen.borrow_mut())(runs);
        own.set(own.get().saturating_add(work));
        work
    };
    let ask = walk::Search {
        found: &found,
        within,
        seen: Some(&tell),
    };
    // The pieces' fills count what `seen` made of them; the thin segments' pixels are counted here.
    let mut thin = 0u64;
    let mut work = search(path, s, memory, None, ask, &mut |runs| {
        thin = thin.saturating_add(tell(runs));
        check("work", own.get(), s.fill_limits.work)
    })?;
    work.records = work.records.saturating_add(thin);
    Ok(work)
}

/// The run of [`stroke_search`] and [`stroke_walk`]; `out` takes the pixels of the thin segments.
fn search(
    path: &Path,
    s: &Stroke<'_>,
    memory: &Gradient,
    rows: Rows,
    ask: walk::Search<'_>,
    out: &mut dyn FnMut(&Runs) -> Result<(), Error>,
) -> Result<Work, Error> {
    let mut memory = memory.clone();
    let mut spent = StrokeWork::default();
    let mut cut = RowCut::default();
    source::run(
        path,
        s,
        &mut memory,
        &mut spent,
        (rows.map(|rows| (rows, (i32::MIN, i32::MAX))), &mut cut),
        Some(ask),
        None,
        None,
        out,
    )?;
    let mut work = spent.fill;
    let generated = spent.segments.saturating_add(spent.edges);
    work.records = work.records.saturating_add(generated);
    Ok(work)
}

/// The pieces and thin segments of [`stroke_rows`] without a clip or a fill, each as a
/// [`record::Mark`] to `out` in drawing order: a piece's contours in device `fixed` (at most two
/// subpaths, the second 'under the join'), a thin segment's ends. The same generation: flattening,
/// the dash over the whole subpath, joins, caps, thin segments, the counts and the
/// `stroke_segments` and `stroke_edges` limits of [`Stroke::limits`]. `window` is a closed box in
/// `fixed` (`[x0, y0, x1, y1]`): a piece whose contour box (control points included) misses it, or
/// a thin segment whose ends' box misses it, is not handed out, while the dash still runs over the
/// whole subpath; `None` hands out every mark. The stroke is generated as an opaque one
/// ([`Stroke::variant`] is not read); [`Stroke::clip`] is not read (no clip test and no thin
/// pixels: `stroke_thin_pixels` is not charged); the recognizer memory starts empty. An error of
/// `out` ends the stroke with that error.
///
/// `left`: `None`, the pieces are the renderer's own, whose union has its overhang at the cut ends
/// and its holes. `Some`, they are those of an outline that keeps the tolerance of
/// [`Stroke::flatness`]: a curve is split until its cut ends keep it, within bounds, and what they
/// go beyond the stroke at most, in `fixed`, is written there when it is more than the value it
/// has; where the search for that depth would look into too many chords ([`stroke_depths`]) every
/// curve keeps the renderer's depth, and what is written tells what that leaves; between the chords
/// of a curve the pen's turn is filled (ISO 32000-2, 8.5.3.2); a dash of length 0 with butt ends is
/// a thin segment across the path, not a piece.
pub fn stroke_marks(
    path: &Path,
    s: &Stroke<'_>,
    window: Option<[i64; 4]>,
    left: Option<&mut i64>,
    spent: &mut StrokeWork,
    out: &mut dyn FnMut(record::Mark) -> Result<(), Error>,
) -> Result<(), Error> {
    marks(path, s, (window, left, out), None, spent)
}

/// [`stroke_marks`] that tells the work of a dashed stroke's gaps: `chords` takes the number of
/// chords of each curve, before the curve is looked at for its depth and before the dash walks over
/// it, whether a dash falls on it or not. It hears nothing of a stroke without a dash, whose every
/// chord is a piece ([`StrokeWork::edges`]), nor of one of width 0, whose every chord is a segment
/// ([`StrokeWork::segments`]), nor of the numbers of the dash. An error of `chords` ends the stroke
/// with that error.
pub fn stroke_marks_charged(
    path: &Path,
    s: &Stroke<'_>,
    window: Option<[i64; 4]>,
    left: Option<&mut i64>,
    chords: &mut dyn FnMut(u64) -> Result<(), Error>,
    spent: &mut StrokeWork,
    out: &mut dyn FnMut(record::Mark) -> Result<(), Error>,
) -> Result<(), Error> {
    marks(path, s, (window, left, out), Some(chords), spent)
}

/// [`stroke_marks`] and [`stroke_marks_charged`].
fn marks(
    path: &Path,
    s: &Stroke<'_>,
    marks: walk::Marks<'_>,
    pay: Option<source::Pay<'_>>,
    spent: &mut StrokeWork,
) -> Result<(), Error> {
    let s = Stroke {
        variant: crate::Variant::Opaque,
        ..*s
    };
    source::run(
        path,
        &s,
        &mut Gradient::default(),
        spent,
        (None, &mut RowCut::default()),
        None,
        Some(marks),
        pay,
        &mut |_| Ok(()),
    )
}

/// The stroke region: the union of pieces and thin segments — for stroking with a pattern and for
/// transparency. The memory of the union is checked against the `memory` limit of the fill
/// ([`Stroke::fill_limits`]) before every allocation and accumulated in [`StrokeWork::memory`].
///
pub fn stroke_area(
    path: &Path,
    s: &Stroke<'_>,
    memory: &mut Gradient,
    spent: &mut StrokeWork,
) -> Result<Runs, Error> {
    stroke_area_rows(path, s, memory, spent, (None, &mut RowCut::default()))
}

/// [`stroke_area`] in the window `window` ([`stroke_rows`]).
pub fn stroke_area_rows(
    path: &Path,
    s: &Stroke<'_>,
    memory: &mut Gradient,
    spent: &mut StrokeWork,
    window: (Held, &mut RowCut),
) -> Result<Runs, Error> {
    let mut union = Union::new(s.fill_limits.memory);
    let got = stroke_rows(path, s, memory, spent, window, &mut |runs| union.add(runs))
        .and_then(|()| union.finish());
    spent.memory = spent.memory.max(union.peak);
    spent.need.memory = spent.need.memory.max(union.need);
    let area = got?;
    spent.memory = spent.memory.max(area.memory());
    Ok(area)
}

/// Bytes per segment of the union accumulator.
const SPAN: u64 = std::mem::size_of::<(i32, i32, i32)>() as u64;

/// The union accumulator: row spans are collected and merged from time to time, so the memory is no
/// more than a few sizes of the result.
struct Union {
    spans: Vec<(i32, i32, i32)>,
    /// Spans after the last merge.
    merged: usize,
    peak: u64,
    /// The need of its comparisons with `limit`.
    need: u64,
    /// The `memory` limit of the fill — the remainder of the page memory.
    ///
    limit: u64,
}

impl Union {
    fn new(limit: u64) -> Union {
        Union {
            spans: Vec::new(),
            merged: 0,
            peak: 0,
            need: 0,
            limit,
        }
    }

    /// The `bytes` memory — before allocation: the limit, then the largest.
    fn charge(&mut self, bytes: u64) -> Result<(), Error> {
        check_need("memory", bytes, self.limit, &mut self.need)?;
        self.peak = self.peak.max(bytes);
        Ok(())
    }

    fn add(&mut self, runs: &Runs) -> Result<(), Error> {
        let need = runs.spans();
        if self.spans.len() + need > 2 * self.merged + 65_536 {
            self.merge()?;
        }
        let count = self.spans.len().saturating_add(need);
        self.charge((count.max(self.spans.capacity()) as u64).saturating_mul(SPAN))?;
        crate::limits::reserve(&mut self.spans, need)?;
        for (row, spans) in runs.rows() {
            for [a, z] in spans {
                self.spans.push((row, *a, *z));
            }
        }
        self.peak = self.peak.max(self.spans.capacity() as u64 * SPAN);
        Ok(())
    }

    /// Sorting and merging touching spans of a row; the merged vector is built beside the old one —
    /// its memory too before allocation.
    fn merge(&mut self) -> Result<(), Error> {
        let len = self.spans.len();
        self.charge(((self.spans.capacity() + len) as u64).saturating_mul(SPAN))?;
        self.spans.sort_unstable();
        let mut out: Vec<(i32, i32, i32)> = Vec::new();
        crate::limits::reserve(&mut out, len)?;
        for &(row, a, z) in &self.spans {
            match out.last_mut() {
                Some(last) if last.0 == row && a <= last.2 => last.2 = last.2.max(z),
                _ => out.push((row, a, z)),
            }
        }
        self.spans = out;
        self.merged = self.spans.len();
        Ok(())
    }

    fn finish(&mut self) -> Result<Runs, Error> {
        self.merge()?;
        let (Some(&(top, ..)), Some(&(bottom, ..))) = (self.spans.first(), self.spans.last())
        else {
            return Ok(Runs::default());
        };
        // The result beside the accumulator: row offsets (`u32`) and spans (`[i32; 2]`).
        let rows = (i64::from(bottom) - i64::from(top) + 2) as u64;
        let output = rows
            .saturating_mul(4)
            .saturating_add(self.spans.len() as u64 * 8);
        self.charge((self.spans.capacity() as u64 * SPAN).saturating_add(output))?;
        let mut b = Builder::sized(top, (rows as usize - 1, self.spans.len()));
        let mut row = top;
        let mut buf: Vec<(i64, i64)> = Vec::new();
        for &(r, a, z) in &self.spans {
            if r != row {
                b.row(row, &mut buf);
                row = r;
            }
            buf.push((i64::from(a), i64::from(z)));
        }
        b.row(row, &mut buf);
        Ok(b.finish())
    }
}

/// The `what` limit by the accumulated: `spent + need`.
fn charge(what: &'static str, spent: &mut u64, need: u64, limit: u64) -> Result<(), Error> {
    let total = spent.saturating_add(need);
    check(what, total, limit)?;
    *spent = total;
    Ok(())
}

/// Thread CPU time for the time bounds of the unit tests of the crate: of the tests below and
/// of `image/tests.rs`; one declaration, since a file loaded as two modules is a
/// `clippy::duplicate_mod` error.
#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../../ifpdf-cos/tests/cpu_time/mod.rs"]
pub(crate) mod cpu_time;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::FRAME_MARGIN;

    use crate::region::PixelRect;

    const PAGE: PixelRect = PixelRect {
        x0: 0,
        y0: 0,
        x1: 100,
        y1: 100,
    };

    fn run(path: &Path, width: f32, limits: &StrokeLimits) -> (Result<Runs, Error>, StrokeWork) {
        run_dash(path, width, limits, None)
    }

    fn run_dash(
        path: &Path,
        width: f32,
        limits: &StrokeLimits,
        dash: Option<Dash<'_>>,
    ) -> (Result<Runs, Error>, StrokeWork) {
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let s = Stroke {
            width,
            cap: Cap::Round,
            join: Join::Round,
            miter: 10.0,
            dash,
            adjust: false,
            gs_adjust: false,
            gs: false,
            glyph: false,
            output_pixel: 1,
            grid: None,
            flatness: 1.0,
            variant: crate::Variant::Opaque,
            reflected: true,
            clip: &clip,
            frame: &frame,
            fill_limits: &Limits::default(),
            limits,
        };
        let mut spent = StrokeWork::default();
        let got = stroke_area(path, &s, &mut Gradient::default(), &mut spent);
        (got, spent)
    }

    fn device(points: &[(f64, f64)]) -> Path {
        let mut p = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        p.move_to(points[0].0, points[0].1);
        for q in &points[1..] {
            p.line_to(q.0, q.1);
        }
        p
    }

    /// A line of a non-zero width under 1/128 px on a pixel edge paints pixels in both
    /// directions, as a wider one does there (ISO 32000-2 §10.7.4), at any scale of the matrix.
    #[test]
    fn hair_line_on_a_pixel_edge_stays() {
        let limits = StrokeLimits::default();
        let bounds = |a: (f64, f64), b: (f64, f64), scale: f32, width: f32| {
            let mut path = Path::new([scale, 0.0, 0.0, scale, 0.0, 0.0]);
            let s = f64::from(scale);
            path.move_to(a.0 / s, a.1 / s);
            path.line_to(b.0 / s, b.1 / s);
            let runs = run_dash(&path, width / scale, &limits, None).0.unwrap();
            runs.bounds().map(|b| (b.x0, b.y0, b.x1, b.y1))
        };
        for scale in [1.0, 0.001, 1000.0] {
            for width in [1e-6, 0.004, 0.007] {
                let v = bounds((40.0, 10.5), (40.0, 60.5), scale, width);
                let h = bounds((10.5, 40.0), (60.5, 40.0), scale, width);
                assert_eq!(v, Some((39, 10, 41, 61)), "vertical {scale} {width}");
                assert_eq!(h, Some((10, 39, 61, 41)), "horizontal {scale} {width}");
            }
        }
    }

    /// The stroke of `path` on [`PAGE`] with butt caps, `edit` applied to its parameters.
    fn drawn(path: &Path, edit: &dyn Fn(&mut Stroke<'_>)) -> Runs {
        drawn_in(std::slice::from_ref(path), &PAGE, edit)
    }

    /// What the strokes of `paths` paint inside `clip`, one after another.
    fn drawn_in(paths: &[Path], clip: &PixelRect, edit: &dyn Fn(&mut Stroke<'_>)) -> Runs {
        let (clip, frame) = (Area::Rect(*clip), Frame::new(100, 100).unwrap());
        let (fill_limits, limits) = (Limits::default(), StrokeLimits::default());
        let mut s = Stroke {
            width: 0.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: None,
            adjust: false,
            gs_adjust: false,
            gs: false,
            glyph: false,
            output_pixel: 4,
            grid: None,
            flatness: 1.0,
            variant: crate::Variant::Opaque,
            reflected: true,
            clip: &clip,
            frame: &frame,
            fill_limits: &fill_limits,
            limits: &limits,
        };
        edit(&mut s);
        let (mut memory, mut spent) = (Gradient::default(), StrokeWork::default());
        let mut all = Vec::new();
        for path in paths {
            all.extend(cells(
                &stroke_area(path, &s, &mut memory, &mut spent).unwrap(),
            ));
        }
        Runs::from_pixels(&mut all)
    }

    /// The pixels of `runs`: row, column.
    fn cells(runs: &Runs) -> Vec<(i64, i64)> {
        let row = |(y, spans): (i32, &[[i32; 2]])| {
            let columns: Vec<i32> = spans.iter().flat_map(|s| s[0]..s[1]).collect();
            columns
                .into_iter()
                .map(move |x| (i64::from(y), i64::from(x)))
        };
        runs.rows().flat_map(row).collect()
    }

    /// The columns painted in the row `row`, the rows in the column `column`.
    fn cross(runs: &Runs, row: i64, column: i64) -> (Vec<i64>, Vec<i64>) {
        let all = cells(runs);
        let of = |on: &dyn Fn(&(i64, i64)) -> Option<i64>| all.iter().filter_map(on).collect();
        (
            of(&|p| (p.0 == row).then_some(p.1)),
            of(&|p| (p.1 == column).then_some(p.0)),
        )
    }

    /// The grid of a stroke on the page where the raster is the picture.
    const WHOLE: Grid = Grid {
        picture: PAGE,
        clip: PAGE,
        whole: true,
    };
    const VARIANTS: [crate::Variant; 2] = [crate::Variant::Opaque, crate::Variant::Transparent];

    /// `s` as a stroke of `width` with `/SA true` where the raster is the picture.
    fn single(s: &mut Stroke<'_>, width: f32, variant: crate::Variant, grid: Option<Grid>) {
        (s.width, s.variant, s.grid) = (width, variant, grid);
        (s.adjust, s.gs_adjust, s.output_pixel) = (true, true, 1);
    }

    /// A rectangle, its corners rounded by `r`.
    fn frame_path([x0, y0, x1, y1]: [f64; 4], r: f64) -> Path {
        let mut p = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        if r == 0.0 {
            p.rect(x0, y0, x1 - x0, y1 - y0);
            return p;
        }
        let k = 0.45 * r;
        p.move_to(x0 + r, y0);
        p.line_to(x1 - r, y0);
        p.curve_to(x1 - k, y0, x1, y0 + k, x1, y0 + r);
        p.line_to(x1, y1 - r);
        p.curve_to(x1, y1 - k, x1 - k, y1, x1 - r, y1);
        p.line_to(x0 + r, y1);
        p.curve_to(x0 + k, y1, x0, y1 - k, x0, y1 - r);
        p.line_to(x0, y0 + r);
        p.curve_to(x0, y0 + k, x0 + k, y0, x0 + r, y0);
        p.close();
        p
    }

    /// ISO 32000-2 10.7.5: a line of a pixel and wider with `/SA true` is the number of whole
    /// pixels nearest to its width, on the nearest place, on a tie the one to the right and down,
    /// opaque and transparent.
    #[test]
    fn adjusted_line_is_as_thick_as_it_is_wide() {
        for (width, first, n) in [
            (1.0, [5, 15, 25, 35], 1),
            (1.2, [5, 15, 25, 35], 1),
            (1.5, [4, 14, 25, 35], 2),
            (2.0, [4, 14, 25, 35], 2),
            (2.5, [4, 14, 24, 34], 3),
            (3.0, [4, 14, 24, 34], 3),
        ] {
            let want: Vec<i64> = first.iter().flat_map(|&a| a..a + n).collect();
            for (turn, variant) in [false, true]
                .into_iter()
                .flat_map(|turn| VARIANTS.map(|variant| (turn, variant)))
            {
                let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                for at in [5.0, 15.25, 25.5, 35.75] {
                    let (a, b) = match turn {
                        false => ((at, 10.5), (at, 30.5)),
                        true => ((10.5, at), (30.5, at)),
                    };
                    path.move_to(a.0, a.1);
                    path.line_to(b.0, b.1);
                }
                let got = cross(
                    &drawn(&path, &|s| single(s, width, variant, Some(WHOLE))),
                    20,
                    20,
                );
                let got = if turn { got.1 } else { got.0 };
                assert_eq!(got, want, "{width} {turn} {variant:?}");
            }
        }
    }

    /// A line along an edge of its clip or of the page whose place is outside stands on the pixel
    /// inside: a frame clipped to itself has its four sides, two cells side by side have theirs.
    /// The clip of the grid may go past the page, whose edge is one all the same.
    #[test]
    fn adjusted_line_on_an_edge_stays() {
        let rect = |x0: i32, y0: i32, x1: i32, y1: i32| PixelRect { x0, y0, x1, y1 };
        let own = |clip: PixelRect, width: f32| {
            let [x0, y0, x1, y1] = [clip.x0, clip.y0, clip.x1, clip.y1].map(f64::from);
            let path = [frame_path([x0, y0, x1, y1], 0.0)];
            let grid = Some(Grid { clip, ..WHOLE });
            drawn_in(&path, &clip, &|s| single(s, width, VARIANTS[0], grid))
        };
        for width in [1.0, 2.0] {
            let sides = (vec![10, 29], vec![10, 29]);
            assert_eq!(cross(&own(rect(10, 10, 30, 30), width), 20, 20), sides);
            let next = cross(&own(rect(30, 10, 50, 30), width), 20, 40);
            assert_eq!(next, (vec![30, 49], vec![10, 29]), "{width}");
            // The page's own frame, the clip without edges.
            let open = Some(Grid {
                clip: rect(-9, -9, 109, 109),
                ..WHOLE
            });
            let page = frame_path([0.0, 0.0, 100.0, 100.0], 0.0);
            let got = drawn(&page, &|s| single(s, width, VARIANTS[0], open));
            assert_eq!(cross(&got, 20, 20), (vec![0, 99], vec![0, 99]), "{width}");
        }
        let narrow = rect(0, 0, 60, 100);
        let grid = Some(Grid {
            picture: narrow,
            ..WHOLE
        });
        let path = [device(&[(60.3, 10.5), (60.3, 30.5)])];
        let got = drawn_in(&path, &narrow, &|s| single(s, 1.0, VARIANTS[0], grid));
        assert_eq!(cross(&got, 20, 20).0, [59]);
    }

    /// The straight sides of a path with a curve or a slant are placed one by one: as thick, on
    /// an edge inside it, meeting the curve; two that meet at a right angle end at one corner. A
    /// dot of a dash on the edge of the page stays too.
    #[test]
    fn adjusted_lines_beside_curves_are_placed() {
        // Every pixel is reached from the first one over sides and corners.
        let joined = |runs: &Runs| {
            let mut left: std::collections::BTreeSet<(i64, i64)> =
                cells(runs).into_iter().collect();
            let mut next: Vec<(i64, i64)> = left.pop_first().into_iter().collect();
            while let Some((y, x)) = next.pop() {
                for at in (-1..2).flat_map(|dy| (-1..2).map(move |dx| (y + dy, x + dx))) {
                    if left.remove(&at) {
                        next.push(at);
                    }
                }
            }
            left.is_empty()
        };
        let own = PixelRect {
            x0: 10,
            y0: 10,
            x1: 30,
            y1: 30,
        };
        let round = frame_path([10.0, 10.0, 30.0, 30.0], 4.0);
        for variant in VARIANTS {
            for (clip, far) in [(PAGE, 30), (own, 29)] {
                let grid = Some(Grid { clip, ..WHOLE });
                let path = std::slice::from_ref(&round);
                let got = drawn_in(path, &clip, &|s| single(s, 1.0, variant, grid));
                for at in 15..=25 {
                    let sides = (vec![10, far], vec![10, far]);
                    assert_eq!(cross(&got, at, at), sides, "{variant:?} {far}: {at}");
                }
                assert!(joined(&got), "{variant:?} {far}");
            }
            // Along the right and the bottom side of the page, then a slant.
            let path = device(&[(100.0, 20.5), (100.0, 100.0), (20.5, 100.0), (10.2, 90.4)]);
            let got = drawn(&path, &|s| single(s, 1.0, variant, Some(WHOLE)));
            assert_eq!(cross(&got, 60, 60), (vec![99], vec![99]), "{variant:?}");
            assert!(joined(&got), "{variant:?}");
            // The corner in the middle of the page: nothing past the lines' columns and rows, also
            // under the disc of a round join.
            for (corner, width) in [40.0, 40.25, 40.5, 40.75]
                .into_iter()
                .flat_map(|corner| [1.0, 1.4, 2.0, 2.5, 3.0].map(|width| (corner, width)))
            {
                let points = [
                    (corner, 60.5),
                    (corner, corner),
                    (60.5, corner),
                    (70.2, 50.4),
                ];
                let n = (f64::from(width) + 0.5).floor();
                let from = (corner - n / 2.0 + 0.5).floor() as i64;
                let line = from..from + n as i64;
                let want: Vec<(i64, i64)> = (from..45)
                    .flat_map(|y| (from..45).map(move |x| (y, x)))
                    .filter(|(y, x)| line.contains(y) || line.contains(x))
                    .collect();
                for join in [Join::Miter, Join::Round] {
                    let got = drawn(&device(&points), &|s| {
                        single(s, width, variant, Some(WHOLE));
                        s.join = join;
                    });
                    let around: Vec<(i64, i64)> = cells(&got)
                        .into_iter()
                        .filter(|p| p.0 < 45 && p.1 < 45)
                        .collect();
                    assert_eq!(around, want, "{variant:?} {corner} {width} {join:?}");
                }
            }
            // Every join of such a corner is the one of the same two lines placed whole: a bevel and
            // the arc of a wide line leave pixels out, and which ones the crossing decides.
            for (at, side) in [40.0, 40.25, 40.5, 40.75]
                .into_iter()
                .flat_map(|at| [-1.0, 1.0].map(|side| (at, side)))
            {
                let points = [
                    (at, at + 20.0),
                    (at, at),
                    (at + side * 20.0, at),
                    (at + side * 30.2, at + 10.4),
                ];
                for (join, width) in [Join::Bevel, Join::Round]
                    .into_iter()
                    .flat_map(|join| [2.5, 8.0].map(|width| (join, width)))
                {
                    let around = |points: &[(f64, f64)]| {
                        let mut got = cells(&drawn(&device(points), &|s| {
                            single(s, width, variant, Some(WHOLE));
                            s.join = join;
                        }));
                        got.retain(|p| (30..50).contains(&p.0) && (30..50).contains(&p.1));
                        got
                    };
                    let (alone, whole) = (around(&points), around(&points[..3]));
                    assert_eq!(alone, whole, "{variant:?} {at} {side} {width} {join:?}");
                }
            }
            let dots = device(&[(100.0, 10.5), (100.0, 30.5)]);
            let got = drawn(&dots, &|s| {
                single(s, 1.0, variant, Some(WHOLE));
                s.cap = Cap::Round;
                s.dash = Some(Dash {
                    array: &[0.0, 2.0],
                    phase: 0.0,
                });
            });
            let want: Vec<(i64, i64)> = (10..=30).step_by(2).map(|y| (y, 99)).collect();
            assert_eq!(cells(&got), want, "{variant:?}");
        }
        // Stairs shorter than half a pixel, whose ends the crossings swap: the opaque stroke is the
        // transparent one.
        for (at, step) in [40.0, 40.25, 40.5, 40.75]
            .into_iter()
            .flat_map(|at| [0.1, 0.3, 0.45].map(|step| (at, step)))
        {
            for (x, y) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                let path = device(&[
                    (at, at + y * 20.0),
                    (at, at),
                    (at + x * step, at),
                    (at + x * step, at + y * step),
                ]);
                let [opaque, clear] =
                    VARIANTS.map(|variant| drawn(&path, &|s| single(s, 1.5, variant, None)));
                assert_eq!(opaque, clear, "{at} {step} {x} {y}");
            }
        }
    }

    /// Strokes that touch stay solid where the raster is the picture, placed whole and line by line.
    /// Lines of 1.2 are a pixel thick and a pixel or two apart: each is widened to the one before
    /// it.
    #[test]
    fn adjusted_strokes_that_touch_stay_solid() {
        for (width, step, from) in [(1.0, 1.0, 10.3), (1.5, 1.5, 10.0), (1.2, 1.2, 10.0)] {
            let line = |i: i32| {
                let x = from + step * f64::from(i);
                device(&[(x, 10.5), (x, 30.5)])
            };
            let lines: Vec<Path> = (0..12).map(line).collect();
            for grid in [Some(WHOLE), None] {
                let got = drawn_in(&lines, &PAGE, &|s| single(s, width, VARIANTS[0], grid));
                let (got, _) = cross(&got, 20, 20);
                let solid: Vec<i64> = (got[0]..=got[got.len() - 1]).collect();
                assert_eq!(got, solid, "{width} {}", grid.is_some());
            }
        }
    }

    /// A segment without length with round caps is a dot as wide as a line: under a pixel and at
    /// one the pixel that holds it, also on the middle of a row, where the thin path finds no
    /// centre; so a dotted line has all its dots. A width of 0 stays gs' own.
    #[test]
    fn adjusted_dot_is_never_lost() {
        let points: [(f64, f64); 5] = [
            (20.0, 20.5),
            (20.5, 10.5),
            (30.0, 20.0),
            (30.5, 30.0),
            (40.25, 20.25),
        ];
        let round = |s: &mut Stroke<'_>, width: f32, variant: crate::Variant| {
            single(s, width, variant, Some(WHOLE));
            s.cap = Cap::Round;
        };
        let dot = |at: (f64, f64)| device(&[at, at]);
        for variant in VARIANTS {
            for at in points {
                let (x, y) = (at.0.floor() as i64, at.1.floor() as i64);
                for width in [0.3, 0.6, 0.9, 1.0] {
                    let got = drawn(&dot(at), &|s| round(s, width, variant));
                    assert_eq!(cells(&got), [(y, x)], "{at:?} {width} {variant:?}");
                }
                let got = drawn(&dot(at), &|s| round(s, 1.5, variant));
                let (x, y) = ((at.0 - 0.5).floor() as i64, (at.1 - 0.5).floor() as i64);
                let square = [(y, x), (y, x + 1), (y + 1, x), (y + 1, x + 1)];
                assert_eq!(cells(&got), square, "{at:?} {variant:?}");
                let zero = |gs: bool| {
                    drawn(&dot(at), &|s| {
                        round(s, 0.0, variant);
                        s.gs = gs;
                    })
                };
                assert_eq!(zero(false), zero(true), "{at:?} {variant:?}");
            }
            let line = device(&[(10.0, 20.5), (50.0, 20.5)]);
            let got = drawn(&line, &|s| {
                round(s, 0.6, variant);
                s.dash = Some(Dash {
                    array: &[0.0, 2.0],
                    phase: 0.0,
                });
            });
            let (got, _) = cross(&got, 20, 20);
            for x in (10..50).step_by(2) {
                assert!(got.contains(&x), "{variant:?}: {got:?}");
            }
        }
    }

    /// A line of width 0 at `output_pixel` 4 has the same pixels under transparency (a polygon)
    /// as without it, so its weight does not change at `/CA`.
    #[test]
    fn output_pixel_line_is_the_same_under_transparency() {
        for points in [
            [(10.25, 40.0), (60.75, 40.0)],
            [(10.25, 40.25), (60.75, 40.25)],
            [(40.0, 10.25), (40.0, 60.75)],
            [(40.25, 10.25), (40.25, 60.75)],
            [(20.25, 20.25), (33.6, 60.75)],
        ] {
            let path = device(&points);
            let opaque = drawn(&path, &|_| ());
            let transparent = drawn(&path, &|s| s.variant = crate::Variant::Transparent);
            assert!(!opaque.is_empty());
            assert_eq!(opaque, transparent, "{points:?}");
        }
    }

    /// With the adjustment a line under one pixel of the finished picture is 4 pixels across (ISO
    /// 32000-2 10.7.5) and one of exactly that pixel goes the thick way (5); under a matrix that
    /// is not uniform a single segment is judged by its own width; without the adjustment nothing
    /// changes.
    #[test]
    fn output_pixel_widens_the_adjusted_thin_line() {
        // The pixels of each column of `cols`.
        let across = |runs: &Runs, cols: std::ops::Range<i32>| -> Vec<i64> {
            cols.map(|c| {
                let column = PixelRect {
                    x0: c,
                    x1: c + 1,
                    ..PAGE
                };
                runs.clip_rect(&column).count() as i64
            })
            .collect()
        };
        // A line of the device points `a`, `b` under the matrix `m`.
        let line = |m: [f32; 6], a: (f64, f64), b: (f64, f64)| {
            let [xx, xy, yx, yy] = [m[0], m[1], m[2], m[3]].map(f64::from);
            let det = xx * yy - xy * yx;
            let back = |(x, y): (f64, f64)| ((x * yy - y * yx) / det, (y * xx - x * xy) / det);
            let mut path = Path::new(m);
            path.move_to(back(a).0, back(a).1);
            path.line_to(back(b).0, back(b).1);
            path
        };
        let adjusted = |path: &Path, width: f32| {
            drawn(path, &|s| {
                (s.width, s.adjust, s.gs_adjust) = (width, true, true);
            })
        };
        let one = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let level = line(one, (10.0, 42.0), (90.0, 42.0));
        for (width, want) in [(0.4, 4), (2.4, 4), (3.96, 4), (4.0, 5)] {
            let got = across(&adjusted(&level, width), 20..80);
            assert_eq!(got, vec![want; 60], "{width}");
        }
        let (sin, cos) = (0.5, 0.75f32.sqrt());
        let turned = line([cos, sin, -sin, cos, 0.0, 0.0], (10.0, 20.0), (90.0, 66.2));
        for width in [2.4, 3.96] {
            let got = across(&adjusted(&turned, width), 20..80);
            assert_eq!(got, vec![4; 60], "turned {width}");
        }
        let flat = [10.0, 0.0, 0.0, 0.1, 0.0, 0.0];
        for end in [42.0, 60.0] {
            let got = across(
                &adjusted(&line(flat, (10.0, 42.0), (90.0, end)), 1.0),
                20..80,
            );
            assert!(got.iter().all(|&n| n >= 4), "flattened to {end}: {got:?}");
        }
        // D4: without `/SA`, and a nonzero width in a Type 3 glyph.
        for (width, glyph) in [(2.4, false), (0.4, true)] {
            let of = |side: u8| {
                drawn(&level, &|s| {
                    (s.width, s.glyph, s.output_pixel) = (width, glyph, side);
                })
            };
            assert_eq!(of(4), of(1), "{width} {glyph}");
        }
    }

    /// A thin segment under transparency — a polygon with adjustment: a horizontal at an integer
    /// y without adjustment — in the row above, with adjustment — in its own; the gs adjustment
    /// with `/SA` unset (`gs_adjust`) moves the polygon — a divergence count, as for a piece. A
    /// slanted polygon is not moved by the adjustment, and a thin line without the flag is never
    /// adjusted by gs (§17.6) — there is no count there, although `adjust` ≠ `gs_adjust`. The
    /// count has the kind `adjust` and no other.
    ///
    #[test]
    fn transparent_thin_adjust_counts_differs() {
        let path = device(&[(10.0, 40.0), (60.0, 40.0)]);
        let slant = device(&[(10.0, 40.0), (60.0, 47.3)]);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let go = |path: &Path, variant: crate::Variant, adjust: bool, gs_adjust: bool| {
            let s = Stroke {
                width: 0.0,
                cap: Cap::Butt,
                join: Join::Miter,
                miter: 10.0,
                dash: None,
                adjust,
                gs_adjust,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &Limits::default(),
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let runs = stroke_area(path, &s, &mut Gradient::default(), &mut spent).unwrap();
            (
                runs.bounds().map(|b| (b.y0, b.y1)),
                spent.gs_differs,
                spent.kinds,
            )
        };
        let t = crate::Variant::Transparent;
        let none = StrokeKinds::default();
        let adjust = StrokeKinds {
            adjust: true,
            ..none
        };
        assert_eq!(go(&path, t, false, true), (Some((39, 40)), 1, adjust));
        assert_eq!(go(&path, t, true, true), (Some((40, 41)), 0, none));
        assert_eq!(go(&path, t, false, false), (Some((39, 40)), 0, none));
        // Slanted: the adjustment does not change it — the same pixels, no count.
        assert_eq!(go(&slant, t, false, true), go(&slant, t, true, true));
        assert_eq!(go(&slant, t, false, true).1, 0);
        // Without the flag — a thin line of §4.2: no adjustment either in gs or in the engine.
        let o = crate::Variant::Opaque;
        assert_eq!(go(&path, o, false, true), go(&path, o, true, true));
        assert_eq!(go(&path, o, false, true).1, 0);
        assert_eq!(go(&slant, o, false, true).1, 0);
    }

    /// Zero segments are skipped (§11.1): a trailing zero segment does not cancel the end by `J` of
    /// a thin polygon under transparency — the pixels and the contour box are the same as without
    /// it; likewise with a zero segment at the start and in the middle of the polyline.
    ///
    #[test]
    fn transparent_thin_end_cap_survives_zero_segment() {
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let go = |points: &[(f64, f64)], cap: Cap, variant: crate::Variant| {
            let s = Stroke {
                width: 0.0,
                cap,
                join: Join::Miter,
                miter: 10.0,
                dash: None,
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &Limits::default(),
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let runs = stroke_area(&device(points), &s, &mut Gradient::default(), &mut spent);
            (format!("{:?}", runs.unwrap()), spent.thin_frame)
        };
        let line = [(10.0, 40.5), (60.0, 40.5), (60.0, 70.25)];
        let zeros: [&[(f64, f64)]; 3] = [
            &[(10.0, 40.5), (60.0, 40.5), (60.0, 70.25), (60.0, 70.25)],
            &[(10.0, 40.5), (10.0, 40.5), (60.0, 40.5), (60.0, 70.25)],
            &[(10.0, 40.5), (60.0, 40.5), (60.0, 40.5), (60.0, 70.25)],
        ];
        for variant in [crate::Variant::Transparent, crate::Variant::Opaque] {
            for cap in [Cap::Butt, Cap::Round, Cap::Square] {
                let plain = go(&line, cap, variant);
                for z in zeros {
                    assert_eq!(go(z, cap, variant), plain, "{variant:?} {cap:?} {z:?}");
                }
            }
        }
        // The end by `J` is really visible: a square one is longer than a flat one.
        let t = crate::Variant::Transparent;
        assert_ne!(go(&line, Cap::Square, t).0, go(&line, Cap::Butt, t).0);
    }

    /// T-need-raster, strokes: the need of a dashed opaque polyline, whose pieces each run under
    /// the room less the earlier pieces' work (its work need is decided by a late piece), and of
    /// the same stroke under transparency, whose pieces go to the combined path (its bytes against
    /// the room, then its fill under the room less them), passes at itself and refuses one less in
    /// each kind.
    #[test]
    fn stroke_need_is_the_least_room() {
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let array = [6.0f32, 3.0];
        let path = device(&[(5.0, 10.0), (90.0, 20.0), (15.0, 50.0), (85.0, 90.0)]);
        // A line placed on the finished picture's pixels.
        let line = device(&[(5.0, 10.0), (90.0, 10.0)]);
        let grid = Grid {
            picture: PAGE,
            clip: PAGE,
            whole: true,
        };
        for (variant, path, grid) in [
            (crate::Variant::Opaque, &path, None),
            (crate::Variant::Transparent, &path, None),
            (crate::Variant::Opaque, &line, Some(grid)),
        ] {
            let need = crate::testing::need_holds(|work, memory| {
                let fill_limits = Limits {
                    work,
                    memory,
                    ..Limits::default()
                };
                let s = Stroke {
                    width: 3.0,
                    cap: Cap::Butt,
                    join: Join::Miter,
                    miter: 10.0,
                    dash: grid.is_none().then_some(Dash {
                        array: &array,
                        phase: 0.0,
                    }),
                    adjust: grid.is_some(),
                    gs_adjust: false,
                    gs: false,
                    glyph: false,
                    output_pixel: if grid.is_some() { 2 } else { 1 },
                    grid,
                    flatness: 1.0,
                    variant,
                    reflected: true,
                    clip: &clip,
                    frame: &frame,
                    fill_limits: &fill_limits,
                    limits: &limits,
                };
                let mut spent = StrokeWork::default();
                let runs = stroke_area(path, &s, &mut Gradient::default(), &mut spent)?;
                Ok(((format!("{runs:?}"), spent.fill, spent.memory), spent.need))
            });
            assert!(need.work > 0, "{variant:?}");
        }
    }

    /// The common stroke path under transparency lives while its fill goes on: the memory in the
    /// count — the path plus the fill, the fill gets the remainder of the limit. A limit equal to
    /// the count passes with the same pixels; one byte less — `Limit` `memory`.
    ///
    #[test]
    fn transparent_combined_path_memory_counted() {
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let array = [0.7f32, 0.5];
        let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        for k in 0..12 {
            let y = 5.0 + 7.5 * f64::from(k);
            path.move_to(3.0, y);
            path.line_to(96.0, y + 2.5);
        }
        let go = |memory: u64| {
            let fill_limits = Limits {
                memory,
                ..Limits::default()
            };
            let s = Stroke {
                width: 2.0,
                cap: Cap::Round,
                join: Join::Round,
                miter: 10.0,
                dash: Some(Dash {
                    array: &array,
                    phase: 0.0,
                }),
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Transparent,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &fill_limits,
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let runs = stroke_area(&path, &s, &mut Gradient::default(), &mut spent);
            (runs.map(|r| format!("{r:?}")), spent.fill.memory)
        };
        let (runs, counted) = go(u64::MAX);
        assert!(runs.is_ok());
        let limit_of = |memory: u64| match go(memory).0 {
            Err(Error::Limit {
                what: "memory",
                need,
                limit,
            }) => (need, limit),
            other => panic!("{memory}: expected Limit memory, got {other:?}"),
        };
        // A limit equal to the count is small for the fill: its check is an upper estimate. The
        // fill refusal — with the limit minus the path: the path memory B.
        let b = counted - limit_of(counted).1;
        assert!(b > 0 && b < counted, "{b} {counted}");
        // The path accumulates up to B: one byte less — a refusal on it (exactly B is needed); at B
        // and more the fill gets the remainder.
        assert_eq!(limit_of(b - 1), (b, b - 1));
        assert_eq!(limit_of(b).1, 0);
        assert_eq!(limit_of(b + 1000).1, 1000);
    }

    /// Pixels of thin segments — the limit before enumeration.
    #[test]
    fn thin_pixels_limit_before_painting() {
        let limits = StrokeLimits {
            thin_pixels: 50,
            ..StrokeLimits::default()
        };
        let (got, spent) = run(&device(&[(1.0, 1.0), (90.0, 80.0)]), 0.0, &limits);
        assert!(matches!(
            got,
            Err(Error::Limit {
                what: "stroke_thin_pixels",
                ..
            })
        ));
        assert_eq!(spent.thin_pixels, 0);
        let (got, _) = run(
            &device(&[(1.0, 1.0), (90.0, 80.0)]),
            0.0,
            &StrokeLimits::default(),
        );
        // Almost horizontal: a pixel per column with the centre in [1, 90).
        assert_eq!(got.unwrap().count(), 89);
    }

    /// A path beyond ±2²³ px with distant curves — the segment count before generation,
    /// without copying the points (the union memory is untouched).
    #[test]
    fn far_curves_are_counted_before_points() {
        let mut p = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        p.move_to(50.0, 50.0);
        for i in 0..64 {
            let y = 50.0 + f64::from(i);
            p.curve_to(1e12, y, -1e12, y + 0.5, 50.0, y + 1.0);
        }
        let limits = StrokeLimits {
            segments: 1000,
            ..StrokeLimits::default()
        };
        let (got, spent) = run(&p, 2.0, &limits);
        assert!(matches!(
            got,
            Err(Error::Limit {
                what: "stroke_segments",
                ..
            })
        ));
        assert!(spent.beyond_gs);
        assert_eq!((spent.segments, spent.pieces, spent.memory), (0, 0, 0));
    }

    /// R13, A2: a line up to 10⁹ px — the same pixels as the same line clipped by the box 2¹⁶ + 2R;
    /// 10³⁰ and infinity — no panic, two runs are equal.
    #[test]
    fn far_line_equals_cut_line() {
        let limits = StrokeLimits::default();
        let reach = 1.0 * std::f64::consts::SQRT_2;
        let edge = 100.0 + FRAME_MARGIN + 2.0 * reach;
        let (far, spent) = run(&device(&[(10.0, 50.0), (1e9, 50.3)]), 2.0, &limits);
        let t = (edge - 10.0) / (1e9 - 10.0);
        let cut = device(&[(10.0, 50.0), (edge, 50.0 + 0.3 * t)]);
        let (near, _) = run(&cut, 2.0, &limits);
        assert!(spent.beyond_gs);
        assert_eq!(far.unwrap(), near.unwrap());
        for x in [1e30, f64::INFINITY, f64::NAN] {
            let path = device(&[(10.0, 50.0), (x, 60.0), (20.0, x)]);
            let a = run(&path, 2.0, &limits).0;
            let b = run(&path, 2.0, &limits).0;
            assert_eq!(a, b);
        }
    }

    /// A2: the dash `[]` = no dash on a polyline, a closed subpath and a curve. A dash finer than
    /// the gs threshold §10.2 (gs — solid) goes as dashes, as ISO 32000-1 §8.4.3.6 prescribes (the
    /// standard overrides gs), and is counted in `gs_differs`; a coarse one is not counted. The
    /// count has the kind `dash` and no other.
    #[test]
    fn empty_dash_equals_solid() {
        let mut curve = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        curve.move_to(10.0, 10.0);
        curve.curve_to(80.0, 5.0, 20.0, 90.0, 90.0, 90.0);
        let mut closed = device(&[(10.0, 10.0), (60.0, 15.0), (30.0, 70.0)]);
        closed.close();
        let limits = StrokeLimits::default();
        for path in [
            device(&[(5.0, 5.0), (90.0, 40.0), (20.0, 80.0)]),
            closed,
            curve,
        ] {
            for width in [0.0, 3.0] {
                let solid = run(&path, width, &limits).0.unwrap();
                let dash = |array: &[f32], phase: f64| {
                    run_dash(&path, width, &limits, Some(Dash { array, phase }))
                        .0
                        .unwrap()
                };
                assert_eq!(dash(&[], 0.0), solid);
                assert_eq!(dash(&[], 7.5), solid);
                assert_ne!(dash(&[5.0, 4.0], 0.0), solid);
                let counted = |array: &[f32]| {
                    let work = run_dash(&path, width, &limits, Some(Dash { array, phase: 0.3 })).1;
                    (work.gs_differs, work.kinds)
                };
                let dash = StrokeKinds {
                    dash: true,
                    ..StrokeKinds::default()
                };
                // |det| = 1: the gs threshold — 0.5 px, at hw = 1.5 — 0.5/hw ≈ 0.33 px.
                assert_eq!(counted(&[0.3, 0.2]), (1, dash));
                assert_eq!(counted(&[5.0, 4.0]), (0, StrokeKinds::default()));
            }
        }
    }

    /// A dash finer than the gs threshold (§10.2) — the same pixels as its dashes written as
    /// subpaths (ISO 32000-1 §8.4.3.6): a polyline along the axes, binary numbers, the dash
    /// boundaries not at vertices; one vertex inside a dash (a join), the other in a gap (no join).
    /// The rollback (solid at a fine dash) fails the test. The count has the kind `dash` and no
    /// other.
    #[test]
    fn small_dash_equals_its_dashes() {
        let points: [(f64, f64); 4] = [(10.0, 20.0), (60.0, 20.0), (60.0, 70.0), (20.0, 70.0)];
        let (array, phase) = ([0.25f32, 0.125], 0.0625f64);
        // The point at distance `t` along the polyline.
        let at = |t: f64| {
            let mut left = t;
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                let len = (b.0 - a.0).abs() + (b.1 - a.1).abs();
                if left <= len {
                    let k = left / len;
                    return (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
                }
                left -= len;
            }
            points[points.len() - 1]
        };
        let vertices = [50.0f64, 100.0];
        let total = 140.0f64;
        let period = 0.375f64;
        let mut explicit = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let mut k = 0.0f64;
        loop {
            let (a, b) = (k * period - phase, k * period - phase + 0.25);
            if a >= total {
                break;
            }
            let (a, b) = (a.max(0.0), b.min(total));
            let p = at(a);
            explicit.move_to(p.0, p.1);
            for v in vertices {
                if a < v && v < b {
                    let q = at(v);
                    explicit.line_to(q.0, q.1);
                }
            }
            let q = at(b);
            explicit.line_to(q.0, q.1);
            k += 1.0;
        }
        let limits = StrokeLimits::default();
        for width in [0.0, 3.0] {
            let (dashed, spent) = run_dash(
                &device(&points),
                width,
                &limits,
                Some(Dash {
                    array: &array,
                    phase,
                }),
            );
            assert_eq!(spent.gs_differs, 1);
            assert_eq!(
                spent.kinds,
                StrokeKinds {
                    dash: true,
                    ..StrokeKinds::default()
                }
            );
            let (own, spent) = run(&explicit, width, &limits);
            assert_eq!(spent.gs_differs, 0);
            assert_eq!(dashed.unwrap(), own.unwrap(), "{width}");
        }
    }

    /// The dash array is walked on every stroke, and its length is written off in
    /// `stroke_segments` before parsing. A dash of 10⁶ elements and up to 10⁵ strokes `0 0 m 0 0
    /// l S`: `Limit` no later than the stroke ⌊2²⁶ / 10⁶⌋ + 1, not after 10⁵ full walks of the
    /// array (the rollback — without writing off — makes the test fail on it).
    #[test]
    fn long_dash_array_is_charged_per_stroke() {
        let array = vec![1.0f32; 1_000_000];
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let s = Stroke {
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 10.0,
            dash: Some(Dash {
                array: &array,
                phase: 0.0,
            }),
            adjust: false,
            gs_adjust: false,
            gs: false,
            glyph: false,
            output_pixel: 1,
            grid: None,
            flatness: 1.0,
            variant: crate::Variant::Opaque,
            reflected: true,
            clip: &clip,
            frame: &frame,
            fill_limits: &Limits::default(),
            limits: &limits,
        };
        let path = device(&[(0.0, 0.0), (0.0, 0.0)]);
        let bound = limits.segments / array.len() as u64 + 1;
        let mut spent = StrokeWork::default();
        let mut gradient = Gradient::default();
        for n in 1..=100_000u64 {
            match stroke(&path, &s, &mut gradient, &mut spent, &mut |_| Ok(())) {
                Ok(()) => assert!(
                    n < bound,
                    "stroke {n} without Limit: the array is not written off"
                ),
                Err(error) => {
                    assert!(
                        matches!(
                            error,
                            Error::Limit {
                                what: "stroke_segments",
                                ..
                            }
                        ),
                        "{error:?}"
                    );
                    assert!(spent.segments <= limits.segments);
                    return;
                }
            }
        }
        panic!("10⁵ strokes without Limit");
    }

    /// The exact count of a curve (`flatten::exact_count`) halves it — 2^(k−10) calls, and the
    /// subpath count does not spend the work that it limits. (a) 10⁴ curves across the whole
    /// working range in the branch `f == 0` (k = 25): without leaving the loop by the sum — 10⁴
    /// full counts; (b) a distant path (R13) with curves in the cut box, k = 39: without checking
    /// 2^k before counting — 2^30 calls already on the first curve. Both — `Limit`
    /// `stroke_segments` faster than the threshold (the rollback of any part fails the test).
    #[test]
    fn curve_count_stops_at_budget() {
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(1);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let go = |path: &Path, width: f32| {
            let s = Stroke {
                width,
                cap: Cap::Butt,
                join: Join::Round,
                miter: 10.0,
                dash: None,
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Opaque,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &Limits::default(),
                limits: &limits,
            };
            // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock
            // sample also measures the load of the machine. The stroke runs on the calling
            // thread.
            let mut last = None;
            let [time] = cpu_time::least(cpu_time::ROUNDS, |_| {
                let mut spent = StrokeWork::default();
                let (time, got) = cpu_time::spent(|| {
                    stroke(path, &s, &mut Gradient::default(), &mut spent, &mut |_| {
                        Ok(())
                    })
                });
                last = Some((got, spent));
                time
            });
            let (got, spent) = last.expect("cpu_time::least takes at least one sample");
            (got, time, spent)
        };
        // Curves back and forth along y = 50; the y spread is 1 `fixed`: at `hw` ≥ 1 px part of the
        // y tolerance is 0, that is `f = 0`, and k — by the spread of the ends.
        let zigzag = |x: f64, n: usize| {
            let mut p = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            p.move_to(-x, 50.0);
            for i in 0..n {
                let (from, to, y) = if i % 2 == 0 {
                    (-x, x, 50.0 + 1.0 / 256.0)
                } else {
                    (x, -x, 50.0)
                };
                let third = (to - from) / 3.0;
                p.curve_to(from + third, 50.0, to - third, 50.0, to, y);
            }
            p
        };
        let limited = |got: &Result<(), Error>| {
            matches!(
                got,
                Err(Error::Limit {
                    what: "stroke_segments",
                    ..
                })
            )
        };
        // (a) Ends at ±(2²³ − 1) px, inside the gs range.
        let (got, time, spent) = go(&zigzag(8_388_607.0, 10_000), 2.0);
        assert!(limited(&got) && !spent.beyond_gs, "{got:?}");
        assert!(time < LIMIT, "(a): {time:?}");
        // (b) hw = 2³⁸ px: the cut box is ±2R ≈ ±7.8·10¹¹ px, the curves up to ±10¹¹ px in it.
        let (got, time, spent) = go(&zigzag(1e11, 100), 549_755_813_888.0);
        assert!(limited(&got) && spent.beyond_gs, "{got:?}");
        assert!(time < LIMIT, "(b): {time:?}");
    }

    /// The union memory `stroke_area` is checked against the `memory` limit of the fill before the
    /// reserve. A dash across the page — many small pieces: with a limit below the union memory
    /// but not below the piece memory, `stroke_area` gives `Limit` `memory`, while the direct
    /// painting `stroke` with the same limit does not; with a limit equal to the count — the same
    /// area (the rollback of the check fails the test).
    #[test]
    fn union_memory_is_limited() {
        let path = device(&[(1.0, 2.0), (99.0, 98.0), (2.0, 97.0), (98.0, 3.0)]);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let array = [1.0f32, 1.0];
        let go = |memory: u64, area: bool| {
            let fill_limits = Limits {
                memory,
                ..Limits::default()
            };
            let s = Stroke {
                width: 2.0,
                cap: Cap::Butt,
                join: Join::Miter,
                miter: 10.0,
                dash: Some(Dash {
                    array: &array,
                    phase: 0.0,
                }),
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Opaque,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &fill_limits,
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let got = if area {
                stroke_area(&path, &s, &mut Gradient::default(), &mut spent)
            } else {
                stroke(&path, &s, &mut Gradient::default(), &mut spent, &mut |_| {
                    Ok(())
                })
                .map(|()| Runs::default())
            };
            (got, spent)
        };
        let (whole, spent) = go(u64::MAX, true);
        let whole = whole.unwrap();
        let (piece, union) = (spent.fill.memory, spent.memory);
        assert!(spent.pieces > 100 && 2 * piece < union, "{spent:?}");
        let limit = union / 2;
        let (got, _) = go(limit, true);
        assert!(
            matches!(got, Err(Error::Limit { what: "memory", .. })),
            "{got:?}"
        );
        assert!(go(limit, false).0.is_ok());
        assert_eq!(go(union, true).0.unwrap(), whole);
    }

    /// gs mode: a dash finer than the gs threshold — solid, a non-zero width thinner than a pixel —
    /// as a thin path, like `0 w`; no count. Without the mode — dashes and pieces, count 1. The
    /// rollback of these two switches fails the test; the `a[0]` error in gs mode is caught by
    /// `gs_mode_equals_gs_canon` (`tests/stroke_table.rs`, Zh41), the device adjustment in gs mode
    /// — by the stand and the random pages A3. Without the mode the dash count has the kind `dash`,
    /// the thin width the kind `thin`.
    #[test]
    fn gs_mode_takes_gs_rules() {
        let path = device(&[(5.0, 5.0), (90.0, 40.0), (20.0, 80.0)]);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let array = [0.3f32, 0.2];
        let go = |width: f32, dashed: bool, gs: bool| {
            let s = Stroke {
                width,
                cap: Cap::Butt,
                join: Join::Miter,
                miter: 10.0,
                dash: dashed.then_some(Dash {
                    array: &array,
                    phase: 0.0,
                }),
                adjust: false,
                gs_adjust: false,
                gs,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Opaque,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &Limits::default(),
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let runs = stroke_area(&path, &s, &mut Gradient::default(), &mut spent).unwrap();
            (runs, spent.gs_differs, spent.kinds)
        };
        let none = StrokeKinds::default();
        let (solid, counted, _) = go(3.0, false, false);
        assert_eq!(counted, 0);
        assert_eq!(go(3.0, true, true), (solid.clone(), 0, none));
        let (dashes, counted, kinds) = go(3.0, true, false);
        assert!(dashes != solid && counted == 1);
        assert_eq!(kinds, StrokeKinds { dash: true, ..none });
        let (zero, _, _) = go(0.0, false, false);
        assert_eq!(go(0.5, false, true), (zero.clone(), 0, none));
        let (pieces, counted, kinds) = go(0.5, false, false);
        assert!(pieces != zero && counted == 1);
        assert_eq!(kinds, StrokeKinds { thin: true, ..none });
    }

    /// For `0 w` with `M` beyond f32 the stroke box extension is 0·∞ = NaN; the stroke goes the
    /// same as with `M` 10 (a thin path does not depend on `M`). The rollback (without the
    /// finiteness check) — the stroke silently disappears, the test fails.
    ///
    #[test]
    fn zero_width_with_infinite_miter_is_drawn() {
        let path = device(&[(10.0, 10.0), (80.0, 20.0), (30.0, 70.0)]);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let go = |miter: f32| {
            let s = Stroke {
                width: 0.0,
                cap: Cap::Butt,
                join: Join::Miter,
                miter,
                dash: None,
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Opaque,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &Limits::default(),
                limits: &limits,
            };
            stroke_area(
                &path,
                &s,
                &mut Gradient::default(),
                &mut StrokeWork::default(),
            )
            .unwrap()
        };
        let finite = go(10.0);
        assert_ne!(finite, Runs::default());
        assert_eq!(go(f32::INFINITY), finite);
    }

    /// The remainder of the work limit `Limits::work` — for all pieces of the stroke together: each
    /// piece fits the limit, but their sum does not.
    #[test]
    fn piece_work_shares_caller_budget() {
        let path = device(&[
            (10.0, 10.0),
            (90.0, 12.0),
            (12.0, 30.0),
            (88.0, 50.0),
            (15.0, 70.0),
            (85.0, 90.0),
        ]);
        let limits = StrokeLimits::default();
        let clip = Area::Rect(PAGE);
        let frame = Frame::new(100, 100).unwrap();
        let go = |work: u64| {
            let fill_limits = Limits {
                work,
                ..Limits::default()
            };
            let s = Stroke {
                width: 6.0,
                cap: Cap::Round,
                join: Join::Round,
                miter: 10.0,
                dash: None,
                adjust: false,
                gs_adjust: false,
                gs: false,
                glyph: false,
                output_pixel: 1,
                grid: None,
                flatness: 1.0,
                variant: crate::Variant::Opaque,
                reflected: true,
                clip: &clip,
                frame: &frame,
                fill_limits: &fill_limits,
                limits: &limits,
            };
            let mut spent = StrokeWork::default();
            let got = stroke(&path, &s, &mut Gradient::default(), &mut spent, &mut |_| {
                Ok(())
            })
            .map(|()| spent.fill.total());
            (got, spent)
        };
        let (total, spent) = go(u64::MAX);
        let total = total.unwrap();
        assert_eq!(spent.pieces, 5);
        // Pieces of equal length: a limit of half the sum holds any piece alone but not all
        // together (the rollback — the whole limit for every piece — fails the test).
        let half = total / 2;
        let (got, _) = go(half);
        assert!(
            matches!(got, Err(Error::Limit { what: "work", .. })),
            "{got:?}"
        );
        assert!(go(total).0.is_ok());
    }

    /// A stroke for [`strokes_by_window`] and [`frame_by_window`]: flatness 1, no adjustment.
    fn plain<'a>(width: f32, clip: &'a Area, frame: &'a Frame) -> Stroke<'a> {
        static FILL: std::sync::LazyLock<Limits> = std::sync::LazyLock::new(Limits::default);
        static LIMITS: std::sync::LazyLock<StrokeLimits> =
            std::sync::LazyLock::new(StrokeLimits::default);
        Stroke {
            width,
            cap: Cap::Round,
            join: Join::Round,
            miter: 10.0,
            dash: None,
            adjust: false,
            gs_adjust: false,
            gs: false,
            glyph: false,
            output_pixel: 1,
            grid: None,
            flatness: 1.0,
            variant: crate::Variant::Opaque,
            reflected: true,
            clip,
            frame,
            fill_limits: &FILL,
            limits: &LIMITS,
        }
    }

    /// The window `w` of a raster of `side` rows and columns, unbounded at its edges.
    fn held(w: &PixelRect, side: i32) -> Held {
        let open = |a: i32, z: i32| {
            let a = if a == 0 { i32::MIN } else { a };
            (a, if z == side { i32::MAX } else { z })
        };
        Some((open(w.y0, w.y1), open(w.x0, w.x1)))
    }

    /// A stroke in a window against the whole stroke, for every window of one row, of one column
    /// and of 16 x 16 pixels: the runs inside the window are the whole's, runs that differ
    /// outside it are marked, and what does not depend on the window is the whole's. Over 50
    /// pieces with curves, one rectangle and zero height are the three facts the fill of the
    /// common path takes of the whole stroke.
    #[test]
    fn strokes_by_window() {
        const SIDE: i32 = 48;
        let zigzag: Vec<(f64, f64)> = (0..=60)
            .map(f64::from)
            .map(|i| (3.3 + 0.7 * i, 24.0 + 19.0 * (i * 2.399).sin()))
            .collect();
        let mut curve = device(&[(4.2, 40.1)]);
        curve.curve_to(10.0, -12.0, 40.0, 60.0, 44.3, 6.7);
        let mut ring = device(&[(8.0, 8.0), (40.0, 8.0), (40.0, 39.0), (8.0, 39.0)]);
        ring.close();
        let dash = Dash {
            array: &[5.0, 3.0],
            phase: 1.5,
        };
        let (clip, frame) = (
            Area::Rect(PixelRect {
                x0: 0,
                y0: 0,
                x1: SIDE,
                y1: SIDE,
            }),
            Frame::new(SIDE as u32, SIDE as u32).unwrap(),
        );
        let of = |width: f32| plain(width, &clip, &frame);
        let miter = Stroke {
            cap: Cap::Butt,
            join: Join::Miter,
            ..of(4.0)
        };
        let tip = device(&[(6.0, 10.0), (36.0, 15.0), (7.0, 21.0)]);
        let steep = device(&[(16.2, 2.7), (19.1, 45.3)]);
        let cases = [
            ("zigzag", device(&zigzag), of(3.0)),
            ("tip", tip, miter),
            (
                "dashed curve",
                curve,
                Stroke {
                    dash: Some(dash),
                    ..of(2.0)
                },
            ),
            ("steep hairline", steep, of(0.0)),
            (
                "frame of zero width",
                ring.clone(),
                Stroke {
                    width: 0.0,
                    ..miter
                },
            ),
            (
                "frame 0.001 wide",
                ring,
                Stroke {
                    width: 0.001,
                    ..miter
                },
            ),
        ];
        let rect = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
        let mut windows = Vec::new();
        for k in 0..SIDE {
            windows.push(rect(0, k, SIDE, k + 1));
            windows.push(rect(k, 0, k + 1, SIDE));
        }
        for k in 0..9 {
            let (x, y) = (k % 3 * 16, k / 3 * 16);
            windows.push(rect(x, y, x + 16, y + 16));
        }
        for (name, path, s) in &cases {
            for variant in [crate::Variant::Opaque, crate::Variant::Transparent] {
                let s = Stroke { variant, ..*s };
                let go = |window: Held| {
                    let (mut gradient, mut work) = (Gradient::default(), StrokeWork::default());
                    let mut cut = RowCut::default();
                    let runs =
                        stroke_area_rows(path, &s, &mut gradient, &mut work, (window, &mut cut))
                            .unwrap();
                    let uncut = (
                        (work.segments, work.edges, work.pieces, work.thin_pixels),
                        (work.kinds, work.beyond_gs, work.gs_differs),
                        (work.gradient_after, work.thin_frame),
                        format!("{gradient:?}"),
                    );
                    (runs, cut.cut, uncut)
                };
                let (whole, _, facts) = go(None);
                for w in &windows {
                    let (runs, cut, got) = go(held(w, SIDE));
                    let inside = Area::Rect(*w);
                    let why = format!("{name}, {variant:?}, {w:?}");
                    assert_eq!(inside.cut(&runs), inside.cut(&whole), "{why}: the pixels");
                    assert!(cut || runs == whole, "{why}: the mark");
                    assert_eq!(got, facts, "{why}: the uncut fields");
                }
            }
        }
    }

    /// A frame round a raster of 4,000 pixels builds in a window the records of the sides that
    /// meet it at most: no piece is walked that misses the window's rows or columns.
    #[test]
    fn frame_by_window() {
        const SIDE: i32 = 4_000;
        let end = f64::from(SIDE) - 5.0;
        let mut path = device(&[(5.0, 5.0), (end, 5.0), (end, end), (5.0, end)]);
        path.close();
        let clip = Area::Rect(PixelRect {
            x0: 0,
            y0: 0,
            x1: SIDE,
            y1: SIDE,
        });
        let frame = Frame::new(SIDE as u32, SIDE as u32).unwrap();
        let records = |x: i32, y: i32| {
            let w = PixelRect {
                x0: x,
                y0: y,
                x1: x + 64,
                y1: y + 64,
            };
            let mut work = StrokeWork::default();
            let window = (held(&w, SIDE), &mut RowCut::default());
            let s = Stroke {
                join: Join::Miter,
                ..plain(6.0, &clip, &frame)
            };
            stroke_area_rows(&path, &s, &mut Gradient::default(), &mut work, window).unwrap();
            work.fill.records
        };
        assert_eq!(records(2_000, 2_000), 0, "a window no side meets");
        // The left side alone, at most its chain over every row of the side: two edges a row and
        // the rows of its two corners. The top side: its 6 rows, the pixels of two corners beyond them.
        let (left, top) = (records(0, 2_000), records(2_000, 0));
        assert!(
            (1..=2 * 4_000 + 64).contains(&left),
            "the left side: {left}"
        );
        assert!((1..=64).contains(&top), "the top side: {top}");
    }

    /// A search in rows that the path does not meet costs what it made for them all the same, as
    /// a clip built a block at a time asks once a block: a stroke its segments and piece edges,
    /// a fill its edges.
    #[test]
    fn a_search_beside_the_path_is_counted() {
        const SIDE: i32 = 400;
        let line: Vec<_> = (0..100)
            .map(|i| (10.0 + f64::from(i % 2 * 9), 200.0 + f64::from(i)))
            .collect();
        let path = device(&line);
        let clip = Area::Rect(PixelRect {
            x0: 0,
            y0: 0,
            x1: SIDE,
            y1: SIDE,
        });
        let frame = Frame::new(SIDE as u32, SIDE as u32).unwrap();
        let s = plain(3.0, &clip, &frame);
        let beside = Some((0, 100));
        let mut whole = StrokeWork::default();
        let window = (None, &mut RowCut::default());
        stroke_area_rows(&path, &s, &mut Gradient::default(), &mut whole, window).unwrap();
        let (found, work) = stroke_search(&path, &s, &Gradient::default(), None, beside).unwrap();
        assert!(!found);
        assert!(work.records >= whole.segments + whole.edges, "{work:?}");
        let limits = crate::Limits::default();
        let fill = crate::Fill {
            rule: crate::Rule::NonZero,
            coverage: crate::Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let (_, whole) = crate::fill(&path, &fill).unwrap();
        let (found, work) = crate::fill_search(&path, &fill, None, beside).unwrap();
        assert!(!found);
        assert_eq!(work.edges, whole.edges);
    }
}
