//! Averaging of the k × ppi raster of an RGB or grey device: in the device space, by the grid and
//! shift of the preview ([`crate::shift`]: output row i takes raster rows k·i + d … k·i + d + k −
//! 1, d = H_k − k·H; there is no shift horizontally, the excess columns on the right are dropped).
//! With `render.resolution` the raster is k times that resolution on each axis.
//!
//!
//! - A subpixel outside the raster is white (255) with alpha 0: the space is additive, paper is not
//!   0, as with plates.
//! - Without alpha — per channel: v = ⌊(Σ + k²/2) / k²⌋.
//! - With alpha: A = ⌊(ΣA + k²/2) / k²⌋; the colour C = ⌊(Σ(c·a) + ΣA/2) / ΣA⌋ at ΣA > 0, otherwise
//!   255: the colour is not premultiplied, an empty pixel is (255, 255, 255, 0).
//!
//! Raster rows arrive by render passes in order ([`Averager::feed`]): in memory — the sums of one
//! output row and that row; each finished row goes to an [`ImageRows`] consumer.
//!

use ifpdf_render::{Error, Plates, Samples as Plane};

use crate::ImageRows;
use crate::composite::shift;
use crate::image::Samples;

/// Averaging of the k × ppi raster rows into an image `w × h`.
pub(crate) struct Averager {
    k: usize,
    d: i64,
    h: usize,
    /// Colour channels: 3 or 1 (without alpha).
    colors: usize,
    alpha: bool,
    /// Sums of an output row: per pixel the colour channels (with alpha — Σ(c·a)), then ΣA.
    sums: Vec<u32>,
    /// Raster rows in the sums.
    rows_in: usize,
    /// The width of the k × ppi raster (from the first rows).
    raster_w: usize,
    /// The output row being accumulated.
    next: usize,
    /// The output row, handed out when it closes.
    data: Vec<u8>,
}

impl Averager {
    /// `kh` — the height of the k × ppi raster of the whole page, `w × h` — the output, `samples` —
    /// its samples.
    pub(crate) fn new(k: u8, kh: u32, w: u32, h: u32, samples: Samples) -> Averager {
        let k8 = k.max(1);
        let alpha = samples == Samples::Rgba;
        let colors = samples.channels() - usize::from(alpha);
        let (w, h) = (w as usize, h as usize);
        Averager {
            k: usize::from(k8),
            d: shift(kh, k8, h as u32),
            h,
            colors,
            alpha,
            sums: vec![0; w * (colors + usize::from(alpha))],
            rows_in: 0,
            raster_w: 0,
            next: 0,
            data: Vec::with_capacity(w * samples.channels()),
        }
    }

    /// Raster rows from `y0`; the planes are the device channels in order (`Red`, `Green`, `Blue`
    /// or `Gray`), with alpha — then `Alpha`.
    pub(crate) fn feed(
        &mut self,
        y0: u32,
        rows: &Plates,
        out: &mut dyn ImageRows,
    ) -> Result<(), Error> {
        let need = self.colors + usize::from(self.alpha);
        let Some(planes) = rows.planes.get(..need) else {
            return Err(Error::Options(format!(
                "device page: {} planes, need {need}",
                rows.planes.len()
            )));
        };
        self.raster_w = rows.width as usize;
        let width = self.raster_w;
        // The average of one sample is the sample.
        let plain = self.k == 1 && !self.alpha;
        let mut line = vec![0u8; width * need];
        for j in 0..rows.height as usize {
            let r = i64::from(y0) + j as i64 - self.d;
            if r < 0 {
                continue;
            }
            let i = usize::try_from(r).unwrap_or(usize::MAX) / self.k;
            if i >= self.h {
                break;
            }
            while self.next < i {
                self.close(out)?;
            }
            if plain {
                self.plain(planes, j);
                self.next += 1;
                out.row(&self.data)?;
                continue;
            }
            for (p, plane) in planes.iter().enumerate() {
                let dst = line.get_mut(p * width..(p + 1) * width).unwrap_or_default();
                match &plane.samples {
                    Plane::U8(v) => {
                        let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                        dst.fill(0);
                        dst.get_mut(..src.len())
                            .unwrap_or_default()
                            .copy_from_slice(src);
                    }
                    Plane::U16(v) => {
                        let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                        dst.fill(0);
                        for (d, &s) in dst.iter_mut().zip(src) {
                            *d = (s >> 8) as u8;
                        }
                    }
                }
            }
            self.add(&line);
        }
        Ok(())
    }

    /// Row `j` of `planes` as the output row at k = 1 without alpha: its samples side by side, the
    /// high byte of 16 bits. The raster has the width of the output there.
    fn plain(&mut self, planes: &[ifpdf_render::Plane], j: usize) {
        let (width, colors) = (self.raster_w, self.colors);
        self.data.clear();
        self.data.resize(self.sums.len(), 0);
        for (p, plane) in planes.iter().enumerate() {
            let pixels = self.data.chunks_exact_mut(colors);
            let to = pixels.filter_map(|pixel| pixel.get_mut(p));
            let row = j * width..(j + 1) * width;
            match &plane.samples {
                Plane::U8(v) => {
                    let from = v.get(row).unwrap_or_default();
                    to.zip(from).for_each(|(d, &s)| *d = s);
                }
                Plane::U16(v) => {
                    let from = v.get(row).unwrap_or_default();
                    to.zip(from).for_each(|(d, &s)| *d = (s >> 8) as u8);
                }
            }
        }
    }

    /// A raster row (planes in a row by `raster_w`) — into the sums of the output row.
    fn add(&mut self, line: &[u8]) {
        let (k, width, colors) = (self.k, self.raster_w, self.colors);
        let slots = colors + usize::from(self.alpha);
        for (x, sum) in self.sums.chunks_exact_mut(slots).enumerate() {
            for c in 0..k {
                let col = k * x + c;
                if col >= width {
                    break;
                }
                let at = |p: usize| u32::from(line.get(p * width + col).copied().unwrap_or(0));
                if self.alpha {
                    let a = at(colors);
                    for (p, s) in sum.iter_mut().take(colors).enumerate() {
                        *s += at(p) * a;
                    }
                    if let Some(s) = sum.get_mut(colors) {
                        *s += a;
                    }
                } else {
                    for (p, s) in sum.iter_mut().enumerate() {
                        *s += at(p);
                    }
                }
            }
        }
        self.rows_in += 1;
    }

    /// The output row `next` from the sums; subpixels outside the raster are white with alpha 0.
    fn close(&mut self, out: &mut dyn ImageRows) -> Result<(), Error> {
        self.data.clear();
        let (k, width, colors) = (self.k, self.raster_w, self.colors);
        let slots = colors + usize::from(self.alpha);
        let area = (k * k) as u32;
        for (x, sum) in self.sums.chunks_exact_mut(slots).enumerate() {
            let cols = width.saturating_sub(k * x).min(k);
            let outside = area.saturating_sub((self.rows_in * cols) as u32);
            if self.alpha {
                let total = sum.get(colors).copied().unwrap_or(0);
                for &s in sum.iter().take(colors) {
                    // ΣA = 0 — an empty pixel: white.
                    let c = (s + total / 2)
                        .checked_div(total)
                        .map_or(255, |c| c.min(255));
                    self.data.push(c as u8);
                }
                self.data.push(((total + area / 2) / area).min(255) as u8);
            } else {
                for &s in sum.iter() {
                    self.data
                        .push(((s + 255 * outside + area / 2) / area).min(255) as u8);
                }
            }
            sum.fill(0);
        }
        self.rows_in = 0;
        self.next += 1;
        out.row(&self.data)
    }

    /// The rows to which no raster rows arrived, outside the raster: the image is complete.
    pub(crate) fn finish(mut self, out: &mut dyn ImageRows) -> Result<(), Error> {
        while self.next < self.h {
            self.close(out)?;
        }
        Ok(())
    }
}
