//! S1-233 P3: a text paint (`Tr` 0, 4) cut by the window (brief S1-233 P3 (T1)).

use ifpdf_content::{Color, ColorSpace, GState, Glyph};
use ifpdf_raster::{Area, Coverage, Fill, Path, RowCut, Rows, Rule, Runs};

use super::compose::Look;
use super::{Device, NO_ROWS, RowsCols, box_misses, misses};
use crate::Error;

/// The least em of a text paint the window cuts, in device rows ((T1), the em rule): a smaller
/// text is painted whole and stays out of the record's row facts, so that a page of it keeps its
/// page hits.
const EM_ROWS: f64 = 32.0;

/// The window of a text paint ((T1)): a path's, by the paint's eligibility.
pub(super) struct ShowCut {
    eligible: bool,
    /// W, `None` where an eligible glyph is whole too; the columns go with it.
    rows: Rows,
    cols: (i32, i32),
}

impl ShowCut {
    /// A glyph's box `drawn` (its reach) misses the window.
    fn misses(&self, drawn: RowsCols) -> bool {
        self.rows
            .is_some_and(|window| box_misses(drawn, window, self.cols))
    }

    /// The cut facts of a bitmap glyph with the box `drawn`: its box rows are its range; under a
    /// window it is cut where they are not all inside it or the box misses its columns.
    fn bitmap_cut(&self, (rows, cols): RowsCols) -> RowCut {
        RowCut {
            cut: (self.rows)
                .is_some_and(|(a, z)| rows.0 < a || rows.1 > z || misses(cols, self.cols)),
            rows: Some(rows),
            reach: None,
        }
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

    /// The window of the text paint of `glyphs`: the one a path takes ([`super::ImageCut`]).
    pub(super) fn show_cut(&self, state: &GState<'_>, glyphs: &[Glyph]) -> ShowCut {
        let eligible = self.show_eligible(state, glyphs);
        ShowCut {
            eligible,
            rows: self.image_cut.path_window(eligible),
            cols: self.image_cut.path_cols(),
        }
    }

    /// A bitmap glyph with the box `drawn` (rows, columns) and its pixels `runs` ((T1)): one whose
    /// box misses the window paints nothing, any other is painted whole.
    pub(super) fn show_bitmap(
        &mut self,
        drawn: RowsCols,
        runs: impl FnOnce() -> Runs,
        area: &Area,
        state: &GState<'_>,
        show: &ShowCut,
    ) -> Result<(), Error> {
        if show.eligible {
            let cut = show.bitmap_cut(drawn);
            self.image_cut.path(true, cut);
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
        show: &ShowCut,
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
}
