//! A stroke in the device (brief S1-24, R1, R7–R9, R11–R14): `S`, `s`, `B`, `B*`, `b`, `b*` by
//! `research/22` §2 — with the `ifpdf-raster` stroker, with the colour `state.stroke` through the
//! S1-15 conversion (`Op::Stroke`, the flag `OP`), the clip of the moment of painting. Each piece
//! and thin segment is painted at once: the colourant is opaque, the result is the union (§12).
//!
//! Under the S1-20 compositor (step 5v) a stroke is one object: the union of the pieces and thin
//! segments ([`ifpdf_raster::stroke_area`]) is composed once (ISO 32000-1 §11.6.2).
//!
//! The memory of the 'gradient of strokes' recognizer (§5.4) lives in the page device (R8): strokes
//! write and erase it by §5.4; a fill, an image and text showing on a page without transparency do
//! not erase it (measurement B72, Z4 `measurements.md` §2.6) — the device marks them with
//! [`Gradient::event`] for the risk counter. Under the flag 'compositor' — [`Gradient::forget`].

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
    /// page (`research/27` §1), and then a fill, the start of an image and of text showing erase
    /// the memory (S1-20, step 5v: the stroke under a compositor is composed).
    compositor: bool,
    /// The count of the strokes of a page (R14): the limits — by the accumulated.
    work: StrokeWork,
    limits: StrokeLimits,
    /// The gs stroke adjust if `/SA` is not set: a resolution below 150 ppi (`research/22` §1,
    /// `research/20` §3.1) — for the discrepancy count and the gs mode. Its own default is `false`
    /// (ISO 32000-1, Table 52; the coordinator's answer of 2026-11-29, `review.md`).
    gs_adjust: bool,
    /// The gs mode ([`Options::gs_mode`]): the gs rules where a stroke by the standard differs from
    /// it.
    gs: bool,
    /// The depth of Type 3 glyphs: a non-zero width in a glyph, thin for gs, is stroked by a thin
    /// path, as in gs (ISO 32000-1 §10.6.4, last paragraph; diff review of steps 4–5, item 3).
    glyphs: u32,
    /// R₀ — the reflection of the default device matrix: `xy·yx > xx·yy` (§3; R9). For `tiffsep`
    /// and `psdcmyk16` always true.
    reflected: bool,
    /// The dash of the last stroke in `f32` — a copy per `d` and length multiplier, not per stroke:
    /// the same `Arc` of the state with the same multiplier — the same array.
    dash: Option<(Arc<ifpdf_content::Dash>, u64, Vec<f32>)>,
    /// Strokes of a glyph path where the rule of ISO 32000-1 §9.3.6 replaced the gs rule (pen and
    /// dash in user space, fill and stroke per glyph): into the discrepancy count and its own
    /// `pdf.by_standard` text (brief S1-18, step 5).
    pub(super) text_differs: u64,
    /// S1-276 D1: a stroke that can write the memory (stroke adjustment with a butt cap, the only
    /// case §5.4's write takes) was met on the page: until then the memory is surely empty.
    written: bool,
}

/// The pen of a glyph path stroke (brief S1-18, step 5; `research/25` §11.1; ISO 32000-1 §9.3.6):
/// the pen matrix is in the path ([`ifpdf_raster::Path::with_pen`]), here the width and the dash
/// multiplier.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pen {
    /// |w| for the stroker: the half-width — f32(width/2) (`research/22` §1).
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
            // The gs stroke adjust by default (`research/20` §3.1; brief S1-78 P2a, item 1,
            // measurement): on if min(rx, ry) < 150.
            gs_adjust: {
                let [rx, ry] = options.axes();
                rx.min(ry) < 150.0
            },
            gs: options.gs_mode,
            glyphs: 0,
            reflected: xy * yx > xx * yy,
            dash: None,
            text_differs: 0,
            written: false,
        }
    }

    /// Whether a stroke in `state` adjusts (an unset `/SA` is `false`, Table 52; in the gs mode,
    /// the gs fit), as [`Stroke::adjust`] takes it.
    fn adjust(&self, state: &GState<'_>) -> bool {
        state.stroke_adjust.unwrap_or(self.gs && self.gs_adjust)
    }

    /// S1-276 D1: a culled stroke erases the memory ([`Device::stroke_cull_memory`]).
    pub(super) fn forget_culled(&mut self) {
        self.gradient.forget();
    }

    /// S1-276 D1: a paint with a stroke part in `state` was met (drawn or culled): one that adjusts
    /// with a butt cap can leave the memory written.
    pub(super) fn note_writer(&mut self, state: &GState<'_>) {
        if self.adjust(state) && state.line.cap == 0 {
            self.written = true;
        }
    }

    /// S1-276 D3 (row 7): no paint met so far can have written the §5.4 memory
    /// ([`Strokes::note_writer`]): it is empty, and a stroked show that cannot write leaves it so.
    pub(super) fn unwritten(&self) -> bool {
        !self.written
    }

    /// Entry into a Type 3 glyph (`Scope::Glyph`, brief S1-18 R10) — also when the glyph is
    /// skipped.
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
        let event = match kind {
            PaintKind::Path { fill, .. } => fill.is_some(),
            PaintKind::Text { .. } | PaintKind::Image(_) => true,
            PaintKind::Shading { .. } => false,
        };
        if !event {
            return;
        }
        if self.compositor {
            self.gradient.forget();
        } else {
            self.gradient.event();
        }
    }

    /// Bytes of the dash copy — into the memory estimate of the stroke.
    fn dash_memory(&self) -> u64 {
        self.dash.as_ref().map_or(0, |(_, _, array)| {
            (array.capacity() as u64).saturating_mul(4)
        })
    }
}

/// S1-215 P4 (A): the scalars of a cut composed stroke's [`Stroke`] for its search
/// ([`Device::stroke_search_uncut`]); the dash array stays in [`Strokes`]' cache, `phase` is its
/// phase where it is in effect.
struct Scalars {
    width: f32,
    cap: Cap,
    join: Join,
    miter: f32,
    phase: Option<f64>,
    adjust: bool,
    gs_adjust: bool,
    gs: bool,
    glyph: bool,
    flatness: f64,
    variant: ifpdf_raster::Variant,
    reflected: bool,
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

/// A space that never paints (ISO 32000-2 §8.6.6.4; S1-50 Ts5a): `Separation /None`, DeviceN of
/// `None` only ([`ifpdf_content::no_ink`]). An empty name, `N`, `No`, `Non` paint their plate; the
/// colour conversion counts an event of kind Ts5 at drawing. A Separation name cut at byte 0 to
/// `None` paints through its alternate ([`ColorSpace::cut_name`]; brief S1-148, D5).
fn never_marks(space: &ColorSpace) -> bool {
    match space {
        ColorSpace::Separation { name, cut, .. } => !cut && ifpdf_content::no_ink(name.as_bytes()),
        ColorSpace::DeviceN { names, .. } => names
            .iter()
            .all(|name| ifpdf_content::no_ink(name.as_bytes())),
        _ => false,
    }
}

/// S1-215 P4 (C): how far a stroke's pixels reach from its path, in device pixels: half the line
/// `width` times the largest stretch of the pen matrix `m` and the join's or cap's factor (a miter
/// join up to its `miter` limit, the triangular join `4 j` 2 as the raster's stroker reaches,
/// otherwise √2: a square cap's corner), at least one pixel (the thinnest line).
fn stroke_reach((width, miter): (f32, f32), (_, join): (Cap, Join), m: [f32; 6]) -> f64 {
    let [a, b, c, d] = [m[0], m[1], m[2], m[3]].map(f64::from);
    let sum = a * a + b * b + c * c + d * d;
    let root = ((a * a + b * b - c * c - d * d).powi(2) + 4.0 * (a * c + b * d).powi(2)).sqrt();
    let stretch = ((sum + root) / 2.0).sqrt();
    let factor = match join {
        Join::Miter => f64::from(miter).max(std::f64::consts::SQRT_2),
        Join::Triangle => 2.0,
        _ => std::f64::consts::SQRT_2,
    };
    (f64::from(width) / 2.0 * stretch * factor).max(1.0)
}

/// S1-293: the reach of a stroke of the line `line` under the pen matrix `m` ([`stroke_reach`]).
pub(super) fn line_reach(line: &ifpdf_content::Line, m: [f32; 6]) -> f64 {
    stroke_reach(
        (line.width.abs() as f32, line.miter as f32),
        (cap(line.cap), join(line.join)),
        m,
    )
}

/// S1-215 P4 (C): a stroke's own share of the page's stroke counters, from the counters before it
/// (`start`) and after it (`ran`, whose peaks and flags it counted from zero).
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

/// S1-215 P4 (C): the page's stroke counters `work` after a stroke whose share is `own`: sums
/// added, peaks as maxima, flags joined, the thin frame the stroke left.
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
    /// S1-233 P2 (R): a run of jumped units with the effect `run`, `gradient` the recognizer
    /// memory its last stroke left on record. Each site's gate and refusal check of the fresh
    /// render are decided by the run's maxima and its totals (audit (c), (e)): `memory_now` is
    /// constant over the run, the totals only grow. `false` where one fails: the fresh render takes
    /// no shortcut there or refuses, and the call is rendered again without jumps.
    pub(crate) fn jump(
        &mut self,
        run: &super::Agg,
        gradient: Option<&Gradient>,
        units: u64,
    ) -> bool {
        let memory_now = self.memory_now();
        let room = self.limits.work.saturating_sub(self.spent.work);
        let memory_room =
            (self.limits.memory).saturating_sub(memory_now.saturating_add(self.images.held));
        let work = self.spent.work.saturating_add(run.work);
        if self.error.is_some()
            || run.gate > room
            || run.need_memory > memory_room
            || work > self.limits.work
            || (run.strokes > 0 && !fits(&self.strokes.work, &run.own, &self.strokes.limits))
        {
            return false;
        }
        if run.walked {
            self.spent.edges = self.spent.edges.max(run.edges);
            self.spent.records = self.spent.records.max(run.records);
            let peak = memory_now.saturating_add(run.fill_memory);
            self.spent.memory = self.spent.memory.max(peak);
        }
        self.spent.work = work;
        self.sites.shortcuts = self.sites.shortcuts.saturating_add(run.shortcuts);
        if run.strokes > 0 {
            add_own(&mut self.strokes.work, &run.own);
            let work = self.strokes.work;
            self.spent.text_stroke_gs_differs = self.strokes.text_differs;
            self.spent.strokes = self.spent.strokes.saturating_add(run.strokes);
            self.spent.stroke_segments = work.segments;
            self.spent.stroke_edges = work.edges;
            self.spent.stroke_thin_pixels = work.thin_pixels;
            self.spent.gradient_after = work.gradient_after;
            self.spent.stroke_gs_differs = work.gs_differs;
            self.spent.stroke_kinds = work.kinds;
            let peak = memory_now
                .saturating_add(work.fill.memory)
                .saturating_add(work.memory);
            self.spent.memory = self.spent.memory.max(peak);
        }
        // A stroke's outside record without a cut holds no piece: it has no reach (S1-238 (S)).
        let cut = |cut, rows| ifpdf_raster::RowCut {
            cut,
            rows,
            reach: None,
        };
        if run.cut {
            self.image_cut.path(true, cut(true, None));
        }
        if run.rows.is_some() {
            self.image_cut.path(true, cut(false, run.rows));
        }
        // (P): the recognizer memory after the run's last unit, as the shortcut and the paints'
        // events leave it ([`Strokes::mark`] of a fill).
        if let (Some(_), Some(gradient)) = (run.stroke, gradient) {
            self.strokes.gradient = gradient.clone();
            self.strokes.written = true;
        }
        if run.event > run.stroke {
            if self.strokes.compositor {
                self.strokes.gradient.forget();
            } else {
                self.strokes.gradient.event();
            }
        }
        // Class (1) of S after any unit (audit (c)): its paint operator's effect.
        self.operator_skipped();
        self.sites.units = self.sites.units.saturating_add(units);
        self.sites.jumped = self.sites.jumped.saturating_add(units);
        true
    }

    /// S1-215 P4 (A): the uncut nonemptiness of a cut composed stroke of the device path `raster`
    /// whose window built no span ([`ifpdf_raster::stroke_search`]; `rows`: the rows that hold none
    /// of its pixels at any column), with the recognizer memory `memory` as it stood before the
    /// stroke: its clip node read as the uncut call reads it, the work into the page's count.
    fn stroke_search_uncut(
        &mut self,
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        (pen, memory): (&Scalars, &Gradient),
        rows: (i32, i32),
    ) -> Result<bool, Error> {
        let area = self.area(&state.clip)?;
        let area = self.glyph_cut(area);
        let memory_now = self.memory_now();
        let mut fill_limits = self.raster_limits();
        fill_limits.memory = self.limits.memory.saturating_sub(memory_now);
        let s = Stroke {
            width: pen.width,
            cap: pen.cap,
            join: pen.join,
            miter: pen.miter,
            dash: self
                .strokes
                .dash
                .as_ref()
                .zip(pen.phase)
                .map(|((_, _, array), phase)| Dash { array, phase }),
            adjust: pen.adjust,
            gs_adjust: pen.gs_adjust,
            gs: pen.gs,
            glyph: pen.glyph,
            flatness: pen.flatness,
            variant: pen.variant,
            reflected: pen.reflected,
            clip: &area,
            frame: &self.frame,
            fill_limits: &fill_limits,
            limits: &self.strokes.limits,
        };
        let (any, work) = ifpdf_raster::stroke_search(raster, &s, memory, Some(rows))
            .map_err(|e| self.raster_error(e))?;
        self.account(&work)?;
        Ok(any)
    }

    /// Whether there is a stroke beyond the gs working range (R13): `pdf.gs_limit`.
    pub(crate) fn stroke_beyond_gs(&self) -> bool {
        self.strokes.work.beyond_gs
    }

    /// The colour conversion of a stroke (R11): the values and the mask — into `ink`, `mask`. A
    /// put logs its outcome, a served call of a closed page takes the put's (S1-233 P2 (C)).
    fn stroke_color(&mut self, state: &GState<'_>) -> Result<Draw, Error> {
        if let Some(answer) = self.color_planned() {
            return Ok(match answer {
                3 => Draw::Paint,
                4 => Draw::Trace,
                _ => Draw::Skip,
            });
        }
        let draw = self.stroke_color_live(state)?;
        self.color_logged(match draw {
            Draw::Skip => 2,
            Draw::Paint => 3,
            Draw::Trace => 4,
        });
        Ok(draw)
    }

    fn stroke_color_live(&mut self, state: &GState<'_>) -> Result<Draw, Error> {
        let color = &state.stroke;
        if let ColorSpace::Pattern { .. } = &*color.space {
            // A stroke of a path and of text with a pattern goes by the stroke area past the colour
            // conversion (`stroke`, `compose_stroke_shading`, `paint_outlines`; brief S1-19, S1-49,
            // S1-73 P2, T1, T4); here — past them: the guard [`Device::pattern_aside`].
            // No pattern set (the initial colour, or a skipped `SCN` whose record the content run
            // births): nothing is painted (ISO 32000-2 Table 73, `CS`; S1-263 P1-1).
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
    /// page (R14). The work of the fills of the pieces — into the page work of S1-14.
    pub(super) fn stroke(
        &mut self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Result<(), Error> {
        // A stroke with a tiling pattern (brief S1-49, part 3): the stroke area (as for a shading
        // pattern) — into the queue before the tiles of the interpreter.
        if super::tiling_color(&state.stroke) {
            let id = state.stroke.pattern.as_ref().and_then(|p| p.id);
            let runs = self
                .stroke_pass(path, state, Pass::Shading)?
                .unwrap_or_default();
            self.tiling_region(true, id, runs, state);
            return Ok(());
        }
        // A stroke with a shading pattern (brief S1-19, the coordinator's addition of 2026-11-28):
        // the stroke area (`stroke_area` of S1-24) — the pattern area (§3.4), the flag `OP`.
        if let Some(pattern) = shading_pattern(state) {
            if let Some(runs) = self.stroke_pass(path, state, Pass::Shading)? {
                crate::shading::pattern_area(self, runs, state, &pattern, true)?;
            }
            return Ok(());
        }
        // A `d1` glyph in the cache (brief S1-34, R3): the stroke is part of the glyph shape,
        // painted with the fill colour of the text and the flag `op` (ISO 32000-1 Table 113;
        // measurement Sh0.2), as under the compositor (`compose_path`). The width, joins, dash —
        // from the state of the glyph.
        if self.in_cached_glyph() {
            // S1-263 P4-1 (ISO 32000-2 9.6.4): with a show painted by a shading pattern the
            // stroke's area is painted by the pattern, as a fill of the glyph is.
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

    /// S1-276 D3: the box of a path stroke in `state`: the path's control points through the CTM
    /// widened by the stroke's reach (width, cap, join, miter limit, matrix) as the cut stroke
    /// takes it; `None` beyond the fixed range or without a point.
    pub(super) fn stroke_box(
        &self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Option<PixelRect> {
        let raster = super::raster_path(&path.segments, state.ctm.gs, (0, 0));
        let line = &state.line;
        let reach = stroke_reach(
            (line.width.abs() as f32, line.miter as f32),
            (cap(line.cap), join(line.join)),
            raster.matrix(),
        );
        let (y0, y1) = ifpdf_raster::reach_rows(&raster, reach)?;
        let (x0, x1) = ifpdf_raster::reach_cols(&raster, reach)?;
        Some(PixelRect { x0, y0, x1, y1 })
    }

    /// S1-276 D3 (row 7): the box of a glyph path stroke: the device path `raster` (its matrix
    /// the pen's, [`ifpdf_raster::Path::with_pen`]) widened by the reach of the stroke the pen
    /// `pen` takes in `state`, as [`Device::stroke_box`] widens a path's.
    pub(super) fn glyph_stroke_box(
        raster: &ifpdf_raster::Path,
        state: &GState<'_>,
        pen: &Pen,
    ) -> Option<PixelRect> {
        let line = &state.line;
        let reach = stroke_reach(
            (pen.width, line.miter as f32),
            (cap(line.cap), join(line.join)),
            raster.matrix(),
        );
        let (y0, y1) = ifpdf_raster::reach_rows(raster, reach)?;
        let (x0, x1) = ifpdf_raster::reach_cols(raster, reach)?;
        Some(PixelRect { x0, y0, x1, y1 })
    }

    /// S1-276 D1: the §5.4 transition of a culled path stroke in `state` where it needs no walk:
    /// `Some(false)` leaves the memory as it is, `Some(true)` erases it; `None`, the stroke is not
    /// culled. A stroke that adjusts with a butt cap can write the memory (§5.4): its walk decides.
    /// Any other leaves an empty memory empty (each segment erases it or leaves it), so before the
    /// first writer of the page ([`Strokes::note_writer`]) it changes nothing. After one, it
    /// erases where it surely walks a segment that erases: a colour that surely paints (a device
    /// space without `OP`; a stroke whose colour call paints nothing leaves the memory), no dash,
    /// a pen no thinner than 1 pixel across (no segment is thin), a line, rectangle side or
    /// closing segment of at least a pixel.
    pub(super) fn stroke_cull_memory(
        &self,
        path: &ifpdf_content::Path,
        state: &GState<'_>,
    ) -> Option<bool> {
        if self.strokes.adjust(state) && state.line.cap == 0 {
            return None;
        }
        if !self.strokes.written {
            return Some(false);
        }
        // A drawn stroke whose colour call paints nothing walks nothing and leaves the memory:
        // only a device space without `OP`, converted, surely paints (every plane drawn).
        let device = matches!(
            &*state.stroke.space,
            ColorSpace::DeviceGray | ColorSpace::DeviceRGB | ColorSpace::DeviceCMYK
        );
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
        let across = f64::from(line.width.abs() as f32) / 2.0 * narrow;
        if across.is_nan() || across < 1.0 {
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

    /// A path stroke with a shading pattern under the compositor (brief S1-73 P2, T4): the area is
    /// the one of a solid-colour stroke (an object, `in_b` — part of `B`, `b`), the shading paints
    /// it as one object with `CA` and `OP`.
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
        // S1-233 (I): the device path is built only where it is read.
        let raster = super::Geometry::lazy(&path.segments, state.ctm.gs, self.offset());
        self.stroke_on(&raster, state, pass, None)
            .map(|(_, runs)| runs)
    }

    /// The stroke colour for a glyph path (brief S1-18, step 5): `Some(true)` — paint with the
    /// values `ink`, `mask`; `Some(false)` — without painting (the recognizer memory); `None` — no
    /// stroke.
    pub(super) fn text_stroke_color(&mut self, state: &GState<'_>) -> Result<Option<bool>, Error> {
        Ok(match self.stroke_color(state)? {
            Draw::Paint => Some(true),
            Draw::Trace => Some(false),
            Draw::Skip => None,
        })
    }

    /// The fill of a glyph path touched the stroke of the previous glyph of the line with different
    /// colours (ISO 32000-1 §9.3.6: fill and stroke per glyph; gs — the whole line by fill, then by
    /// stroke): into the discrepancy count (brief S1-18, step 5).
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
    /// and thin segments (`Pass::Area`, the S1-20 compositor: a stroke is one object). `pen` — the
    /// width and dash of a glyph path, otherwise — from the state. The result — the frame of the
    /// painted pixels (for a pass without painting — those it would have painted) and for
    /// `Pass::Area` — the union.
    fn stroke_on(
        &mut self,
        raster: &super::Geometry<'_>,
        state: &GState<'_>,
        pass: Pass,
        pen: Option<&Pen>,
    ) -> Result<(Option<PixelRect>, Option<Runs>), Error> {
        let paint = matches!(pass, Pass::Paint);
        // S1-215 P2: a path stroke (no glyph pen: its `painted` feeds the pen's counts) not
        // painted by a pattern (`Pass::Shading`; a pattern stroke under the compositor by its
        // colour) may build only the window's rows.
        let eligible =
            pen.is_none() && !matches!(pass, Pass::Shading) && self.path_cut(state, true);
        let window = self.image_cut.path_window(eligible);
        self.uncut = false;
        let mut cut = ifpdf_raster::RowCut::default();
        let line = &state.line;
        // S1-232 (C): a cut stroke's box widened by its reach, its rows and columns. One whose box
        // misses the held area's rows or columns builds no row (`rows`), so every piece of it is
        // left out and the answer is the one of any such window (S1-238 (S)).
        let cols = self.image_cut.path_cols();
        // S1-215 P4 (C): the site's outside work in a put, its record in a replay.
        let (at, planned) = self.site(true);
        // S1-233 (I): a replayed site with the put's record takes its box from it (the box depends
        // on the path and the pen alone).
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
                    raster.matrix(),
                );
                Some((
                    ifpdf_raster::reach_rows(raster, reach)?,
                    ifpdf_raster::reach_cols(raster, reach)?,
                ))
            })
        });
        let rows = match (drawn, window) {
            // S1-293: in a rough render nothing of such a stroke is walked.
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
        // S1-215 P4 (B), the miss path: a cut stroke under an unbuilt clip that does not reach the
        // clip's box is not drawn at all, whatever the area (`reaches_clip`): it runs under an
        // empty area, which the stroker reads only there. One that reaches the box reads the clip.
        self.note_unbuilt(eligible, &state.clip);
        let lazy = match rows {
            Some(_) => Some(self.lazy_clip(&state.clip)?),
            None => None,
        };
        // In a Type 3 glyph — also by the `d1` cache frame, as a fill (measurement of step 5 of
        // S1-18: T-d1-stroke-*).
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
        // S1-233 (I): the put's answer for the same box (the reach depends on the path, the pen
        // and the box alone).
        let reaches = bound.map(|bound| match &planned {
            Some(super::Outside::Stroke(o)) if o.bound == Some(bound) => !o.empty,
            _ => ifpdf_raster::stroke_reaches(raster.get(), pen_of, bound),
        });
        let area = match lazy {
            Some(super::LazyClip::Bound(_)) if reaches == Some(false) => {
                empty = true;
                Arc::new(ifpdf_raster::Area::Runs(Runs::default()))
            }
            // S1-233 (K): an unbuilt clip the stroke reaches is built over the window where its
            // box lies in it.
            Some(super::LazyClip::Bound(bound)) => {
                let area = self.cut_clip(&state.clip, bound)?;
                self.glyph_cut(area)
            }
            Some(super::LazyClip::Area(area)) => self.glyph_cut(area),
            None => {
                let area = self.draw_area(&state.clip)?;
                self.glyph_cut(area)
            }
        };
        let divisor = pen.map_or(1.0, |pen| pen.dash_divisor);
        let collecting = self.glyph_collecting();
        // The fill variant of the pieces and the thin line — by the state in the compositor
        // (measurement of step 5v); in a Type 3 glyph with a cache (`d1`) — without it, in `d0` and
        // when the cache refuses — by the state (`research/27` §17.11 items 2–3); a glyph path
        // (`pen`, modes 1, 2, 5, 6) — by the glyph rule.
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
        let strokes = &mut self.strokes;
        if !strokes.dash.as_ref().is_some_and(|(arc, bits, _)| {
            Arc::ptr_eq(arc, &line.dash) && *bits == divisor.to_bits()
        }) {
            // The elements are already f32 by the gs reading (R3): the conversion is exact. The
            // dash of a glyph path in user space with a similar Trm — lengths / s in f32, as gs
            // would read them from the file (brief S1-18, step 5).
            let array = line
                .dash
                .array
                .iter()
                .map(|&v| (v / divisor) as f32)
                .collect();
            strokes.dash = Some((Arc::clone(&line.dash), divisor.to_bits(), array));
        }
        let dash_memory = strokes.dash_memory();
        let memory_now = self.memory_now().saturating_add(dash_memory);
        let mut fill_limits = self.raster_limits();
        fill_limits.memory = self.limits.memory.saturating_sub(memory_now);
        let Strokes {
            gradient,
            work,
            limits,
            gs_adjust,
            gs,
            glyphs,
            reflected,
            dash,
            ..
        } = &mut self.strokes;
        // S1-215 P4 (C), the shortcut: a replayed stroke whose box misses the window and whose
        // stroker pass the put kept takes its share on record, under the same clip (the empty
        // stand-in or the area), with fill limits no smaller than the stroke's need (S1-232, step
        // 1) and the page's stroke counters inside their limits after it (the stroker's checks
        // pass where they passed).
        let short = match (&planned, window) {
            (Some(super::Outside::Stroke(o)), Some(window))
                if o.empty == empty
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
        // S1-233 P2 (O): a put's painting pass keeps the recognizer memory and the counters it
        // starts from, for the second pass of a stroke it paints.
        let again = (zeroed && window.is_some() && !matches!(pass, Pass::Area | Pass::Shading))
            .then(|| (gradient.clone(), *work));
        let dash = dash
            .as_ref()
            .map(|(_, _, array)| array.as_slice())
            .filter(|array| !array.is_empty())
            .map(|array| Dash {
                array,
                phase: line.dash.phase / divisor,
            });
        let s = Stroke {
            width: pen.map_or(line.width.abs() as f32, |pen| pen.width),
            cap: cap(line.cap),
            join: join(line.join),
            miter: line.miter as f32,
            dash,
            // An unset `/SA` is `false` (Table 52); in the gs mode — the gs fit.
            adjust: state.stroke_adjust.unwrap_or(*gs && *gs_adjust),
            gs_adjust: state.stroke_adjust.unwrap_or(*gs_adjust),
            gs: *gs,
            glyph: *glyphs > 0,
            flatness: state.flatness,
            variant,
            reflected: *reflected,
            clip: &area,
            frame: &self.frame,
            fill_limits: &fill_limits,
            limits,
        };
        // S1-215 P4 (A): a cut composed stroke keeps what its search needs, the recognizer memory
        // (a few points) as it stands before the stroke among it.
        let kept =
            (matches!(pass, Pass::Area) && rows.is_some() && !self.in_fill_stroke).then(|| {
                let pen = Scalars {
                    width: s.width,
                    cap: s.cap,
                    join: s.join,
                    miter: s.miter,
                    phase: s.dash.as_ref().map(|d| d.phase),
                    adjust: s.adjust,
                    gs_adjust: s.gs_adjust,
                    gs: s.gs,
                    glyph: s.glyph,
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
            // planes, the dropping of the 'smooth colour' (S1-17).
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
        // S1-233 P2 (O): a put keeps for a stroke it painted the record a window missing its box
        // would make (one answer for every such window, S1-232 `Need`): a second pass over no
        // row from the stroke's start, under the same clip, off the books (neither `Spent` nor a
        // room check takes it); one that fails keeps no record.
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
        // nothing — does not count (diff review of step 5, item 2).
        if pen.is_some_and(|pen| pen.differs) && !self.strokes.gs && painted.is_some() {
            self.strokes.text_differs = self.strokes.text_differs.saturating_add(1);
            if self.strokes.work.gs_differs == counted {
                self.strokes.work.gs_differs = counted.saturating_add(1);
            }
        }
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
        if let (Some((pen, memory)), Some(_), Some(runs)) = (kept, rows, out.as_ref())
            && cut.nonempty(runs).is_none()
            && self.uncut_reads(&compose::Look::stroke(state))
        {
            // S1-238 (S): the window's rows too, since a piece beside its columns lies in them.
            let rows = super::NO_ROWS;
            self.uncut = self.stroke_search_uncut(raster.get(), state, (&pen, &memory), rows)?;
        }
        Ok((painted, out))
    }

    /// A path under the compositor (brief S1-20, step 5v; `measurements.md` 'Step 5v'): a fill
    /// (`f`), a stroke (`S`) or both by one operator (`B`, `b`, ISO 32000-1 §11.7.4.4). A stroke is
    /// the union of the pieces, composed once (§11.6.2). In a Type 3 glyph with a cache (`d1`) the
    /// stroke is part of the glyph: it goes into its union and is painted with the fill colour of
    /// the text (measurement Z1–Z3). With `Keys::no_glyph_cache` (S1-123 D3) a `d1` glyph
    /// collects its fills but not its strokes, and `cached` is false.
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
            // S1-123 D3: with `Keys::no_glyph_cache` (`-dNOCACHE`) the stroke is not joined into
            // the union: it is painted where it stands in the stroke colour, with the cut of a
            // refused cache, as on a page without the compositor (gs 10.08 measured). The fills
            // collected before it are painted first, and the fill ink is back after it: gs paints
            // the stroke over the fill (diff review P1, finding 1).
            if stroke && self.no_glyph_cache {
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
            // (ISO 32000-2 9.6.4; S1-263 P4-1).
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
        let frame = self.tile_cut(fill_stroke_frame(
            path,
            state,
            shift,
            self.width,
            self.height,
        ));
        self.rough_frame(frame)
    }

    /// `B`, `b` with a pattern in the fill and/or the stroke under transparency (brief S1-85,
    /// R1–R3): the implicit group of the solid `B` ([`Device::compose_path`]: its kind, frame
    /// and mask rule); a shading part is the single object of its pattern on the part's area,
    /// painted with the part's inner look ([`compose::Look::part_state`]); a tiling part's
    /// area goes to the queue with that look, its cell paints it, and the group stays open
    /// until then.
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
                self.tiling_region(stroke, id, runs, state);
                Ok(())
            }
        }
    }

    /// The late stroke of `B`, `b` with a tiling fill (`late_stroke` of `ifpdf-content`) inside
    /// the open implicit group (brief S1-85, R3): the stroke part of [`Device::compose_path`]
    /// with the group's inner look.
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
        let runs = match draw {
            Draw::Skip => return Ok(()),
            Draw::Trace => return self.stroke_pass(path, state, Pass::Trace).map(|_| ()),
            Draw::Paint => {
                self.in_fill_stroke = true;
                let runs = self.stroke_area_of(path, state);
                self.in_fill_stroke = false;
                runs?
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
        };
        self.paint_part(&mut part, &look, state, true, &by, None)
    }

    /// The parts of `B`, `b` before painting: the fill and the stroke (`None` — the part is not
    /// drawn). A part by a shading pattern (`fill_pattern`, `stroke_pattern`; brief S1-85, R2)
    /// takes the area of its single object and no colour; the third value is the shading group
    /// frame of the fill pattern ([`crate::shading::pattern_fill_area`]).
    fn fill_stroke_parts(
        &mut self,
        path: &ifpdf_content::Path,
        rule: ifpdf_content::FillRule,
        state: &GState<'_>,
        fill_by: &By<'_, '_>,
        stroke_by: &By<'_, '_>,
    ) -> Result<FillStrokeParts, Error> {
        let pattern_part = |runs: Runs, look: compose::Look| compose::Part {
            runs,
            ink: ifpdf_color::Ink::default(),
            opm1: false,
            look,
            double: 0,
        };
        let mut fill_frame = None;
        let fill_part = if let By::Shading(_) = fill_by {
            crate::shading::pattern_fill_area(self, path, rule, state)?.map(|(runs, frame)| {
                fill_frame = frame;
                pattern_part(runs, compose::Look::of(state))
            })
        } else if let By::Tiling = fill_by {
            // A tiling part: the area a solid fill would paint (S1-49 rule 1).
            let runs = self.fill_runs(path, rule, state, false)?;
            Some(pattern_part(runs, compose::Look::of(state)))
        } else if self.color(state)? {
            // The parts of `B` — outside R4 of S1-39: `fill_runs` yields no `twice` list.
            let runs = self.fill_runs(path, rule, state, true)?;
            Some(compose::Part {
                runs,
                ink: self.ink.clone(),
                opm1: self.converter.as_ref().is_some_and(|c| c.opm1()),
                look: compose::Look::of(state),
                double: std::mem::take(&mut self.double),
            })
        } else {
            None
        };
        let stroke_part = if !matches!(stroke_by, By::Solid) {
            let runs = self.stroke_area_of(path, state)?;
            return Ok((
                fill_part,
                Some(pattern_part(runs, compose::Look::stroke(state))),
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
                })
            }
        };
        Ok((fill_part, stroke_part, fill_frame))
    }

    /// The union of the pieces and thin segments of a stroke (compositor); the fill variant — by
    /// the state ([`compose::variant`]). Under a soft mask (`research/27` §17.5) the frame of the
    /// temporary group in gs is the frame of the stroke outline (pieces, outlines 'under a join',
    /// polygons of thin segments; `StrokeWork::thin_frame`, ⌊⌋/⌈⌉): a thin line without the flag
    /// outside it is lost, it does not clip the pieces (diff review of step 5v, item 2); the memory
    /// of the 'gradient of strokes' recognizer is erased before the stroke.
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
    /// outside the compositor (brief S1-73 P2, T1): the one a solid colour would mark, as for a
    /// path stroke with a pattern (`Pass::Shading`).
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
    /// last stroke (`research/27` §17.5), if there were any.
    fn masked_thin_cut(&self, runs: Runs, masked: bool) -> Runs {
        if masked && let Some([x0, y0, x1, y1]) = self.strokes.work.thin_frame {
            let ceil = |v: i64| -(-v).div_euclid(256);
            let px = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            return runs.clip_rect(&ifpdf_raster::PixelRect {
                x0: px(x0.div_euclid(256)),
                y0: px(y0.div_euclid(256)),
                x1: px(ceil(x1)),
                y1: px(ceil(y1)),
            });
        }
        runs
    }
}

/// How a part of `B`, `b` paints (brief S1-85, R2): a solid colour, a shading pattern, a
/// tiling pattern.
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
    /// The stroke area with a shading pattern without a compositor (brief S1-19): the union of the
    /// pieces, as for `Area`, without the fill variant and the double-painting count.
    Shading,
}

/// The frame of the implicit group of `B` in gs (measurement of step 5v, D1 against D15, Zh7–Zh38):
/// the frame of the path points in the device (with the control points of curves), extended along
/// the axis by `hw · k` — `k` as in rule Z7 of the S1-24 stroker (the end √2 for a square one, the
/// join `M` for a sharp one, 2 for a triangular one, otherwise 1; a join does not extend a path of
/// one segment and a path of closed subpaths with axis-aligned segments), — without the +0.5 px
/// margin: ⌊⌋/⌈⌉, moved by the whole pixels `shift`, and the intersection with the page (§2.3). A
/// pixel of the stroke 'ceiling' with an integer boundary it clips.
fn fill_stroke_frame(
    path: &ifpdf_content::Path,
    state: &GState<'_>,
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
