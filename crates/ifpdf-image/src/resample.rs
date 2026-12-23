//! Image downsampling like gs `pdfwrite`.
//!
//!
//! [`plan`] decides whether to downsample the image and with which filter, [`Resampler`] computes
//! the samples row by row: the input is the rows of [`crate::Opened::rows`] (samples before
//! `/Decode`, packed by bits), the output is the result rows in the same packing. The memory is the
//! window of filter rows, not the image.
//!
//! The filter sees samples of 1, 2, 4 bits stretched to a byte (v·255/(2ᵇ − 1)), 8 bits as they
//! are; the result is reduced to the output bit depth D by dropping the low bits (v >> (8 − D)), as
//! in gs (§10.8). 16 bits are filtered in 16 bits (T6: 16 are not reduced to 8; gs always reduces
//! them: a difference 'by principle'), the output with D < 16 takes the high bits.

use std::collections::VecDeque;

use ifpdf_raster::image::{Axis, FilterRules, Taps};

use crate::{Error, Limits, limit, not_ready};

/// The downsampling type (`*DownsampleType`) or the gs rule for 1 bit and `Indexed`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Kind {
    /// `/Subsample`: with an integer factor, the middle sample of the block (§10.5); with a
    /// non-integer one, the 'old bicubic' (§10.6), as gs does.
    Subsample,
    /// `/Average`: with an integer factor, the block average (§10.5); with a non-integer one, the
    /// 'old bicubic' (§10.6), as gs does.
    Average,
    /// `/Bicubic`: the gs `/Interpolate` filter (§4.4) with the `pdfwrite` factors (§10.7).
    Bicubic,
    /// The choice of a block sample for any fractional part of the factor: gs downsamples 1-bit and
    /// `Indexed` images so (§10.4); we also do it for the colour key (T4). There are no new sample
    /// values.
    Pick,
}

/// The downsampling filter after the factor rounding (§10.4, item 4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    /// The middle sample of a k×k block (§10.5).
    Subsample(u32),
    /// ⌊block sum / k²⌋ (§10.5).
    Average(u32),
    /// A sample of a k×k block with no stretch to a byte: `Indexed`, 1 bit, the colour key.
    Pick(u32),
    /// The 'old bicubic': Catmull–Rom at the points f32(i·F) (§10.6).
    Cubic(f32),
    /// The §4.4 filter by the axes n → m (§10.7).
    Bicubic,
    /// The 'old bicubic' did not start (W or H < 4): the size and the samples are as before, gs
    /// writes such an image without a compression filter (§10.4, item 6).
    Aborted,
}

/// The result of [`plan`]: the output size and the filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub method: Method,
    /// The factor after rounding (F, §10.4).
    pub factor: f32,
}

/// The drawing resolution as gs computes it (§10.3): the drawing matrix `[a b c d e f]` (pt per
/// unit square of the image) becomes the device matrix of 720 pixels per inch with the elements
/// f32(10·a), f32(10·b), f32(10·c), f32(10·d) (gs matrices are float32); the sample step along the
/// row is (xx/W, xy/W), along the column (yx/H, yy/H); the ppi of an axis is 1 / hypot(step/720) in
/// double; the ppi is the smaller of the two axes. A zero axis does not give ∞: an image with no
/// area gives 0.
pub fn ppi(matrix: [f64; 6], width: u32, height: u32) -> f64 {
    let device = |v: f64| f64::from(10.0f32 * (v as f32));
    let [a, b, c, d, _, _] = matrix;
    let (w, h) = (f64::from(width), f64::from(height));
    let axis = |p: f64, q: f64, n: f64| {
        let length = ((p / n) / 720.0).hypot((q / n) / 720.0);
        if length > 0.0 { 1.0 / length } else { 0.0 }
    };
    let x = axis(device(a), device(b), w);
    let y = axis(device(c), device(d), h);
    x.min(y)
}

/// Whether to downsample an image `width × height` with the drawing resolution `ppi` to the target
/// `target` at the threshold `threshold` by the type `kind` (§10.4):
///
///
/// - f = ppi / target (double); downsample if f ≥ f32(threshold) (non-strict), and f ≤ W, f ≤ H,
///   and f ≥ 1 (no upsampling);
/// - F = f32(f); `Pick`: F := ⌊F + ½⌋; `Subsample`, `Average`: k = ⌊F + ½⌋, if |k − F| < 0.1 F := k
///   and the block filter, otherwise the 'old bicubic'; `Bicubic`: F as is;
/// - the size is trunc(f32(f32(W) / F)), trunc(f32(f32(H) / F)), not less than 1;
/// - k = 1 is also a downsampling (the same size), as in gs (§10.4).
///
/// The gs defaults (the target, the replacement of a threshold outside [1, 10]) are not part of
/// this: the CLI key layer sets them.
pub fn plan(
    width: u32,
    height: u32,
    ppi: f64,
    target: f64,
    threshold: f64,
    kind: Kind,
) -> Option<Size> {
    if width == 0 || height == 0 || !(ppi.is_finite() && target > 0.0 && threshold.is_finite()) {
        return None;
    }
    let f = ppi / target;
    let t = f64::from(threshold as f32);
    if !(f >= t && f >= 1.0 && f <= f64::from(width) && f <= f64::from(height)) {
        return None;
    }
    let mut factor = f as f32;
    let k = (factor + 0.5).floor();
    let method = match kind {
        Kind::Pick => {
            factor = k;
            Method::Pick(k as u32)
        }
        Kind::Subsample | Kind::Average if (k - factor).abs() < 0.1 => {
            factor = k;
            if kind == Kind::Subsample {
                Method::Subsample(k as u32)
            } else {
                Method::Average(k as u32)
            }
        }
        Kind::Subsample | Kind::Average if width < 4 || height < 4 => {
            return Some(Size {
                width,
                height,
                method: Method::Aborted,
                factor,
            });
        }
        Kind::Subsample | Kind::Average => Method::Cubic(factor),
        Kind::Bicubic => Method::Bicubic,
    };
    if factor.is_nan() || factor < 1.0 {
        return None;
    }
    let side = |n: u32| (((n as f32) / factor) as u32).max(1);
    Some(Size {
        width: side(width),
        height: side(height),
        method,
        factor,
    })
}

/// Row-by-row downsampling: the input rows in order ([`Resampler::push`]), the output rows go to
/// the callback by ascending number.
pub struct Resampler {
    width: u32,
    height: u32,
    components: usize,
    bits: u8,
    out_width: u32,
    out_height: u32,
    out_bits: u8,
    /// The largest sample value of the filter: 255 (1–8 bits) or 65 535 (16 bits).
    max: u32,
    engine: Engine,
    /// Input rows supplied.
    rows_in: u32,
    /// Output rows delivered.
    rows_out: u32,
    /// An output row, packed.
    packed: Vec<u8>,
    /// The memory of the row window with the queue slots (or the `Average` sums), checked against
    /// the limit at creation, in bytes.
    budget: u64,
}

enum Engine {
    /// The middle sample of a block (`Subsample`, `Pick`): row k·j + ⌊k/2⌋.
    Sample { k: u32, raw: bool },
    /// Block sums by output columns.
    Average { k: u32, sums: Vec<u64> },
    /// 'Old bicubic': rows after the x convolution (in double), with the row number.
    Cubic {
        factor: f32,
        rows: VecDeque<(u32, Vec<f64>)>,
    },
    /// The §4.4 filter: rows after the x pass, with the row number.
    Bicubic {
        x: Taps,
        y: Taps,
        rows: VecDeque<(u32, Vec<u32>)>,
    },
    /// Unchanged.
    Copy,
}

/// A row's samples (n · W numbers) from `bits`-bit packing: the samples themselves (`raw`) or
/// stretched to a byte for 1–8 bits.
fn unpack(row: &[u8], bits: u8, count: usize, raw: bool, out: &mut Vec<u32>) {
    out.clear();
    match bits {
        8 => out.extend(row.iter().take(count).map(|&b| u32::from(b))),
        16 => out.extend(
            row.as_chunks::<2>()
                .0
                .iter()
                .take(count)
                .map(|&p| u32::from(u16::from_be_bytes(p))),
        ),
        _ => {
            let mask = (1u32 << bits) - 1;
            let stretch = if raw { 1 } else { 255 / mask };
            let per_byte = 8 / usize::from(bits);
            for i in 0..count {
                let byte = row.get(i / per_byte).copied().unwrap_or(0);
                let shift = 8 - usize::from(bits) * (i % per_byte + 1);
                out.push((u32::from(byte) >> shift & mask) * stretch);
            }
        }
    }
    out.resize(count, 0);
}

/// Packing `count` samples `values` (already in `bits` bits) into a row; the buffer is exactly one
/// row.
fn pack(values: impl Iterator<Item = u32>, count: usize, bits: u8, out: &mut Vec<u8>) {
    out.clear();
    out.reserve_exact((count * usize::from(bits)).div_ceil(8));
    match bits {
        8 => out.extend(values.map(|v| v as u8)),
        16 => {
            for v in values {
                out.extend_from_slice(&(v as u16).to_be_bytes());
            }
        }
        _ => {
            let per_byte = 8 / usize::from(bits);
            let mut byte = 0u8;
            let mut filled = 0;
            for v in values {
                filled += 1;
                byte |= (v as u8) << (8 - usize::from(bits) * filled);
                if filled == per_byte {
                    out.push(byte);
                    byte = 0;
                    filled = 0;
                }
            }
            if filled > 0 {
                out.push(byte);
            }
        }
    }
}

/// The Catmull–Rom convolution (Keys, a = −½) at the point d ∈ [0, 1) between p₁ and p₂, by Horner
/// in gs's order (§10.6).
fn catmull_rom(p0: f64, p1: f64, p2: f64, p3: f64, d: f64) -> f64 {
    p1 + 0.5
        * d
        * (p2 - p0 + d * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + d * (3.0 * (p1 - p2) + p3 - p0)))
}

impl Resampler {
    /// Downsamples an image `width × height`, `components` components of `bits` bits (1, 2, 4, 8,
    /// 16) to `size` ([`plan`]); `depth` is the output bit depth (1, 2, 4, 8; `None` is the input
    /// bit depth; for `Pick` and `Aborted` only `None`).
    ///
    /// The memory is checked against the `limits.codec_memory` limit before allocation: the row
    /// window with the queue slots ([`Resampler::budget`]), the Bicubic weights (the y weights go
    /// into the remainder after the x weights) and the working rows of one [`Resampler::push`]: an
    /// input row u32, an output row u32, a Bicubic sum i64 with a u32 result, and the packing. The
    /// whole heap of a run (creation, all rows, the end) is not more than the checked amount; when
    /// the limit refuses, the heap before the refusal is not more than the limit. The input and
    /// output images as wholes are not more than `limits.image_bytes`.
    pub fn new(
        width: u32,
        height: u32,
        components: u8,
        bits: u8,
        size: &Size,
        depth: Option<u8>,
        limits: &Limits,
    ) -> Result<Resampler, Error> {
        if width == 0 || height == 0 || components == 0 || ![1, 2, 4, 8, 16].contains(&bits) {
            return Err(not_ready(format!(
                "downsampling: image {width}×{height}, {components} components of {bits} bits"
            )));
        }
        if depth.is_some_and(|d| ![1, 2, 4, 8].contains(&d)) {
            return Err(not_ready(format!(
                "downsampling: output bit depth {depth:?}"
            )));
        }
        // `Size` is also built by the caller: a block k ≥ 1, the 'old bicubic' multiplier is finite
        // and at least 1 (otherwise division by zero in `push` or a meaningless output).
        match size.method {
            Method::Subsample(0) | Method::Average(0) | Method::Pick(0) => {
                return Err(not_ready(format!(
                    "downsampling: block 0 ({:?})",
                    size.method
                )));
            }
            Method::Cubic(factor) if !(factor.is_finite() && factor >= 1.0) => {
                return Err(not_ready(format!("downsampling: factor {factor}")));
            }
            _ => {}
        }
        let fixed = matches!(size.method, Method::Pick(_) | Method::Aborted);
        if fixed && depth.is_some_and(|d| d != bits) {
            return Err(not_ready(
                "downsampling: for Pick and Aborted the output bit depth is the input bit depth",
            ));
        }
        let components = usize::from(components);
        let (out_width, out_height) = match size.method {
            Method::Aborted => (width, height),
            _ => (size.width.max(1), size.height.max(1)),
        };
        let max = if bits == 16 { 65_535 } else { 255 };
        let out_row = u64::from(out_width) * components as u64;
        // The input and output image — no more than `image_bytes` (a bomb — a refusal before
        // allocation).
        let image = |w: u32, h: u32, b: u8| {
            (u64::from(w) * components as u64 * u64::from(b))
                .div_ceil(8)
                .saturating_mul(u64::from(h))
        };
        let size_bytes =
            image(width, height, bits).max(image(out_width, out_height, depth.unwrap_or(bits)));
        if size_bytes > limits.image_bytes {
            return Err(limit("image_bytes", size_bytes, limits.image_bytes));
        }
        // Working rows count into `codec_memory` together with the window: an input row as u32
        // numbers (4 bytes per sample), an output row u32 (4) and the output row's temporary
        // buffers — the Bicubic i64 sum (8), its result u32 (4), packing (up to 2 bytes per sample
        // for 16 bits).
        let row_work = (u64::from(width) * components as u64)
            .saturating_mul(4)
            .saturating_add(out_row.saturating_mul(4 + 8 + 4 + 2));
        let fits = |need: u64| check(limits, need.saturating_add(row_work));
        fits(0)?;
        let mut budget = 0;
        let engine = match size.method {
            Method::Subsample(k) => Engine::Sample { k, raw: false },
            Method::Pick(k) => Engine::Sample { k, raw: true },
            Method::Average(k) => {
                budget = out_row.saturating_mul(8);
                fits(budget)?;
                Engine::Average {
                    k,
                    sums: vec![0; out_row as usize],
                }
            }
            Method::Cubic(factor) => {
                // The window — rows ⌊y_j⌋ − 1 … ⌊y_j⌋ + 2 of the next output and the one just fed:
                // no more than five double rows (rows outside the windows are not stored) and five
                // queue places.
                let entry = std::mem::size_of::<(u32, Vec<f64>)>() as u64;
                budget = out_row
                    .saturating_mul(8)
                    .saturating_add(entry)
                    .saturating_mul(5);
                fits(budget)?;
                Engine::Cubic {
                    factor,
                    rows: VecDeque::with_capacity(5),
                }
            }
            Method::Bicubic => {
                // Weight multipliers r_x = 255/256, r_y = 256/255 (§10.7 at D = 8; at D < 8 gs
                // saturates — a gs error, we count as at D = 8). For 16 bits gs has no pair (gs
                // reduces 16 to 8): r = 1, a constant stays constant.
                let (rx, ry) = if bits == 16 {
                    (1.0, 1.0)
                } else {
                    (255.0 / 256.0, 256.0 / 255.0)
                };
                let rules = FilterRules::default();
                let taps_limit = limits.codec_memory;
                let tap = |e: ifpdf_raster::Error| match e {
                    ifpdf_raster::Error::Limit { need, limit: l, .. } => {
                        limit("codec_memory", need, l)
                    }
                };
                let x = Taps::new(
                    Axis {
                        n: width,
                        m: out_width,
                    },
                    rx,
                    0..out_width,
                    &rules,
                    taps_limit,
                )
                .map_err(tap)?;
                // The y weights go into the remainder of the limit after the x weights: both sets
                // together are no more than the limit already at allocation.
                let y = Taps::new(
                    Axis {
                        n: height,
                        m: out_height,
                    },
                    ry,
                    0..out_height,
                    &rules,
                    taps_limit.saturating_sub(x.memory()),
                )
                .map_err(tap)?;
                // The row window: the widest output window by y.
                let widest = (0..out_height)
                    .filter_map(|i| y.span(i).map(|(a, b)| u64::from(b - a + 1)))
                    .max()
                    .unwrap_or(1);
                // Only the rows of the next output's window are stored (up to the widest) — and as
                // many queue places.
                let entry = std::mem::size_of::<(u32, Vec<u32>)>() as u64;
                budget = out_row
                    .saturating_mul(4)
                    .saturating_add(entry)
                    .saturating_mul(widest);
                let need = budget.saturating_add(x.memory()).saturating_add(y.memory());
                fits(need)?;
                Engine::Bicubic {
                    x,
                    y,
                    rows: VecDeque::with_capacity(widest as usize),
                }
            }
            Method::Aborted => Engine::Copy,
        };
        Ok(Resampler {
            width,
            height,
            components,
            bits,
            out_width,
            out_height,
            out_bits: depth.unwrap_or(bits),
            max,
            engine,
            rows_in: 0,
            rows_out: 0,
            packed: Vec::new(),
            budget,
        })
    }

    /// The memory of the row window with the queue slots (or the `Average` sums) that the limit
    /// checked at creation, in bytes; the weights and the working rows are not included.
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// The memory of the row window (and the `Average` sums) now, in bytes, with the queue slots:
    /// not more than [`Resampler::budget`].
    pub fn memory(&self) -> u64 {
        fn window<T>(rows: &VecDeque<(u32, Vec<T>)>) -> u64 {
            let places = rows.capacity() * std::mem::size_of::<(u32, Vec<T>)>();
            let data: usize = rows
                .iter()
                .map(|(_, v)| v.capacity() * std::mem::size_of::<T>())
                .sum();
            (places + data) as u64
        }
        match &self.engine {
            Engine::Average { sums, .. } => (sums.capacity() * 8) as u64,
            Engine::Cubic { rows, .. } => window(rows),
            Engine::Bicubic { rows, .. } => window(rows),
            Engine::Sample { .. } | Engine::Copy => 0,
        }
    }

    /// The first input row the next output needs (`None` means the outputs are over).
    fn window_start(&self) -> Option<u32> {
        if self.rows_out >= self.out_height {
            return None;
        }
        match &self.engine {
            Engine::Cubic { factor, .. } => {
                let y0 = f64::from(self.rows_out as f32 * *factor).floor() as i64;
                Some((y0 - 1).clamp(0, i64::from(u32::MAX)) as u32)
            }
            Engine::Bicubic { y, .. } => y.span(self.rows_out).map(|(lo, _)| lo),
            _ => Some(0),
        }
    }

    /// Drops the window rows below `start` and decides whether to keep row `y`.
    fn keep(&mut self, y: u32) -> bool {
        let Some(start) = self.window_start() else {
            match &mut self.engine {
                Engine::Cubic { rows, .. } => rows.clear(),
                Engine::Bicubic { rows, .. } => rows.clear(),
                _ => {}
            }
            return false;
        };
        match &mut self.engine {
            Engine::Cubic { rows, .. } => {
                while rows.front().is_some_and(|(index, _)| *index < start) {
                    rows.pop_front();
                }
            }
            Engine::Bicubic { rows, .. } => {
                while rows.front().is_some_and(|(index, _)| *index < start) {
                    rows.pop_front();
                }
            }
            _ => {}
        }
        y >= start
    }

    /// The width, height and bit depth of the output.
    pub fn output(&self) -> (u32, u32, u8) {
        (self.out_width, self.out_height, self.out_bits)
    }

    /// The bytes of an output row.
    pub fn row_bytes(&self) -> usize {
        (self.out_width as usize * self.components * usize::from(self.out_bits)).div_ceil(8)
    }

    /// The filter value (0…`max`) to an output sample: the high bits (§10.8).
    fn reduce(&self, v: u32) -> u32 {
        let from = if self.bits == 16 { 16 } else { 8 };
        v.min(self.max) >> (from - u32::from(self.out_bits).min(from))
    }

    fn emit(&mut self, values: &[u32], sink: &mut dyn FnMut(u32, &[u8])) {
        let mut packed = std::mem::take(&mut self.packed);
        let raw = matches!(self.engine, Engine::Sample { raw: true, .. } | Engine::Copy);
        if raw {
            pack(
                values.iter().copied(),
                values.len(),
                self.out_bits,
                &mut packed,
            );
        } else {
            pack(
                values.iter().map(|&v| self.reduce(v)),
                values.len(),
                self.out_bits,
                &mut packed,
            );
        }
        sink(self.rows_out, &packed);
        self.rows_out += 1;
        self.packed = packed;
    }

    /// The next input row (packed, `bits` bits per sample); the ready output rows go to
    /// `sink(number, row)`.
    pub fn push(&mut self, row: &[u8], sink: &mut dyn FnMut(u32, &[u8])) -> Result<(), Error> {
        if self.rows_in >= self.height {
            return Err(not_ready("downsampling: more rows than the image height"));
        }
        let y = self.rows_in;
        self.rows_in += 1;
        let n = self.components;
        let count = self.width as usize * n;
        let raw = matches!(self.engine, Engine::Sample { raw: true, .. } | Engine::Copy);
        let mut values = Vec::with_capacity(count);
        unpack(row, self.bits, count, raw, &mut values);
        let (ow, oh) = (self.out_width as usize, self.out_height);
        match &mut self.engine {
            Engine::Copy => self.emit(&values, sink),
            Engine::Sample { k, .. } => {
                let k = *k;
                if y % k == k / 2 && y / k < oh {
                    let mut picked = Vec::with_capacity(ow * n);
                    picked.extend((0..ow).flat_map(|i| {
                        let x = i * k as usize + (k / 2) as usize;
                        values
                            .get(x * n..x * n + n)
                            .unwrap_or_default()
                            .iter()
                            .copied()
                    }));
                    self.emit(&picked, sink);
                }
            }
            Engine::Average { k, sums } => {
                let k = *k;
                if y / k < oh {
                    let ku = k as usize;
                    for (i, sum) in sums.iter_mut().enumerate() {
                        let (px, c) = (i / n, i % n);
                        let start = px * ku;
                        *sum += (start..start + ku)
                            .map(|x| u64::from(values.get(x * n + c).copied().unwrap_or(0)))
                            .sum::<u64>();
                    }
                    if y % k == k - 1 {
                        let area = u64::from(k) * u64::from(k);
                        let out: Vec<u32> = sums.iter().map(|&s| (s / area) as u32).collect();
                        sums.iter_mut().for_each(|s| *s = 0);
                        self.emit(&out, sink);
                    }
                }
            }
            Engine::Cubic { factor, .. } => {
                let factor = *factor;
                if !self.keep(y) {
                    return Ok(());
                }
                let last = i64::from(self.width) - 1;
                let mut filtered = Vec::with_capacity(ow * n);
                for i in 0..ow {
                    let x = f64::from(i as f32 * factor);
                    let x0 = x.floor();
                    let d = x - x0;
                    let x0 = x0 as i64;
                    for c in 0..n {
                        let p = |t: i64| {
                            let t = t.clamp(0, last) as usize;
                            f64::from(values.get(t * n + c).copied().unwrap_or(0))
                        };
                        filtered.push(catmull_rom(p(x0 - 1), p(x0), p(x0 + 1), p(x0 + 2), d));
                    }
                }
                if let Engine::Cubic { rows, .. } = &mut self.engine {
                    rows.push_back((y, filtered));
                }
                self.cubic_rows(sink);
            }
            Engine::Bicubic { .. } => {
                if !self.keep(y) {
                    return Ok(());
                }
                let Engine::Bicubic { x, .. } = &self.engine else {
                    return Ok(());
                };
                let max = i64::from(self.max);
                let mut passed = Vec::with_capacity(ow * n);
                for i in 0..ow as u32 {
                    for c in 0..n {
                        let a: i64 = x
                            .of(i)
                            .iter()
                            .map(|&(j, q)| {
                                let v = values.get(j as usize * n + c).copied().unwrap_or(0);
                                i64::from(v) * i64::from(q)
                            })
                            .sum();
                        passed.push(((a + 2048) >> 12).clamp(0, max) as u32);
                    }
                }
                if let Engine::Bicubic { rows, .. } = &mut self.engine {
                    rows.push_back((y, passed));
                }
                self.bicubic_rows(sink);
            }
        }
        Ok(())
    }

    /// The ready rows of the 'old bicubic': row j waits for row ⌊y_j⌋ + 2 (or the last one).
    fn cubic_rows(&mut self, sink: &mut dyn FnMut(u32, &[u8])) {
        let Engine::Cubic { factor, .. } = &self.engine else {
            return;
        };
        let factor = *factor;
        let last = i64::from(self.height) - 1;
        let have = i64::from(self.rows_in) - 1;
        while self.rows_out < self.out_height {
            let yj = f64::from(self.rows_out as f32 * factor);
            let y0 = yj.floor();
            let d = yj - y0;
            let y0 = y0 as i64;
            if (y0 + 2).min(last) > have {
                break;
            }
            let Engine::Cubic { rows, .. } = &self.engine else {
                return;
            };
            let row = |t: i64| {
                let t = t.clamp(0, last) as u32;
                rows.iter().find(|(index, _)| *index == t).map(|(_, r)| r)
            };
            let (Some(r0), Some(r1), Some(r2), Some(r3)) =
                (row(y0 - 1), row(y0), row(y0 + 1), row(y0 + 2))
            else {
                break;
            };
            let max = f64::from(self.max);
            let out: Vec<u32> = (0..r1.len())
                .map(|i| {
                    let p = |r: &Vec<f64>| r.get(i).copied().unwrap_or(0.0);
                    let v = catmull_rom(p(r0), p(r1), p(r2), p(r3), d);
                    (v.clamp(0.0, max) + 0.5).floor() as u32
                })
                .collect();
            self.emit(&out, sink);
            // Rows below the next output's window are no longer needed.
            self.keep(u32::MAX);
        }
    }

    /// The ready rows of the §4.4 filter: row i waits for the last row of its window.
    fn bicubic_rows(&mut self, sink: &mut dyn FnMut(u32, &[u8])) {
        let max = i64::from(self.max);
        while self.rows_out < self.out_height {
            let Engine::Bicubic { y, rows, .. } = &self.engine else {
                return;
            };
            let taps = y.of(self.rows_out);
            let Some(&(hi, _)) = taps.last() else {
                break;
            };
            if hi >= self.rows_in {
                break;
            }
            let width = rows.front().map_or(0, |(_, r)| r.len());
            let mut out = vec![0i64; width];
            for &(j, q) in taps {
                if let Some((_, row)) = rows.iter().find(|(index, _)| *index == j) {
                    for (acc, &u) in out.iter_mut().zip(row) {
                        *acc += i64::from(u) * i64::from(q);
                    }
                }
            }
            let out: Vec<u32> = out
                .into_iter()
                .map(|a| ((a + 2048) >> 12).clamp(0, max) as u32)
                .collect();
            self.emit(&out, sink);
            self.keep(u32::MAX);
        }
    }

    /// The end of the input: all rows are supplied, all output rows are delivered.
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.rows_in != self.height || self.rows_out != self.out_height {
            return Err(not_ready(format!(
                "downsampling: rows supplied {} of {}, delivered {} of {}",
                self.rows_in, self.height, self.rows_out, self.out_height
            )));
        }
        Ok(())
    }
}

fn check(limits: &Limits, need: u64) -> Result<(), Error> {
    if need > limits.codec_memory {
        return Err(limit("codec_memory", need, limits.codec_memory));
    }
    Ok(())
}
