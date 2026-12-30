//! A band of the output rows: the buffers of the plate planes and of the 'smooth colour' mask on
//! the rows [y0, y1) of the page. The buffers are private: written only by the methods of the
//! band, a row outside [y0, y1) is not written (the row filter). A new place that writes pixels
//! bypassing the band is a build error, not a silent divergence (R7).

use std::ops::Range;

use ifpdf_model::Name;
use ifpdf_raster::Runs;

use crate::device::compose::screen_w;
use crate::{Bits, Error, Plane, Samples, Smooth};

/// The buffer of a band plane: allocated at the first painting with non-0.
enum Buffer {
    None,
    U8(Vec<u8>),
    U16(Vec<u16>),
}

/// A band plane row for writing: `width` samples.
pub(crate) enum Row<'a> {
    U8(&'a mut [u8]),
    U16(&'a mut [u16]),
}

/// The plate planes by names, in hash order: the process colourants, then the spot colourants
/// (R16), then the shared buffer of the free slots (the name is empty) — on the band rows. The
/// values are cv (16 bit); 8 bit — by the rule of the writing place.
pub(crate) struct Band {
    /// The columns the band holds: `width` of them from the page column `x0` (a window holds only
    /// its columns inside the page; otherwise the whole row). A write outside them is dropped, as
    /// a write outside the rows.
    width: usize,
    x0: usize,
    /// The page width and height: the text of an allocation refusal — in the numbers of the page,
    /// as without bands.
    page_width: usize,
    height: usize,
    y0: usize,
    y1: usize,
    bits: Bits,
    /// The page's `memory` limit — into the OS refusal at the allocation of a plane.
    limit: u64,
    list: Vec<(Name, Buffer)>,
    /// The 'smooth colour' mask of the band rows; `None` — not kept.
    smooth: Option<Vec<Option<Smooth>>>,
    /// The 16-bit planes are the screen input of `tiffsep1` (`Options::screen` on a page without
    /// the compositor): [`Band::level`].
    screen: bool,
    /// The cancel flag of the run ([`Band::with_cancel`]): [`Band::periodic`] reads it once per
    /// row.
    cancel: ifpdf_host::Cancel,
    /// cv → the 8-bit sample of [`Band::put_runs`], [`Band::span`], [`Band::cover`] and
    /// [`Band::periodic`]: [`ifpdf_color::quant::device_eight`] on the composite CMYK device, otherwise
    /// [`ifpdf_color::quant::eight`]; [`Band::solid`] and [`Band::linear`] keep cv >> 8 (D4).
    eight: fn(u16) -> u8,
}

/// The 8-bit sample of a 16-bit shading cv (`≫ 8`): [`Band::solid`] and [`Band::pixels`].
fn eight(cv: u16) -> u8 {
    (cv >> 8) as u8
}

impl Band {
    /// The band [y0, y1) of a page `width × height`; `smooth` — keep the 'smooth colour' mask;
    /// `eight` — cv → the 8-bit sample of the writers of a paint.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        width: u32,
        height: u32,
        rows: Range<u32>,
        bits: Bits,
        limit: u64,
        names: impl IntoIterator<Item = Name>,
        smooth: bool,
        eight: fn(u16) -> u8,
    ) -> Band {
        let (width, height) = (width as usize, height as usize);
        let y1 = (rows.end as usize).min(height);
        let y0 = (rows.start as usize).min(y1);
        Band {
            width,
            x0: 0,
            page_width: width,
            height,
            y0,
            y1,
            bits,
            limit,
            list: names.into_iter().map(|name| (name, Buffer::None)).collect(),
            smooth: smooth.then(|| vec![None; width * (y1 - y0)]),
            screen: false,
            cancel: ifpdf_host::Cancel::new(),
            eight,
        }
    }

    /// The cancel flag [`Band::periodic`] polls once per row; unset by default.
    pub(crate) fn with_cancel(mut self, cancel: ifpdf_host::Cancel) -> Band {
        self.cancel = cancel;
        self
    }

    /// The band holds only the page columns `cols`, cut to the page; the buffers are `cols` wide,
    /// a write is shifted by `cols.start`.
    pub(crate) fn with_cols(mut self, cols: Range<u32>) -> Band {
        let end = (cols.end as usize).min(self.page_width);
        let start = (cols.start as usize).min(end);
        self.x0 = start;
        self.width = end - start;
        if self.smooth.is_some() {
            self.smooth = Some(vec![None; self.width * (self.y1 - self.y0)]);
        }
        self
    }

    /// The page columns [a, b) as columns of the band buffer, cut to those it holds.
    fn cols_of(&self, a: i64, b: i64) -> Range<usize> {
        let (x0, x1) = (self.x0 as i64, (self.x0 + self.width) as i64);
        let a = a.clamp(x0, x1);
        let b = b.clamp(a, x1);
        (a - x0) as usize..(b - x0) as usize
    }

    /// The page column `x` as a column of the band buffer; `None` — the band does not hold it.
    fn col(&self, x: i64) -> Option<usize> {
        let at = x.checked_sub(self.x0 as i64)?;
        usize::try_from(at).ok().filter(|&at| at < self.width)
    }

    /// The 16-bit planes are the screen input ([`Band::level`]); not read at 8 bits.
    pub(crate) fn with_screen(mut self, on: bool) -> Band {
        self.screen = on && self.bits == Bits::Sixteen;
        self
    }

    /// On the screen input a fill, a stroke, a glyph, a shading and a tiling cell write the level of
    /// their 16-bit cv, [`ifpdf_color::quant::screen_w`]; the spans and coverage of images and stencil
    /// masks come mapped by their producer (`Device::plate_screen`; [`Band::span`] and [`Band::cover`]
    /// do not map). Elsewhere the cv itself.
    ///
    fn level(&self, cv: u16) -> u16 {
        if self.screen { screen_w(cv) } else { cv }
    }

    /// The bit depth of the planes.
    pub(crate) fn bits(&self) -> Bits {
        self.bits
    }

    /// The number of planes.
    pub(crate) fn planes(&self) -> usize {
        self.list.len()
    }

    /// The rows of the band [y0, y1) of the page.
    pub(crate) fn rows(&self) -> Range<usize> {
        self.y0..self.y1
    }

    /// The row number in the band; `None` — the row is outside the band.
    fn local(&self, y: i32) -> Option<usize> {
        let y = usize::try_from(y).ok()?;
        (y >= self.y0 && y < self.y1).then(|| y - self.y0)
    }

    /// An OS refusal at the allocation of a plane: the page's `memory` limit and the bytes of the
    /// page's plane.
    fn fail(&self) -> Error {
        Error::Limit {
            what: "memory",
            need: ((self.page_width * self.height) as u64).saturating_mul(sample_bytes(self.bits)),
            limit: self.limit,
        }
    }

    /// Allocate the band buffer.
    fn allocate(&self) -> Result<Buffer, Error> {
        allocate(self.bits, self.width * (self.y1 - self.y0), &self.fail())
    }

    /// The painting of a set in the band rows: the values and the mask — by planes in hash order. A
    /// plane with a mask gets its value in every pixel of the band's `runs`, 0 included; a plane
    /// without a mask does not change and is not allocated; 8 bit — the band's `eight`
    /// ([`Band::new`]).
    pub(crate) fn put_runs(
        &mut self,
        runs: &Runs,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        let Some(rows) = self.rows_of(runs) else {
            return Ok(());
        };
        for k in 0..self.list.len() {
            let (Some(&value), Some(&paint)) = (values.get(k), mask.get(k)) else {
                break;
            };
            if !paint {
                continue;
            }
            let (cols, y0) = ((self.x0, self.width), self.y0);
            let level = self.level(value);
            let eight = (self.eight)(value);
            match self.buffer(k, value != 0)? {
                Some(Buffer::U8(samples)) => {
                    write_rows(samples, cols, y0, runs, rows.clone(), eight);
                }
                Some(Buffer::U16(samples)) => {
                    write_rows(samples, cols, y0, runs, rows.clone(), level);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A span of an image [x0, x1) of the row `y` (`image::write`): the values and the mask — by
    /// planes; a plane is allocated at the first non-0 value (R16); the 'smooth colour' mask of the
    /// span — `source`. With `part` its pixels are painted in part: each plane keeps the greater of
    /// the old value and the new one.
    pub(crate) fn span(
        &mut self,
        y: i32,
        x0: usize,
        x1: usize,
        values: &[u16],
        mask: &[bool],
        (source, part): (Option<Smooth>, bool),
    ) -> Result<(), Error> {
        let span = self.cols_of(x0 as i64, x1 as i64);
        if span.is_empty() {
            return Ok(());
        }
        let eight = self.eight;
        for (k, (&value, &paint)) in values.iter().zip(mask).enumerate().take(self.planes()) {
            if !paint {
                continue;
            }
            match self.row(k, y, value != 0)? {
                Some(Row::U8(row)) => {
                    if let Some(slice) = row.get_mut(span.clone()) {
                        let value = eight(value);
                        match part {
                            true => slice.iter_mut().for_each(|v| *v = value.max(*v)),
                            false => slice.fill(value),
                        }
                    }
                }
                Some(Row::U16(row)) => {
                    if let Some(slice) = row.get_mut(span.clone()) {
                        match part {
                            true => slice.iter_mut().for_each(|v| *v = value.max(*v)),
                            false => slice.fill(value),
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(slice) = self.smooth_row(y).and_then(|row| row.get_mut(span)) {
            slice.fill(source);
        }
        Ok(())
    }

    /// The pixels from the column `x0` of the row `y`, each with its entry of `table` in `codes`: the
    /// [`Band::span`] calls of the runs of equal entries.
    pub(crate) fn codes(
        &mut self,
        y: i32,
        x0: usize,
        codes: &[u8],
        table: &crate::list::CodeInks,
    ) -> Result<(), Error> {
        let span = self.cols_of(x0 as i64, x0 as i64 + codes.len() as i64);
        let skip = (self.x0 + span.start).saturating_sub(x0);
        let Some(codes) = codes.get(skip..skip + span.len()).filter(|c| !c.is_empty()) else {
            return Ok(());
        };
        let eight = self.eight;
        let planes = table.drawn.len().max(1);
        let entries = table.values.len() / planes;
        // The bits of an old value that stay under the new one: all where the pixel is painted in
        // part or not at all.
        let mut under = [0u16; 256];
        let kept = table.parts.min(entries);
        under.iter_mut().skip(kept).for_each(|v| *v = u16::MAX);
        let keeps = codes.iter().any(|&code| usize::from(code) >= kept);
        for (k, _) in (table.drawn.iter().enumerate())
            .take(self.planes())
            .filter(|(_, drawn)| **drawn)
        {
            let mut values = [0u16; 256];
            for (slot, entry) in values.iter_mut().zip(table.values.chunks(planes)) {
                *slot = entry.get(k).copied().unwrap_or(0);
            }
            let of = |code: &u8| values.get(usize::from(*code)).copied().unwrap_or(0);
            let under = |code: &u8| under.get(usize::from(*code)).copied().unwrap_or(0);
            let any = codes.iter().fold(0, |any, code| any | of(code)) != 0;
            match self.row(k, y, any)? {
                Some(Row::U8(row)) => {
                    let bytes = values.map(eight);
                    let of = |code: &u8| bytes.get(usize::from(*code)).copied().unwrap_or(0);
                    let row = row.get_mut(span.clone()).into_iter().flatten().zip(codes);
                    match keeps {
                        true => row.for_each(|(to, k)| *to = of(k).max(*to & under(k) as u8)),
                        false => row.for_each(|(to, k)| *to = of(k)),
                    }
                }
                Some(Row::U16(row)) => {
                    let row = row.get_mut(span.clone()).into_iter().flatten().zip(codes);
                    match keeps {
                        true => row.for_each(|(to, k)| *to = of(k).max(*to & under(k))),
                        false => row.for_each(|(to, k)| *to = of(k)),
                    }
                }
                None => {}
            }
        }
        if let Some(slice) = self.smooth_row(y).and_then(|row| row.get_mut(span)) {
            for (smooth, _) in
                (slice.iter_mut().zip(codes)).filter(|(_, code)| usize::from(**code) < entries)
            {
                *smooth = None;
            }
        }
        Ok(())
    }

    /// The blending of the `ImageMask` coverage in the pixel (x, y) (`image::coverage`, §4.4 item
    /// 7): for each drawn plane new = `blend`(old, C, a) in 16-bit values; the 8-bit old — v·257
    /// (measurement M7).
    pub(crate) fn cover(
        &mut self,
        y: i32,
        x: usize,
        a: u8,
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        let Some(x) = self.col(x as i64) else {
            return Ok(());
        };
        for (k, (&color, &paint)) in values.iter().zip(mask).enumerate().take(self.planes()) {
            if !paint {
                continue;
            }
            let old = match self.row(k, y, false)? {
                None => 0,
                Some(Row::U8(row)) => u16::from(row.get(x).copied().unwrap_or(0)) * 257,
                Some(Row::U16(row)) => row.get(x).copied().unwrap_or(0),
            };
            let new = ifpdf_raster::image::blend(old, color, a);
            let eight = (self.eight)(new);
            match self.row(k, y, new != 0)? {
                Some(Row::U8(row)) => {
                    if let Some(slot) = row.get_mut(x) {
                        *slot = eight;
                    }
                }
                Some(Row::U16(row)) => {
                    if let Some(slot) = row.get_mut(x) {
                        *slot = new;
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    /// A segment [x0, x1) of the row `y` in the solid shading colour `cv` (16 bit; 8 bit — `≫ 8`)
    /// in the drawn planes `drawn`; `smooth` — the write of the 'smooth colour' mask (source or
    /// removal), `None` — the mask is not touched.
    pub(crate) fn solid(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        cv: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        let range = self.cols_of(i64::from(x0.max(0)), i64::from(x1.max(0)));
        for k in 0..cv.len().min(drawn.len()) {
            if !drawn.get(k).copied().unwrap_or(false) {
                continue;
            }
            let value = cv.get(k).copied().unwrap_or(0);
            let level = self.level(value);
            match self.row(k, y, value != 0)? {
                Some(Row::U8(s)) => {
                    if let Some(slice) = s.get_mut(range.clone()) {
                        slice.fill(eight(value));
                    }
                }
                Some(Row::U16(s)) => {
                    if let Some(slice) = s.get_mut(range.clone()) {
                        slice.fill(level);
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, x0, x1, smooth);
        Ok(())
    }

    /// A segment [x0, x1) of the row `y` with a colour per pixel: `values` holds the 16-bit cv
    /// of every plane per pixel, the plane takes it as [`Band::solid`] does (16 bit — its
    /// level; 8 bit — [`eight`]) in the drawn planes `drawn`; `smooth` — as [`Band::solid`].
    ///
    pub(crate) fn pixels(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        values: &[u16],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        let planes = drawn.len();
        if planes == 0 || x0 >= x1 {
            return Ok(());
        }
        // The page columns the band holds; the pixel of the page column `i` is `i - x0`.
        let held = self.cols_of(i64::from(x0.max(0)), i64::from(x1.max(0)));
        let first = held.start + self.x0;
        let skip = usize::try_from(first as i64 - i64::from(x0)).unwrap_or(0);
        for (k, &on) in drawn.iter().enumerate() {
            if !on {
                continue;
            }
            let plane = || values.iter().skip(k).step_by(planes).skip(skip);
            let nonzero = plane().take(held.len()).any(|&v| v != 0);
            let screen = self.screen;
            match self.row(k, y, nonzero)? {
                Some(Row::U8(s)) => {
                    for (slot, &value) in s
                        .get_mut(held.clone())
                        .unwrap_or_default()
                        .iter_mut()
                        .zip(plane())
                    {
                        *slot = eight(value);
                    }
                }
                Some(Row::U16(s)) => {
                    for (slot, &value) in s
                        .get_mut(held.clone())
                        .unwrap_or_default()
                        .iter_mut()
                        .zip(plane())
                    {
                        *slot = if screen { screen_w(value) } else { value };
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, x0, x1, smooth);
        Ok(())
    }

    /// A segment [x0, x1) of the row `y` in the linear shading colour: c = c0 + ⌊(i − il)·(c1 −
    /// c0)/den⌋, the sample — c ≫ 15 (16 bit), c ≫ 23 (8 bit).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear(
        &mut self,
        y: i32,
        (x0, x1): (i32, i32),
        (il, den): (i32, i64),
        c0: &[i64],
        c1: &[i64],
        drawn: &[bool],
        smooth: Option<Option<Smooth>>,
    ) -> Result<(), Error> {
        for k in 0..c0.len().min(drawn.len()) {
            if !drawn.get(k).copied().unwrap_or(false) {
                continue;
            }
            let ca = c0.get(k).copied().unwrap_or(0);
            let cb = c1.get(k).copied().unwrap_or(ca);
            let nonzero = ca != 0 || cb != 0;
            let screen = self.screen;
            // The page columns the band holds; a sample keeps its page column `i`.
            let held = self.cols_of(i64::from(x0), i64::from(x1));
            let off = self.x0 as i64;
            let first = (held.start as i64 + off) as i32;
            // The value of the page column `i` steps from the first held one.
            let ramp = crate::shading::Ramp::new(ca, cb, i64::from(first) - i64::from(il), den);
            match self.row(k, y, nonzero)? {
                Some(Row::U8(s)) => {
                    for (value, slot) in ramp.zip(s.get_mut(held.clone()).unwrap_or_default()) {
                        *slot = (value >> 23).clamp(0, 255) as u8;
                    }
                }
                Some(Row::U16(s)) => {
                    for (value, slot) in ramp.zip(s.get_mut(held.clone()).unwrap_or_default()) {
                        let cv = (value >> 15).clamp(0, 65535) as u16;
                        *slot = if screen { screen_w(cv) } else { cv };
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, x0, x1, smooth);
        Ok(())
    }

    /// The 'smooth colour' mask of the segment [a, b) of the row `y`: `Some(source)` — a write.
    fn smooth_span(&mut self, y: i32, a: i32, b: i32, smooth: Option<Option<Smooth>>) {
        let Some(source) = smooth else {
            return;
        };
        let cols = self.cols_of(i64::from(a.max(0)), i64::from(b.max(0)));
        if let Some(slice) = self.smooth_row(y).and_then(|r| r.get_mut(cols)) {
            slice.fill(source);
        }
    }

    /// The painting of a fill, stroke or text set ([`crate::device::Painter`]): the values and the
    /// mask, the removal of 'smooth colour'.
    pub(crate) fn put(&mut self, runs: &Runs, values: &[u16], mask: &[bool]) -> Result<(), Error> {
        self.put_runs(runs, values, mask)?;
        self.smooth_runs(runs, None);
        Ok(())
    }

    /// A periodic fill: a pixel of the region in the band rows takes the sample of the tile drawn
    /// last among those whose clip touches it and whose sample writes this plane (the order of
    /// rule 4: later — more to the right and lower), with an offset by a whole number of pixels.
    /// The same as tiles one at a time: each tile is the same raster with its own whole offset
    /// (rule 3). The order goes by the column first, and in one column the sample's column is the
    /// same for every row of tiles, so these are laid into one row first.
    ///
    pub(crate) fn periodic(&mut self, p: &crate::list::Periodic) -> Result<(), Error> {
        let outer = p.region.outer();
        let (Ok(top), Ok(bottom)) = (i32::try_from(self.y0), i32::try_from(self.y1)) else {
            return Ok(());
        };
        let (y0, y1) = (outer.y0.max(top), outer.y1.min(bottom));
        // The page columns of the region the band holds; `off` — the page column of the first
        // buffer column.
        let (Ok(off), Ok(end)) = (i32::try_from(self.x0), i32::try_from(self.x0 + self.width))
        else {
            return Ok(());
        };
        let (x0, x1) = (outer.x0.max(off), outer.x1.min(end));
        if y0 >= y1 || x0 >= x1 {
            return Ok(());
        }
        let planes = self.planes();
        let w = p.sample.width;
        // One row of the raster of the sample, at the rows of all tiles that meet the band row.
        let mut value = vec![0u16; planes.saturating_mul(w)];
        let mut written = vec![false; planes.saturating_mul(w)];
        let mut covered = vec![false; if self.smooth.is_some() { w } else { 0 }];
        let mut parts: Vec<(i32, i32)> = Vec::new();
        // The offsets of the sample along the axes: the windows of the distinct tile origins — for
        // the band row and for the pixels of the row, by descending origin (the later drawn —
        // first).
        let (xs, ys) = (&p.starts.0, &p.starts.1);
        let mut vs: Vec<usize> = Vec::new();
        let mut cols: Vec<(i64, &[i64])> = Vec::new();
        let mut row_px: Vec<(i32, i32)> = Vec::new();
        let mut found: Vec<u16> = Vec::new();
        let mut hit: Vec<bool> = Vec::new();
        for y in y0..y1 {
            // One poll per row of the replication: one region over many rows is one command, which
            // the pipeline's poll per command does not split.
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let at_y = i64::from(y) - p.frame.1;
            vs.clear();
            vs.extend(
                ys.window(at_y, p.y.clip)
                    .iter()
                    .rev()
                    .filter_map(|&t| usize::try_from(at_y - t).ok()),
            );
            if vs.is_empty() {
                continue;
            }
            row_px.clear();
            match &*p.region {
                ifpdf_raster::Area::Rect(r) => row_px.push((r.x0, r.x1)),
                ifpdf_raster::Area::Runs(runs) | ifpdf_raster::Area::Cut { runs, .. } => {
                    row_px.extend(runs.row(y).iter().map(|&[a, b]| (a, b)));
                }
            }
            cols.clear();
            for &(a, b) in &row_px {
                for x in a.max(x0)..b.min(x1) {
                    let at = i64::from(x) - p.frame.0;
                    cols.push((at, xs.window(at, p.x.clip)));
                }
            }
            // The columns of the sample under the pixels of the row: all, or those of each tile
            // that meets a span, where they are fewer.
            parts.clear();
            let mut wide = 0;
            'parts: for &(a, b) in &row_px {
                let (a, b) = (a.max(x0), b.min(x1));
                if a >= b {
                    continue;
                }
                let (a, b) = (i64::from(a) - p.frame.0, i64::from(b) - p.frame.0);
                for &t in xs.between(a, b, p.x.clip) {
                    let (from, to) = ((a - t).max(0), (b - t).min(p.x.clip));
                    if let (Ok(from), Ok(to)) = (i32::try_from(from), i32::try_from(to))
                        && from < to
                    {
                        parts.push((from, to));
                        wide += (to - from) as usize;
                    }
                    if wide >= w {
                        parts.clear();
                        parts.push((0, i32::try_from(w).unwrap_or(i32::MAX)));
                        break 'parts;
                    }
                }
            }
            for &(from, to) in &parts {
                let part = from as usize..to as usize;
                for k in 0..planes {
                    if let Some(flags) = written.get_mut(k * w + part.start..k * w + part.end) {
                        flags.fill(false);
                    }
                }
                if let Some(flags) = covered.get_mut(part) {
                    flags.fill(false);
                }
            }
            // The sample rows of the tiles, the one drawn last over the others.
            for &v in vs.iter().rev() {
                for &(from, to) in &parts {
                    for ([a, b], values, mask) in p.sample.row(v, from, to) {
                        let (a, b) = (a as usize, b as usize);
                        for (k, (&val, _)) in (values.iter().zip(mask).enumerate().take(planes))
                            .filter(|(_, (_, paint))| **paint)
                        {
                            let at = k * w + a..k * w + b;
                            if let Some(row) = value.get_mut(at.clone()) {
                                row.fill(val);
                            }
                            if let Some(row) = written.get_mut(at) {
                                row.fill(true);
                            }
                        }
                        if let Some(row) = covered.get_mut(a..b) {
                            row.fill(true);
                        }
                    }
                }
            }
            for k in 0..planes {
                found.clear();
                hit.clear();
                let base = k * w;
                for &(at, col) in &cols {
                    let winner =
                        candidates(at, col).find(|&i| written.get(base + i) == Some(&true));
                    hit.push(winner.is_some());
                    found.push(
                        winner
                            .and_then(|i| value.get(base + i).copied())
                            .unwrap_or(0),
                    );
                }
                let nonzero = found.iter().zip(&hit).any(|(&v, &h)| h && v != 0);
                if !hit.iter().any(|&h| h) {
                    continue;
                }
                let mut n = 0;
                let (screen, eight) = (self.screen, self.eight);
                match self.row(k, y, nonzero)? {
                    Some(Row::U8(samples)) => {
                        for &(a, b) in &row_px {
                            for x in a.max(x0)..b.min(x1) {
                                if hit.get(n) == Some(&true)
                                    && let (Ok(x), Some(&v)) =
                                        (usize::try_from(x - off), found.get(n))
                                    && let Some(slot) = samples.get_mut(x)
                                {
                                    *slot = eight(v);
                                }
                                n += 1;
                            }
                        }
                    }
                    Some(Row::U16(samples)) => {
                        for &(a, b) in &row_px {
                            for x in a.max(x0)..b.min(x1) {
                                if hit.get(n) == Some(&true)
                                    && let (Ok(x), Some(&v)) =
                                        (usize::try_from(x - off), found.get(n))
                                    && let Some(slot) = samples.get_mut(x)
                                {
                                    *slot = if screen { screen_w(v) } else { v };
                                }
                                n += 1;
                            }
                        }
                    }
                    None => {}
                }
            }
            // The removal of 'smooth colour' from the covered pixels (as [`Band::put`]).
            if self.smooth.is_some() {
                let cover: Vec<usize> = cols
                    .iter()
                    .filter(|&&(at, col)| {
                        candidates(at, col).any(|i| covered.get(i) == Some(&true))
                    })
                    .filter_map(|&(at, _)| usize::try_from(at + p.frame.0 - i64::from(off)).ok())
                    .collect();
                if let Some(row) = self.smooth_row(y) {
                    for x in cover {
                        if let Some(slot) = row.get_mut(x) {
                            *slot = None;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// A fill on a turned or skewed lattice: the tiles that meet the rows of the band in drawing
    /// order, each the spans of the cell sample at its shift, clipped by the region. The last tile
    /// wins, as with [`Band::put`] in the same order.
    pub(crate) fn slanted(&mut self, p: &crate::list::Slanted) -> Result<(), Error> {
        let outer = p.region.outer();
        let side = |v: usize| i64::try_from(v).unwrap_or(i64::MAX);
        let (x0, x1) = (
            i64::from(outer.x0).max(side(self.x0)),
            i64::from(outer.x1).min(side(self.x0 + self.width)),
        );
        let (y0, y1) = (
            i64::from(outer.y0).max(side(self.y0)),
            i64::from(outer.y1).min(side(self.y1)),
        );
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let (dx, dy) = p.frame;
        let (width, height) = p.slant.clip;
        let bounds = [x0 - dx, y0 - dy, x1 - dx, y1 - dy];
        let cancel = self.cancel.clone();
        let mut last = None;
        crate::tiling::over(&p.slant, bounds, &cancel, |(x, y)| {
            // At steps under a pixel a tile often falls on the one before it: the same paint.
            if last.replace((x, y)) == Some((x, y)) {
                return Ok(());
            }
            let (x, y) = (x + dx, y + dy);
            let (from, to) = (x.max(x0), x.saturating_add(width).min(x1));
            if from >= to {
                return Ok(());
            }
            for row in y.max(y0)..y.saturating_add(height).min(y1) {
                // Inside the page: they fit `i32` and `usize`.
                let (at, v) = (row as i32, (row - y) as usize);
                for ([a, b], values, mask) in p.sample.row(v, (from - x) as i32, (to - x) as i32) {
                    let (a, b) = ((i64::from(a) + x) as i32, (i64::from(b) + x) as i32);
                    match &*p.region {
                        ifpdf_raster::Area::Rect(_) => self.paint(at, (a, b), values, mask)?,
                        ifpdf_raster::Area::Runs(runs) | ifpdf_raster::Area::Cut { runs, .. } => {
                            let spans = runs.row(at);
                            let first = spans.partition_point(|&[_, end]| end <= a);
                            let spans = spans.get(first..).unwrap_or_default();
                            for &[c, d] in spans.iter().take_while(|&&[c, _]| c < b) {
                                self.paint(at, (a.max(c), b.min(d)), values, mask)?;
                            }
                        }
                    }
                }
            }
            Ok(())
        })
    }

    /// The span [a, b) of the row `y` in the band as [`Band::put`] paints it.
    fn paint(
        &mut self,
        y: i32,
        (a, b): (i32, i32),
        values: &[u16],
        mask: &[bool],
    ) -> Result<(), Error> {
        let cols = self.cols_of(i64::from(a), i64::from(b));
        for (k, (&value, _)) in (values.iter().zip(mask).enumerate().take(self.planes()))
            .filter(|(_, (_, paint))| **paint)
        {
            let (level, eight) = (self.level(value), (self.eight)(value));
            match self.row(k, y, value != 0)? {
                Some(Row::U8(row)) => {
                    if let Some(row) = row.get_mut(cols.clone()) {
                        row.fill(eight);
                    }
                }
                Some(Row::U16(row)) => {
                    if let Some(row) = row.get_mut(cols.clone()) {
                        row.fill(level);
                    }
                }
                None => {}
            }
        }
        self.smooth_span(y, a, b, Some(None));
        Ok(())
    }

    /// The cancel flag of the run.
    pub(crate) fn cancel(&self) -> &ifpdf_host::Cancel {
        &self.cancel
    }

    /// The 'smooth colour' mask of the band's pixels `runs` — `source` (removal — `None`).
    pub(crate) fn smooth_runs(&mut self, runs: &Runs, source: Option<Smooth>) {
        let Some(rows) = self.rows_of(runs) else {
            return;
        };
        let (cols, y0) = ((self.x0, self.width), self.y0);
        if let Some(smooth) = self.smooth.as_mut() {
            write_rows(smooth, cols, y0, runs, rows, source);
        }
    }

    /// The `runs` rows in the band; `None` — empty.
    fn rows_of(&self, runs: &Runs) -> Option<Range<i32>> {
        let b = runs.bounds()?;
        let y0 = b.y0.max(i32::try_from(self.y0).ok()?);
        let y1 = b.y1.min(i32::try_from(self.y1).ok()?);
        (y0 < y1).then_some(y0..y1)
    }

    /// A row `y` of the plane `k` for writing. A plane not yet allocated is allocated if `nonzero`;
    /// otherwise — `None` (an unpainted plane is zeros). `None` also for a row outside the band.
    pub(crate) fn row(
        &mut self,
        k: usize,
        y: i32,
        nonzero: bool,
    ) -> Result<Option<Row<'_>>, Error> {
        let Some(local) = self.local(y) else {
            return Ok(None);
        };
        let range = local * self.width..(local + 1) * self.width;
        Ok(match self.buffer(k, nonzero)? {
            Some(Buffer::U8(samples)) => samples.get_mut(range).map(Row::U8),
            Some(Buffer::U16(samples)) => samples.get_mut(range).map(Row::U16),
            _ => None,
        })
    }

    /// The buffer of the plane `k`; an unallocated one is allocated if non-0 is written, otherwise
    /// — `None`.
    fn buffer(&mut self, k: usize, nonzero: bool) -> Result<Option<&mut Buffer>, Error> {
        let fresh = match self.list.get(k) {
            None => return Ok(None),
            Some((_, Buffer::None)) if !nonzero => return Ok(None),
            Some((_, Buffer::None)) => Some(self.allocate()?),
            Some(_) => None,
        };
        let Some((_, buffer)) = self.list.get_mut(k) else {
            return Ok(None);
        };
        if let Some(fresh) = fresh {
            *buffer = fresh;
        }
        Ok(Some(buffer))
    }

    /// The row `y` of the 'smooth colour' mask; `None` — the mask is not kept or the row is outside
    /// the band.
    pub(crate) fn smooth_row(&mut self, y: i32) -> Option<&mut [Option<Smooth>]> {
        let local = self.local(y)?;
        let width = self.width;
        self.smooth
            .as_mut()?
            .get_mut(local * width..(local + 1) * width)
    }

    /// The planes of the compositor buffer (output in place) — the band buffers in order; the extra
    /// ones stay with the caller.
    pub(crate) fn adopt_u8(&mut self, planes: &mut std::vec::IntoIter<Vec<u8>>) {
        for (_, buffer) in &mut self.list {
            match planes.next() {
                Some(plane) => *buffer = Buffer::U8(plane),
                None => break,
            }
        }
    }

    /// As [`Band::adopt_u8`], 16 bit.
    pub(crate) fn adopt_u16(&mut self, planes: &mut std::vec::IntoIter<Vec<u16>>) {
        for (_, buffer) in &mut self.list {
            match planes.next() {
                Some(plane) => *buffer = Buffer::U16(plane),
                None => break,
            }
        }
    }

    /// The 'smooth colour' mask of the band to hand out.
    pub(crate) fn take_smooth(&mut self) -> Option<Vec<Option<Smooth>>> {
        self.smooth.take()
    }

    /// The planes to hand out: an unpainted one — zeros; with `shared` the last is the shared
    /// buffer of the free slots. `equivalents` — the CMYK equivalents of the named planes in order.
    pub(crate) fn finish(
        self,
        shared: bool,
        equivalents: &[Option<[u16; 4]>],
    ) -> Result<(Vec<Plane>, Option<Samples>), Error> {
        let (bits, area, fail) = (self.bits, self.width * (self.y1 - self.y0), self.fail());
        let mut planes = Vec::with_capacity(self.list.len());
        for (index, (name, buffer)) in self.list.into_iter().enumerate() {
            let buffer = match buffer {
                Buffer::None => allocate(bits, area, &fail)?,
                painted => painted,
            };
            let samples = match buffer {
                Buffer::U8(samples) => Samples::U8(samples),
                Buffer::U16(samples) => Samples::U16(samples),
                Buffer::None => Samples::U8(Vec::new()),
            };
            planes.push(Plane {
                name,
                samples,
                equivalent: equivalents.get(index).copied().flatten(),
            });
        }
        let free = if shared {
            planes.pop().map(|plane| plane.samples)
        } else {
            None
        };
        Ok((planes, free))
    }

    /// The band planes for assembling the page ([`join`]), like [`Band::finish`], but an unpainted
    /// plane is `None`: the assembly writes the zeros, the band buffer is not allocated and not
    /// copied.
    pub(crate) fn part(self, shared: bool, equivalents: &[Option<[u16; 4]>]) -> Part {
        let area = self.width * (self.y1 - self.y0);
        let (bits, fail) = (self.bits, self.fail());
        let mut planes: Vec<Piece> = Vec::with_capacity(self.list.len());
        for (index, (name, buffer)) in self.list.into_iter().enumerate() {
            let samples = match buffer {
                Buffer::None => None,
                Buffer::U8(samples) => Some(Samples::U8(samples)),
                Buffer::U16(samples) => Some(Samples::U16(samples)),
            };
            planes.push((name, samples, equivalents.get(index).copied().flatten()));
        }
        let free = if shared {
            planes.pop().map(|(_, samples, _)| samples)
        } else {
            None
        };
        Part {
            area,
            bits,
            fail,
            planes,
            free,
        }
    }
}

/// A band plane for assembly: the name, the samples (`None` — not painted, zeros), the equivalent.
type Piece = (Name, Option<Samples>, Option<[u16; 4]>);

/// The band planes for assembling the page ([`Band::part`]).
pub(crate) struct Part {
    /// The samples in a band plane.
    area: usize,
    bits: Bits,
    /// An allocation refusal — in the numbers of the page ([`Band::fail`]).
    fail: Error,
    planes: Vec<Piece>,
    /// The shared buffer of the free slots: `None` — there is none, `Some(None)` — not painted.
    free: Option<Option<Samples>>,
}

impl Part {
    /// The shared buffer of the free slots of a band, if it has none (the compositor buffer).
    pub(crate) fn or_free(&mut self, free: Option<Samples>) {
        if self.free.is_none() {
            self.free = free.map(Some);
        }
    }
}

/// The planes of the bands by row order — the planes of the page, each allocated once; a plane not
/// painted in any band is zeros, as with one band ([`Band::finish`]). The shared buffer of the free
/// slots — the same (all bands have it or none does). The copy of the painted band planes — on
/// `threads` threads.
pub(crate) fn join(
    mut parts: Vec<Part>,
    threads: usize,
) -> Result<(Vec<Plane>, Option<Samples>), Error> {
    let Some(first) = parts.first() else {
        return Ok((Vec::new(), None));
    };
    let (bits, fail, count) = (first.bits, first.fail.clone(), first.planes.len());
    let total: usize = parts.iter().map(|part| part.area).sum();
    let mut planes = Vec::with_capacity(count);
    for k in 0..count {
        let mut name = None;
        let mut equivalent = None;
        let mut pieces = Vec::with_capacity(parts.len());
        for part in &mut parts {
            let Some(piece) = part.planes.get_mut(k) else {
                continue;
            };
            if name.is_none() {
                name = Some(piece.0.clone());
                equivalent = piece.2;
            }
            pieces.push((part.area, piece.1.take()));
        }
        let Some(name) = name else {
            continue;
        };
        planes.push(Plane {
            name,
            samples: assemble(pieces, bits, total, &fail, threads)?,
            equivalent,
        });
    }
    let free = match parts.iter().all(|part| part.free.is_some()) {
        true => {
            let pieces = parts
                .iter_mut()
                .map(|part| (part.area, part.free.take().flatten()))
                .collect();
            Some(assemble(pieces, bits, total, &fail, threads)?)
        }
        false => None,
    };
    Ok((planes, free))
}

/// A page plane from the band planes in row order: `None` — the band's zeros; all `None` — the
/// page's zeros by one allocation. The painted band planes are copied on `threads` threads.
fn assemble(
    pieces: Vec<(usize, Option<Samples>)>,
    bits: Bits,
    total: usize,
    fail: &Error,
    threads: usize,
) -> Result<Samples, Error> {
    if pieces.iter().all(|(_, piece)| piece.is_none()) {
        return Ok(match allocate(bits, total, fail)? {
            Buffer::U16(samples) => Samples::U16(samples),
            Buffer::U8(samples) => Samples::U8(samples),
            Buffer::None => Samples::U8(Vec::new()),
        });
    }
    // One band for the whole plane (a pass by one band) — its plane without a copy.
    if let [(area, Some(piece))] = pieces.as_slice()
        && *area == total
        && piece.len() == total
    {
        if let Some((_, Some(piece))) = pieces.into_iter().next() {
            return Ok(piece);
        }
        return Err(fail.clone());
    }
    Ok(match bits {
        Bits::Eight => {
            let pieces = pieces.into_iter().map(|(area, piece)| match piece {
                Some(Samples::U8(part)) => (area, Some(part)),
                _ => (area, None),
            });
            Samples::U8(gather(pieces, total, fail, threads)?)
        }
        Bits::Sixteen => {
            let pieces = pieces.into_iter().map(|(area, piece)| match piece {
                Some(Samples::U16(part)) => (area, Some(part)),
                _ => (area, None),
            });
            Samples::U16(gather(pieces, total, fail, threads)?)
        }
    })
}

/// A page plane: zeros, then the band samples — each into its rows, the bands are divided among
/// `threads` threads equally by samples.
fn gather<T: Copy + Default + Send + Sync>(
    pieces: impl Iterator<Item = (usize, Option<Vec<T>>)>,
    total: usize,
    fail: &Error,
    threads: usize,
) -> Result<Vec<T>, Error> {
    let mut all: Vec<T> = Vec::new();
    all.try_reserve_exact(total).map_err(|_| fail.clone())?;
    all.resize(total, T::default());
    let mut rest = all.as_mut_slice();
    let mut jobs: Vec<(&mut [T], Vec<T>)> = Vec::new();
    for (area, piece) in pieces {
        let at = area.min(rest.len());
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(at);
        rest = tail;
        if let Some(part) = piece {
            jobs.push((head, part));
        }
    }
    let copy = |jobs: Vec<(&mut [T], Vec<T>)>| {
        #[cfg(test)]
        crate::worker_class::seen("gather");
        for (to, part) in jobs {
            let n = to.len().min(part.len());
            if let (Some(to), Some(from)) = (to.get_mut(..n), part.get(..n)) {
                to.copy_from_slice(from);
            }
        }
    };
    let bytes: usize = jobs.iter().map(|(to, _)| to.len()).sum();
    let threads = threads.clamp(1, jobs.len().max(1));
    if threads == 1 {
        copy(jobs);
        return Ok(all);
    }
    let share = bytes.div_ceil(threads).max(1);
    let mut groups: Vec<Vec<(&mut [T], Vec<T>)>> = Vec::with_capacity(threads);
    let mut group = Vec::new();
    let mut size = 0;
    for job in jobs {
        size += job.0.len();
        group.push(job);
        if size >= share {
            groups.push(std::mem::take(&mut group));
            size = 0;
        }
    }
    if !group.is_empty() {
        groups.push(group);
    }
    // The workers take the calling thread's priority class.
    let class = ifpdf_host::ThreadClass::current();
    std::thread::scope(|scope| {
        for group in groups {
            scope.spawn(move || {
                class.apply();
                copy(group);
            });
        }
    });
    Ok(all)
}

fn sample_bytes(bits: Bits) -> u64 {
    match bits {
        Bits::Eight => 1,
        Bits::Sixteen => 2,
    }
}

/// A buffer of `area` samples of zeros; an OS refusal — `fail`.
fn allocate(bits: Bits, area: usize, fail: &Error) -> Result<Buffer, Error> {
    Ok(match bits {
        Bits::Eight => {
            let mut v: Vec<u8> = Vec::new();
            v.try_reserve_exact(area).map_err(|_| fail.clone())?;
            v.resize(area, 0);
            Buffer::U8(v)
        }
        Bits::Sixteen => {
            let mut v: Vec<u16> = Vec::new();
            v.try_reserve_exact(area).map_err(|_| fail.clone())?;
            v.resize(area, 0);
            Buffer::U16(v)
        }
    })
}

/// The sample columns that touch the pixel `at` (the starts `col` ascending), in the order 'drawn
/// later — first' (rule 4).
fn candidates(at: i64, col: &[i64]) -> impl Iterator<Item = usize> {
    col.iter()
        .rev()
        .filter_map(move |&t| usize::try_from(at - t).ok())
}

/// A write of `value` into the pixels `runs` of the rows `rows` of the band buffer with the first
/// row `y0` and the columns `(x0, width)`: `width` page columns from `x0`.
fn write_rows<T: Copy>(
    samples: &mut [T],
    (x0, width): (usize, usize),
    y0: usize,
    runs: &Runs,
    rows: Range<i32>,
    value: T,
) {
    for y in rows {
        let Some(start) = usize::try_from(y)
            .ok()
            .and_then(|y| y.checked_sub(y0))
            .map(|row| row * width)
        else {
            continue;
        };
        for &[a, b] in runs.row(y) {
            let (Ok(a), Ok(b)) = (usize::try_from(a), usize::try_from(b)) else {
                continue;
            };
            let a = a.saturating_sub(x0).min(width);
            let b = b.saturating_sub(x0).min(width);
            if let Some(slice) = samples.get_mut(start + a..start + b.max(a)) {
                slice.fill(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ifpdf_raster::PixelRect;

    use super::*;

    const PROCESS: [&[u8]; 4] = [b"Cyan", b"Magenta", b"Yellow", b"Black"];

    fn rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Runs {
        Runs::from_rect(&PixelRect { x0, y0, x1, y1 })
    }

    fn samples(planes: Vec<Plane>) -> Vec<(Vec<u8>, Samples)> {
        planes
            .into_iter()
            .map(|p| (p.name.as_bytes().to_vec(), p.samples))
            .collect()
    }

    fn band(width: u32, height: u32, rows: Range<u32>, bits: Bits) -> Band {
        let names = PROCESS.iter().map(|name| Name::new(*name));
        Band::new(
            width,
            height,
            rows,
            bits,
            1 << 30,
            names,
            true,
            ifpdf_color::quant::eight,
        )
    }

    /// A plane without a mask does not change: neither one painted earlier nor one not yet
    /// allocated (R16).
    #[test]
    fn mask_leaves_plane_untouched() {
        let mut planes = band(4, 3, 0..3, Bits::Sixteen);
        planes
            .put_runs(&rect(0, 0, 4, 3), &[100, 200, 300, 400], &[true; 4])
            .unwrap();
        planes
            .put_runs(
                &rect(1, 1, 3, 2),
                &[1, 2, 3, 4],
                &[true, false, true, false],
            )
            .unwrap();
        let painted = |v: u16, inner: u16| {
            let mut s = vec![v; 12];
            s[5] = inner;
            s[6] = inner;
            Samples::U16(s)
        };
        assert_eq!(
            samples(planes.finish(false, &[]).unwrap().0),
            vec![
                (b"Cyan".to_vec(), painted(100, 1)),
                (b"Magenta".to_vec(), painted(200, 200)),
                (b"Yellow".to_vec(), painted(300, 3)),
                (b"Black".to_vec(), painted(400, 400)),
            ]
        );

        // An unallocated plane without a mask stays zeros also at a non-0 value.
        let mut planes = band(2, 1, 0..1, Bits::Eight);
        planes
            .put_runs(&rect(0, 0, 2, 1), &[65535; 4], &[false, true, false, true])
            .unwrap();
        assert_eq!(
            samples(planes.finish(false, &[]).unwrap().0),
            vec![
                (b"Cyan".to_vec(), Samples::U8(vec![0, 0])),
                (b"Magenta".to_vec(), Samples::U8(vec![255, 255])),
                (b"Yellow".to_vec(), Samples::U8(vec![0, 0])),
                (b"Black".to_vec(), Samples::U8(vec![255, 255])),
            ]
        );
    }

    /// An OS refusal at the allocation of a plane names the page's `memory` limit, not 0.
    ///
    #[test]
    fn refused_allocation_names_memory_limit() {
        // Bytes above isize::MAX — `try_reserve_exact` refuses without calling the OS.
        let names = PROCESS.iter().map(|name| Name::new(*name));
        let mut huge = Band::new(
            u32::MAX,
            u32::MAX,
            0..u32::MAX,
            Bits::Sixteen,
            4 << 30,
            names,
            false,
            ifpdf_color::quant::eight,
        );
        let error = huge.row(0, 0, true).err();
        assert!(
            matches!(
                error,
                Some(Error::Limit {
                    what: "memory",
                    limit: 4294967296,
                    ..
                })
            ),
            "{error:?}"
        );
    }

    /// Bands of any height, glued in order, are the same page as one band: fills across the band
    /// borders, rows outside the page, empty sets, the 'smooth colour' mask (A2 at the level of a
    /// band write).
    #[test]
    fn bands_join_to_page() {
        let (width, height) = (9u32, 11u32);
        let paint = |band: &mut Band| {
            let jobs: [(Runs, [u16; 4], [bool; 4]); 5] = [
                (rect(1, 0, 8, 11), [100, 0, 300, 0], [true; 4]),
                (
                    rect(-3, 2, 4, 7),
                    [0, 65535, 0, 0],
                    [true, true, false, false],
                ),
                (rect(2, 5, 12, 6), [1, 2, 3, 4], [true, false, true, true]),
                (rect(0, 9, 9, 40), [7, 7, 7, 0], [true; 4]),
                (Runs::default(), [9; 4], [true; 4]),
            ];
            for (runs, values, mask) in &jobs {
                band.put_runs(runs, values, mask).unwrap();
                band.smooth_runs(runs, Some(Smooth::Shade));
            }
            band.smooth_runs(&rect(3, 3, 5, 10), None);
            for y in -1..12 {
                if let Some(Row::U8(row)) = band.row(2, y, true).unwrap() {
                    row[4] = 200;
                }
                if let Some(row) = band.smooth_row(y) {
                    row[0] = Some(Smooth::Patch);
                }
            }
        };
        let whole = {
            let mut page = band(width, height, 0..height, Bits::Eight);
            paint(&mut page);
            let smooth = page.take_smooth();
            (samples(page.finish(false, &[]).unwrap().0), smooth)
        };
        for step in [1u32, 2, 3, 7, 64] {
            let mut planes: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            let mut smooth = Vec::new();
            let mut y0 = 0;
            while y0 < height {
                let y1 = (y0 + step).min(height);
                let mut part = band(width, height, y0..y1, Bits::Eight);
                paint(&mut part);
                smooth.extend(part.take_smooth().unwrap());
                let got = samples(part.finish(false, &[]).unwrap().0);
                if planes.is_empty() {
                    planes = got
                        .iter()
                        .map(|(name, _)| (name.clone(), Vec::new()))
                        .collect();
                }
                for ((_, all), (_, s)) in planes.iter_mut().zip(got) {
                    let Samples::U8(s) = s else { panic!("8 bits") };
                    all.extend(s);
                }
                y0 = y1;
            }
            let joined: Vec<(Vec<u8>, Samples)> = planes
                .into_iter()
                .map(|(name, s)| (name, Samples::U8(s)))
                .collect();
            assert_eq!(joined, whole.0, "band height {step}");
            assert_eq!(Some(smooth), whole.1, "band height {step}");
        }
    }
}
