//! The fill of shading pieces on the device: the centre rule, the linear fill of a trapezoid and a
//! triangle in integers (a 31-bit colour fraction), the edge band in 'wedge mode' and solid
//! polygons. A pixel is written only if it is in the region (`Area`) and in the rectangle `R`
//! (§3.2).

use ifpdf_raster::{Area, PixelRect};

use super::color::Few;
use super::cover::Spans;
use super::num::{P, Ramp};
use crate::Error;
use crate::device::compose::{Compose, SpanInk};
use crate::list::Target;

/// The samples a segment counts in [`crate::Limits::pixels`] beside its own: 80 to 100 ns.
///
const SEGMENT: u64 = 64;

/// The samples that a pixel computed for itself counts beside its own: 65 to 124 ns.
const COMPUTED: u64 = 64;

/// The samples that a row or a pixel counts where the region is no rectangle and holds nothing of
/// it: with the walk of its piece of a mesh it takes 80 to 93 ns, as a row with a segment does
/// ([`SEGMENT`]).
const MISSED: u64 = 64;

/// Where a shading writes: the planes, the region, `R`, the drawn plane mask, the count.
pub(crate) struct Canvas<'a> {
    pub(crate) target: &'a mut Target,
    pub(crate) region: &'a Area,
    /// The drawing rectangle in pixels: `R` (§3.2), for an eligible draw of a window cut to the
    /// window's held area H. Every writer clips its rows and columns to it; the layout (the
    /// subdivision, the cuts and trims) keeps `R` (`Filler::r`).
    pub(crate) r: PixelRect,
    /// The drawing rectangle uncut by the window: `R`. The uncut operations ([`Canvas::uncut`])
    /// draw with it.
    pub(crate) uncut: PixelRect,
    /// The uncut operations begun and not ended ([`Canvas::uncut`]).
    pub(crate) whole: u32,
    /// An uncut operation wrote pixels: in a window that misses the draw its `pixels` are not 0,
    /// and it keeps no record.
    pub(crate) uncut_drew: bool,
    /// The plane is drawn (overprint at OPM 0, §10.3).
    pub(crate) drawn: Vec<bool>,
    /// Pixels written (one sample for all planes).
    pub(crate) pixels: u64,
    /// The price of the rows that met no segment of the region ([`MISSED`]), beside `pixels`, whose
    /// growth says that a part drew something.
    pub(crate) missed: u64,
    /// The remainder of the page `pixels` limit.
    pub(crate) left: u64,
    /// The 'smooth colour' mask is kept: writing a shading of any type sets its source. Under the
    /// compositor — `None`: the segments go into its buffer, it does not keep the mask (as for
    /// images, `image::write`).
    pub(crate) smooth: bool,
    /// The 'smooth colour' source of this shading's writing, set for every type.
    pub(crate) source: Option<crate::Smooth>,
    pub(crate) error: Option<Error>,
    /// The page `pixels` limit (for the error text).
    pub(crate) limit: u64,
    /// Written before this shading (for the error text).
    pub(crate) before: u64,
    /// Compositor: the segments — into its top buffer, not into the planes; the object is started
    /// (`compose_shading_begin`).
    pub(crate) compose: Option<&'a mut Compose>,
    /// The per-pixel colours of a segment for the compositor.
    pub(crate) row: Vec<u8>,
    /// The segments of a row, kept between rows (no allocation per row).
    pub(crate) spans: Vec<(i32, i32)>,
    /// The frame of the gs shading group for a pattern and the flag: the shading drew outside
    /// it (gs does not draw there — a 'by the standard' record).
    pub(crate) frame: Option<PixelRect>,
    pub(crate) outside: bool,
    /// The writing shift: a shading in a tiling pattern cell is built in the coordinates of the
    /// cell raster (`r`, the rows and pixels of the painters), written with the tile shift onto
    /// the device by a whole number of pixels; `region` — already on the device. Outside a cell —
    /// (0, 0).
    pub(crate) shift: (i32, i32),
    /// The cancel flag of the run: [`Canvas::count`] reads it before every segment, on the planes
    /// and under the compositor alike.
    pub(crate) cancel: &'a ifpdf_host::Cancel,
    /// The coverage mode of a type 1 shading: the writers record their region-clipped
    /// segments here instead of writing, and count no pixels.
    pub(crate) coverage: Option<Coverage>,
    /// The coverage mode of a mesh element: the same, one list.
    pub(crate) flat: Option<Spans>,
    /// The probe mode of a cut shading draw: the writers take the branch of the coverage mode (no
    /// count, no write; a type 1 shading runs its coverage pass alone), and the first
    /// region-clipped segment that leaves [`Canvas::frame`] (the test of [`Canvas::compose_span`])
    /// sets [`Canvas::outside`] and stops the probe without an error ([`Canvas::stopped`]).
    ///
    pub(crate) probe: bool,
}

/// The pixels a type 1 shading covers: per device row, the union of the recorded segments,
/// in device coordinates.
pub(crate) struct Coverage {
    /// The device row of `rows[0]`.
    y0: i32,
    rows: Vec<Vec<(i32, i32)>>,
}

impl Coverage {
    /// An empty coverage of the device rows `[y0, y1)`.
    pub(crate) fn new(y0: i32, y1: i32) -> Coverage {
        let height = usize::try_from(i64::from(y1) - i64::from(y0)).unwrap_or(0);
        Coverage {
            y0,
            rows: vec![Vec::new(); height],
        }
    }

    /// The segment `[x0, x1)` of the device row `y`: merged with the last one of its row when they
    /// touch.
    fn record(&mut self, y: i32, x0: i32, x1: i32) {
        let Some(row) = usize::try_from(i64::from(y) - i64::from(self.y0))
            .ok()
            .and_then(|k| self.rows.get_mut(k))
        else {
            return;
        };
        if x0 >= x1 {
            return;
        }
        match row.last_mut() {
            Some(last) if x0 <= last.1 && x1 >= last.0 => {
                *last = (last.0.min(x0), last.1.max(x1));
            }
            _ => row.push((x0, x1)),
        }
    }

    /// The rows top down: the device row and its disjoint segments left to right.
    pub(crate) fn rows(mut self) -> impl Iterator<Item = (i32, Vec<(i32, i32)>)> {
        let y0 = self.y0;
        std::mem::take(&mut self.rows)
            .into_iter()
            .zip(0i32..)
            .filter(|(row, _)| !row.is_empty())
            .map(move |(mut row, k)| {
                row.sort_unstable();
                let mut merged: Vec<(i32, i32)> = Vec::with_capacity(row.len());
                for (a, b) in row {
                    match merged.last_mut() {
                        Some(last) if a <= last.1 => last.1 = last.1.max(b),
                        _ => merged.push((a, b)),
                    }
                }
                (y0.saturating_add(k), merged)
            })
    }
}

/// ⌈n/d⌉ for d > 0.
fn ceil_div(n: i128, d: i128) -> i128 {
    -((-n).div_euclid(d))
}

/// [`ceil_div`] in `i64`; `None` where a step leaves `i64`. The operands are the same integers
/// in either width, so the quotient is the same.
fn ceil_div64(n: i64, d: i64) -> Option<i64> {
    n.checked_neg()?.checked_div_euclid(d)?.checked_neg()
}

/// The numerator `x·dy + t·run` of an edge's line in `i64`; `None` where a step leaves `i64`.
///
fn line64(x: i64, dy: i64, t: i64, run: i64) -> Option<i64> {
    x.checked_mul(dy)?.checked_add(t.checked_mul(run)?)
}

impl Canvas<'_> {
    /// An uncut operation begins: the drawing rectangle becomes the uncut one, and the one it replaces
    /// is returned; the caller puts it back after the operation ([`Canvas::recut`]), so its growth of
    /// `pixels`, which a `pdf.by_standard` test reads, is the uncut draw's. Nested operations restore
    /// the outer state.
    pub(crate) fn uncut(&mut self) -> PixelRect {
        self.whole += 1;
        std::mem::replace(&mut self.r, self.uncut)
    }

    /// The uncut operation ends: the drawing rectangle is again the one it replaced.
    pub(crate) fn recut(&mut self, drawing: PixelRect) {
        self.whole = self.whole.saturating_sub(1);
        self.r = drawing;
    }

    /// The drawing stops: an error, or a probe that found a segment leaving the frame. The
    /// row loops of the writers check it per row.
    pub(crate) fn stopped(&self) -> bool {
        self.error.is_some() || (self.probe && self.outside)
    }

    /// The writers record their segments instead of writing them: the coverage or the probe mode.
    fn recording(&self) -> bool {
        self.coverage.is_some() || self.flat.is_some() || self.probe
    }

    /// The device segment `[x0, x1)` of the device row `row` leaves the frame of the gs shading
    /// group ([`Canvas::frame`]).
    fn leaves_frame(&self, row: i32, x0: i32, x1: i32) -> bool {
        self.frame
            .as_ref()
            .is_some_and(|f| x0 < x1 && (row < f.y0 || row >= f.y1 || x0 < f.x0 || x1 > f.x1))
    }

    /// Charges one segment of `n` pixels, which costs [`SEGMENT`] samples beside its own: the
    /// error, the cancel poll and the `pixels` limit.
    pub(crate) fn count(&mut self, n: u64) -> bool {
        self.charge(n, n.saturating_add(SEGMENT))
    }

    /// [`Canvas::count`] of a segment whose pixels are computed one by one, each a colour of its
    /// own: types 1 and 4 to 7.
    pub(crate) fn count_computed(&mut self, n: u64) -> bool {
        let pixels = n.saturating_mul(COMPUTED + 1);
        self.charge(n, pixels.saturating_add(SEGMENT))
    }

    /// Charges `price` for a segment of `n` pixels.
    fn charge(&mut self, n: u64, price: u64) -> bool {
        if !self.pay(price) {
            return false;
        }
        self.pixels += price;
        self.uncut_drew |= self.whole > 0 && n > 0;
        true
    }

    /// Charges [`MISSED`] for a row or a pixel that meets nothing of the region; the probe and a
    /// rectangle count none. An uncut operation that misses keeps no record: a served draw would not
    /// pay for it.
    fn miss(&mut self) -> bool {
        if self.probe || matches!(self.region, Area::Rect(_)) {
            return true;
        }
        if !self.pay(MISSED) {
            return false;
        }
        self.missed += MISSED;
        self.uncut_drew |= self.whole > 0;
        true
    }

    /// Takes `price` from what is left of the limit.
    fn pay(&mut self, price: u64) -> bool {
        if self.error.is_some() {
            return false;
        }
        // The poll inside one shading operator: one load per segment.
        if self.cancel.is_cancelled() {
            self.error = Some(Error::Cancelled);
            return false;
        }
        if price > self.left {
            self.error = Some(Error::Limit {
                what: "pixels",
                need: (self.before.saturating_add(self.pixels))
                    .saturating_add(self.missed)
                    .saturating_add(price),
                limit: self.limit,
            });
            return false;
        }
        self.left -= price;
        true
    }

    /// A row or pixel of the shading raster on the device.
    fn y(&self, row: i32) -> i32 {
        row.saturating_add(self.shift.1)
    }

    fn x(&self, col: i32) -> i32 {
        col.saturating_add(self.shift.0)
    }

    /// The segments of the row `row` of the shading raster within `[a, b)` inside the region — on
    /// the device.
    fn spans(&self, row: i32, a: i32, b: i32, out: &mut Vec<(i32, i32)>) {
        out.clear();
        if b <= a {
            return;
        }
        let (row, a, b) = (self.y(row), self.x(a), self.x(b));
        match self.region {
            Area::Rect(rect) => {
                if row >= rect.y0 && row < rect.y1 {
                    let (x0, x1) = (a.max(rect.x0), b.min(rect.x1));
                    if x0 < x1 {
                        out.push((x0, x1));
                    }
                }
            }
            Area::Runs(runs) | Area::Cut { runs, .. } => {
                for &[s0, s1] in runs.met(row, a, b) {
                    crate::limits::looked();
                    out.push((a.max(s0), b.min(s1)));
                }
            }
        }
    }

    /// A device pixel in the region.
    fn inside(&self, x: i32, y: i32) -> bool {
        match self.region {
            Area::Rect(rect) => x >= rect.x0 && x < rect.x1 && y >= rect.y0 && y < rect.y1,
            Area::Runs(runs) | Area::Cut { runs, .. } => {
                !runs.met(y, x, x.saturating_add(1)).is_empty()
            }
        }
    }

    /// Coverage mode: the device segment `[x0, x1)` of the device row `row` goes into the coverage
    /// (one cancel poll per segment); in it as in the probe mode a segment leaving the frame sets
    /// `outside`, whatever its pixels are painted, and ends the probe; `false` — stop.
    ///
    fn record(&mut self, row: i32, x0: i32, x1: i32) -> bool {
        if self.stopped() {
            return false;
        }
        if self.cancel.is_cancelled() {
            self.error = Some(Error::Cancelled);
            return false;
        }
        if self.leaves_frame(row, x0, x1) {
            self.outside = true;
        }
        if self.probe {
            return !self.outside;
        }
        if let Some(coverage) = self.coverage.as_mut() {
            coverage.record(row, x0, x1);
        }
        if let Some(flat) = self.flat.as_mut() {
            flat.record(row, x0, x1);
        }
        true
    }

    /// A write error — the first shading error.
    fn wrote(&mut self, result: Result<(), Error>) {
        if let Err(error) = result {
            self.error = Some(error);
        }
    }

    /// Writing the 'smooth colour' mask: the shading source or clearing; `None` — not kept.
    fn smooth_write(&self) -> Option<Option<crate::Smooth>> {
        self.smooth.then_some(self.source)
    }

    /// A segment into the compositor (if there is one): `true` — the segment went there.
    fn compose_span(&mut self, row: i32, x0: i32, x1: i32, ink: SpanInk<'_>) -> bool {
        if self.compose.is_none() {
            return false;
        }
        if self.leaves_frame(row, x0, x1) {
            self.outside = true;
        }
        let Some(compose) = self.compose.as_deref_mut() else {
            return false;
        };
        if let Err(error) = compose.object_span(row, x0, x1, ink, &self.drawn)
            && self.error.is_none()
        {
            self.error = Some(error);
        }
        true
    }

    /// The row `row`, pixels `[a, b)` (already in `R`) with the solid colour `cv` (16 bit).
    pub(crate) fn solid_row(&mut self, row: i32, a: i32, b: i32, cv: &[u16]) {
        let mut spans = std::mem::take(&mut self.spans);
        self.spans(row, a, b, &mut spans);
        if spans.is_empty() && a < b {
            self.miss();
        }
        let row = self.y(row);
        for &(x0, x1) in &spans {
            if self.recording() {
                if !self.record(row, x0, x1) {
                    break;
                }
                continue;
            }
            if !self.count((x1 - x0) as u64) {
                break;
            }
            if self.compose_span(row, x0, x1, SpanInk::Planes(cv)) {
                continue;
            }
            let smooth = self.smooth_write();
            let result = self.target.solid(row, (x0, x1), cv, &self.drawn, smooth);
            self.wrote(result);
        }
        self.spans = spans;
    }

    /// The column `col`, rows `[a, b)` (already in `R`) with a solid colour (a band with swapped
    /// axes, §4.2).
    pub(crate) fn solid_column(&mut self, col: i32, a: i32, b: i32, cv: &[u16]) {
        let col = self.x(col);
        for row in a..b {
            let row = self.y(row);
            if !self.inside(col, row) {
                if !self.miss() {
                    return;
                }
                continue;
            }
            if self.recording() {
                if !self.record(row, col, col + 1) {
                    return;
                }
                continue;
            }
            if !self.count(1) {
                return;
            }
            if self.compose_span(row, col, col + 1, SpanInk::Planes(cv)) {
                continue;
            }
            let smooth = self.smooth_write();
            let result = self
                .target
                .solid(row, (col, col + 1), cv, &self.drawn, smooth);
            self.wrote(result);
        }
    }

    /// The row `row`, pixels `[a, b)` (in `R`) with the linear colour of §5 item 6: c = c0 + ⌊(i −
    /// il)·(c1 − c0)/den⌋, the sample — c >> 15 (16 bit), c >> 23 (8 bit).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linear_row(
        &mut self,
        row: i32,
        a: i32,
        b: i32,
        il: i32,
        den: i64,
        c0: &[i64],
        c1: &[i64],
    ) {
        let mut spans = std::mem::take(&mut self.spans);
        self.spans(row, a, b, &mut spans);
        if spans.is_empty() && a < b {
            self.miss();
        }
        let (row, il) = (self.y(row), self.x(il));
        for &(x0, x1) in &spans {
            if self.recording() {
                if !self.record(row, x0, x1) {
                    break;
                }
                continue;
            }
            if !self.count((x1 - x0) as u64) {
                break;
            }
            if let Some(compose) = self.compose.as_deref() {
                // The compositor buffer 8 bit: the sample c >> 23, as for an 8-bit plane; 16
                // bit: c >> 15, as for a 16-bit one.
                let (process, spots) = compose.span_channels();
                // The pixel-interleaved samples: the process channels, then the spots (channel 4
                // + j); each channel's value steps along the span.
                let width = process + spots;
                let pixels = usize::try_from(x1 - x0).unwrap_or(0);
                let off = i64::from(x0) - i64::from(il);
                let ramps = (0..process).chain((0..spots).map(|j| 4 + j)).map(|k| {
                    let ca = c0.get(k).copied().unwrap_or(0);
                    let cb = c1.get(k).copied().unwrap_or(ca);
                    Ramp::new(ca, cb, off, den)
                });
                if compose.sixteen() {
                    let screen = compose.screen_input();
                    let channel = |value: i64| {
                        let c = (value >> 15).clamp(0, 65535) as u16;
                        // The screen input takes the level of the shading's 16-bit colour.
                        //
                        if screen {
                            crate::device::compose::screen_w(c)
                        } else {
                            c
                        }
                    };
                    let mut buf = vec![0u16; pixels * width];
                    for (slot, ramp) in ramps.enumerate() {
                        for (px, value) in buf.chunks_exact_mut(width.max(1)).zip(ramp) {
                            if let Some(sample) = px.get_mut(slot) {
                                *sample = channel(value);
                            }
                        }
                    }
                    self.compose_span(row, x0, x1, SpanInk::Row16(&buf));
                    continue;
                }
                // 8 bit — `eight` of the top buffer: cv ≫ 8 equals c >> 23, the buffer of an RGB
                // or gray device — by rounding; a nested mask group — cv ≫ 8
                // (`Compose::shading_eight`). By runs of equal pixels where they are worth it:
                // the same bytes; the runs' thresholds are those of `Compose::eight`, so a
                // shading's own `eight` goes pixel by pixel.
                let own = compose.shading_eight();
                let eight = own.unwrap_or(compose.eight());
                let lines: Few<Line> = (0..process)
                    .chain((0..spots).map(|j| 4 + j))
                    .map(|k| {
                        let ca = c0.get(k).copied().unwrap_or(0);
                        let cb = c1.get(k).copied().unwrap_or(ca);
                        (ca, cb)
                    })
                    .collect();
                let mut buf = std::mem::take(&mut self.row);
                buf.clear();
                buf.resize(pixels * width, 0);
                let compose = &mut self.compose;
                let thresholds = move || {
                    let compose = compose;
                    compose
                        .as_deref_mut()
                        .filter(|_| own.is_none())
                        .map(|c| c.thresholds())
                };
                eight_row(&mut buf, width, &lines, (off, den), eight, thresholds);
                self.compose_span(row, x0, x1, SpanInk::Row(&buf));
                self.row = buf;
                continue;
            }
            let smooth = self.smooth_write();
            let result = self
                .target
                .linear(row, (x0, x1), (il, den), c0, c1, &self.drawn, smooth);
            self.wrote(result);
        }
        self.spans = spans;
    }

    /// The device segment `[x0, x1)` of the device row `row`, already counted, with a colour per
    /// pixel: `values` holds the 16-bit `c16` of every plate per pixel.
    pub(crate) fn pixel_row(&mut self, row: i32, x0: i32, x1: i32, values: &[u16]) {
        let planes = self.drawn.len();
        if x0 >= x1 || planes == 0 {
            return;
        }
        if let Some(compose) = self.compose.as_deref() {
            // The samples, the channel order, `eight` and `screen_w` of the compositor branch of
            // [`Canvas::linear_row`], from `c16` per plate.
            let (process, spots) = compose.span_channels();
            let width = process + spots;
            let pixels = usize::try_from(x1 - x0).unwrap_or(0);
            let plates: Vec<usize> = (0..process).chain((0..spots).map(|j| 4 + j)).collect();
            let cv = |p: usize, k: usize| values.get(p * planes + k).copied().unwrap_or(0);
            if compose.sixteen() {
                let screen = compose.screen_input();
                let mut buf = vec![0u16; pixels * width];
                for (p, px) in buf.chunks_exact_mut(width.max(1)).enumerate() {
                    for (sample, &k) in px.iter_mut().zip(&plates) {
                        let c = cv(p, k);
                        *sample = if screen {
                            crate::device::compose::screen_w(c)
                        } else {
                            c
                        };
                    }
                }
                self.compose_span(row, x0, x1, SpanInk::Row16(&buf));
                return;
            }
            let eight = compose.shading_eight().unwrap_or(compose.eight());
            let mut buf = std::mem::take(&mut self.row);
            buf.clear();
            buf.resize(pixels * width, 0);
            for (p, px) in buf.chunks_exact_mut(width.max(1)).enumerate() {
                for (sample, &k) in px.iter_mut().zip(&plates) {
                    *sample = eight(cv(p, k));
                }
            }
            self.compose_span(row, x0, x1, SpanInk::Row(&buf));
            self.row = buf;
            return;
        }
        let smooth = self.smooth_write();
        let result = self
            .target
            .pixels(row, (x0, x1), values, &self.drawn, smooth);
        self.wrote(result);
    }
}

/// One channel of a linear row: the colour values `c0` at `il` and `c1` at `il + den` (§5 item 6).
type Line = (i64, i64);

/// The 8-bit sample of the compositor of a linear colour value: `eight` of c >> 15 clamped to 16
/// bits.
fn sample_eight(eight: fn(u16) -> u8, value: i64) -> u8 {
    eight((value >> 15).clamp(0, 65535) as u16)
}

/// The compositor's 8-bit linear row: `buf` holds `width` interleaved channels per pixel, its
/// first pixel at `off = x0 − il`, `ramp = (off, den)`; channel k is `sample_eight` of c0 + ⌊(x
/// − il)·(c1 − c0)/den⌋ of `lines[k]`. By runs ([`eight_runs`]) when [`runs_worth`] and
/// `thresholds` gives the thresholds of `eight`, pixel by pixel otherwise ([`eight_pixels`]):
/// the same bytes.
fn eight_row<'t>(
    buf: &mut [u8],
    width: usize,
    lines: &[Line],
    ramp: (i64, i64),
    eight: fn(u16) -> u8,
    thresholds: impl FnOnce() -> Option<&'t [u32; 257]>,
) {
    let pixels = buf.len().checked_div(width).unwrap_or(0);
    if runs_worth(pixels, ramp.1, lines)
        && let Some(th) = thresholds()
    {
        eight_runs(buf, width, lines, ramp, eight, th);
    } else {
        eight_pixels(buf, width, lines, ramp, eight);
    }
}

/// Runs are worth it: a span of at least 16 pixels; no `c0`, `c1` of magnitude 2⁶² or more
/// (checked first: below it no value of the span wraps, as [`Ramp`] may); every channel's 8-bit
/// sample changing at most once per 4 pixels on average, 4·|c1 − c0| ≤ den·2²³ (in `i128`: no
/// overflow for any `den`).
fn runs_worth(pixels: usize, den: i64, lines: &[Line]) -> bool {
    const WRAP: u64 = 1 << 62;
    pixels >= 16
        && lines
            .iter()
            .all(|&(c0, c1)| c0.unsigned_abs() < WRAP && c1.unsigned_abs() < WRAP)
        && lines.iter().all(|&(c0, c1)| {
            4 * (i128::from(c1) - i128::from(c0)).abs() <= i128::from(den) * (1 << 23)
        })
}

/// The 8-bit row pixel by pixel: a [`Ramp`] per channel, `eight` per sample.
fn eight_pixels(
    buf: &mut [u8],
    width: usize,
    lines: &[Line],
    (off, den): (i64, i64),
    eight: fn(u16) -> u8,
) {
    for (slot, &(ca, cb)) in lines.iter().enumerate() {
        let ramp = Ramp::new(ca, cb, off, den);
        for (px, value) in buf.chunks_exact_mut(width.max(1)).zip(ramp) {
            if let Some(sample) = px.get_mut(slot) {
                *sample = sample_eight(eight, value);
            }
        }
    }
}

/// The state of one channel of [`eight_runs`].
#[derive(Clone, Copy, Debug, Default)]
struct Run {
    c0: i128,
    /// c1 − c0.
    d: i128,
    /// The sample at the current pixel.
    sample: u8,
    /// The first `t = x − il` after the current pixel where the sample changes.
    end: i128,
}

impl Run {
    /// The sample at `t = x − il` and the first t after it where it changes. With `eight`
    /// non-decreasing, `eight(clamp(c >> 15)) ≥ v` iff c ≥ `th[v]`·2¹⁵ for `th[v]` in 1 to 65 535,
    /// always for 0 and never for 65 536. A rising ramp (c1 > c0) leaves the sample s at the first
    /// t with c(t) ≥ `th[s+1]`·2¹⁵: t ≥ ⌈(`th[s+1]`·2¹⁵ − c0)·den/(c1 − c0)⌉; a falling one at the
    /// first t with c(t) < `th[s]`·2¹⁵: t ≥ ⌊(c0 − `th[s]`·2¹⁵)·den/(c0 − c1)⌋ + 1.
    fn at(&mut self, t: i128, den: i128, eight: fn(u16) -> u8, th: &[u32; 257]) {
        const NEVER: i128 = i128::MAX;
        let c = self.c0 + (t * self.d).div_euclid(den);
        self.sample = sample_eight(eight, c as i64);
        let s = usize::from(self.sample);
        let end = if self.d > 0 {
            match th.get(s + 1) {
                Some(&k) if k < 65_536 => ceil_div(((i128::from(k) << 15) - self.c0) * den, self.d),
                _ => NEVER,
            }
        } else if self.d < 0 {
            match th.get(s) {
                Some(&k) if k > 0 => {
                    ((self.c0 - (i128::from(k) << 15)) * den).div_euclid(-self.d) + 1
                }
                _ => NEVER,
            }
        } else {
            NEVER
        };
        self.end = end.max(t + 1);
    }
}

/// The 8-bit row by runs of equal pixels: each channel's run end comes from one division
/// ([`Run::at`]); a run ends at the nearest channel's end, and its pixel (all channels) is written
/// over it. Equal to [`eight_pixels`] for the ramps [`runs_worth`] admits (T4).
fn eight_runs(
    buf: &mut [u8],
    width: usize,
    lines: &[Line],
    (off, den): (i64, i64),
    eight: fn(u16) -> u8,
    th: &[u32; 257],
) {
    if width == 0 || den <= 0 {
        return;
    }
    let den = i128::from(den);
    let start = i128::from(off);
    let stop = start + (buf.len() / width) as i128;
    let mut runs: Few<Run> = lines
        .iter()
        .map(|&(c0, c1)| {
            let mut run = Run {
                c0: i128::from(c0),
                d: i128::from(c1) - i128::from(c0),
                ..Run::default()
            };
            run.at(start, den, eight, th);
            run
        })
        .collect();
    let mut pixel: Few<u8> = runs.iter().map(|run| run.sample).collect();
    let mut chunks = buf.chunks_exact_mut(width);
    let mut t = start;
    while t < stop {
        let end = runs
            .iter()
            .map(|run| run.end)
            .min()
            .unwrap_or(stop)
            .min(stop);
        for px in chunks.by_ref().take((end - t) as usize) {
            for (sample, &value) in px.iter_mut().zip(pixel.iter()) {
                *sample = value;
            }
        }
        t = end;
        if t >= stop {
            break;
        }
        for (run, value) in runs.iter_mut().zip(pixel.iter_mut()) {
            if run.end == t {
                run.at(t, den, eight, th);
                *value = run.sample;
            }
        }
    }
}

/// A trapezoid edge: from (x0, y0) to (x1, y1), y0 < y1 (in its own axes).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Edge {
    pub(crate) a: P,
    pub(crate) b: P,
}

impl Edge {
    /// 'Almost vertical' (§4.2): the start and the end are in one interval of centres.
    fn vertical(&self) -> bool {
        (self.a.x + 127) & !255 == (self.b.x + 127) & !255
    }

    /// xl = ⌈X⌉ − 1 (§5 item 3): the largest integer strictly less than the intersection of the
    /// edge with the centre line `yc`; for an 'almost vertical' one X is the start of the edge.
    pub(crate) fn below(&self, yc: i64) -> i64 {
        if self.vertical() {
            return self.a.x - 1;
        }
        let (dy, t, run) = (self.b.y - self.a.y, yc - self.a.y, self.b.x - self.a.x);
        // In `i64` where every step fits, else in `i128`.
        line64(self.a.x, dy, t, run)
            .and_then(|n| ceil_div64(n, dy)?.checked_sub(1))
            .unwrap_or_else(|| {
                let dy = i128::from(dy);
                let n = i128::from(self.a.x) * dy + i128::from(t) * i128::from(run);
                (ceil_div(n, dy) - 1) as i64
            })
    }
}

/// The end of the pixels of a linear fill row (§5 item 6 [2026-11-29]): at `ir = il` the row is
/// empty, at `ir < il` (the edges crossed after rounding) — one pixel `il` (with the colour c0: for
/// it i − il = 0).
fn row_end(il: i64, ir: i64) -> Option<i64> {
    (ir != il).then_some(ir.max(il + 1))
}

/// The first pixel with the centre > xl: ⌊(xl − 128)/256⌋ + 1.
pub(crate) fn first_pixel(xl: i64) -> i64 {
    (xl - 128).div_euclid(256) + 1
}

/// The rows with y_from ≤ 256j + 128 < y_to.
fn rows(y_from: i64, y_to: i64) -> (i64, i64) {
    // In `i64` where every step fits, else in `i128`.
    let row = |y: i64| {
        ceil_div64(y - 128, 256).unwrap_or_else(|| ceil_div(i128::from(y - 128), 256) as i64)
    };
    (row(y_from), row(y_to))
}

/// The edge colour in a row: c_s + ⌊(c_e − c_s)·(yc − ys)/(ye − ys)⌋ (§5 item 1).
fn along(cs: i64, ce: i64, yc: i64, ys: i64, ye: i64) -> i64 {
    let (dc, t, h) = (ce - cs, yc - ys, ye - ys);
    // In `i64` where every step fits, else in `i128`.
    let q = dc
        .checked_mul(t)
        .and_then(|n| n.checked_div_euclid(h))
        .unwrap_or_else(|| (i128::from(dc) * i128::from(t)).div_euclid(i128::from(h)) as i64);
    cs + q
}

/// A linear trapezoid of §5: the left and right edges with the colours of the ends; the rows in
/// `[y_from, y_to)` and in `R`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn trapezoid(
    canvas: &mut Canvas<'_>,
    left: Edge,
    right: Edge,
    lc: (&[i64], &[i64]),
    rc: (&[i64], &[i64]),
    y_from: i64,
    y_to: i64,
) {
    let r = canvas.r;
    let y_from = y_from.max(i64::from(r.y0) * 256);
    let y_to = y_to.min(i64::from(r.y1) * 256);
    if y_to <= y_from {
        return;
    }
    let (j0, j1) = rows(y_from, y_to);
    let n = lc.0.len();
    let mut cl = vec![0i64; n];
    let mut cr = vec![0i64; n];
    let mut c0 = vec![0i64; n];
    let mut c1 = vec![0i64; n];
    // A recording canvas (the coverage or the probe) takes the rows' segments only and reads no
    // colour, so its rows skip the colours of the edges and the row.
    let recording = canvas.recording();
    for j in j0..j1 {
        if canvas.stopped() {
            return;
        }
        let yc = 256 * j + 128;
        let xl = left.below(yc);
        let xr = right.below(yc);
        let il = first_pixel(xl);
        let ir = first_pixel(xr);
        let Some(last) = row_end(il, ir) else {
            continue;
        };
        let den = (ir - il - 1).max(1);
        if !recording {
            for (((l, r), (&l0, &l1)), (&r0, &r1)) in cl
                .iter_mut()
                .zip(cr.iter_mut())
                .zip(lc.0.iter().zip(lc.1))
                .zip(rc.0.iter().zip(rc.1))
            {
                *l = along(l0, l1, yc, left.a.y, left.b.y);
                *r = along(r0, r1, yc, right.a.y, right.b.y);
            }
            let x0 = 256 * il + 128;
            let x1 = 256 * ir - 128;
            let w = xr - xl;
            for (((o0, o1), &l), &r) in c0.iter_mut().zip(c1.iter_mut()).zip(&cl).zip(&cr) {
                let d = r - l;
                if w == 0 {
                    *o0 = l;
                    *o1 = l;
                } else {
                    *o0 = l + mul_quot(d, x0 - xl, i128::from(w));
                    *o1 = l + mul_quot(d, x1 - xl, i128::from(w));
                }
            }
        }
        let a = il.max(i64::from(r.x0));
        let b = last.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        canvas.linear_row(j as i32, a as i32, b as i32, il as i32, den, &c0, &c1);
    }
}

/// A 'wedge mode' trapezoid (the edge band §4.2, the wedge §6.7): the colour by row — from `c0` at
/// `y_from` to `c1` at `y_to`, does not change along x. `swap` — the axes are swapped: a row of its
/// own axes is a device column.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wedge(
    canvas: &mut Canvas<'_>,
    swap: bool,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    span: (i64, i64),
    c0: &[i64],
    c1: &[i64],
) {
    let r = if swap {
        PixelRect {
            x0: canvas.r.y0,
            y0: canvas.r.x0,
            x1: canvas.r.y1,
            y1: canvas.r.x1,
        }
    } else {
        canvas.r
    };
    let yb = y_from.max(i64::from(r.y0) * 256);
    let yt = y_to.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let n = c0.len();
    let mut cv = vec![0u16; n];
    for j in j0..j1 {
        if canvas.stopped() {
            return;
        }
        let yc = 256 * j + 128;
        let il = first_pixel(left.below(yc));
        let ir = first_pixel(right.below(yc));
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        for ((slot, &a), &b) in cv.iter_mut().zip(c0).zip(c1) {
            let c = along(a, b, yc, span.0, span.1);
            *slot = (c >> 15).clamp(0, 65535) as u16;
        }
        if swap {
            canvas.solid_column(j as i32, a as i32, b as i32, &cv);
        } else {
            canvas.solid_row(j as i32, a as i32, b as i32, &cv);
        }
    }
}

/// A solid trapezoid (`swap` — in swapped axes): the rows `[y_from, y_to)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn solid_trapezoid(
    canvas: &mut Canvas<'_>,
    swap: bool,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    cv: &[u16],
) {
    let r = if swap {
        PixelRect {
            x0: canvas.r.y0,
            y0: canvas.r.x0,
            x1: canvas.r.y1,
            y1: canvas.r.x1,
        }
    } else {
        canvas.r
    };
    let yb = y_from.max(i64::from(r.y0) * 256);
    let yt = y_to.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    for j in j0..j1 {
        if canvas.stopped() {
            return;
        }
        let yc = 256 * j + 128;
        let il = first_pixel(left.below(yc));
        let ir = first_pixel(right.below(yc));
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a >= b {
            continue;
        }
        if swap {
            canvas.solid_column(j as i32, a as i32, b as i32, cv);
        } else {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// A solid convex polygon by the centre rule (§4.2): a row — between the extreme intersections of
/// the edges with the centre line.
pub(crate) fn solid_polygon(canvas: &mut Canvas<'_>, pts: &[P], cv: &[u16]) {
    let r = canvas.r;
    let (Some(ymin), Some(ymax)) = (pts.iter().map(|p| p.y).min(), pts.iter().map(|p| p.y).max())
    else {
        return;
    };
    let yb = ymin.max(i64::from(r.y0) * 256);
    let yt = ymax.min(i64::from(r.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let n = pts.len();
    for j in j0..j1 {
        if canvas.stopped() {
            return;
        }
        let yc = 256 * j + 128;
        let mut lo = i64::MAX;
        let mut hi = i64::MIN;
        for (k, &a) in pts.iter().enumerate() {
            let b = pts.get((k + 1) % n).copied().unwrap_or(a);
            if a.y == b.y {
                continue;
            }
            let edge = if a.y < b.y {
                Edge { a, b }
            } else {
                Edge { a: b, b: a }
            };
            if !(edge.a.y <= yc && yc < edge.b.y) {
                continue;
            }
            let x = edge.below(yc);
            lo = lo.min(x);
            hi = hi.max(x);
        }
        if lo > hi {
            continue;
        }
        let il = first_pixel(lo);
        let ir = first_pixel(hi);
        let a = il.max(i64::from(r.x0));
        let b = ir.min(i64::from(r.x1));
        if a < b {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// A solid gs quadrilateral (§19.9 item 1): the vertices `q` in circular order `Q00, Q01, Q11,
/// Q10`, the cycle — from the first vertex with the smallest y. The piece is cut by horizontals at
/// the y of the vertices into trapezoids; the edges — two chains from the bottom vertex to the top
/// one (through q1 and through q3), for a non-convex chain — the first edge from the bottom that
/// overlaps the band. The left and right edge — by one flag `orient` (the sign of the product at
/// the bottom vertex) for the whole piece: a row where the 'left' is to the right of the 'right' is
/// empty. Collinear sides at the bottom vertex (`orient = 0`) — special gs branches are not
/// described: by a polygon. `clip` — `R` in fixed, if the piece is not marked 'inside `R`': the
/// trapezoids are cut by §20.2.
pub(crate) fn solid_quadrangle(
    canvas: &mut Canvas<'_>,
    q: [P; 4],
    cv: &[u16],
    clip: Option<[i64; 4]>,
) {
    let [q0, q1, q2, q3] = q;
    // The first vertex in circular order with the smallest y and the cycle from it.
    let v = if q0.y <= q1.y && q0.y <= q2.y && q0.y <= q3.y {
        [q0, q1, q2, q3]
    } else if q1.y <= q2.y && q1.y <= q3.y {
        [q1, q2, q3, q0]
    } else if q2.y <= q3.y {
        [q2, q3, q0, q1]
    } else {
        [q3, q0, q1, q2]
    };
    let [v0, v1, v2, v3] = v;
    let turn = i128::from(v1.x - v0.x) * i128::from(v3.y - v0.y)
        - i128::from(v1.y - v0.y) * i128::from(v3.x - v0.x);
    if turn == 0 {
        // Collinearity (§19.9 item 1): both sides at the bottom vertex are degenerate — nothing;
        // otherwise the special gs branches for 2 trapezoids are not described — by a polygon.
        if v1 == v0 && v3 == v0 {
            return;
        }
        solid_polygon(canvas, &q, cv);
        return;
    }
    let e = |a: P, b: P| Edge { a, b };
    // The top vertex (the first in circular order on a tie) and the two chains to it: through q1
    // (forward in circular order) and through q3 (backward).
    let ahead = [e(v0, v1), e(v1, v2), e(v2, v3)];
    let behind = [e(v0, v3), e(v3, v2), e(v2, v1)];
    let (nf, nb) = if v1.y >= v2.y && v1.y >= v3.y {
        (1, 3)
    } else if v2.y >= v3.y {
        (2, 2)
    } else {
        (3, 1)
    };
    let forward = ahead.get(..nf).unwrap_or_default();
    let backward = behind.get(..nb).unwrap_or_default();
    // The chain edge on the band [ya, yb): the first from the bottom that goes up and overlaps it.
    let active = |chain: &[Edge], ya: i64, yb: i64| -> Option<Edge> {
        chain
            .iter()
            .find(|e| e.a.y < e.b.y && e.a.y <= ya && yb <= e.b.y)
            .copied()
    };
    let mut ys = [v0.y, v1.y, v2.y, v3.y];
    ys.sort_unstable();
    for w in ys.windows(2) {
        let [ya, yb] = [w.first().copied(), w.get(1).copied()].map(|y| y.unwrap_or(0));
        if ya >= yb {
            continue;
        }
        let (Some(f), Some(b)) = (active(forward, ya, yb), active(backward, ya, yb)) else {
            continue;
        };
        // turn > 0: the chain through q1 is on the right.
        let (left, right) = if turn > 0 { (b, f) } else { (f, b) };
        match clip {
            Some(frame) => framed_trapezoid(canvas, left, right, ya, yb, frame, cv),
            None => solid_trapezoid(canvas, false, left, right, ya, yb, cv),
        }
    }
}

/// The quotient with truncation toward zero.
fn quot(n: i128, d: i128) -> i64 {
    (n / d) as i64
}

/// [`quot`] of the product `a·b` by `d`: the product and the quotient in `i64` where every step
/// fits, else in `i128`; the same integers, so the same truncated quotient.
fn mul_quot(a: i64, b: i64, d: i128) -> i64 {
    i64::try_from(d)
        .ok()
        .and_then(|d| a.checked_mul(b)?.checked_div(d))
        .unwrap_or_else(|| quot(i128::from(a) * i128::from(b), d))
}

/// A vertical at `x` over `[lo, hi]`.
fn plumb(x: i64, lo: i64, hi: i64) -> Edge {
    Edge {
        a: P::new(x, lo),
        b: P::new(x, hi),
    }
}

/// A vertical edge: both ends at one x.
fn upright(e: &Edge) -> bool {
    e.a.x == e.b.x
}

/// The x of the exact line of the edge `e` at the height `y`, rounded outward: for the left edge —
/// down, for the right one — up.
fn x_at(e: &Edge, y: i64, outward_right: bool) -> i64 {
    let (dy, t, run) = (e.b.y - e.a.y, y - e.a.y, e.b.x - e.a.x);
    // In `i64` where every step fits, else in `i128`.
    line64(e.a.x, dy, t, run)
        .and_then(|n| match outward_right {
            true => ceil_div64(n, dy),
            false => n.checked_div_euclid(dy),
        })
        .unwrap_or_else(|| {
            let dy = i128::from(dy);
            let n = i128::from(e.a.x) * dy + i128::from(t) * i128::from(run);
            if outward_right {
                ceil_div(n, dy) as i64
            } else {
                n.div_euclid(dy) as i64
            }
        })
}

/// An edge snapped to the band `[lo, hi]` (§20.2 item 3): a start below `lo` — on the line of the
/// edge at `lo`, an end above `hi` — on the line through the new start and the former end at `hi`;
/// both rounded outward.
fn bind(e: Edge, lo: i64, hi: i64, outward_right: bool) -> Edge {
    let mut out = e;
    if e.a.y < lo {
        out.a = P::new(x_at(&e, lo, outward_right), lo);
    }
    if e.b.y > hi {
        out.b = P::new(x_at(&out, hi, outward_right), hi);
    }
    out
}

/// The zone where the row boundary is the frame vertical `wall`, not the edge `e` (§20.2 item 5):
/// the half-interval `[from, to)` in fixed. `left` — the edge is the left one.
fn wall_zone(e: &Edge, wall: i64, lo: i64, hi: i64, left: bool) -> (i64, i64) {
    if upright(e) {
        return (lo, hi);
    }
    let h = e.b.y - e.a.y;
    let run = e.b.x - e.a.x;
    // The edge goes outward (the left one — left, the right one — right): the vertical serves as
    // the boundary above the intersection, otherwise — below.
    let outward = if left { run < 0 } else { run > 0 };
    let gap = if left {
        if outward { e.a.x - wall } else { e.b.x - wall }
    } else if outward {
        wall - e.a.x
    } else {
        wall - e.b.x
    };
    let rise = mul_quot(gap, h, i128::from(run).abs());
    if outward {
        (hi.min(lo + rise), hi)
    } else {
        (lo, lo.max(hi - rise))
    }
}

/// If no edge crosses the frame verticals — an ordinary fill; otherwise the edges are snapped to
/// the band with an outward shift, the junction of the edges raises the band edge, and at the frame
/// verticals the row boundary is the vertical itself in its zone.
///
///
#[allow(clippy::too_many_arguments)]
fn framed_trapezoid(
    canvas: &mut Canvas<'_>,
    left: Edge,
    right: Edge,
    y_from: i64,
    y_to: i64,
    frame: [i64; 4],
    cv: &[u16],
) {
    let [fx0, fy0, fx1, fy1] = frame;
    // item 1: the band is in the frame; the edges are entirely beyond the frame.
    let mut lo = y_from.max(fy0);
    let mut hi = y_to.min(fy1);
    if lo >= hi || (left.a.x > fx1 && left.b.x > fx1) || (right.a.x < fx0 && right.b.x < fx0) {
        return;
    }
    let mut l = if left.a.x < fx0 && left.b.x < fx0 {
        plumb(fx0, lo, hi)
    } else {
        left
    };
    let mut r = if right.a.x > fx1 && right.b.x > fx1 {
        plumb(fx1, lo, hi)
    } else {
        right
    };
    // item 2: the ends of the whole edges decide.
    let crosses = |e: &Edge| (e.a.x < fx0) != (e.b.x < fx0) || (e.a.x > fx1) != (e.b.x > fx1);
    if !crosses(&l) && !crosses(&r) {
        solid_trapezoid(canvas, false, l, r, lo, hi, cv);
        return;
    }
    // item 5: the verticals — by the ends before snapping.
    let wl = fx0.max(l.a.x.min(l.b.x));
    let wr = fx1.min(r.a.x.max(r.b.x));
    // item 3: snapping to the band.
    l = bind(l, lo, hi, false);
    r = bind(r, lo, hi, true);
    if l.a.x < fx0 && l.b.x < fx0 {
        l = plumb(fx0, lo, hi);
    }
    if r.a.x > fx1 && r.b.x > fx1 {
        r = plumb(fx1, lo, hi);
    }
    // item 4: the junction at the bottom, then at the top (by the values after the bottom).
    if l.a.x > r.a.x {
        if upright(&l) && upright(&r) {
            return;
        }
        let gap = l.a.x - r.a.x;
        let at = if upright(&l) {
            lo += mul_quot(r.b.y - r.a.y, gap, i128::from(r.b.x - r.a.x));
            P::new(l.a.x, lo)
        } else {
            lo += mul_quot(l.b.y - l.a.y, gap, i128::from(l.a.x - l.b.x));
            P::new(r.a.x, lo)
        };
        l.a = at;
        r.a = at;
        if lo >= hi {
            return;
        }
    }
    if l.b.x > r.b.x {
        if upright(&l) && upright(&r) {
            return;
        }
        let gap = l.b.x - r.b.x;
        let at = if upright(&l) {
            hi -= mul_quot(r.b.y - r.a.y, gap, i128::from(r.a.x - r.b.x));
            P::new(l.b.x, hi)
        } else {
            hi -= mul_quot(l.b.y - l.a.y, gap, i128::from(l.b.x - l.a.x));
            P::new(r.b.x, hi)
        };
        l.b = at;
        r.b = at;
        if lo >= hi {
            return;
        }
    }
    // item 5: the vertical zones; for two edges going left there is no left zone if the right one
    // ends below its start.
    let mut zl = wall_zone(&l, wl, lo, hi, true);
    let zr = wall_zone(&r, wr, lo, hi, false);
    if l.b.x < l.a.x && r.b.x < r.a.x && zr.1 < zl.0 {
        zl = (hi, hi);
    }
    // item 6: the rows with the centre in the band and in `R`, the boundary — by the centre rule.
    let px = canvas.r;
    let yb = lo.max(i64::from(px.y0) * 256);
    let yt = hi.min(i64::from(px.y1) * 256);
    if yt <= yb {
        return;
    }
    let (j0, j1) = rows(yb, yt);
    let within = |z: (i64, i64), yc: i64| z.0 <= yc && yc < z.1;
    for j in j0..j1 {
        if canvas.stopped() {
            return;
        }
        let yc = 256 * j + 128;
        let xl = if within(zl, yc) { wl - 1 } else { l.below(yc) };
        let xr = if within(zr, yc) { wr - 1 } else { r.below(yc) };
        let a = first_pixel(xl).max(i64::from(px.x0));
        let b = first_pixel(xr).min(i64::from(px.x1));
        if a < b {
            canvas.solid_row(j as i32, a as i32, b as i32, cv);
        }
    }
}

/// A linear triangle of §5: orientation, the first — with the smallest y, the split into
/// trapezoids.
pub(crate) fn triangle(canvas: &mut Canvas<'_>, p: [P; 3], c: [&[i64]; 3]) {
    let (mut p0, mut p1, mut p2) = (p[0], p[1], p[2]);
    let (mut c0, mut c1, mut c2) = (c[0], c[1], c[2]);
    let (dx1, dy1) = (i128::from(p1.x - p0.x), i128::from(p1.y - p0.y));
    let (dx2, dy2) = (i128::from(p2.x - p0.x), i128::from(p2.y - p0.y));
    if dx1 * dy2 < dx2 * dy1 {
        std::mem::swap(&mut p1, &mut p2);
        std::mem::swap(&mut c1, &mut c2);
    }
    // The first — the vertex with the smallest y; the triple is rotated in circular order.
    if p0.y <= p1.y && p0.y <= p2.y {
    } else if p1.y <= p0.y && p1.y <= p2.y {
        (p0, p1, p2) = (p1, p2, p0);
        (c0, c1, c2) = (c1, c2, c0);
    } else {
        (p0, p1, p2) = (p2, p0, p1);
        (c0, c1, c2) = (c2, c0, c1);
    }
    let e = |a: P, b: P| Edge { a, b };
    if p0.y == p1.y {
        trapezoid(canvas, e(p0, p2), e(p1, p2), (c0, c2), (c1, c2), p0.y, p2.y);
    } else if p1.y == p2.y {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p1.y);
    } else if p1.y < p2.y {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p1.y);
        trapezoid(canvas, e(p0, p2), e(p1, p2), (c0, c2), (c1, c2), p1.y, p2.y);
    } else {
        trapezoid(canvas, e(p0, p2), e(p0, p1), (c0, c2), (c0, c1), p0.y, p2.y);
        trapezoid(canvas, e(p2, p1), e(p0, p1), (c2, c1), (c0, c1), p2.y, p1.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D2's steps against their `i128` forms (the code before D2). The operands cover the
    /// classes of each step: fits in `i64`; a product past `i64`; a sum past `i64` (an edge's
    /// line); negative numerators (floor against truncation); divisors ±1; `i64::MIN` by −1.
    /// Combinations where the `i128` form itself overflows, or an `i64` step outside D2 does (an
    /// edge's end, the centre interval of `vertical`), are left out.
    #[test]
    fn wide_steps_equal_i128() {
        let big = [
            i64::MAX,
            i64::MIN,
            i64::MAX - 1,
            i64::MIN + 1,
            3 << 60,
            -(3 << 60),
        ];
        let mid = [
            1 << 22,
            -(1 << 22),
            1 << 31,
            -(1 << 31),
            (1 << 32) + 3,
            1 << 40,
            -(1 << 40),
        ];
        let small = [0, 1, -1, 2, -2, -7, 127, 128, 255, 256, -256, 65_535];
        let all: Vec<i64> = small.iter().chain(&mid).chain(&big).copied().collect();
        let few: Vec<i64> = [
            0,
            1,
            -1,
            2,
            -7,
            255,
            256,
            -256,
            1 << 22,
            -(1 << 22),
            1 << 40,
        ]
        .iter()
        .chain(&[-(1 << 40), i64::MAX, i64::MIN])
        .copied()
        .collect();
        // `mul_quot` (the colour step of `trapezoid`, `wall_zone`, `framed_trapezoid`): `quot`
        // of the `i128` product; a divisor past `i64` too.
        let mut divisors: Vec<i128> = all.iter().map(|&d| i128::from(d)).collect();
        divisors.push(i128::from(i64::MIN).abs());
        for &a in &all {
            for &b in &all {
                for &d in divisors.iter().filter(|&&d| d != 0) {
                    let want = (i128::from(a) * i128::from(b) / d) as i64;
                    assert_eq!(mul_quot(a, b, d), want, "mul_quot({a}, {b}, {d})");
                }
            }
        }
        // `along`: cs + ⌊(ce − cs)·(yc − ys)/(ye − ys)⌋, here with cs = ys = 0.
        for &dc in &all {
            for &t in &all {
                for &h in all.iter().filter(|&&h| h != 0) {
                    let want = (i128::from(dc) * i128::from(t)).div_euclid(i128::from(h)) as i64;
                    assert_eq!(along(0, dc, t, 0, h), want, "along(0, {dc}, {t}, 0, {h})");
                }
            }
        }
        // `rows`: ⌈(y − 128)/256⌉ at both ends.
        for &y in all.iter().filter(|&&y| y >= i64::MIN + 128) {
            let want = ceil_div(i128::from(y - 128), 256) as i64;
            assert_eq!(rows(y, y), (want, want), "rows({y})");
        }
        // `Edge::below` and `x_at`: the line x·dy + t·run of an edge from (x, 0) to
        // (x + run, dy) at the height t, both rounding directions.
        let centre = |x: i64| x.checked_add(127).is_some();
        for &x in &few {
            for &run in &few {
                let Some(end) = x.checked_add(run).filter(|&end| centre(x) && centre(end)) else {
                    continue;
                };
                for &dy in few.iter().filter(|&&dy| dy != 0) {
                    let e = Edge {
                        a: P::new(x, 0),
                        b: P::new(end, dy),
                    };
                    for &t in &few {
                        let wide = i128::from(dy);
                        let Some(n) = i128::from(x)
                            .checked_mul(wide)
                            .zip(i128::from(t).checked_mul(i128::from(run)))
                            .and_then(|(p, q)| p.checked_add(q))
                        else {
                            continue;
                        };
                        // An almost vertical edge at `i64::MIN` leaves `i64` outside D2.
                        let below = match e.vertical() {
                            true => x.checked_sub(1),
                            false => Some((ceil_div(n, wide) - 1) as i64),
                        };
                        if let Some(below) = below {
                            assert_eq!(e.below(t), below, "below({x}, {run}, {dy}, {t})");
                        }
                        let (up, down) = (ceil_div(n, wide) as i64, n.div_euclid(wide) as i64);
                        assert_eq!(x_at(&e, t, true), up, "x_at({x}, {run}, {dy}, {t}) up");
                        assert_eq!(x_at(&e, t, false), down, "x_at({x}, {run}, {dy}, {t})");
                    }
                }
            }
        }
    }

    /// §4.2: the rows with the centre in [y_from, y_to); the columns with XL ≤ centre < XR.
    #[test]
    fn center_rule_rows_and_columns() {
        assert_eq!(rows(39 * 256 + 128, 160 * 256 + 128), (39, 160));
        assert_eq!(rows(40 * 256, 160 * 256), (40, 160));
        // The centre of row 40 (40·256 + 128) is below y_from = 40·256 + 129 — the row is not
        // included.
        assert_eq!(rows(40 * 256 + 129, 160 * 256 + 129), (41, 161));
        // The edge x = 50 pixels: the first centre > xl = 50·256 − 1 — pixel 50 (50.5).
        let edge = Edge {
            a: P::new(50 * 256, 0),
            b: P::new(50 * 256, 256 * 10),
        };
        assert_eq!(first_pixel(edge.below(128)), 50);
        // The edge 50.5: the centre 50.5 = XL — included (XL ≤ centre).
        assert_eq!(first_pixel(50 * 256 + 128 - 1), 50);
        assert_eq!(first_pixel(50 * 256 + 128), 51);
    }

    /// §5 item 6: crossed edges give one pixel `il`, coinciding ones — none.
    #[test]
    fn crossed_edges_paint_one_pixel() {
        // The left edge at 10 pixels, the right one at 9.5: il = 10, ir = 9.
        let left = Edge {
            a: P::new(10 * 256, 0),
            b: P::new(10 * 256, 2560),
        };
        let right = Edge {
            a: P::new(9 * 256 + 128, 0),
            b: P::new(9 * 256 + 128, 2560),
        };
        let il = first_pixel(left.below(128));
        let ir = first_pixel(right.below(128));
        assert!(ir < il);
        assert_eq!(row_end(il, ir), Some(il + 1));
        assert_eq!(row_end(il, il), None);
        assert_eq!(row_end(il, il + 3), Some(il + 3));
    }

    /// `draw` on a 20 × 30 canvas (one plane), and the plane.
    fn on_canvas(draw: impl FnOnce(&mut Canvas<'_>)) -> Target {
        on_region(
            &Area::Rect(PixelRect {
                x0: 0,
                y0: 0,
                x1: 20,
                y1: 30,
            }),
            draw,
        )
    }

    /// A row and a column find their segment of the region by a search, and where there is none a row
    /// and each pixel of a column count what a segment does.
    #[test]
    fn a_segment_of_a_region_is_searched() {
        let bars: Vec<[i32; 2]> = (0..300).map(|k| [4 * k - 1186, 4 * k - 1184]).collect();
        let region = Area::Runs(ifpdf_raster::Runs::from_bands(&mut [((0, 30), &bars)]));
        on_region(&region, |canvas| {
            crate::limits::LOOKED.set(0);
            for y in 0..30 {
                canvas.solid_row(y, 9, 13, &[500]);
            }
            let rows = crate::limits::LOOKED.replace(0);
            canvas.solid_column(10, 0, 30, &[500]);
            let column = crate::limits::LOOKED.get();
            assert_eq!(canvas.pixels, 30 * (2 + SEGMENT) + 30 * (1 + SEGMENT));
            assert!(rows < 30 * 32 && column < 30 * 32, "{rows}, {column}");
            let pixels = canvas.pixels;
            (0..30).for_each(|y| canvas.solid_row(y, 12, 20, &[500]));
            assert_eq!(canvas.missed, 30 * SEGMENT);
            canvas.solid_column(15, 0, 30, &[500]);
            assert_eq!((canvas.missed, canvas.pixels), (60 * SEGMENT, pixels));
        });
    }

    /// [`on_canvas`] in the region `region`.
    fn on_region(region: &Area, draw: impl FnOnce(&mut Canvas<'_>)) -> Target {
        let mut planes = Target::Band(crate::band::Band::new(
            20,
            30,
            0..30,
            crate::Bits::Eight,
            u64::MAX,
            [ifpdf_model::Name::new(b"Cyan")],
            false,
            ifpdf_color::quant::eight,
        ));
        let r = PixelRect {
            x0: 0,
            y0: 0,
            x1: 20,
            y1: 30,
        };
        let cancel = ifpdf_host::Cancel::new();
        let mut canvas = Canvas {
            target: &mut planes,
            region,
            r,
            uncut: r,
            whole: 0,
            uncut_drew: false,
            drawn: vec![true],
            pixels: 0,
            missed: 0,
            left: u64::MAX,
            smooth: false,
            source: None,
            error: None,
            limit: u64::MAX,
            before: 0,
            compose: None,
            row: Vec::new(),
            spans: Vec::new(),
            frame: None,
            outside: false,
            shift: (0, 0),
            cancel: &cancel,
            coverage: None,
            flat: None,
            probe: false,
        };
        draw(&mut canvas);
        planes
    }

    /// A segment of n pixels costs n + 64, one of computed pixels 65 n + 64.
    #[test]
    fn a_segment_and_a_computed_pixel_have_a_price() {
        for n in [1, 7, 1200] {
            for (computed, price) in [(false, n + 64), (true, 65 * n + 64)] {
                on_canvas(|canvas| {
                    let go = match computed {
                        true => canvas.count_computed(n),
                        false => canvas.count(n),
                    };
                    assert!(go);
                    assert_eq!(canvas.pixels, price, "{n}, computed {computed}");
                });
            }
        }
    }

    /// The painted rows of a solid piece on a 20 × 30 canvas (one plane).
    fn painted(quad: bool, q: [P; 4]) -> Vec<(usize, usize)> {
        let planes = on_canvas(|canvas| {
            if quad {
                solid_quadrangle(canvas, q, &[65535], None);
            } else {
                solid_polygon(canvas, &q, &[65535]);
            }
        });
        let Target::Band(planes) = planes else {
            return Vec::new();
        };
        let Ok((list, _)) = planes.finish(false, &[]) else {
            return Vec::new();
        };
        let Some(crate::Samples::U8(ink)) = list.into_iter().next().map(|p| p.samples) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for y in 0..30 {
            let row = &ink[y * 20..y * 20 + 20];
            let n = row.iter().filter(|&&v| v != 0).count();
            if n > 0 {
                out.push((y, n));
            }
        }
        out
    }

    /// §19.9 item 1: a solid gs piece — trapezoids between the chains from the bottom vertex, the
    /// left and right by one sign at the bottom vertex. For a twisted piece (edges 0–1 and 3–2
    /// cross) the rows where the 'left' chain is to the right of the 'right' one are empty; the
    /// 'min/max of intersections' polygon paints them. For a convex piece both paths are equal.
    #[test]
    fn solid_quadrangle_by_chains() {
        let twisted = [
            P::new(0, 0),
            P::new(2560, 3840),
            P::new(1280, 5120),
            P::new(2560, 1280),
        ];
        let ours = painted(true, twisted);
        let polygon = painted(false, twisted);
        // The edges cross at y ≈ 2 987 (row 11.7); the rows 12…18 above — only for the polygon.
        for y in 12..19 {
            assert!(ours.iter().all(|&(row, _)| row != y), "{ours:?}");
            assert!(polygon.iter().any(|&(row, _)| row == y), "{polygon:?}");
        }
        let convex = [
            P::new(512, 0),
            P::new(4096, 2560),
            P::new(2048, 6400),
            P::new(0, 3000),
        ];
        assert_eq!(painted(true, convex), painted(false, convex));
    }

    /// §19.9 item 1: for a solid quadrilateral whose both sides at the bottom vertex degenerate
    /// into a point nothing is painted (the polygon by pixel centres for such a segment is empty
    /// too — a rule without a trace on the pixels).
    #[test]
    fn solid_quadrangle_degenerate_sides() {
        let q = [
            P::new(1280, 1280),
            P::new(1280, 1280),
            P::new(3840, 5120),
            P::new(1280, 1280),
        ];
        assert!(painted(true, q).is_empty());
        assert_eq!(painted(true, q), painted(false, q));
    }

    /// §5 item 1: the edge colour — division rounding down.
    #[test]
    fn edge_color_floors() {
        assert_eq!(along(0, 10, 1, 0, 3), 3);
        assert_eq!(along(10, 0, 1, 0, 3), 6);
        assert_eq!(along(0, -10, 1, 0, 3), -4);
    }

    /// A named `eight` function.
    type Eight = (&'static str, fn(u16) -> u8);

    /// The compositor's `eight` functions.
    const EIGHTS: [Eight; 2] = [
        ("eight", ifpdf_color::quant::eight),
        ("device_eight", ifpdf_color::quant::device_eight),
    ];

    /// The colour value of the 16-bit level 65 535.
    const FULL: i64 = 65_535 << 15;

    /// Both `eight` functions are non-decreasing over all 65 536 inputs, as the binary
    /// search of the thresholds needs.
    #[test]
    fn eight_non_decreasing() {
        for (name, eight) in EIGHTS {
            for c in 1..=u16::MAX {
                assert!(eight(c - 1) <= eight(c), "{name} at {c}");
            }
        }
    }

    /// The row of `pixels` pixels from `off` by the per-pixel reference and by `build`.
    fn against_pixels(
        (name, eight): Eight,
        lines: &[Line],
        (off, den): (i64, i64),
        pixels: usize,
        build: impl Fn(&mut [u8]),
    ) {
        let width = lines.len();
        let mut want = vec![0u8; pixels * width];
        eight_pixels(&mut want, width, lines, (off, den), eight);
        let mut got = vec![0u8; pixels * width];
        build(&mut got);
        assert_eq!(
            got, want,
            "{name}: {lines:?}, off {off}, den {den}, {pixels} pixels"
        );
    }

    /// The run builder called directly (past the 16-pixel and slope guards) equals the
    /// per-pixel reference.
    #[test]
    fn eight_runs_equal_pixels() {
        for named in EIGHTS {
            let (_, eight) = named;
            let th = crate::device::compose::eight_thresholds(eight);
            let check = |lines: &[Line], off: i64, den: i64, pixels: usize| {
                against_pixels(named, lines, (off, den), pixels, |buf| {
                    eight_runs(buf, lines.len(), lines, (off, den), eight, &th);
                });
            };
            // Increasing, decreasing and flat; spans of 4 096 and 16 pixels.
            check(&[(0, FULL)], 0, 4095, 4096);
            check(&[(FULL, 0)], 0, 4095, 4096);
            check(&[(FULL / 3, FULL / 3)], 0, 4095, 4096);
            check(&[(FULL / 5, FULL)], 0, 15, 16);
            check(&[(FULL, FULL / 5)], 0, 15, 16);
            // Clamped below 0 and above 65 535 at either end.
            check(&[(-FULL, 2 * FULL)], 0, 255, 256);
            check(&[(2 * FULL, -FULL)], 0, 255, 256);
            check(&[(-FULL / 2, FULL / 2)], 0, 255, 256);
            check(&[(FULL / 2, 3 * FULL / 2)], 0, 255, 256);
            // `den` 1.
            check(&[(0, 1 << 20)], 0, 1, 16);
            check(&[(FULL, FULL - (1 << 21))], 0, 1, 16);
            // An offset x0 > il.
            check(&[(0, FULL)], 1000, 4095, 2000);
            check(&[(FULL, 0)], 333, 999, 600);
            // 1, 4 and 5 channels: a run ends at the nearest channel's end.
            let four = [
                (0, FULL),
                (FULL, 0),
                (FULL / 2, FULL / 2 + (7 << 15)),
                (-FULL, 2 * FULL),
            ];
            check(&four, 37, 999, 600);
            let mut five = four.to_vec();
            five.push((FULL / 3, FULL / 4));
            check(&five, 5, 1499, 1400);
            // 2 000 fixed-seed ramps; half of them with `c0`, `c1` on exact thresholds.
            let mut seed = 0x9E37_79B9_7F4A_7C15u64;
            let mut next = move |n: u64| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % n) as i64
            };
            for k in 0..2000 {
                let channels = 1 + next(5) as usize;
                let pixels = 1 + next(256) as usize;
                let off = next(128);
                let exact = k % 2 == 0;
                let den = if exact { 1 + next(64) } else { 1 + next(4096) };
                let mut value = || {
                    if exact {
                        let v = next(257) as usize;
                        i64::from(th[v]) << 15
                    } else {
                        next(3 * FULL as u64) - FULL
                    }
                };
                let lines: Vec<Line> = (0..channels).map(|_| (value(), value())).collect();
                check(&lines, off, den, pixels);
            }
        }
    }

    /// Through the run decision, each case equals the per-pixel reference without a panic. A
    /// 15-pixel span and a steep ramp take the reference itself, so they check only that fallback
    /// and the absence of a panic (runs are exact at any slope). A ramp that wraps in [`Ramp`] (`c0` =
    /// `i64::MAX` − 2²⁰, `den` 1: samples 255, 255, then 0 after the wrap; runs would give 255
    /// throughout) checks the wrap guard. The widest ramp the guard admits, with `den` 1 and `den`
    /// at its type's maximum, checks the slope test's range.
    #[test]
    fn eight_row_decides() {
        for named in EIGHTS {
            let (_, eight) = named;
            let th = crate::device::compose::eight_thresholds(eight);
            let check = |lines: &[Line], den: i64, pixels: usize| {
                against_pixels(named, lines, (0, den), pixels, |buf| {
                    eight_row(buf, lines.len(), lines, (0, den), eight, || Some(&*th));
                });
            };
            check(&[(0, FULL)], 14, 15);
            check(&[(0, FULL)], 1, 64);
            check(&[(i64::MAX - (1 << 20), i64::MAX)], 1, 16);
            let wide = [(-((1 << 62) - 1), (1 << 62) - 1)];
            check(&wide, 1, 16);
            check(&wide, i64::MAX, 16);
        }
    }
}
