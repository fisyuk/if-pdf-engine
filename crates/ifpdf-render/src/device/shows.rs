//! S1-233 P3: a text paint (`Tr` 0, 4) cut by the window (brief S1-233 P3 (T1)), its outside
//! record in a prepared page ((T2)) and the font engine's final values of a font-closed page
//! (`design.md`, 'P3 audit').

use std::sync::Arc;

use ifpdf_content::{Color, ColorSpace, GState, Glyph, Paint};
use ifpdf_raster::{Area, Coverage, Fill, Path, RowCut, Rows, Rule, Runs, Work};

use super::compose::Look;
use super::{Device, NO_ROWS, Outside, Site, UnitBox, box_misses, misses};
use crate::Error;

/// The least em of a text paint the window cuts, in device rows ((T1), the em rule): a smaller
/// text is painted whole and stays out of the record's row facts, so that a page of it keeps its
/// page hits.
const EM_ROWS: f64 = 32.0;

/// The outside record of a text paint (brief S1-233 P3 (T2)): what its glyph loop gives in a
/// window that misses every glyph, joined over the glyphs as [`Device::account`] and
/// [`super::ImageCut::path`] join them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShowOutside {
    /// The union of the glyphs' reaches, rows and columns.
    pub(super) rows: (i32, i32),
    pub(super) cols: (i32, i32),
    /// The glyphs with a position: [`super::compose::Compose::next_glyphs`] takes them.
    glyphs: u64,
    /// The room the loop needs at its start: the largest of (the work before a glyph + its need),
    /// the largest memory need.
    pub(super) limits: (u64, u64),
    /// The totals and the peaks of the glyphs' walks, and whether one walked at all (a bitmap does
    /// not).
    pub(super) work: u64,
    pub(super) edges: usize,
    pub(super) records: u64,
    pub(super) memory: u64,
    pub(super) walked: bool,
    /// The cut facts: a cut glyph, the uncut glyphs' rows.
    pub(super) cut: RowCut,
}

/// A put's outside record of the text paint in hand.
#[derive(Default)]
struct ShowLog {
    drawn: Option<UnitBox>,
    /// The origin of the first glyph with a position: the box of a paint whose glyphs are empty.
    origin: Option<UnitBox>,
    glyphs: u64,
    need: (u64, u64),
    work: u64,
    peak: Work,
    walked: bool,
    cut: RowCut,
}

/// The window of a text paint ((T1)): a path's, by the paint's eligibility, and in a put its
/// record so far.
pub(super) struct ShowCut {
    eligible: bool,
    /// W, `None` where an eligible glyph is whole too; the columns go with it.
    rows: Rows,
    cols: (i32, i32),
    log: Option<ShowLog>,
}

impl ShowCut {
    /// A glyph of the paint has the integer origin `(x, y)`.
    pub(super) fn glyph_at(&mut self, [x, y]: [i32; 2]) {
        if let Some(log) = self.log.as_mut() {
            log.glyphs += 1;
            log.origin.get_or_insert(((y, y), (x, x)));
        }
    }

    /// A glyph's box `drawn` (its reach) misses the window.
    fn misses(&self, drawn: UnitBox) -> bool {
        self.rows
            .is_some_and(|window| box_misses(drawn, window, self.cols))
    }

    /// The cut facts of a bitmap glyph with the box `drawn`: its box rows are its range; under a
    /// window it is cut where they are not all inside it or the box misses its columns.
    fn bitmap_cut(&self, (rows, cols): UnitBox) -> RowCut {
        RowCut {
            cut: (self.rows)
                .is_some_and(|(a, z)| rows.0 < a || rows.1 > z || misses(cols, self.cols)),
            rows: Some(rows),
            reach: None,
        }
    }
}

impl ShowLog {
    fn reach(&mut self, (rows, cols): UnitBox) {
        self.drawn = Some(match self.drawn {
            None => (rows, cols),
            Some((r, c)) => (
                (r.0.min(rows.0), r.1.max(rows.1)),
                (c.0.min(cols.0), c.1.max(cols.1)),
            ),
        });
    }

    /// An outline glyph with the answer `work`, `cut` of a window that misses it.
    fn outline(&mut self, drawn: UnitBox, work: &Work, cut: RowCut) {
        self.reach(drawn);
        self.need.0 = (self.need.0).max(self.work.saturating_add(work.need.work));
        self.need.1 = self.need.1.max(work.need.memory);
        self.work = self.work.saturating_add(work.total());
        self.peak.edges = self.peak.edges.max(work.edges);
        self.peak.records = self.peak.records.max(work.records);
        self.peak.memory = self.peak.memory.max(work.memory);
        self.walked = true;
        self.join(cut);
    }

    /// A bitmap glyph: its box and no work; a window that misses it leaves it out, whatever the
    /// put did with it.
    fn bitmap(&mut self, drawn: UnitBox) {
        self.reach(drawn);
        self.join(RowCut {
            cut: true,
            rows: None,
            reach: None,
        });
    }

    /// As [`super::ImageCut::path`]: a cut glyph cuts the record, an uncut one adds its rows.
    fn join(&mut self, one: RowCut) {
        self.cut.add(RowCut {
            cut: one.cut,
            rows: one.rows.filter(|_| !one.cut),
            reach: None,
        });
    }

    fn outside(&self) -> Option<ShowOutside> {
        let (rows, cols) = self.drawn.or(self.origin)?;
        Some(ShowOutside {
            rows,
            cols,
            glyphs: self.glyphs,
            limits: self.need,
            work: self.work,
            edges: self.peak.edges,
            records: self.peak.records,
            memory: self.peak.memory,
            walked: self.walked,
            cut: self.cut,
        })
    }
}

/// The font engine's final values of a font-closed page's put (audit (b)): every render of the
/// level asks the engine the same questions in the same order, so a served call that left some out
/// ends with the put's counters, refusals and warnings.
pub(crate) struct FontEnd {
    pub(super) spent: crate::FontSpent,
    pub(super) warnings: Vec<ifpdf_model::Warning>,
}

impl FontEnd {
    /// The bytes it holds: its lists and their text (their debug form, an upper estimate).
    pub(crate) fn bytes(&self) -> u64 {
        (size_of::<FontEnd>() as u64).saturating_add(format!("{:?}", self.warnings).len() as u64)
    }
}

/// Whether a colour paints by a pattern.
fn pattern(color: &Color<'_>) -> bool {
    matches!(&*color.space, ColorSpace::Pattern { .. })
}

impl Device<'_> {
    /// (T1), the eligible paint, a fact of the page: page device coordinates
    /// ([`Device::cuttable`]), no pattern, an em of at least [`EM_ROWS`] device rows under the
    /// show's glyph matrix, and no reader of whole glyphs in the compositor
    /// ([`super::compose::Compose::whole_glyph_readers`]).
    fn show_eligible(&self, state: &GState<'_>, glyphs: &[Glyph]) -> bool {
        // S1-293: a rough render cuts every show in page device coordinates.
        if self.image_cut.rough() {
            return !pattern(&state.fill) && self.cuttable();
        }
        let em = (glyphs.iter().find_map(|glyph| glyph.gs)).map_or(0.0, |gs| {
            f64::from(gs.matrix[1]).abs() + f64::from(gs.matrix[3]).abs()
        });
        em >= EM_ROWS
            && !pattern(&state.fill)
            && self.cuttable()
            && !self.whole_glyph_readers(state)
    }

    /// The window of the text paint of `glyphs`: the one a path takes ([`super::ImageCut`]); a put
    /// logs the paint's outside record where the window cuts, as for a path.
    pub(super) fn show_cut(&self, state: &GState<'_>, glyphs: &[Glyph]) -> ShowCut {
        let eligible = self.show_eligible(state, glyphs);
        let rows = self.image_cut.path_window(eligible);
        ShowCut {
            eligible,
            rows,
            cols: self.image_cut.path_cols(),
            log: (rows.is_some() && self.sites.log.is_some()).then(ShowLog::default),
        }
    }

    /// (T2), a served call of a font-closed page: the put's outside record in place of the glyph
    /// loop, where the paint's box misses the window, the rooms cover its need and no later reader
    /// asks for the glyphs' uncut emptiness.
    pub(super) fn show_served(&mut self, state: &GState<'_>, show: &ShowCut) -> bool {
        if !self.sites.texts || show.rows.is_none() {
            return false;
        }
        let site = self.sites.plan.as_ref().and_then(|(plan, _)| plan.first());
        let Some(Outside::Show(show_out)) = site.and_then(|site| site.outside.clone()) else {
            return false;
        };
        let limits = self.raster_limits();
        if !show.misses((show_out.rows, show_out.cols))
            || limits.work < show_out.limits.0.max(show_out.work)
            || limits.memory < show_out.limits.1
            || self.uncut_reads(&Look::of(state))
        {
            return false;
        }
        if show_out.walked {
            self.spent.edges = self.spent.edges.max(show_out.edges);
            self.spent.records = self.spent.records.max(show_out.records);
            self.spent.work = self.spent.work.saturating_add(show_out.work);
            let memory = self.memory_now().saturating_add(show_out.memory);
            self.spent.memory = self.spent.memory.max(memory);
        }
        self.show_facts(show_out.cut);
        if let Some(compose) = self.compose.as_mut() {
            compose.next_glyphs(show_out.glyphs);
        }
        self.sites.shortcuts += 1;
        self.sites.texts_taken = true;
        true
    }

    /// The joined cut facts of a paint left out into the record's.
    fn show_facts(&mut self, cut: RowCut) {
        let one = |cut, rows| RowCut {
            cut,
            rows,
            reach: None,
        };
        if cut.cut {
            self.image_cut.path(true, one(true, None));
        }
        if cut.rows.is_some() {
            self.image_cut.path(true, one(false, cut.rows));
        }
    }

    /// A put: the outside record of the text paint that ended, its one site.
    pub(super) fn show_kept(&mut self, show: ShowCut) {
        if let Some(outside) = show.log.and_then(|log| log.outside())
            && let Some(log) = self.sites.log.as_mut()
        {
            log.push(Site {
                stroke: false,
                outside: Some(Outside::Show(Box::new(outside))),
            });
        }
    }

    /// S1-233 (I), (J), at the put: the box of a text paint's unit, where its one site has an
    /// outside record and its colours are solid ([`Device::unit_box`]).
    pub(super) fn show_box(&self, paint: &Paint<'_>, sites: Option<&[Site]>) -> Option<UnitBox> {
        let state = paint.state;
        if !paint.visible
            || !self.plain_operators()
            || !self.cuttable()
            || pattern(&state.fill)
            || pattern(&state.stroke)
        {
            return None;
        }
        match sites? {
            [
                Site {
                    outside: Some(Outside::Show(show)),
                    ..
                },
            ] => Some((show.rows, show.cols)),
            _ => None,
        }
    }

    /// A bitmap glyph with the box `drawn` (rows, columns) and its pixels `runs` ((T1)): one whose
    /// box misses the window paints nothing, any other is painted whole.
    pub(super) fn show_bitmap(
        &mut self,
        drawn: UnitBox,
        runs: impl FnOnce() -> Runs,
        area: &Area,
        state: &GState<'_>,
        show: &mut ShowCut,
    ) -> Result<(), Error> {
        if show.eligible {
            let cut = show.bitmap_cut(drawn);
            self.image_cut.path(true, cut);
            if let Some(log) = show.log.as_mut() {
                log.bitmap(drawn);
            }
            if show.misses(drawn) {
                // S1-215 P4 (A): the glyph left out reports its uncut emptiness where a later
                // drawing or note reads it.
                self.uncut = self.composing()
                    && self.uncut_reads(&Look::of(state))
                    && !area.cut(&runs()).is_empty();
                return match self.uncut {
                    true => self.put_text_runs(&Runs::default(), state),
                    false => Ok(()),
                };
            }
        }
        let runs = area.cut(&runs());
        self.put_text_runs(&runs, state)
    }

    /// The fill of a glyph's device path by the non-zero winding rule and the centre rule inside
    /// `area`; an eligible paint's ((T1)) builds the rows of the window alone, none where its box
    /// misses the window's columns, as [`Device::fill_runs`] for a path; one beyond the fixed range
    /// is whole.
    pub(super) fn show_outline(
        &mut self,
        path: &Path,
        flatness: f64,
        area: &Area,
        state: &GState<'_>,
        show: &mut ShowCut,
    ) -> Result<(), Error> {
        if path.is_empty() {
            return Ok(());
        }
        let far = path.beyond_fixed();
        self.far |= far;
        let limits = self.raster_limits();
        let composed = self.composing() && !self.glyph_collecting();
        let variant = if composed {
            self.glyph_variant(state, super::compose::Op::Fill)
        } else {
            ifpdf_raster::Variant::Opaque
        };
        let fill = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::Center,
            variant,
            flatness,
            clip: area,
            frame: &self.frame,
            limits: &limits,
        };
        let window = show.rows.filter(|_| !far);
        let drawn = window.and_then(|_| {
            ifpdf_raster::reach_rows(path, 0.0).zip(ifpdf_raster::reach_cols(path, 0.0))
        });
        let rows = match drawn {
            Some((_, across)) if misses(across, show.cols) => Some(NO_ROWS),
            _ => window,
        };
        let (runs, work, cut) =
            ifpdf_raster::fill_rows(path, &fill, rows).map_err(|e| self.raster_error(e))?;
        // (T2): a put keeps the answer of a window that misses the glyph: this walk's where it
        // missed, else a second walk's over no row (S1-233 P2 (O), off the books), over the path
        // in hand. A glyph without a box or an answer leaves the paint without a site.
        if let Some(log) = show.log.as_mut() {
            let outside = match drawn {
                Some(drawn)
                    if runs.is_empty()
                        && window.is_some_and(|window| box_misses(drawn, window, show.cols)) =>
                {
                    Some((drawn, work, cut))
                }
                Some(drawn) => ifpdf_raster::fill_rows(path, &fill, Some(NO_ROWS))
                    .ok()
                    .filter(|(none, ..)| none.is_empty())
                    .map(|(_, work, cut)| (drawn, work, cut)),
                None => None,
            };
            match outside {
                Some((drawn, work, cut)) => log.outline(drawn, &work, cut),
                None => show.log = None,
            }
        }
        self.image_cut.path(show.eligible, cut);
        self.account(&work)?;
        self.double = if composed { work.double } else { 0 };
        // S1-215 P4 (A), for a glyph: the uncut emptiness of a cut glyph without runs, where the
        // page reads it.
        self.uncut = false;
        if composed
            && let Some(rows) = rows
            && cut.nonempty(&runs).is_none()
            && self.uncut_reads(&Look::of(state))
        {
            let limits = self.raster_limits();
            let fill = Fill {
                rule: Rule::NonZero,
                coverage: Coverage::Center,
                variant,
                flatness,
                clip: area,
                frame: &self.frame,
                limits: &limits,
            };
            let (any, work) = ifpdf_raster::fill_search(path, &fill, Some(rows))
                .map_err(|e| self.raster_error(e))?;
            self.account(&work)?;
            self.uncut = any;
        }
        self.put_text_runs(&runs, state)
    }

    /// A served call of a font-closed page: its text paints may take the put's records.
    pub(crate) fn serve_texts(&mut self) {
        self.sites.texts = true;
    }

    /// A served call took a text paint's record in place of its glyph loop.
    pub(crate) fn texts_taken(&self) -> bool {
        self.sites.texts_taken
    }

    /// A put: the codes the CIDs of the page are shown with, from here on.
    pub(crate) fn watch_codes(&mut self) {
        if let Some(text) = self.text.as_mut() {
            text.watch_codes();
        }
    }

    /// The font engine's answers do not depend on what it was asked before
    /// ([`super::text::Text::closed`]).
    pub(crate) fn fonts_closed(&self) -> bool {
        self.text.as_ref().is_none_or(super::text::Text::closed)
    }

    /// A put of a font-closed page, at its end: the font engine's final values; `warnings` — the
    /// text warnings taken.
    pub(crate) fn font_end(&self, warnings: &[ifpdf_model::Warning]) -> Option<FontEnd> {
        let text = self.text.as_ref()?;
        Some(FontEnd {
            spent: crate::FontSpent::of(&text.spent()),
            warnings: warnings.to_vec(),
        })
    }

    /// A served call of a font-closed page, after its replay: the put's final font values.
    pub(crate) fn font_finish(&mut self, end: &Arc<FontEnd>) {
        self.font_end = Some(Arc::clone(end));
    }
}
