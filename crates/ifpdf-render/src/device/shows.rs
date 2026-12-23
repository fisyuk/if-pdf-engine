//! A text paint (`Tr` 0, 4) cut by the window.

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
    pub(super) eligible: bool,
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
    /// show's glyph matrix. In a tall tile any show, whose area holds H's rows alone.
    fn show_eligible(&self, state: &GState<'_>, glyphs: &[Glyph]) -> bool {
        if self.tall_tile() && !self.in_glyph() && self.on_page() && self.image_cut.rows_cut() {
            return !pattern(&state.fill);
        }
        // A rough render cuts every show in page device coordinates.
        if self.image_cut.rough() {
            return !pattern(&state.fill) && self.cuttable();
        }
        let em = (glyphs.iter().find_map(|glyph| glyph.gs)).map_or(0.0, |gs| {
            f64::from(gs.matrix[1]).abs() + f64::from(gs.matrix[3]).abs()
        });
        em >= EM_ROWS && !pattern(&state.fill) && self.cuttable()
    }

    /// The window of the text paint of `glyphs`: the one a path takes ([`super::ImageCut`]).
    pub(super) fn show_cut(&self, state: &GState<'_>, glyphs: &[Glyph]) -> ShowCut {
        // A region collected in some rows takes every column.
        if let Some(gather) = &self.gather {
            return ShowCut {
                eligible: true,
                rows: Some(gather.rows),
                cols: (i32::MIN, i32::MAX),
            };
        }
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
        if self.gather.is_some() {
            return self.gather_bitmap(runs(), state);
        }
        if show.eligible {
            let cut = show.bitmap_cut(drawn);
            self.image_cut.path(true, cut);
            if show.misses(drawn) {
                // The glyph left out reports its uncut emptiness where a later drawing or
                // note reads it.
                self.uncut = self.composing()
                    && self.uncut_reads(&Look::of(state))
                    && self.bitmap_marks(&runs(), area, state)?;
                return match self.uncut {
                    true => self.put_text_runs(&Runs::default(), state),
                    false => Ok(()),
                };
            }
        }
        let runs = match area {
            // Under a clip known in H's rows the glyph is drawn there.
            Area::Cut { held, .. } => {
                let whole = runs();
                let runs = area.cut(&whole.clip_rect(held));
                self.uncut = runs.is_empty()
                    && self.composing()
                    && self.uncut_reads(&Look::of(state))
                    && self.bitmap_marks(&whole, area, state)?;
                runs
            }
            _ => area.cut(&runs()),
        };
        self.put_text_runs(&runs, state)
    }

    /// Whether the bitmap glyph `runs` marks a pixel anywhere under the clip of `state`, whose part
    /// at hand is `area`.
    fn bitmap_marks(
        &mut self,
        runs: &Runs,
        area: &Area,
        state: &GState<'_>,
    ) -> Result<bool, Error> {
        if !matches!(area, Area::Cut { .. }) {
            return Ok(!area.cut(runs).is_empty());
        }
        let Some(bounds) = runs.bounds() else {
            return Ok(false);
        };
        self.search_clip(&state.clip, NO_ROWS, &mut |_, area, (within, _)| {
            let (y0, y1) = within.unwrap_or((bounds.y0, bounds.y1));
            let block = ifpdf_raster::PixelRect { y0, y1, ..bounds };
            Ok(!area.cut(&runs.clip_rect(&block)).is_empty())
        })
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
        // A path beyond the fixed range is built whole.
        let whole = match far && matches!(area, Area::Cut { .. }) {
            true => Some(self.whole_area(&state.clip)?),
            false => None,
        };
        let area = whole.as_deref().unwrap_or(area);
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
        // The uncut emptiness of a cut glyph without runs, where the page reads it.
        //
        self.uncut = false;
        if self.gather.is_some() {
            let how = (variant, flatness);
            return self.gather_outline(path, how, (&runs, far), state);
        }
        if composed
            && let Some(rows) = rows
            && cut.nonempty(&runs).is_none()
            && self.uncut_reads(&Look::of(state))
        {
            let how = (Rule::NonZero, Coverage::Center, variant, flatness);
            self.uncut = self.fill_search_uncut(path, &state.clip, how, rows)?;
        }
        self.put_text_runs(&runs, state)
    }
}
