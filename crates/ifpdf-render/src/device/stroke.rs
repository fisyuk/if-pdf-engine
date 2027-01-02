//! A stroke in the device: `S`, `s`, `B`, `B*`, `b`, `b*` with the `ifpdf-raster` stroker, with
//! the colour `state.stroke` through the colour conversion (`Op::Stroke`, the flag `OP`), the
//! clip of the moment of painting. Each piece and thin segment is painted at once: the colourant
//! is opaque, the result is the union.
//!
//!
//!
//!
//! The memory of the 'gradient of strokes' recognizer (§5.4) lives in the page device (R8): strokes
//! write and erase it by §5.4; a fill, an image and text showing on a page without transparency do
//! not erase it (measurement B72) — the device marks them with [`Gradient::event`] for the risk
//! counter. Under the flag 'compositor' — [`Gradient::forget`].

use std::sync::Arc;

use ifpdf_color::{Op, Painted};
use ifpdf_content::{ColorSpace, GState, PaintKind};
use ifpdf_raster::{Cap, Dash, Gradient, Join, PixelRect, Runs, Stroke, StrokeLimits, StrokeWork};

use super::{Device, compose};
use crate::geometry::Layout;
use crate::{Error, Options};

/// The strokes of a page: the memory of the recognizer, the count and the limits per page, the
/// defaults of the state.
pub(super) struct Strokes {
    /// The memory of the §5.4 recognizer (R8): a new page — empty.
    gradient: Gradient,
    /// The flag 'compositor' (R8): gs enables the transparency compositor by the resources of the
    /// page, and then a fill, the start of an image and of text showing erase the memory (the
    /// stroke under a compositor is composed).
    compositor: bool,
    /// The count of the strokes of a page (R14): the limits — by the accumulated.
    work: StrokeWork,
    limits: StrokeLimits,
    /// The gs stroke adjust if `/SA` is not set: a resolution below 150 ppi — for the discrepancy
    /// count and the gs mode. Its own default is `false` (ISO 32000-1, Table 52).
    ///
    gs_adjust: bool,
    /// The gs mode ([`Options::gs_mode`]): the gs rules where a stroke by the standard differs from
    /// it.
    gs: bool,
    /// [`Options::output_pixel`]; 1 in the gs mode.
    output_pixel: u8,
    /// The finished picture ([`Layout::picture`]), and the box a side of a clip on or outside is no
    /// edge at ([`Strokes::grid`]): the raster, or the page clip ([`Layout::clip`]) on a side where
    /// that begins at most one pixel of the picture inside it. A page side that ends inside a pixel
    /// leaves that pixel out.
    picture: (PixelRect, PixelRect),
    /// The depth of Type 3 glyphs: a non-zero width in a glyph, thin for gs, is stroked by a thin
    /// path, as in gs (ISO 32000-1 §10.6.4, last paragraph).
    glyphs: u32,
    /// R₀ — the reflection of the default device matrix: `xy·yx > xx·yy` (§3; R9). For `tiffsep`
    /// and `psdcmyk16` always true.
    reflected: bool,
    /// The dash of the last stroke in `f32` — a copy per `d` and length multiplier, not per stroke:
    /// the same `Arc` of the state with the same multiplier — the same array.
    dash: Option<DashOf>,
    /// The dashes converted ([`Strokes::keep_dash`]).
    #[cfg(test)]
    pub(crate) converted: u64,
    /// Strokes of a glyph path where the rule of ISO 32000-1 §9.3.6 replaced the gs rule (pen and
    /// dash in user space, fill and stroke per glyph): into the discrepancy count and its own
    /// `pdf.by_standard` text.
    pub(super) text_differs: u64,
    /// A stroke that can write the memory (stroke adjustment with a butt cap, the only case
    /// §5.4's write takes) was met on the page: until then the memory is surely empty.
    written: bool,
    /// The last answer of [`Device::cell_clip_box`] and what it was asked about.
    cell_clip: Option<(CellClip, PixelRect)>,
}

/// A clip in a pattern cell: the node, the cell's frame, its offset and the rectangle that the
/// frames of the open `d1` glyphs cut by.
type CellClip = (
    Arc<ifpdf_content::Clip>,
    PixelRect,
    (i32, i32),
    Option<PixelRect>,
);

/// The pen of a glyph path stroke (ISO 32000-1 §9.3.6): the pen matrix is in the path
/// ([`ifpdf_raster::Path::with_pen`]), here the width and the dash multiplier.
///
#[derive(Clone, Copy, Debug)]
pub(super) struct Pen {
    /// |w| for the stroker: the half-width — f32(width/2).
    pub(super) width: f32,
    /// The divisor of the dash lengths and phase (the scale s of a Trm that is a similarity); 1 —
    /// as in the state.
    pub(super) dash_divisor: f64,
    /// The rule of the standard replaced the gs rule for this stroke: pen or dash (§9.3.6).
    pub(super) differs: bool,
}

impl Strokes {
    pub(super) fn new(layout: &Layout, options: &Options, compositor: bool) -> Strokes {
        let [xx, xy, yx, yy, ..] = layout.geometry.default;
        Strokes {
            gradient: Gradient::default(),
            compositor,
            work: StrokeWork::default(),
            limits: StrokeLimits {
                segments: options.limits.stroke_segments,
                edges: options.limits.stroke_edges,
                thin_pixels: options.limits.stroke_thin_pixels,
            },
            // The gs stroke adjust by default: on if min(rx, ry) < 150.
            //
            gs_adjust: {
                let [rx, ry] = options.axes();
                rx.min(ry) < 150.0
            },
            gs: options.gs_mode,
            output_pixel: if options.gs_mode {
                1
            } else {
                options.output_pixel
            },
            picture: (layout.picture, {
                let one = i32::from(options.output_pixel);
                let (w, h) = (layout.geometry.width as i32, layout.geometry.height as i32);
                let clip = layout.clip;
                let side = |of_clip: i32, of_raster: i32| {
                    if (of_clip - of_raster).abs() <= one {
                        of_clip
                    } else {
                        of_raster
                    }
                };
                PixelRect {
                    x0: side(clip.x0, 0),
                    y0: side(clip.y0, 0),
                    x1: side(clip.x1, w),
                    y1: side(clip.y1, h),
                }
            }),
            glyphs: 0,
            reflected: xy * yx > xx * yy,
            dash: None,
            #[cfg(test)]
            converted: 0,
            text_differs: 0,
            written: false,
            cell_clip: None,
        }
    }

    /// Whether a stroke in `state` adjusts (an unset `/SA` is `false`, Table 52; in the gs mode,
    /// the gs fit), as [`Stroke::adjust`] takes it.
    fn adjust(&self, state: &GState<'_>) -> bool {
        state.stroke_adjust.unwrap_or(self.gs && self.gs_adjust)
    }

    /// How many pixels across a thin segment of a stroke of the width `width` in `state` is
    /// ([`ifpdf_raster::thin_side`]): what every bound of a stroke's pixels allows for.
    pub(super) fn side(&self, state: &GState<'_>, width: f32) -> u8 {
        ifpdf_raster::thin_side(width, self.adjust(state), self.gs, self.output_pixel)
    }

    /// The pixels a stroke of the width `width` in `state` can be moved by where its lines are
    /// placed on the finished picture's ([`Strokes::grid`]): one of those, otherwise 0. `tile`:
    /// [`Device::in_tile`]. Where the raster is the picture the lines of a [`Strokes::thick`] stroke
    /// are placed everywhere.
    fn step(&self, state: &GState<'_>, width: f32, tile: bool) -> u8 {
        match self.side(state, width) {
            side if side > 1 && self.placing(tile) => side,
            1 => u8::from(self.thick(state, width, state.ctm.gs)),
            _ => 0,
        }
    }

    /// Whether strokes stand on the page's grid with their ends and corners: not in a Type 3 glyph
    /// nor in a pattern cell, whose copies must look the same at steps that are not whole pixels.
    fn placing(&self, tile: bool) -> bool {
        self.glyphs == 0 && !tile
    }

    /// Where the raster is the picture, a stroke with `/SA true` of the width `width` under the pen
    /// matrix `m` of a pixel and wider in some direction: its lines along an axis are placed. The
    /// stroker decides ([`ifpdf_raster::Stroke::grid`]); a hair under a pixel is a yes here.
    ///
    fn thick(&self, state: &GState<'_>, width: f32, m: [f32; 6]) -> bool {
        self.output_pixel == 1
            && !self.gs
            && self.adjust(state)
            && f64::from(width) / 2.0 * stretch(m) >= 0.5 - 1e-6
    }

    /// The pixels of the finished picture for a stroke under a clip of the outer box `clip`. A side
    /// of it on the raster's own, or on that of the page beside it, is no edge: it goes past the
    /// picture. Where the raster is the picture no side is an edge, and the box goes as it is.
    fn grid(&self, clip: PixelRect, tile: bool) -> Option<ifpdf_raster::Grid> {
        let (picture, sides) = self.picture;
        if self.output_pixel == 1 {
            return self.placing(tile).then_some(ifpdf_raster::Grid {
                picture,
                clip,
                whole: true,
            });
        }
        let low = |v: i32, edge: i32| if v <= edge { i32::MIN } else { v };
        let high = |v: i32, edge: i32| if v >= edge { i32::MAX } else { v };
        self.placing(tile).then_some(ifpdf_raster::Grid {
            picture,
            clip: PixelRect {
                x0: low(clip.x0, sides.x0),
                y0: low(clip.y0, sides.y0),
                x1: high(clip.x1, sides.x1),
                y1: high(clip.y1, sides.y1),
            },
            whole: true,
        })
    }

    /// A culled stroke erases the memory ([`Device::stroke_cull_memory`]).
    pub(super) fn forget_culled(&mut self) {
        self.gradient.forget();
    }

    /// A paint with a stroke part in `state` was met (drawn or culled) that can
    /// leave the memory written.
    pub(super) fn note_writer(&mut self, state: &GState<'_>, tile: bool) {
        if self.writes(state, tile) {
            self.written = true;
        }
    }

    /// Whether a stroke in `state` can leave the memory written: one that adjusts, with a butt cap
    /// or, with placed lines, with any. `tile`: [`Device::in_tile`].
    fn writes(&self, state: &GState<'_>, tile: bool) -> bool {
        let placed = !self.gs && (self.output_pixel == 1 || self.placing(tile));
        self.adjust(state) && (state.line.cap == 0 || placed)
    }

    /// No paint met so far can have written the §5.4 memory ([`Strokes::note_writer`]): it is
    /// empty, and a stroked show that cannot write leaves it so.
    pub(super) fn unwritten(&self) -> bool {
        !self.written
    }

    /// Entry into a Type 3 glyph (`Scope::Glyph`) — also when the glyph is skipped.
    ///
    pub(super) fn enter_glyph(&mut self) {
        self.glyphs += 1;
    }

    /// Exit from a Type 3 glyph.
    pub(super) fn leave_glyph(&mut self) {
        self.glyphs = self.glyphs.saturating_sub(1);
    }

    /// A painting event for the recognizer memory (R8): a fill (including the fill of `B`, `b`
    /// before their stroke), an image, text showing. `sh` is not an event (Z4).
    pub(super) fn mark(&mut self, kind: &PaintKind<'_>) {
        if Self::is_event(kind) {
            self.mark_event();
        }
    }

    /// Whether a paint of `kind` is such an event ([`Strokes::mark`]).
    pub(super) fn is_event(kind: &PaintKind<'_>) -> bool {
        match kind {
            PaintKind::Path { fill, .. } => fill.is_some(),
            PaintKind::Text { .. } | PaintKind::Image(_) => true,
            PaintKind::Shading { .. } => false,
        }
    }

    /// The event itself ([`Strokes::mark`]).
    pub(super) fn mark_event(&mut self) {
        if self.compositor {
            self.gradient.forget();
        } else {
            self.gradient.event();
        }
    }

    /// The dash `dash` over `divisor` is the one kept.
    fn has_dash(&self, dash: &Arc<ifpdf_content::Dash>, divisor: f64) -> bool {
        (self.dash.as_ref())
            .is_some_and(|(arc, bits, _)| Arc::ptr_eq(arc, dash) && *bits == divisor.to_bits())
    }

    /// Keep the dash `dash` over `divisor` for a stroke that reads it ([`kept_dash`]).
    fn keep_dash(&mut self, dash: &Arc<ifpdf_content::Dash>, divisor: f64) {
        if self.has_dash(dash, divisor) {
            return;
        }
        // The elements are already f32 by the gs reading (R3): the conversion is exact. The dash of
        // a glyph path in user space with a similar Trm — lengths / s in f32, as gs would read them
        // from the file.
        let array = dash.array.iter().map(|&v| (v / divisor) as f32).collect();
        self.dash = Some((Arc::clone(dash), divisor.to_bits(), array));
        #[cfg(test)]
        {
            self.converted += 1;
        }
    }
}

/// The dash that `kept` holds of `dash` over `divisor` ([`Strokes::keep_dash`]); an empty one is no
/// dash.
fn kept_dash<'k>(
    kept: &'k Option<DashOf>,
    dash: &ifpdf_content::Dash,
    divisor: f64,
) -> Option<Dash<'k>> {
    let (_, _, array) = kept.as_ref()?;
    (!array.is_empty()).then(|| Dash {
        array,
        phase: dash.phase / divisor,
    })
}

/// The bytes of the numbers of a dash, converted for its stroke or not: the estimate of a stroke
/// does not hang on the strokes before it.
fn dash_memory(dash: &ifpdf_content::Dash) -> u64 {
    (dash.array.len() * size_of::<f32>()) as u64
}

/// The numbers of a dash that are converted without a look at whether its stroke is drawn.
const SHORT_DASH: usize = 64;

/// The dash of a stroke, the bits of its length multiplier and its array in `f32`
/// ([`Strokes::dash`]).
type DashOf = (Arc<ifpdf_content::Dash>, u64, Vec<f32>);

/// The scalars of a cut composed stroke's [`Stroke`] for its search
/// ([`Device::stroke_search_uncut`]), and the dash of the state over its divisor: a later walk
/// reads it when the one kept is another stroke's.
pub(super) struct Scalars {
    width: f32,
    cap: Cap,
    join: Join,
    miter: f32,
    dash: Arc<ifpdf_content::Dash>,
    divisor: f64,
    adjust: bool,
    gs_adjust: bool,
    gs: bool,
    glyph: bool,
    output_pixel: u8,
    /// Taken under the stroke's own clip: a later walk goes under a cut one.
    grid: Option<ifpdf_raster::Grid>,
    flatness: f64,
    variant: ifpdf_raster::Variant,
    reflected: bool,
}

impl Scalars {
    /// The bytes of the numbers of its dash.
    pub(super) fn dash_memory(&self) -> u64 {
        dash_memory(&self.dash)
    }

    /// The margin of this stroke for [`ifpdf_raster::stroke_reaches`].
    fn margin(&self) -> f64 {
        let side = ifpdf_raster::thin_side(self.width, self.adjust, self.gs, self.output_pixel);
        margin(side, if self.grid.is_some() { side } else { 0 })
    }
}

/// How far past the widened path [`ifpdf_raster::stroke_reaches`] looks: half of a thin segment of
/// `side` pixels, and the `step` of a placed stroke ([`Strokes::step`]).
fn margin(side: u8, step: u8) -> f64 {
    f64::from(side) / 2.0 + f64::from(step)
}

/// The line cap code of the state (0…3; the interpreter lets no others through, R10).
fn cap(code: u8) -> Cap {
    match code {
        0 => Cap::Butt,
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Triangle,
    }
}

/// The line join code of the state (0…4).
fn join(code: u8) -> Join {
    match code {
        0 => Join::Miter,
        1 => Join::Round,
        2 => Join::Bevel,
        3 => Join::None,
        _ => Join::Triangle,
    }
}

/// What to do with a stroke by its colour.
enum Draw {
    /// Paint with the values and the mask `ink`, `mask` of the device.
    Paint,
    /// `Separation /None` (and DeviceN of `None` only): the stroke passes without painting — it
    /// writes and erases the recognizer memory, as in gs (measurement Z7).
    Trace,
    /// Overprint without drawn planes — in gs the stroke does not go at all, the memory is not
    /// touched (measurement Z7); not-ready or a gs complaint — the page refuses with a list, in a
    /// 'draft' — skipped.
    Skip,
}

/// A space that never paints (ISO 32000-2 §8.6.6.4): `Separation /None`, DeviceN of `None` only
/// ([`ifpdf_content::no_ink`]). An empty name, `N`, `No`, `Non` paint their plate; the colour
/// conversion counts an event of kind Ts5 at drawing. A Separation name cut at byte 0 to `None`
/// paints through its alternate ([`ColorSpace::cut_name`]).
fn never_marks(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { name, cut, .. } => !cut && ifpdf_content::no_ink(name.as_bytes()),
        ColorSpace::DeviceN { names, .. } => names
            .iter()
            .all(|name| ifpdf_content::no_ink(name.as_bytes())),
        _ => false,
    }
}

/// How far a stroke's pixels reach from its path, in device pixels: half the line `width` times
/// the largest stretch of the pen matrix `m` and the join's or cap's factor (a miter join up to
/// its `miter` limit, the triangular join `4 j` 2 as the raster's stroker reaches, otherwise √2: a
/// square cap's corner), at least `side` pixels (the thinnest line, [`Strokes::side`]), and
/// further by the `step` of a placed stroke ([`Strokes::step`]).
fn stroke_reach(
    (width, miter): (f32, f32),
    (_, join): (Cap, Join),
    (side, step): (u8, u8),
    m: [f32; 6],
) -> f64 {
    let stretch = stretch(m);
    let factor = match join {
        Join::Miter => f64::from(miter).max(std::f64::consts::SQRT_2),
        Join::Triangle => 2.0,
        _ => std::f64::consts::SQRT_2,
    };
    (f64::from(width) / 2.0 * stretch * factor).max(f64::from(side)) + f64::from(step)
}

/// The largest stretch of the matrix `m`.
fn stretch(m: [f32; 6]) -> f64 {
    let [a, b, c, d] = [m[0], m[1], m[2], m[3]].map(f64::from);
    let sum = a * a + b * b + c * c + d * d;
    let root = ((a * a + b * b - c * c - d * d).powi(2) + 4.0 * (a * c + b * d).powi(2)).sqrt();
    ((sum + root) / 2.0).sqrt()
}

/// Whether a stroke of `raster` with the line `line` can have a line along an axis or a dot,
/// the only ones placed by themselves; one that is not told from its segments, yes.
fn has_axial(raster: &super::Geometry<'_>, line: &ifpdf_content::Line, m: [f32; 6]) -> bool {
    let super::Geometry::Lazy { segments, .. } = raster else {
        return true;
    };
    // Two units of 1/256 pixel: both ends are rounded to them.
    let near = |x: f64, y: f64| {
        let [a, b, c, d] = [m[0], m[1], m[2], m[3]].map(f64::from);
        let (dx, dy) = (a * x + c * y, b * x + d * y);
        dx.abs().min(dy.abs()) <= 2.0 / 256.0
    };
    let (mut at, mut start) = ((0.0, 0.0), (0.0, 0.0));
    line.cap == 1
        || segments.iter().any(|segment| {
            let mut to = |x: f64, y: f64| {
                let from = std::mem::replace(&mut at, (x, y));
                near(x - from.0, y - from.1)
            };
            match *segment {
                ifpdf_content::Segment::Move(x, y) => {
                    (at, start) = ((x, y), (x, y));
                    false
                }
                ifpdf_content::Segment::Line(x, y) => to(x, y),
                ifpdf_content::Segment::Curve(.., x, y) => {
                    at = (x, y);
                    false
                }
                ifpdf_content::Segment::Rect(x, y, w, h) => {
                    (at, start) = ((x, y), (x, y));
                    near(w, 0.0) || near(0.0, h)
                }
                ifpdf_content::Segment::Close => to(start.0, start.1),
            }
        })
}

/// The reach of a stroke of the line `line` under the pen matrix `m` ([`stroke_reach`]); `side`:
/// [`Strokes::side`].
pub(super) fn line_reach(line: &ifpdf_content::Line, side: u8, m: [f32; 6]) -> f64 {
    stroke_reach(
        (line.width.abs() as f32, line.miter as f32),
        (cap(line.cap), join(line.join)),
        (side, 0),
        m,
    )
}

/// A stroke's own share of the page's stroke counters, from the counters before it (`start`) and
/// after it (`ran`, whose peaks and flags it counted from zero).
fn own_share(start: &StrokeWork, ran: &StrokeWork) -> StrokeWork {
    let mut own = *ran;
    own.segments = ran.segments.saturating_sub(start.segments);
    own.edges = ran.edges.saturating_sub(start.edges);
    own.pieces = ran.pieces.saturating_sub(start.pieces);
    own.thin_pixels = ran.thin_pixels.saturating_sub(start.thin_pixels);
    own.gradient_after = ran.gradient_after.saturating_sub(start.gradient_after);
    own.gs_differs = ran.gs_differs.saturating_sub(start.gs_differs);
    own.fill.edges = ran.fill.edges.saturating_sub(start.fill.edges);
    own.fill.records = ran.fill.records.saturating_sub(start.fill.records);
    own.fill.double = ran.fill.double.saturating_sub(start.fill.double);
    own
}

/// The page's stroke counters `work` after a stroke whose share is `own`: sums added, peaks
/// as maxima, flags joined, the thin frame the stroke left.
pub(super) fn add_own(work: &mut StrokeWork, own: &StrokeWork) {
    work.segments = work.segments.saturating_add(own.segments);
    work.edges = work.edges.saturating_add(own.edges);
    work.pieces = work.pieces.saturating_add(own.pieces);
    work.thin_pixels = work.thin_pixels.saturating_add(own.thin_pixels);
    work.gradient_after = work.gradient_after.saturating_add(own.gradient_after);
    work.gs_differs = work.gs_differs.saturating_add(own.gs_differs);
    work.fill.edges = work.fill.edges.saturating_add(own.fill.edges);
    work.fill.records = work.fill.records.saturating_add(own.fill.records);
    work.fill.double = work.fill.double.saturating_add(own.fill.double);
    work.fill.memory = work.fill.memory.max(own.fill.memory);
    work.memory = work.memory.max(own.memory);
    work.thin_frame = own.thin_frame;
    work.beyond_gs |= own.beyond_gs;
    work.kinds = work.kinds.union(own.kinds);
}

/// Whether the page's stroke counters `work` stay under their `limits` with a stroke whose share
/// is `own` (strictly: the stroker's charge refuses past the limit).
fn fits(work: &StrokeWork, own: &StrokeWork, limits: &StrokeLimits) -> bool {
    work.segments.saturating_add(own.segments) < limits.segments
        && work.edges.saturating_add(own.edges) < limits.edges
        && work.thin_pixels.saturating_add(own.thin_pixels) < limits.thin_pixels
}

impl Device<'_> {
    /// The uncut nonemptiness of a cut composed stroke of the device path `raster` whose window
    /// built no span ([`ifpdf_raster::stroke_search`]; `rows`: the rows that hold none of its
    /// pixels at any column), with the recognizer memory `memory` as it stood before the stroke:
    /// its clip node read as the uncut call reads it, the work into the page's count.
    fn stroke_search_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        (pen, memory): (&Scalars, &Gradient),
        rows: (i32, i32),
    ) -> Result<bool, Error> {
        let pen_of = (pen.width, pen.cap, pen.join, pen.miter);
        // Under a mask a thin line past the frame of the stroke's outlines is lost: one in a frame
        // of no pixel paints nothing.
        let masked = state.soft_mask.is_some();
        if masked && self.thin_rect().is_some_and(|rect| rect.is_empty()) {
            return Ok(false);
        }
        self.search_clip(&state.clip, rows, &mut |dev, area, (within, held)| {
            if let Some((y0, y1)) = within {
                let block = ifpdf_raster::PixelRect {
                    y0,
                    y1,
                    ..area.outer()
                };
                if !ifpdf_raster::stroke_reaches(raster, pen_of, pen.margin(), block) {
                    return Ok(false);
                }
            }
            let (any, mut work) =
                dev.stroke_on_copy(raster, area, (pen, memory), held, |raster, s, memory| {
                    ifpdf_raster::stroke_search(raster, s, memory, None, within)
                })?;
            work.memory = work.memory.saturating_add(held);
            dev.account(&work)?;
            Ok(any)
        })
    }

    /// The box of the uncut area of the stroke that [`Device::stroke_search_uncut`] asks about;
    /// `masked`: without what a mask's frame takes off it ([`Device::masked_thin_cut`]).
    fn stroke_box_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: (&Scalars, &Gradient),
        masked: bool,
    ) -> Result<Option<PixelRect>, Error> {
        let frame = self
            .thin_rect()
            .filter(|_| masked)
            .map(ifpdf_raster::Area::Rect);
        self.stroke_walk_uncut(
            raster,
            (&state.clip, frame),
            pen,
            &mut super::tiles::box_seen,
        )
    }

    /// The box that the boxes `seen` gives of the pixels that the uncut stroke of the device path
    /// `raster` marks under the clip `clip` and inside `frame` make.
    pub(super) fn stroke_walk_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        (clip, frame): (&Arc<ifpdf_content::Clip>, Option<ifpdf_raster::Area>),
        (pen, memory): (&Scalars, &Gradient),
        seen: &mut super::tiles::Seen<'_>,
    ) -> Result<Option<PixelRect>, Error> {
        let pen_of = (pen.width, pen.cap, pen.join, pen.miter);
        let found = self.region_box(clip, &mut |dev, area, (within, held)| {
            let block = within.map_or(area.outer(), |(y0, y1)| PixelRect {
                y0,
                y1,
                ..area.outer()
            });
            if !ifpdf_raster::stroke_reaches(raster, pen_of, pen.margin(), block) {
                return Ok((None, ifpdf_raster::Work::default()));
            }
            let framed = frame.as_ref().map(|frame| super::text::meet(area, frame));
            let area = framed.as_ref().unwrap_or(area);
            dev.stroke_on_copy(raster, area, (pen, memory), held, |raster, s, memory| {
                let mut taken = super::tiles::Taken::new(seen, s.fill_limits);
                let walk = ifpdf_raster::stroke_walk(raster, s, memory, within, &mut |runs| {
                    taken.block(runs)
                });
                taken.done(walk)
            })
        });
        found.map(|(outer, _)| outer)
    }

    /// The outer box of the clip `node` in the pattern cell whose frame is `cell`, over the whole
    /// frame: the part of it that the pattern paints is not that of the cell's other copies, which
    /// one raster serves. The chain is built past the cache of clips, so the last box is kept for a
    /// run of strokes under one clip.
    fn cell_clip_box(
        &mut self,
        node: &Arc<ifpdf_content::Clip>,
        cell: PixelRect,
    ) -> Result<PixelRect, Error> {
        let key = (Arc::clone(node), cell, self.offset(), self.frame_rect());
        if let Some(((clip, cell, offset, frame), found)) = &self.strokes.cell_clip
            && Arc::ptr_eq(clip, node)
            && (*cell, *offset, *frame) == (key.1, key.2, key.3)
        {
            return Ok(*found);
        }
        // Clips that change in turn walk the chain each time, and a clip by text without an outline
        // has no work of its own.
        let walked: usize = std::iter::successors(Some(node), |clip| clip.parent())
            .map(|clip| match &**clip {
                ifpdf_content::Clip::Text { glyphs, .. } => 1 + glyphs.len(),
                _ => 1,
            })
            .sum();
        crate::image::charge(
            self,
            (walked as u64).saturating_mul(super::tiles::WALK_WORK),
        )?;
        let over = self.area_over(node, Arc::new(ifpdf_raster::Area::Rect(cell)))?;
        let found = self.glyph_cut(over)?.outer();
        self.strokes.cell_clip = Some((key, found));
        Ok(found)
    }

    /// The stroke of `path` with a tiling pattern: its area into the queue.
    fn tiling_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        pass: Pass,
    ) -> Result<(), Error> {
        let id = state.stroke.pattern.as_ref().and_then(|p| p.id);
        let area = self.tiling_stroke_area(state, false, &mut |dev| {
            dev.stroke_pass(path, state, pass)
                .map(Option::unwrap_or_default)
        })?;
        self.tiling_area(true, id, area, state);
        Ok(())
    }

    /// The area under a tiling pattern of the stroke that `stroke` makes, in the rows that the
    /// tiles read or, where they tell nothing, whole; `masked`: a mask's frame cuts its thin lines
    /// ([`Device::masked_thin_cut`]).
    fn tiling_stroke_area(
        &mut self,
        state: &GState<'_>,
        masked: bool,
        stroke: &mut dyn FnMut(&mut Self) -> Result<Runs, Error>,
    ) -> Result<super::tiles::Built, Error> {
        if let Some(wide) = self.tiling_rows(state, true, masked)? {
            let rows = wide.rows;
            // The memory of the recognizer and the counters, for a second pass.
            let start = (self.strokes.gradient.clone(), self.strokes.work);
            // Its source is kept for any tile: the area may be a rectangle.
            self.wide = Some(super::tiles::Wide { tall: true, ..wide });
            let runs = stroke(self)?;
            let source = self.source.take();
            let area = match self.region.take() {
                Some((outer, _)) if super::tiles::tiling_whole(&runs, &outer) => {
                    let rect = match source.as_deref().filter(|_| !masked) {
                        Some(source) => self.source_rect(source, &outer)?,
                        None => None,
                    };
                    rect.map(|rect| match rect {
                        true => ifpdf_raster::Area::Rect(outer),
                        false => self.region_area(runs, outer, rows),
                    })
                }
                Some((outer, _)) => Some(self.region_area(runs, outer, rows)),
                // The stroke was not cut or paints nothing.
                None => Some(ifpdf_raster::Area::Runs(runs)),
            };
            let source = source.filter(|_| wide.tall);
            if let Some(area) = area {
                return Ok((area, source));
            }
            (self.strokes.gradient, self.strokes.work) = start;
            self.spent.strokes = self.spent.strokes.saturating_sub(1);
            self.site_again();
        }
        Ok((ifpdf_raster::Area::Runs(stroke(self)?), None))
    }

    /// The answer of `ask` about the stroke of `raster` with the pen `pen` under the clip `area`,
    /// beside `held` bytes of the clip.
    pub(super) fn stroke_on_copy<T>(
        &mut self,
        raster: &ifpdf_raster::Path,
        area: &ifpdf_raster::Area,
        (pen, memory): (&Scalars, &Gradient),
        held: u64,
        ask: impl FnOnce(&ifpdf_raster::Path, &Stroke<'_>, &Gradient) -> Result<T, ifpdf_raster::Error>,
    ) -> Result<T, Error> {
        self.strokes.keep_dash(&pen.dash, pen.divisor);
        let memory_now = self.memory_now().saturating_add(held);
        let mut fill_limits = self.raster_limits();
        fill_limits.memory = self.limits.memory.saturating_sub(memory_now);
        let s = Stroke {
            width: pen.width,
            cap: pen.cap,
            join: pen.join,
            miter: pen.miter,
            dash: kept_dash(&self.strokes.dash, &pen.dash, pen.divisor),
            adjust: pen.adjust,
            gs_adjust: pen.gs_adjust,
            gs: pen.gs,
            glyph: pen.glyph,
            output_pixel: pen.output_pixel,
            grid: pen.grid,
            flatness: pen.flatness,
            variant: pen.variant,
            reflected: pen.reflected,
            clip: area,
            frame: &self.frame,
            fill_limits: &fill_limits,
            limits: &self.strokes.limits,
        };
        ask(raster, &s, memory).map_err(|e| self.raster_error(e))
    }

    /// Whether there is a stroke beyond the gs working range (R13): `pdf.gs_limit`.
    pub(crate) fn stroke_beyond_gs(&self) -> bool {
        self.strokes.work.beyond_gs
    }

    /// The colour conversion of a stroke (R11): the values and the mask — into `ink`, `mask`.
    fn stroke_color(&mut self, state: &GState<'_>) -> Result<Draw, Error> {
        let color = &state.stroke;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // A stroke of a path and of text with a pattern goes by the stroke area past the colour
            // conversion (`stroke`, `compose_stroke_shading`, `paint_outlines`); here — past them:
            // the guard [`Device::pattern_aside`]. No pattern set (the initial colour, or a skipped
            // `SCN` whose record the content run births): nothing is painted (ISO 32000-2 Table 73,
            // `CS`).
            if color.pattern.is_some() {
                self.pattern_aside(2);
            }
            return Ok(Draw::Skip);
        }
        let Some(converter) = self.converter.as_mut() else {
            return Ok(Draw::Skip);
        };
        let before = converter.last_note().map(|note| note.0);
        match converter.paint(color, state, Op::Stroke, &mut self.ink)? {
            Painted::Ink => {}
            Painted::Nothing if never_marks(&color.space) => return Ok(Draw::Trace),
            Painted::Nothing => {
                self.colour_nothing(2, before, &color.space);
                return Ok(Draw::Skip);
            }
            painted @ (Painted::Cancelled | Painted::Refused) => {
                self.colour_left(2, painted, before, &color.space);
                return Ok(Draw::Skip);
            }
            Painted::Unready => {
                self.unready.insert(super::space_feature(&color.space));
                self.colour_left(2, Painted::Unready, before, &color.space);
                return Ok(Draw::Skip);
            }
        }
        let mut any = false;
        for (plane, slot) in self.mask.iter_mut().enumerate() {
            *slot = self.ink.is_drawn(plane);
            any |= *slot;
        }
        Ok(if any { Draw::Paint } else { Draw::Skip })
    }

    /// A stroke of the path `path` in the state `state` (§2): the line parameters (R9), the clip of
    /// the moment of painting, the recognizer memory of the page (R8), the limits and the count per
    /// page (R14).
    pub(super) fn stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        // A stroke with a tiling pattern: the stroke area (as for a shading pattern) — into the
        // queue before the tiles of the interpreter.
        if super::tiling_color(&state.stroke) {
            return self.tiling_stroke(path, state, Pass::Shading);
        }
        // A stroke with a shading pattern: the stroke area — the pattern area (§3.4), the flag
        // `OP`.
        if let Some(pattern) = shading_pattern(state) {
            if let Some(runs) = self.stroke_pass(path, state, Pass::Shading)? {
                crate::shading::pattern_area(self, runs, state, &pattern, true)?;
            }
            return Ok(());
        }
        // A `d1` glyph in the cache: the stroke is part of the glyph shape, painted with the
        // fill colour of the text and the flag `op` (ISO 32000-1 Table 113; measurement Sh0.2),
        // as under the compositor (`compose_path`). The width, joins, dash — from the state of
        // the glyph.
        if self.in_cached_glyph() {
            // With a show painted by a shading pattern the stroke's area is painted by the
            // pattern, as a fill of the glyph is.
            if let Some(pattern) = super::shading_fill_pattern(state) {
                if let Some(runs) = self.stroke_pass(path, state, Pass::Shading)? {
                    crate::shading::pattern_area(self, runs, state, &pattern, false)?;
                }
                return Ok(());
            }
            if self.color(state)? {
                self.stroke_pass(path, state, Pass::Paint)?;
            }
            return Ok(());
        }
        let pass = match self.stroke_color(state)? {
            Draw::Skip => return Ok(()),
            Draw::Paint => Pass::Paint,
            Draw::Trace => Pass::Trace,
        };
        self.stroke_pass(path, state, pass).map(|_| ())
    }

    /// The box of a path stroke in `state`: the path's control points through the CTM widened by
    /// the stroke's reach (width, cap, join, miter limit, matrix) as the cut stroke takes it;
    /// `None` beyond the fixed range or without a point.
    pub(super) fn stroke_box(
        &self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Option<PixelRect> {
        let raster = super::raster_path(&path.segments, state.ctm.gs, (0, 0));
        let line = &state.line;
        let width = line.width.abs() as f32;
        let reach = stroke_reach(
            (width, line.miter as f32),
            (cap(line.cap), join(line.join)),
            (
                self.strokes.side(state, width),
                self.strokes.step(state, width, self.in_tile()),
            ),
            raster.matrix(),
        );
        let (y0, y1) = ifpdf_raster::reach_rows(&raster, reach)?;
        let (x0, x1) = ifpdf_raster::reach_cols(&raster, reach)?;
        Some(PixelRect { x0, y0, x1, y1 })
    }

    /// The box of a glyph path stroke: the device path `raster` (its matrix the pen's,
    /// [`ifpdf_raster::Path::with_pen`]) widened by the reach of the stroke the pen `pen`
    /// takes in `state`, as [`Device::stroke_box`] widens a path's; `side`: [`Strokes::side`]
    /// of it.
    pub(super) fn glyph_stroke_box(
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
        side: u8,
    ) -> Option<PixelRect> {
        let line = &state.line;
        let reach = stroke_reach(
            (pen.width, line.miter as f32),
            (cap(line.cap), join(line.join)),
            (side, 0),
            raster.matrix(),
        );
        let (y0, y1) = ifpdf_raster::reach_rows(raster, reach)?;
        let (x0, x1) = ifpdf_raster::reach_cols(raster, reach)?;
        Some(PixelRect { x0, y0, x1, y1 })
    }

    /// The §5.4 transition of a culled path stroke in `state` where it needs no walk: `Some(false)`
    /// leaves the memory as it is, `Some(true)` erases it; `None`, the stroke is not culled. A stroke
    /// that can write the memory ([`Strokes::writes`]): its walk decides. Any other leaves an empty
    /// memory empty (each segment erases it or leaves it), so before the first writer of the page
    /// ([`Strokes::note_writer`]) it changes nothing. After one, it erases where it surely walks a
    /// segment that erases: a colour that surely paints (a device space without `OP`; a stroke whose
    /// colour call paints nothing leaves the memory), no dash, a pen no thinner than
    /// [`Strokes::side`] across (no segment is thin), a line, rectangle side or closing segment of at
    /// least a pixel.
    pub(super) fn stroke_cull_memory(
        &self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Option<bool> {
        if self.strokes.writes(state, self.in_tile()) {
            return None;
        }
        if !self.strokes.written {
            return Some(false);
        }
        // A drawn stroke whose colour call paints nothing walks nothing and leaves the memory:
        // only a device space without `OP`, converted, surely paints (every plane drawn).
        // [`Options::icc_cmyk`] gives such a space too, by the answer [`Device::cull`] asked for.
        let device = matches!(
            &*state.stroke.space,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        ) || self.stroke_replaced(&state.stroke.space);
        if !device || state.overprint.stroke || self.converter.is_none() {
            return None;
        }
        let line = &state.line;
        if !line.dash.array.is_empty() {
            return None;
        }
        let [a, b, c, d, e, f] = state.ctm.gs.map(f64::from);
        let sum = a * a + b * b + c * c + d * d;
        let root = ((a * a + b * b - c * c - d * d).powi(2) + 4.0 * (a * c + b * d).powi(2)).sqrt();
        let narrow = ((sum - root) / 2.0).max(0.0).sqrt();
        let width = line.width.abs() as f32;
        let across = f64::from(width) / 2.0 * narrow;
        if across.is_nan() || across < f64::from(self.strokes.side(state, width)) {
            return None;
        }
        let at = |x: f64, y: f64| (a * x + c * y + e, b * x + d * y + f);
        let long = |(x0, y0): (f64, f64), (x1, y1): (f64, f64)| {
            (x1 - x0).abs().max((y1 - y0).abs()) >= 1.0
        };
        let (mut current, mut start) = ((0.0, 0.0), (0.0, 0.0));
        let mut erases = false;
        for segment in &path.segments {
            match *segment {
                ifpdf_content::Segment::Move(x, y) => {
                    current = at(x, y);
                    start = current;
                }
                ifpdf_content::Segment::Line(x, y) => {
                    let to = at(x, y);
                    erases |= long(current, to);
                    current = to;
                }
                ifpdf_content::Segment::Curve(.., x, y) => current = at(x, y),
                ifpdf_content::Segment::Rect(x, y, w, h) => {
                    let corner = at(x, y);
                    erases |= long(corner, at(x + w, y)) || long(corner, at(x, y + h));
                    current = corner;
                    start = corner;
                }
                ifpdf_content::Segment::Close => {
                    erases |= long(current, start);
                    current = start;
                }
            }
        }
        erases.then_some(true)
    }

    /// A path stroke with a shading pattern under the compositor: the area is the one of a
    /// solid-colour stroke (an object, `in_b` — part of `B`, `b`), the shading paints it as one
    /// object with `CA` and `OP`.
    pub(super) fn compose_stroke_shading(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        pattern: &ifpdf_content::PatternRef<'_>,
        in_b: bool,
    ) -> Result<(), Error> {
        self.in_fill_stroke = in_b;
        let runs = self.stroke_area_of(path, state);
        self.in_fill_stroke = false;
        crate::shading::pattern_area(self, runs?, state, pattern, true)
    }

    /// A stroker pass over the path `path` ([`Device::stroke_on`] without the pen of a glyph path).
    fn stroke_pass(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        pass: Pass,
    ) -> Result<Option<Runs>, Error> {
        // The device path is built only where it is read.
        let raster = super::Geometry::lazy(&path.segments, state.ctm.gs, self.offset());
        self.stroke_on(&raster, state, pass, None)
            .map(|(_, runs)| runs)
    }

    /// The stroke colour for a glyph path: `Some(true)` — paint with the values `ink`, `mask`;
    /// `Some(false)` — without painting (the recognizer memory); `None` — no stroke.
    ///
    pub(super) fn text_stroke_color(&mut self, state: &GState<'_>) -> Result<Option<bool>, Error> {
        Ok(match self.stroke_color(state)? {
            Draw::Paint => Some(true),
            Draw::Trace => Some(false),
            Draw::Skip => None,
        })
    }

    /// The fill of a glyph path touched the stroke of the previous glyph of the line with different
    /// colours (ISO 32000-1 §9.3.6: fill and stroke per glyph; gs — the whole line by fill, then by
    /// stroke): into the discrepancy count.
    pub(super) fn count_text_differs(&mut self) {
        if self.strokes.gs {
            return;
        }
        self.strokes.text_differs = self.strokes.text_differs.saturating_add(1);
        self.strokes.work.gs_differs = self.strokes.work.gs_differs.saturating_add(1);
        self.spent.text_stroke_gs_differs = self.strokes.text_differs;
        self.spent.stroke_gs_differs = self.strokes.work.gs_differs;
        self.spent.stroke_kinds = self.strokes.work.kinds;
    }

    /// The counts behind the `pdf.by_standard` message on strokes: the strokes, their kinds, those
    /// of text.
    pub(super) fn stroke_differs(&self) -> (u64, ifpdf_raster::StrokeKinds, u64) {
        let work = &self.strokes.work;
        (work.gs_differs, work.kinds, self.strokes.text_differs)
    }

    /// The counts back to [`Device::stroke_differs`].
    pub(super) fn set_stroke_differs(
        &mut self,
        (count, kinds, text): (u64, ifpdf_raster::StrokeKinds, u64),
    ) {
        self.strokes.work.gs_differs = count;
        self.strokes.work.kinds = kinds;
        self.strokes.text_differs = text;
        self.spent.stroke_gs_differs = count;
        self.spent.stroke_kinds = kinds;
        self.spent.text_stroke_gs_differs = text;
    }

    /// The coverage of a path that is filled or clips: ISO 32000-2 10.7.4, in the gs mode the rule
    /// of gs.
    pub(crate) fn path_coverage(&self) -> ifpdf_raster::Coverage {
        match self.gs_mode() {
            true => ifpdf_raster::Coverage::AnyPart,
            false => ifpdf_raster::Coverage::Touched,
        }
    }

    /// The gs mode ([`Options::gs_mode`]).
    pub(crate) fn gs_mode(&self) -> bool {
        self.strokes.gs
    }

    /// A stroke of the device path `raster` (its matrix is the pen) with the values `ink`, `mask`
    /// (`paint`) or without painting. `pen` — the width and dash of a glyph path, otherwise — from
    /// the state.
    /// The result — the frame of the painted pixels (for a stroke without painting — those it would
    /// have painted).
    pub(super) fn stroke_raster(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        paint: bool,
        pen: Option<&Pen>,
    ) -> Result<Option<PixelRect>, Error> {
        let pass = if paint { Pass::Paint } else { Pass::Trace };
        self.stroke_on(&super::Geometry::Ready(raster), state, pass, pen)
            .map(|(painted, _)| painted)
    }

    /// A stroker pass over the device path `raster` (its matrix is the pen): painting each piece
    /// (`Pass::Paint`), only the memory and the count (`Pass::Trace`) or the union of the pieces
    /// and thin segments (a stroke is one object). `pen` — the width and dash of a glyph path,
    /// otherwise — from the state. The result — the frame of the painted pixels (for a pass
    /// without painting — those it would have painted) and for `Pass::Area` — the union.
    ///
    fn stroke_on(
        &mut self,
        raster: &super::Geometry<'_>,
        state: &GState<'_>,
        pass: Pass,
        pen: Option<&Pen>,
    ) -> Result<(Option<PixelRect>, Option<Runs>), Error> {
        let (paint, glyph) = (matches!(pass, Pass::Paint), pen.is_some());
        // A path stroke (no glyph pen: its `painted` feeds the pen's counts) not painted by a
        // pattern (`Pass::Shading`; a pattern stroke under the compositor by its colour) may
        // build only the window's rows.
        let eligible =
            pen.is_none() && !matches!(pass, Pass::Shading) && self.path_cut(state, true);
        // The area of a stroke with a shading pattern holds H's rows and its box.
        (self.region, self.source) = (None, None);
        let region = match (pen, pass, shading_pattern(state)) {
            (None, Pass::Shading | Pass::Area, Some(_)) => {
                self.region_rows(Some(&state.clip)).is_some()
            }
            _ => false,
        };
        // The area of a stroke with a tiling pattern takes the rows its tiles read, and every column;
        // the stroke of a glyph's outline, H's.
        let wide = self.wide.take();
        let region = region || wide.is_some_and(|wide| wide.boxed);
        let eligible = eligible || wide.is_some() || region;
        let window = wide
            .map(|wide| wide.rows)
            .or_else(|| self.image_cut.path_window(eligible));
        self.uncut = false;
        self.frame_asks(state, true);
        let mut cut = ifpdf_raster::RowCut::default();
        let line = &state.line;
        let width = pen.map_or(line.width.abs() as f32, |pen| pen.width);
        let side = self.strokes.side(state, width);
        // A glyph's outline stays where it is: each side of a stem would go to a pixel of its own,
        // the fill not. Where the raster is the picture its lines go there as any other's, but for
        // their ends.
        let step = match pen {
            None => self.strokes.step(state, width, self.in_tile()),
            Some(_) => u8::from(self.strokes.thick(state, width, raster.get().matrix())),
        };
        // A cut stroke's box widened by its reach, its rows and columns. One whose box misses the
        // held area's rows or columns builds no row (`rows`), so every piece of it is left out and
        // the answer is the one of any such window.
        let cols = match wide {
            Some(_) => (i32::MIN, i32::MAX),
            None => self.image_cut.path_cols(),
        };
        // The site's outside work in a put, its record in a replay.
        let (at, planned) = self.site(true);
        // A replayed site with the put's record takes its box from it (the box depends on the path
        // and the pen alone).
        let recorded = match &planned {
            Some(super::Outside::Stroke(o)) if window.is_some() => Some((o.rows, o.cols)),
            _ => None,
        };
        let drawn = window.and_then(|_| {
            recorded.or_else(|| {
                let raster = raster.get();
                let reach = stroke_reach(
                    (line.width.abs() as f32, line.miter as f32),
                    (cap(line.cap), join(line.join)),
                    (side, step),
                    raster.matrix(),
                );
                Some((
                    ifpdf_raster::reach_rows(raster, reach)?,
                    ifpdf_raster::reach_cols(raster, reach)?,
                ))
            })
        });
        let rows = match (drawn, window) {
            // In a rough render nothing of such a stroke is walked.
            (Some(drawn), Some(window))
                if self.image_cut.rough() && super::box_misses(drawn, window, cols) =>
            {
                self.image_cut.mark_cut();
                let none = matches!(pass, Pass::Area | Pass::Shading).then(Runs::default);
                return Ok((None, none));
            }
            (Some(drawn), Some(window)) if super::box_misses(drawn, window, cols) => {
                Some(super::NO_ROWS)
            }
            _ => window,
        };
        let held = rows.map(|rows| (rows, cols));
        let mut empty = false;
        // A cut stroke under an unbuilt clip that does not reach the clip's box is not drawn at
        // all, whatever the area (`reaches_clip`): it runs under an empty area, which the stroker
        // reads only there. One that reaches the box reads the clip.
        self.note_unbuilt(eligible, &state.clip);
        let lazy = match rows {
            Some(rows) if wide.is_some() => {
                Some(super::LazyClip::Area(self.wide_clip(&state.clip, rows)?))
            }
            Some(_) => Some(self.lazy_clip(&state.clip)?),
            None => None,
        };
        // In a Type 3 glyph — also by the `d1` cache frame, as a fill.
        //
        let bound = match lazy {
            Some(super::LazyClip::Bound(bound)) => Some(bound),
            _ => None,
        };
        let pen_of = (
            line.width.abs() as f32,
            cap(line.cap),
            join(line.join),
            line.miter as f32,
        );
        // The put's answer for the same box (the reach depends on the path, the pen and the box
        // alone).
        let reaches = bound.map(|bound| match &planned {
            Some(super::Outside::Stroke(o)) if o.bound == Some(bound) => !o.empty,
            _ => ifpdf_raster::stroke_reaches(raster.get(), pen_of, margin(side, step), bound),
        });
        let area = match lazy {
            Some(super::LazyClip::Bound(_)) if reaches == Some(false) => {
                empty = true;
                Arc::new(ifpdf_raster::Area::Runs(Runs::default()))
            }
            // An unbuilt clip the stroke reaches is built in the window's rows.
            Some(super::LazyClip::Bound(bound)) => {
                let area = self.cut_clip(&state.clip, bound)?;
                self.glyph_cut(area)?
            }
            Some(super::LazyClip::Area(area)) => self.glyph_cut(area)?,
            None => {
                let area = self.draw_area(&state.clip)?;
                self.glyph_cut(area)?
            }
        };
        // Nothing is left past H in the frame of a `d1` glyph, so the stroker walks nothing; where
        // the frame meets H it walks all, so neither answers for the other.
        let past = self.in_glyph_frame() && area.is_empty();
        let divisor = pen.map_or(1.0, |pen| pen.dash_divisor);
        let collecting = self.glyph_collecting();
        // The fill variant of the pieces and the thin line — by the state in the compositor
        // (measurement of step 5v); in a Type 3 glyph with a cache (`d1`) — without it, in `d0` and
        // when the cache refuses — by the state; a glyph path (`pen`, modes 1, 2, 5, 6) — by the
        // glyph rule.
        let variant = if matches!(pass, Pass::Area) && !collecting {
            let op = if self.in_fill_stroke {
                compose::Op::StrokeOfB
            } else {
                compose::Op::Stroke
            };
            if pen.is_some() {
                self.glyph_variant(state, op)
            } else {
                self.paint_variant(state, op)
            }
        } else {
            ifpdf_raster::Variant::Opaque
        };
        let grid = match step {
            0 => None,
            // The glyph's own frame has cut `area`; a cell's clip is that of all its copies.
            1 if self.strokes.output_pixel == 1
                && (pen.is_some() || !self.strokes.placing(self.in_tile())) =>
            {
                let clip = match self.tile_cell() {
                    Some(_)
                        if empty || area.is_empty() || !has_axial(raster, line, state.ctm.gs) =>
                    {
                        area.outer()
                    }
                    Some(cell) => self.cell_clip_box(&state.clip, cell)?,
                    None => area.outer(),
                };
                let picture = match self.in_tile() {
                    true => clip,
                    false => self.strokes.picture.0,
                };
                Some(ifpdf_raster::Grid {
                    picture,
                    clip,
                    whole: false,
                })
            }
            _ => self.strokes.grid(area.outer(), self.in_tile()),
        };
        // The raster leaves out a stroke that does not reach the clip before it reads the dash: a long
        // one is not converted for it.
        let read = line.dash.array.len() <= SHORT_DASH
            || self.strokes.has_dash(&line.dash, divisor)
            || ifpdf_raster::stroke_reaches(
                raster.get(),
                (width, cap(line.cap), join(line.join), line.miter as f32),
                margin(side, step),
                area.outer(),
            );
        if read {
            self.strokes.keep_dash(&line.dash, divisor);
        }
        let memory_now = self.memory_now().saturating_add(dash_memory(&line.dash));
        let mut fill_limits = self.raster_limits();
        fill_limits.memory = self.limits.memory.saturating_sub(memory_now);
        let Strokes {
            gradient,
            work,
            limits,
            gs_adjust,
            gs,
            output_pixel,
            glyphs,
            reflected,
            dash,
            ..
        } = &mut self.strokes;
        //
        //
        //
        // 1) and the page's stroke counters inside their limits after it (the stroker's checks
        // pass where they passed).
        let short = match (&planned, window) {
            (Some(super::Outside::Stroke(o)), Some(window))
                if o.empty == empty
                    && !past
                    && super::box_misses((o.rows, o.cols), window, cols)
                    && fill_limits.work >= o.limits.0
                    && fill_limits.memory >= o.limits.1
                    && fits(work, &o.own, limits) =>
            {
                Some(o)
            }
            _ => None,
        };
        // A put counts the stroke's own peaks and flags from zero, then joins them to the page's.
        let start = *work;
        let zeroed = at.is_some() && drawn.is_some() && short.is_none();
        if zeroed {
            work.memory = 0;
            work.fill.memory = 0;
            work.kinds = ifpdf_raster::StrokeKinds::default();
            work.beyond_gs = false;
        }
        // A put's painting pass keeps the recognizer memory and the counters it starts from,
        // for the second pass of a stroke it paints.
        let again = (zeroed && window.is_some() && !matches!(pass, Pass::Area | Pass::Shading))
            .then(|| (gradient.clone(), *work));
        let dash = match read {
            true => kept_dash(dash, &line.dash, divisor),
            false => None,
        };
        let s = Stroke {
            width,
            cap: cap(line.cap),
            join: join(line.join),
            miter: line.miter as f32,
            dash,
            // An unset `/SA` is `false` (Table 52); in the gs mode — the gs fit.
            adjust: state.stroke_adjust.unwrap_or(*gs && *gs_adjust),
            gs_adjust: state.stroke_adjust.unwrap_or(*gs_adjust),
            gs: *gs,
            glyph: *glyphs > 0,
            output_pixel: *output_pixel,
            grid,
            flatness: state.flatness,
            variant,
            reflected: *reflected,
            clip: &area,
            frame: &self.frame,
            fill_limits: &fill_limits,
            limits,
        };
        // A cut composed stroke keeps what its search needs, the recognizer memory (a few points)
        // as it stands before the stroke among it.
        let kept = ((region || matches!(pass, Pass::Area)) && rows.is_some()).then(|| {
            let pen = Scalars {
                width: s.width,
                cap: s.cap,
                join: s.join,
                miter: s.miter,
                dash: Arc::clone(&line.dash),
                divisor,
                adjust: s.adjust,
                gs_adjust: s.gs_adjust,
                gs: s.gs,
                glyph: s.glyph,
                output_pixel: s.output_pixel,
                grid: s.grid,
                flatness: s.flatness,
                variant: s.variant,
                reflected: s.reflected,
            };
            (pen, gradient.clone())
        });
        let before = work.fill.total();
        let double_before = work.fill.double;
        let mut pending: Option<Error> = None;
        let counted = work.gs_differs;
        let mut painted: Option<PixelRect> = None;
        let mut out = None;
        let result = if let Some(o) = short {
            self.sites.shortcuts += 1;
            add_own(work, &o.own);
            *gradient = o.gradient.clone();
            cut = o.cut;
            if matches!(pass, Pass::Area | Pass::Shading) {
                out = Some(Runs::default());
            }
            Ok(())
        } else if matches!(pass, Pass::Area | Pass::Shading) {
            ifpdf_raster::stroke_area_rows(raster.get(), &s, gradient, work, (held, &mut cut)).map(
                |runs| {
                    painted = runs.bounds();
                    out = Some(runs);
                },
            )
        } else {
            // The painting is shared with fill and text ([`super::Painter`]): the pixel limit, the
            // planes, the dropping of the 'smooth colour'.
            let mut painter = super::Painter {
                target: &mut self.target,
                values: &self.ink.values,
                mask: &self.mask,
                pixels: &mut self.spent.pixels,
                limit: self.limits.pixels,
            };
            ifpdf_raster::stroke_rows(
                raster.get(),
                &s,
                gradient,
                work,
                (held, &mut cut),
                &mut |runs| {
                    if let Some(b) = runs.bounds() {
                        painted = Some(match painted {
                            Some(r) => PixelRect {
                                x0: r.x0.min(b.x0),
                                y0: r.y0.min(b.y0),
                                x1: r.x1.max(b.x1),
                                y1: r.y1.max(b.y1),
                            },
                            None => b,
                        });
                    }
                    if !paint {
                        return Ok(());
                    }
                    painter.put(runs).map_err(|error| {
                        // A painting refusal is a page error (`pending`, it goes up); to the raster —
                        // only the stop flag.
                        pending = Some(error);
                        ifpdf_raster::Error::Limit {
                            what: "pixels",
                            need: 0,
                            limit: 0,
                        }
                    })
                },
            )
        };
        // A put keeps for a stroke it painted the record a window missing its box would make
        // (one answer for every such window): a second pass over no row from the stroke's start,
        // under the same clip, off the books (neither `Spent` nor a room check takes it); one
        // that fails keeps no record.
        let second = match (again, window, drawn) {
            (Some((mut memory, mut ran)), Some(window), Some(drawn))
                if result.is_ok()
                    && pending.is_none()
                    && !(painted.is_none() && super::box_misses(drawn, window, cols)) =>
            {
                let mut cut = ifpdf_raster::RowCut::default();
                ifpdf_raster::stroke_rows(
                    raster.get(),
                    &s,
                    &mut memory,
                    &mut ran,
                    (Some((super::NO_ROWS, cols)), &mut cut),
                    &mut |runs| {
                        if runs.bounds().is_some() {
                            return Err(ifpdf_raster::Error::Limit {
                                what: "pixels",
                                need: 0,
                                limit: 0,
                            });
                        }
                        Ok(())
                    },
                )
                .ok()
                .map(|()| super::StrokeOutside {
                    rows: drawn.0,
                    cols: drawn.1,
                    bound,
                    empty,
                    limits: (ran.need.work, ran.need.memory),
                    own: own_share(&start, &ran),
                    gradient: memory,
                    cut,
                })
            }
            _ => None,
        };
        // The pen or dash of a glyph path by the standard where gs differs (§9.3.6): the stroke
        // counts once into the discrepancy count, together with the stroker rules; one that drew
        // nothing — does not count.
        if pen.is_some_and(|pen| pen.differs) && !self.strokes.gs && painted.is_some() {
            self.strokes.text_differs = self.strokes.text_differs.saturating_add(1);
            if self.strokes.work.gs_differs == counted {
                self.strokes.work.gs_differs = counted.saturating_add(1);
            }
        }
        let at = at.filter(|_| !past);
        if zeroed {
            let ran = self.strokes.work;
            let work = &mut self.strokes.work;
            work.memory = start.memory.max(ran.memory);
            work.fill.memory = start.fill.memory.max(ran.fill.memory);
            work.kinds = start.kinds.union(ran.kinds);
            work.beyond_gs = start.beyond_gs || ran.beyond_gs;
            if let (Some(at), Some(window), Some(drawn)) = (at, window, drawn)
                && result.is_ok()
                && pending.is_none()
                && painted.is_none()
                && super::box_misses(drawn, window, cols)
            {
                let outside = super::StrokeOutside {
                    rows: drawn.0,
                    cols: drawn.1,
                    bound,
                    empty,
                    limits: (ran.need.work, ran.need.memory),
                    own: own_share(&start, &ran),
                    gradient: self.strokes.gradient.clone(),
                    cut,
                };
                self.keep_site(at, super::Outside::Stroke(Box::new(outside)));
            } else if let (Some(at), Some(outside)) = (at, second) {
                self.keep_site(at, super::Outside::Stroke(Box::new(outside)));
            }
        }
        self.image_cut.path(eligible, cut);
        // The stroke count — into the page count, also on refusal.
        let work = self.strokes.work;
        self.double = if matches!(pass, Pass::Area) {
            work.fill.double.saturating_sub(double_before)
        } else {
            0
        };
        self.spent.text_stroke_gs_differs = self.strokes.text_differs;
        self.spent.strokes = self.spent.strokes.saturating_add(1);
        self.spent.stroke_segments = work.segments;
        self.spent.stroke_edges = work.edges;
        self.spent.stroke_thin_pixels = work.thin_pixels;
        self.spent.gradient_after = work.gradient_after;
        self.spent.stroke_gs_differs = work.gs_differs;
        self.spent.stroke_kinds = work.kinds;
        self.spent.work = self
            .spent
            .work
            .saturating_add(work.fill.total().saturating_sub(before));
        self.spent.memory = self.spent.memory.max(
            memory_now
                .saturating_add(work.fill.memory)
                .saturating_add(work.memory),
        );
        if let Some(error) = pending {
            return Err(error);
        }
        result.map_err(|error| match error {
            // The stroke limits are the stroker numbers (per page, R14).
            ifpdf_raster::Error::Limit { what, need, limit } if what.starts_with("stroke_") => {
                Error::Limit { what, need, limit }
            }
            other => self.raster_error(other),
        })?;
        if self.spent.work > self.limits.work {
            return Err(Error::Limit {
                what: "work",
                need: self.spent.work,
                limit: self.limits.work,
            });
        }
        if region {
            let masked = matches!(pass, Pass::Area) && state.soft_mask.is_some();
            if let Some((pen, memory)) = &kept {
                let outer = self.stroke_box_uncut(raster.get(), state, (pen, memory), masked)?;
                self.region = outer.zip(window);
            }
            let boxed = shading_pattern(state).is_some_and(|p| crate::shading::boxed(self.doc, &p));
            if (boxed || wide.is_some_and(|wide| wide.tall))
                && let Some(pen) = kept
            {
                self.source = Some(Box::new(super::tiles::Source::stroke(
                    raster.get().clone(),
                    Arc::clone(&state.clip),
                    pen,
                    self.thin_rect().filter(|_| masked),
                )));
            }
        } else if let (Some((pen, memory)), Some(_), Some(runs)) = (kept, rows, out.as_ref())
            && cut.nonempty(runs).is_none()
            && self.uncut_reads(&match glyph {
                // A glyph's parts open their group only where one of them has a pixel.
                true => compose::Look::stroke(state),
                false => self.path_look(compose::Look::stroke(state)),
            })
        {
            // The window's rows too, since a piece beside its columns lies in them.
            let rows = super::NO_ROWS;
            self.uncut = self.stroke_search_uncut(raster.get(), state, (&pen, &memory), rows)?;
        }
        Ok((painted, out))
    }

    /// A path under the compositor: a fill (`f`), a stroke (`S`) or both by one operator (`B`, `b`,
    /// ISO 32000-1 §11.7.4.4). A stroke is the union of the pieces, composed once (§11.6.2). In a
    /// Type 3 glyph with a cache (`d1`) the stroke is part of the glyph: it goes into its union and
    /// is painted with the fill colour of the text (measurement Z1–Z3), with `Keys::no_glyph_cache`
    /// too but under a tiling pattern as nonstroking colour ([`Device::strokes_by_fill`]).
    ///
    pub(super) fn compose_path(
        &mut self,
        path: &ifpdf_content::Path,
        fill: Option<ifpdf_content::FillRule>,
        stroke: bool,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        if self.glyph_collecting() {
            if let Some(rule) = fill
                && self.color(state)?
            {
                self.fill(path, rule, state)?;
            }
            // With `Keys::no_glyph_cache` (`-dNOCACHE`) the stroke under a tiling pattern as
            // nonstroking colour is not joined into the union: it is painted where it stands in the
            // stroke colour, with the cut of a refused cache, as on a page without the compositor
            // (gs 10.08 measured). The fills collected before it are painted first, and the fill ink
            // is back after it: gs paints the stroke over the fill.
            //
            if stroke && self.no_glyph_cache && !self.strokes_by_fill(state) {
                self.paint_glyph_union()?;
                let fill_ink = (self.ink.clone(), self.mask.clone());
                let drawn = match self.stroke_color(state)? {
                    Draw::Skip => Ok(()),
                    Draw::Trace => self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
                    Draw::Paint => {
                        let runs = self.stroke_area_of(path, state)?;
                        self.compose_stroke(&runs, state)
                    }
                };
                (self.ink, self.mask) = fill_ink;
                return drawn;
            }
            // A glyph with a cache is rasterized into the cache mask without transparency: the thin
            // line — by the opaque rule. With a show painted by a shading pattern the stroke's
            // area joins the union the shading paints at the glyph's end, as a fill's does
            // (ISO 32000-2 9.6.4).
            if stroke && super::shading_fill_pattern(state).is_some() {
                let runs = self.stroke_area_of(path, state)?;
                self.collect_shaded(runs, state)?;
            } else if stroke && self.color(state)? {
                let runs = self.stroke_area_of(path, state)?;
                self.compose_marks(runs, state)?;
            }
            return Ok(());
        }
        if !stroke {
            if let Some(rule) = fill
                && self.color(state)?
            {
                self.fill(path, rule, state)?;
            }
            return Ok(());
        }
        let Some(rule) = fill else {
            return match self.stroke_color(state)? {
                Draw::Skip => Ok(()),
                Draw::Trace => self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
                Draw::Paint => {
                    let runs = self.stroke_area_of(path, state)?;
                    self.compose_stroke(&runs, state)
                }
            };
        };
        // `B`, `b`: both parts are rasterized before painting — the implicit group of §11.7.4.4 and
        // the temporary group of the mask (§7.2) cover both.
        self.in_fill_stroke = true;
        let parts = self.fill_stroke_parts(path, rule, state, &By::Solid, &By::Solid);
        self.in_fill_stroke = false;
        let (fill_part, stroke_part, _) = parts?;
        let empty = |look: compose::Look| compose::Part {
            runs: Runs::default(),
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
            uncut: false,
            area: None,
        };
        let (fill_part, stroke_part) = match (fill_part, stroke_part) {
            (None, None) => return Ok(()),
            (Some(f), Some(s)) => (f, s),
            (Some(f), None) => (f, empty(compose::Look::stroke(state))),
            (None, Some(s)) => (empty(compose::Look::of(state)), s),
        };
        let frame = self.fill_stroke_frame(path, state);
        self.compose_fill_stroke(fill_part, stroke_part, state, frame)
    }

    /// The frame of the implicit group of `B` ([`fill_stroke_frame`]): in a pattern cell in its tile
    /// ([`Device::offset`]) and no larger than the tile.
    pub(super) fn fill_stroke_frame(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> ifpdf_blend::Rect {
        let shift = self.offset();
        let width = state.line.width.abs() as f32;
        let side = self.strokes.side(state, width);
        let step = self.strokes.step(state, width, self.in_tile());
        let frame = self.tile_cut(fill_stroke_frame(
            path,
            state,
            (side, step),
            shift,
            self.width,
            self.height,
        ));
        self.rough_frame(frame)
    }

    /// `B`, `b` with a pattern in the fill and/or the stroke under transparency: the implicit
    /// group of the solid `B` ([`Device::compose_path`]: its kind, frame and mask rule); a
    /// shading part is the single object of its pattern on the part's area, painted with the
    /// part's inner look ([`compose::Look::part_state`]); a tiling part's area goes to the
    /// queue with that look, its cell paints it, and the group stays open until then.
    ///
    pub(super) fn compose_pattern_path(
        &mut self,
        path: &ifpdf_content::Path,
        rule: ifpdf_content::FillRule,
        state: &GState<'_>,
        fill_by: By<'_, '_>,
        stroke_by: By<'_, '_>,
    ) -> Result<(), Error> {
        self.in_fill_stroke = true;
        let parts = self.fill_stroke_parts(path, rule, state, &fill_by, &stroke_by);
        self.in_fill_stroke = false;
        let (fill_part, stroke_part, fill_frame) = parts?;
        let empty = |look: compose::Look| compose::Part {
            runs: Runs::default(),
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
            uncut: false,
            area: None,
        };
        let tiled = matches!(fill_by, By::Tiling) || matches!(stroke_by, By::Tiling);
        let (mut fill_part, mut stroke_part) = match (fill_part, stroke_part) {
            (None, None) => return Ok(()),
            (Some(f), Some(s)) => (f, s),
            (Some(f), None) => (f, empty(compose::Look::stroke(state))),
            (None, Some(s)) => (empty(compose::Look::of(state)), s),
        };
        let frame = self.fill_stroke_frame(path, state);
        if !tiled {
            let mut paint =
                |dev: &mut Self, part: &mut compose::Part, look: &compose::Look, stroke: bool| {
                    let by = if stroke { &stroke_by } else { &fill_by };
                    dev.paint_part(part, look, state, stroke, by, fill_frame)
                };
            return self.compose_fill_stroke_by(fill_part, stroke_part, state, frame, &mut paint);
        }
        let drawn = match &state.soft_mask {
            Some(_) => compose::cover_of(
                &compose::rect_of(&fill_part.runs),
                &compose::rect_of(&stroke_part.runs),
            ),
            None => frame,
        };
        let spec = compose::FsSpec::of(state, frame, drawn);
        let overlap = [&fill_part.runs, &stroke_part.runs];
        let Some(group) = self.fill_stroke_open(&spec, Some(&overlap))? else {
            return Ok(());
        };
        let (fill_look, stroke_look) = (group.fill.clone(), group.stroke.clone());
        // Open until the cells of its tiling parts (R3): the path's own `operator` event and
        // its cells come after this paint.
        self.fs_push(group, true, true);
        self.paint_part(
            &mut fill_part,
            &fill_look,
            state,
            false,
            &fill_by,
            fill_frame,
        )?;
        self.paint_part(
            &mut stroke_part,
            &stroke_look,
            state,
            true,
            &stroke_by,
            None,
        )
    }

    /// A part of `B`, `b` inside its implicit group with the inner look `look`: solid, by a
    /// shading pattern (its frame `fill_frame` for the fill), or a tiling area to the queue.
    fn paint_part(
        &mut self,
        part: &mut compose::Part,
        look: &compose::Look,
        state: &GState<'_>,
        stroke: bool,
        by: &By<'_, '_>,
        fill_frame: Option<PixelRect>,
    ) -> Result<(), Error> {
        match by {
            By::Solid => self.compose_part(part, look),
            By::Shading(pattern) => {
                let inner = look.part_state(state, stroke);
                let runs = std::mem::take(&mut part.runs);
                if let Some(area) = part.area.take() {
                    return crate::shading::pattern_on(
                        self,
                        area,
                        &inner,
                        pattern,
                        stroke,
                        (fill_frame.filter(|_| !stroke), None),
                    );
                }
                if stroke {
                    crate::shading::pattern_area(self, runs, &inner, pattern, true)
                } else {
                    crate::shading::pattern_fill_on(self, runs, &inner, pattern, fill_frame)
                }
            }
            By::Tiling => {
                let color = if stroke { &state.stroke } else { &state.fill };
                let id = color.pattern.as_ref().and_then(|p| p.id);
                let runs = std::mem::take(&mut part.runs);
                let whole = || (ifpdf_raster::Area::Runs(runs), None);
                let area = part.area.take().unwrap_or_else(whole);
                self.tiling_area(stroke, id, area, state);
                Ok(())
            }
        }
    }

    /// The late stroke of `B`, `b` with a tiling fill (`late_stroke` of `ifpdf-content`) inside
    /// the open implicit group: the stroke part of [`Device::compose_path`] with the group's
    /// inner look.
    pub(super) fn compose_late_stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        let Some(look) = self.fs_stroking().map(|g| g.stroke.clone()) else {
            return self.compose_path_stroke(path, state);
        };
        let pattern = shading_pattern(state);
        let by = match pattern.as_deref() {
            _ if super::tiling_color(&state.stroke) => By::Tiling,
            Some(pattern) => By::Shading(pattern),
            None => By::Solid,
        };
        let draw = match by {
            By::Solid => self.stroke_color(state)?,
            _ => Draw::Paint,
        };
        let (runs, area) = match draw {
            Draw::Skip => return Ok(()),
            Draw::Trace => return self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
            Draw::Paint => {
                self.in_fill_stroke = true;
                let drawn = self.stroke_part_of(path, state, &by);
                self.in_fill_stroke = false;
                drawn?
            }
        };
        self.fs_stroke_part(&runs)?;
        let (ink, opm1, double) = match by {
            By::Solid => (
                self.ink.clone(),
                self.converter.as_ref().is_some_and(|c| c.opm1()),
                std::mem::take(&mut self.double),
            ),
            _ => (ifpdf_color::Ink::default(), false, 0),
        };
        let mut part = compose::Part {
            runs,
            ink,
            opm1,
            look: compose::Look::stroke(state),
            double,
            uncut: std::mem::take(&mut self.uncut),
            area,
        };
        self.paint_part(&mut part, &look, state, true, &by, None)
    }

    /// The parts of `B`, `b` before painting: the fill and the stroke (`None` — the part is not
    /// drawn). A part by a shading pattern (`fill_pattern`, `stroke_pattern`) takes the area of
    /// its single object and no colour; the third value is the shading group frame of the fill
    /// pattern ([`crate::shading::pattern_fill_area`]).
    fn fill_stroke_parts(
        &mut self,
        path: &ifpdf_content::Path,
        rule: ifpdf_content::FillRule,
        state: &GState<'_>,
        fill_by: &By<'_, '_>,
        stroke_by: &By<'_, '_>,
    ) -> Result<FillStrokeParts, Error> {
        let pattern_part = |(runs, area), look: compose::Look| compose::Part {
            runs,
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
            uncut: false,
            area,
        };
        let mut fill_frame = None;
        let fill_part = if let By::Shading(_) = fill_by {
            let rows = self.region_rows(None);
            let filled = crate::shading::pattern_fill_region(self, path, rule, state, rows, false)?;
            filled.map(|(area, frame)| {
                fill_frame = frame;
                let area = super::tiles::shaded(area);
                pattern_part(super::tiles::known(area), compose::Look::of(state))
            })
        } else if let By::Tiling = fill_by {
            // A tiling part: the area a solid fill would paint.
            let area = self.tiling_fill_area(path, rule, state)?;
            Some(pattern_part(
                super::tiles::known(area),
                compose::Look::of(state),
            ))
        } else if self.color(state)? {
            // `fill_runs` yields no `twice` list.
            let runs = self.fill_runs(path, rule, state, true)?;
            Some(compose::Part {
                runs,
                ink: self.ink.clone(),
                opm1: self.converter.as_ref().is_some_and(|c| c.opm1()),
                look: compose::Look::of(state),
                double: std::mem::take(&mut self.double),
                uncut: std::mem::take(&mut self.uncut),
                area: None,
            })
        } else {
            None
        };
        let stroke_part = if !matches!(stroke_by, By::Solid) {
            let area = self.stroke_part_of(path, state, stroke_by)?;
            return Ok((
                fill_part,
                Some(pattern_part(area, compose::Look::stroke(state))),
                fill_frame,
            ));
        } else {
            self.stroke_color(state)?
        };
        let stroke_part = match stroke_part {
            Draw::Skip => None,
            Draw::Trace => {
                self.stroke_pass(path, state, Pass::Trace)?;
                None
            }
            Draw::Paint => {
                let runs = self.stroke_area_of(path, state)?;
                Some(compose::Part {
                    runs,
                    ink: self.ink.clone(),
                    opm1: self.converter.as_ref().is_some_and(|c| c.opm1()),
                    look: compose::Look::stroke(state),
                    double: std::mem::take(&mut self.double),
                    uncut: std::mem::take(&mut self.uncut),
                    area: None,
                })
            }
        };
        Ok((fill_part, stroke_part, fill_frame))
    }

    /// [`Device::stroke_area_of`] for a part of `B`, `b` that `by` paints: its pixels, in H's rows
    /// alone where the area beside them says so.
    fn stroke_part_of(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
        by: &By<'_, '_>,
    ) -> Result<(Runs, Option<super::tiles::Built>), Error> {
        let area = match by {
            By::Solid => return Ok((self.stroke_area_of(path, state)?, None)),
            By::Shading(_) => {
                let runs = self.stroke_area_of(path, state)?;
                match self.region.take() {
                    Some((outer, rows)) => {
                        let area = self.region_area(runs, outer, rows);
                        super::tiles::shaded((area, self.source.take()))
                    }
                    None => (ifpdf_raster::Area::Runs(runs), None),
                }
            }
            By::Tiling => {
                self.tiling_stroke_area(state, state.soft_mask.is_some(), &mut |dev| {
                    dev.stroke_area_of(path, state)
                })?
            }
        };
        Ok(super::tiles::known(area))
    }

    /// The union of the pieces and thin segments of a stroke (compositor); the fill variant — by
    /// the state ([`compose::variant`]). Under a soft mask the frame of the temporary group in gs
    /// is the frame of the stroke outline (pieces, outlines 'under a join', polygons of thin
    /// segments; `StrokeWork::thin_frame`, ⌊⌋/⌈⌉): a thin line without the flag outside it is lost,
    /// it does not clip the pieces; the memory of the 'gradient of strokes' recognizer is erased
    /// before the stroke.
    fn stroke_area_of(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<Runs, Error> {
        let masked = state.soft_mask.is_some() && !self.glyph_collecting();
        if masked {
            self.strokes.gradient.forget();
        }
        let runs = self
            .stroke_pass(path, state, Pass::Area)?
            .unwrap_or_default();
        Ok(self.masked_thin_cut(runs, masked))
    }

    /// The union of the glyph path stroke `raster` (its matrix is the pen `pen`; modes 1, 2, 5, 6
    /// under the compositor), as [`Device::stroke_area_of`]; `in_b` — a part of a fill with a
    /// stroke (modes 2, 6: the variant of a part of `B`).
    pub(super) fn glyph_stroke_area(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
        in_b: bool,
    ) -> Result<Runs, Error> {
        let masked = state.soft_mask.is_some() && !self.glyph_collecting();
        if masked {
            self.strokes.gradient.forget();
        }
        self.in_fill_stroke = in_b;
        let result = self.stroke_on(
            &super::Geometry::Ready(raster),
            state,
            Pass::Area,
            Some(pen),
        );
        self.in_fill_stroke = false;
        let runs = result?.1.unwrap_or_default();
        Ok(self.masked_thin_cut(runs, masked))
    }

    /// The stroke area of the glyph path `raster` (its matrix is the pen `pen`) with a pattern
    /// outside the compositor: the one a solid colour would mark, as for a path stroke with a
    /// pattern (`Pass::Shading`).
    pub(super) fn glyph_stroke_region(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
    ) -> Result<Runs, Error> {
        let result = self.stroke_on(
            &super::Geometry::Ready(raster),
            state,
            Pass::Shading,
            Some(pen),
        );
        Ok(result?.1.unwrap_or_default())
    }

    /// Under a soft mask (`masked`) — clipping by the frame of the thin-segment polygons of the
    /// last stroke, if there were any.
    fn masked_thin_cut(&self, runs: Runs, masked: bool) -> Runs {
        match self.thin_rect() {
            Some(rect) if masked => runs.clip_rect(&rect),
            _ => runs,
        }
    }

    /// The pixels of [`StrokeWork::thin_frame`] of the last stroke.
    fn thin_rect(&self) -> Option<PixelRect> {
        let [x0, y0, x1, y1] = self.strokes.work.thin_frame?;
        let ceil = |v: i64| -(-v).div_euclid(256);
        let px = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        Some(PixelRect {
            x0: px(x0.div_euclid(256)),
            y0: px(y0.div_euclid(256)),
            x1: px(ceil(x1)),
            y1: px(ceil(y1)),
        })
    }
}

/// How a part of `B`, `b` paints: a solid colour, a shading pattern, a tiling pattern.
///
pub(super) enum By<'a, 'd> {
    Solid,
    Shading(&'a ifpdf_content::PatternRef<'d>),
    Tiling,
}

/// Parts of `B`, `b` before painting and the shading group frame of a fill pattern
/// ([`Device::fill_stroke_parts`]).
type FillStrokeParts = (
    Option<compose::Part>,
    Option<compose::Part>,
    Option<PixelRect>,
);

/// How the stroker pass goes ([`Device::stroke_pass`]).
#[derive(Clone, Copy)]
enum Pass {
    Paint,
    Trace,
    Area,
    /// The stroke area with a shading pattern without a compositor: the union of the pieces, as
    /// for `Area`, without the fill variant and the double-painting count.
    Shading,
}

/// A pixel of the stroke 'ceiling' with an integer boundary it clips. Where a thin segment is
/// `side` pixels across, more than one ([`Strokes::side`]), at least half of them on each axis: the
/// frame holds the line whole; `step` pixels more for a placed stroke ([`Strokes::step`]).
///
///
///
///
///
///
fn fill_stroke_frame(
    path: &ifpdf_content::Path,
    state: &GState<'_>,
    (side, step): (u8, u8),
    shift: (i32, i32),
    width: u32,
    height: u32,
) -> ifpdf_blend::Rect {
    let page = ifpdf_blend::Rect::new(0, 0, width, height);
    let m = state.ctm.gs;
    if m.iter().any(|v| !v.is_finite()) {
        return page;
    }
    let point = |x: f64, y: f64| ifpdf_raster::device_point(&m, x, y);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut add = |p: (f64, f64)| {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    };
    // Subpaths — as in the device path of `ifpdf-raster`: `m` opens a subpath with the first
    // drawing operator, `h` after `m` — a subpath from the point, `re` — a closed one.
    let mut subpaths = 0usize;
    let mut lines_in_single = 0usize;
    let mut open_single = true;
    let mut rectilinear = true;
    let mut moved: Option<(f64, f64)> = None;
    let mut current: Option<(f64, f64)> = None;
    let mut start = (0.0, 0.0);
    let mut open = false;
    for segment in &path.segments {
        match *segment {
            ifpdf_content::Segment::Move(x, y) => {
                if open {
                    rectilinear = false;
                }
                open = false;
                moved = Some(point(x, y));
            }
            ifpdf_content::Segment::Line(x, y) | ifpdf_content::Segment::Curve(.., x, y) => {
                if !open {
                    let Some(p) = moved.or(current) else {
                        continue;
                    };
                    subpaths += 1;
                    start = p;
                    current = Some(p);
                    add(p);
                    open = true;
                    moved = None;
                }
                let q = point(x, y);
                if let ifpdf_content::Segment::Curve(ax, ay, bx, by, ..) = *segment {
                    add(point(ax, ay));
                    add(point(bx, by));
                    rectilinear = false;
                    lines_in_single = usize::MAX;
                } else {
                    let last = current.unwrap_or(start);
                    rectilinear &= q.0 == last.0 || q.1 == last.1;
                    lines_in_single = lines_in_single.saturating_add(1);
                }
                add(q);
                current = Some(q);
            }
            ifpdf_content::Segment::Rect(x, y, w, h) => {
                if open {
                    rectilinear = false;
                }
                let [xx, xy, yx, yy, ..] = m.map(f64::from);
                let p0 = point(x, y);
                let step = |p: (f64, f64), d: f64, cx: f64, cy: f64| {
                    let mut q = p;
                    if cx != 0.0 {
                        q.0 += d * cx;
                    }
                    if cy != 0.0 {
                        q.1 += d * cy;
                    }
                    q
                };
                let p1 = step(p0, w, xx, xy);
                let p2 = step(p1, h, yx, yy);
                let p3 = step(p2, -w, xx, xy);
                for p in [p0, p1, p2, p3] {
                    add(p);
                }
                rectilinear &= (p1.0 == p0.0 || p1.1 == p0.1)
                    && (p2.0 == p1.0 || p2.1 == p1.1)
                    && (p3.0 == p2.0 || p3.1 == p2.1);
                subpaths += 1;
                open_single = false;
                open = false;
                moved = None;
                current = Some(p0);
            }
            ifpdf_content::Segment::Close => {
                if !open {
                    if let Some(p) = moved.take() {
                        subpaths += 1;
                        add(p);
                        start = p;
                    } else {
                        continue;
                    }
                }
                open = false;
                if subpaths == 1 {
                    open_single = false;
                }
                current = Some(start);
            }
        }
    }
    if open {
        rectilinear = false;
    }
    if subpaths == 0 || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return ifpdf_blend::Rect::default();
    }
    let single = subpaths == 1 && open_single && lines_in_single == 1;
    let line = &state.line;
    let hw = f64::from((f64::from(line.width.abs() as f32) / 2.0) as f32);
    let cap = if line.cap == 2 {
        std::f64::consts::SQRT_2
    } else {
        1.0
    };
    let join = match line.join {
        _ if single || rectilinear => 1.0,
        0 => f64::from((line.miter as f32).max(1.0)),
        4 => 2.0,
        _ => 1.0,
    };
    let k = hw * cap.max(join);
    let axis = |a: f32, b: f32| (f64::from(a) * f64::from(a) + f64::from(b) * f64::from(b)).sqrt();
    let (ex, ey) = (k * axis(m[0], m[2]), k * axis(m[1], m[3]));
    if !(ex.is_finite() && ey.is_finite()) {
        return page;
    }
    let half = if side > 1 { f64::from(side) / 2.0 } else { 0.0 };
    let step = f64::from(step);
    let (ex, ey) = (ex.max(half) + step, ey.max(half) + step);
    let clamp = |v: f64, by: i32, hi: u32| (v + f64::from(by)).clamp(0.0, f64::from(hi)) as u32;
    ifpdf_blend::Rect::new(
        clamp((x0 - ex).floor(), shift.0, width),
        clamp((y0 - ey).floor(), shift.1, height),
        clamp((x1 + ex).ceil(), shift.0, width),
        clamp((y1 + ey).ceil(), shift.1, height),
    )
}

/// The shading pattern of the stroke colour, if there is one.
pub(super) fn shading_pattern<'a>(
    state: &GState<'a>,
) -> Option<Arc<ifpdf_content::PatternRef<'a>>> {
    match &*state.stroke.space {
        ColorSpace::Pattern { .. } => state
            .stroke
            .pattern
            .as_ref()
            .filter(|p| p.shading.is_some())
            .cloned(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::prepared::tests::staged_in;

    /// The dashes converted on a page of 100 by 400 pt with the content `content`, its memory, and
    /// the numbers of the dash kept last; `window`: of the rows from 0 to 20.
    fn dashes(content: &str, composing: bool, window: bool) -> (u64, u64, usize) {
        let mut options = crate::Options::new(72);
        options.threads = 1;
        options.window = window.then_some(crate::Window {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        });
        let objects = [
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 400] /Contents 4 0 R /Resources << \
             /Pattern << /P 5 0 R >> >> >>"
                .to_owned(),
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
            "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 50 300] /XStep 50 /YStep 300 \
             /Resources << >> /Length 24 >>\nstream\n0 0 0 1 k 0 0 9 290 re f\nendstream"
                .to_owned(),
        ];
        staged_in(
            u64::MAX,
            &objects,
            composing,
            &options,
            |(page, run, _, device)| {
                let mut device = device();
                if window {
                    let held = ifpdf_raster::PixelRect {
                        x0: 0,
                        y0: 0,
                        x1: 100,
                        y1: 20,
                    };
                    device.image_cut.hold(held, false, false);
                }
                run.run_measured(page, &mut device).0.unwrap();
                assert!(device.error.is_none(), "{:?}", device.error);
                let kept = device.strokes.dash.as_ref();
                (
                    device.strokes.converted,
                    device.spent.memory,
                    kept.map_or(0, |(_, _, numbers)| numbers.len()),
                )
            },
        )
    }

    /// A dash of `numbers` numbers.
    fn dash(numbers: usize) -> String {
        format!("[{}] 0 d ", "3 2 ".repeat(numbers / 2))
    }

    /// A stroke off the page converts no long dash, however often two of them take turns, and its
    /// memory is that of its own dash, whatever the one before it.
    #[test]
    fn a_stroke_off_the_page_converts_no_dash() {
        let off = "200 10 m 250 10 l S ";
        let turns = format!("q {}{off}Q q {}{off}Q ", dash(1000), dash(1002)).repeat(50);
        assert_eq!(dashes(&turns, false, false).0, 0);
        let on = "10 10 m 90 10 l S ";
        assert_eq!(dashes(&format!("{}{on}", dash(1000)), false, false).0, 1);
        // Four bytes for each number of its own, which are not made; not those of the one kept.
        let memory = |before: usize, own: usize| {
            let content = format!("q {}{on}Q {}{off}", dash(before), dash(own));
            dashes(&content, false, false).1
        };
        assert_eq!(memory(2, 30_000) - memory(2, 20_000), 40_000);
        assert_eq!(memory(20_000, 30_000), memory(2, 30_000));
    }

    /// A stroke past a window converts its own dash, once for itself and the search of the whole
    /// clip, under the compositor and for the tiles of a tall cell, which count its bytes too. By
    /// which dash it is asked after another stroke, `tests/window.rs` shows by pixels.
    #[test]
    fn a_stroke_past_the_window_converts_its_own_dash() {
        let (past, off) = ("10 10 m 90 10 l S ", "200 10 m 250 10 l S ");
        let longer = format!("q {}{off}Q ", dash(2000));
        let asked = |content: &str, composing| {
            let (converted, _, kept) = dashes(&format!("{longer}{content}"), composing, true);
            (converted, kept)
        };
        assert_eq!(asked(&format!("{}{past}", dash(1000)), true), (1, 1000));
        let tiled = |numbers, at: &str| format!("/Pattern CS /P SCN 5 w {}{at}", dash(numbers));
        assert_eq!(asked(&tiled(1000, past), false), (1, 1000));
        assert_eq!(asked(&tiled(1000, off), false), (0, 0));
        // The tiles of the stroke past the window live beside what its area is built from: they need
        // more than the stroke alone at any length.
        let memory = |at| dashes(&tiled(40_000, at), false, true).1;
        assert!(memory(past) > memory(off));
    }
}
