//! The gs `/Interpolate` filter (§4.4): separable, per component of the source space, before colour
//! conversion. The axis kernel — Mitchell B = C = 1/3 for enlargement and 1:1, the step 1 − 3t² +
//! 2|t|³ of width ±1/s for reduction (item 2); centres, window, normalization, edge repeat (item
//! 3); integer weights in 1/4096 with error carry (item 4); the x pass rounded to a byte, then y in
//! `frac` (item 5); FMA in the Mitchell polynomial — `f64::mul_add` (item 8). The `ImageMask`
//! coverage blend — [`blend`] (item 7). The input (item 1) and the output (item 6) are numbers of
//! `ifpdf-image`.
//!
//! The value of an output depends only on its own window, so the filter computes only the visible
//! columns and rows (item 9: clipping does not affect the values).

use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use crate::limits::{Error, Limits, check, reserve};

/// The unit `frac` (§3.5).
pub const FRAC_ONE: u16 = 32760;

/// Input of pass x (item 1): a table byte 0…255 (1–8 bit, `ImageMask`) or `frac` 0…32 760 (16 bit).
/// Decided by the multiplier r of axis x (item 4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Depth {
    Byte,
    Frac,
}

/// Output of pass y (items 4–5): an image — `frac` 0…32 760, `ImageMask` — coverage 0…255.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Image,
    Mask,
}

/// The gs filter rules with a fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterRules {
    /// The step when reducing (item 2); fallback — Mitchell stretched by 1/s.
    pub step_downscale: bool,
    /// The intermediate byte after pass x (item 5); fallback — without rounding.
    pub byte_between: bool,
    /// Carrying the error of integer weights (item 4); fallback — rounding each weight.
    pub error_carry: bool,
    /// FMA in the Mitchell polynomial (item 8); fallback — multiplication and addition separately.
    pub fma: bool,
    /// A filter on an axis at 1:1 (item 2); fallback — no filter on such an axis.
    pub unit_axis: bool,
}

impl Default for FilterRules {
    fn default() -> Self {
        FilterRules {
            step_downscale: true,
            byte_between: true,
            error_carry: true,
            fma: true,
            unit_axis: true,
        }
    }
}

/// A filter axis: n samples → m outputs (n is `/Width` along a row or `/Height` across, m is Wout
/// or Hout §4.2).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Axis {
    pub n: u32,
    pub m: u32,
}

/// Mitchell–Netravali B = C = 1/3, radius 2 (item 2), with FMA by item 8.
fn mitchell(t: f64, fma: bool) -> f64 {
    let at = t.abs();
    let t2 = t * t;
    let t3 = at * t2;
    let p = if at < 1.0 {
        if fma {
            7.0f64.mul_add(t3, -12.0 * t2) + 16.0 / 3.0
        } else {
            7.0 * t3 + -12.0 * t2 + 16.0 / 3.0
        }
    } else if at < 2.0 {
        if fma {
            (-20.0f64).mul_add(at, (-7.0f64 / 3.0).mul_add(t3, 12.0 * t2)) + 32.0 / 3.0
        } else {
            -20.0 * at + (-7.0 / 3.0 * t3 + 12.0 * t2) + 32.0 / 3.0
        }
    } else {
        return 0.0;
    };
    p / 6.0
}

/// The step 1 − 3t² + 2|t|³ at |t| < 1 (item 2).
fn step(t: f64) -> f64 {
    let at = t.abs();
    if at < 1.0 {
        let t2 = t * t;
        1.0 - 3.0 * t2 + 2.0 * (at * t2)
    } else {
        0.0
    }
}

/// The axis kernel.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kernel {
    /// Mitchell stretched `f` times (f = 1 — item 2; f = 1/s — rollback of the step).
    Mitchell { f: f64 },
    /// The step stretched `f` = 1/s times.
    Step { f: f64 },
    /// No filter (rollback of the 1:1 axis).
    Identity,
}

/// The window of output i (item 3): the centre c = N/D, N = 2·i·n + n − m, D = 2m; the sample
/// numbers j from ⌈(N − R·D)/D⌉ to ⌊(N + R·D)/D⌋, all in double.
#[derive(Clone, Copy, Debug)]
struct Window {
    c: f64,
    lo: f64,
    hi: f64,
    kernel: Kernel,
}

fn window(axis: Axis, i: u32, rules: &FilterRules) -> Window {
    let (n, m) = (f64::from(axis.n), f64::from(axis.m));
    let num = 2 * i128::from(i) * i128::from(axis.n) + i128::from(axis.n) - i128::from(axis.m);
    let (nn, dd) = (num as f64, 2.0 * m);
    let c = nn / dd;
    let (kernel, radius) = if axis.m == axis.n && !rules.unit_axis {
        (Kernel::Identity, 0.0)
    } else if axis.m >= axis.n {
        (Kernel::Mitchell { f: 1.0 }, 2.0)
    } else {
        let s = m / n;
        let f = 1.0 / s;
        if rules.step_downscale {
            (Kernel::Step { f }, f)
        } else {
            (Kernel::Mitchell { f }, 2.0 * f)
        }
    };
    Window {
        c,
        lo: ((nn - radius * dd) / dd).ceil(),
        hi: ((nn + radius * dd) / dd).floor(),
        kernel,
    }
}

impl Window {
    /// The number of window indices (an upper bound of the weight memory).
    fn count(&self) -> u64 {
        if let Kernel::Identity = self.kernel {
            return 1;
        }
        let count = self.hi - self.lo + 1.0;
        if count.is_finite() && count > 0.0 {
            count.min(u64::MAX as f64) as u64
        } else {
            0
        }
    }
}

/// The weights of the outputs `outputs` by their windows, all and the most of one.
fn counts(axis: Axis, outputs: Range<u32>, rules: &FilterRules) -> (u64, u64) {
    outputs.fold((0, 0), |(total, widest): (u64, u64), i| {
        let count = window(axis, i, rules).count();
        (total.saturating_add(count), widest.max(count))
    })
}

/// Integer weights of the outputs of one axis (items 3–4): each output has pairs (sample number
/// after edge repetition, weight in 1/4096), in ascending number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Taps {
    first: u32,
    starts: Vec<usize>,
    taps: Vec<(u32, i32)>,
}

impl Taps {
    /// The weights of axis `axis` with multiplier `r` (item 4) for outputs `outputs`. The weight
    /// memory (estimated by windows, before allocation) is no more than `memory`.
    pub fn new(
        axis: Axis,
        r: f64,
        outputs: Range<u32>,
        rules: &FilterRules,
        memory: u64,
    ) -> Result<Taps, Error> {
        let outputs = outputs.start.min(axis.m)..outputs.end.min(axis.m);
        if axis.n == 0 || outputs.is_empty() {
            return Ok(Taps::default());
        }
        let (total, widest) = counts(axis, outputs.clone(), rules);
        let entry = std::mem::size_of::<(u32, i32)>() as u64;
        let need = total
            .saturating_mul(entry)
            .saturating_add(widest.saturating_mul(8))
            .saturating_add((u64::from(outputs.len() as u32) + 1).saturating_mul(8));
        check("memory", need, memory)?;
        let mut taps = Taps {
            first: outputs.start,
            starts: Vec::new(),
            taps: Vec::new(),
        };
        reserve(&mut taps.starts, outputs.len() + 1)?;
        reserve(&mut taps.taps, total as usize)?;
        let mut raw: Vec<f64> = Vec::new();
        reserve(&mut raw, widest as usize)?;
        let last = i64::from(axis.n) - 1;
        for i in outputs {
            taps.starts.push(taps.taps.len());
            let w = window(axis, i, rules);
            if let Kernel::Identity = w.kernel {
                taps.taps.push((i, (4096.0 * r + 0.5).floor() as i32));
                continue;
            }
            raw.clear();
            let lo = w.lo as i64;
            let count = w.count() as i64;
            for k in 0..count {
                let t = w.c - (lo + k) as f64;
                raw.push(match w.kernel {
                    Kernel::Mitchell { f: 1.0 } => mitchell(t, rules.fma),
                    Kernel::Mitchell { f } => mitchell(t / f, rules.fma) / f,
                    Kernel::Step { f } => step(t / f) / f,
                    Kernel::Identity => 0.0,
                });
            }
            let sum: f64 = raw.iter().sum();
            let mut e = 0.0f64;
            for (k, &value) in raw.iter().enumerate() {
                let weight = if sum != 0.0 { value / sum } else { 0.0 };
                let q = if rules.error_carry {
                    e += weight * r * 4096.0;
                    let q = (e + 0.5).trunc();
                    e -= q;
                    q
                } else {
                    (weight * r * 4096.0 + 0.5).floor()
                } as i32;
                let j = (lo + k as i64).clamp(0, last) as u32;
                let own = taps.starts.last().is_some_and(|&s| s < taps.taps.len());
                match taps.taps.last_mut() {
                    Some(tap) if own && tap.0 == j => tap.1 += q,
                    _ => taps.taps.push((j, q)),
                }
            }
        }
        taps.starts.push(taps.taps.len());
        Ok(taps)
    }

    /// The weights of output `out`.
    pub fn of(&self, out: u32) -> &[(u32, i32)] {
        let k = out.wrapping_sub(self.first) as usize;
        match (self.starts.get(k), self.starts.get(k + 1)) {
            (Some(&a), Some(&b)) => self.taps.get(a..b).unwrap_or_default(),
            _ => &[],
        }
    }

    /// The smallest and largest sample number of output `out`.
    pub fn span(&self, out: u32) -> Option<(u32, u32)> {
        let taps = self.of(out);
        Some((taps.first()?.0, taps.last()?.0))
    }

    /// Bytes of weights.
    pub fn memory(&self) -> u64 {
        (self.taps.capacity() * std::mem::size_of::<(u32, i32)>()
            + self.starts.capacity() * std::mem::size_of::<usize>()) as u64
    }

    fn len(&self) -> usize {
        self.taps.len()
    }
}

/// The pass along the rows: the weights of the output columns, close together in the order of the
/// samples in the stream. The samples a column reads follow one another ([`Taps`] joins the
/// repeated edge ones), so its sum is a loop over two slices. It holds nothing of the rows: threads
/// may share it ([`Filter::along`]).
#[derive(Debug, Default)]
pub struct Along {
    /// The samples of a row by component, those of [`Filter::columns`], and the components.
    width: usize,
    components: usize,
    columns: Vec<Column>,
    /// Parts of 4096 (item 4): the lobes of the kernel leave them far inside `i16`.
    weights: Vec<i16>,
}

/// An output column of [`Along`].
#[derive(Clone, Copy, Debug)]
struct Column {
    /// Its first sample, counted from [`Filter::columns`].
    first: u32,
    /// The number of its weights and the place of the first.
    len: u32,
    place: usize,
}

impl Along {
    /// The weights `taps` of the output columns `cols` of an image `spec`; `reads` is
    /// [`Filter::columns`]. While it is made both forms live, within `memory` bytes.
    fn new(
        taps: &Taps,
        spec: &FilterSpec,
        cols: &Range<u32>,
        reads: &Range<u32>,
        memory: u64,
    ) -> Result<Along, Error> {
        let bytes = cols.len() * size_of::<Column>() + taps.len() * size_of::<i16>();
        check("memory", taps.memory() + bytes as u64, memory)?;
        let mut along = Along {
            width: reads.len(),
            components: spec.components,
            ..Along::default()
        };
        reserve(&mut along.columns, cols.len())?;
        reserve(&mut along.weights, taps.len())?;
        let weight = |&(_, q): &(u32, i32)| q.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        for col in cols.clone() {
            let place = along.weights.len();
            let (low, high) = taps.span(col).unwrap_or_default();
            let taps = taps.of(col);
            let first = if spec.reverse_row {
                along.weights.extend(taps.iter().rev().map(weight));
                spec.x.n - 1 - high
            } else {
                along.weights.extend(taps.iter().map(weight));
                low
            };
            along.columns.push(Column {
                first: first.saturating_sub(reads.start),
                len: taps.len() as u32,
                place,
            });
        }
        Ok(along)
    }

    fn memory(&self) -> u64 {
        (self.columns.capacity() * size_of::<Column>() + self.weights.capacity() * size_of::<i16>())
            as u64
    }

    /// The numbers [`Along::row`] gives: the output columns by components.
    pub fn len(&self) -> usize {
        self.columns.len() * self.components
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn components(&self) -> usize {
        self.components
    }

    /// The multiplications of a row.
    fn cost(&self) -> u64 {
        (self.weights.len() * self.components) as u64
    }

    /// The row whose samples are `planes` ([`Filter::push_planes`]) after the pass, rounded to
    /// bytes (item 5), into `out` of [`Along::len`]: what [`Filter::push_made`] takes.
    pub fn row(&self, planes: &[u16], out: &mut [u8]) {
        for (comp, sums) in self.by_component(planes) {
            let cells = out.iter_mut().skip(comp).step_by(self.components);
            for (cell, a) in cells.zip(sums) {
                *cell = ((a + 2048) >> 12).clamp(0, 255) as u8;
            }
        }
    }

    /// Each component and the sums of its columns.
    fn by_component(
        &self,
        planes: &[u16],
    ) -> impl Iterator<Item = (usize, impl Iterator<Item = i32>)> {
        (0..self.components).map(move |comp| {
            let plane = planes.get(comp * self.width..).unwrap_or_default();
            (comp, self.sums(plane))
        })
    }

    /// The sums of the columns over `plane`, the samples of one component.
    fn sums(&self, plane: &[u16]) -> impl Iterator<Item = i32> {
        self.columns.iter().map(|column| {
            let samples = plane.get(column.first as usize..).unwrap_or_default();
            let weights = column.place..column.place + column.len as usize;
            dot(samples, self.weights.get(weights).unwrap_or_default())
        })
    }
}

/// The sum of samples (0 to [`FRAC_ONE`]) by weights; it fits in `i32` (§4.4, item 5).
#[inline]
fn dot(samples: &[u16], weights: &[i16]) -> i32 {
    (samples.iter().zip(weights))
        .map(|(&v, &q)| i32::from(v as i16) * i32::from(q))
        .fold(0, i32::wrapping_add)
}

/// An image for the filter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterSpec {
    /// Axis x is along the image row (n = `/Width`, m = Wout), axis y is by rows (n = `/Height`, m
    /// = Hout).
    pub x: Axis,
    pub y: Axis,
    /// Components per pixel of input and output.
    pub components: usize,
    pub depth: Depth,
    pub target: Target,
    /// The row is flipped before the filter (§4.4 item 1).
    pub reverse_row: bool,
}

/// The samples of one axis, after edge repetition, that the outputs `outputs` read: the windows of
/// later outputs start and end no earlier, so the first and the last one tell.
fn reach(axis: Axis, outputs: &Range<u32>, rules: &FilterRules) -> Range<u32> {
    if axis.n == 0 || outputs.is_empty() {
        return 0..0;
    }
    let last = f64::from(axis.n - 1);
    let lo = window(axis, outputs.start, rules).lo.clamp(0.0, last) as u32;
    let hi = window(axis, outputs.end - 1, rules).hi.clamp(0.0, last) as u32;
    lo..hi + 1
}

impl FilterSpec {
    /// The input rows and the samples of an input row (numbers in the stream) that a filter of the
    /// output columns `cols` and rows `rows` reads, [`Filter::needs`] and [`Filter::columns`],
    /// before it is made.
    pub fn reads(
        &self,
        cols: &Range<u32>,
        rows: &Range<u32>,
        rules: &FilterRules,
    ) -> (Range<u32>, Range<u32>) {
        let cut = |r: &Range<u32>, m: u32| r.start.min(m)..r.end.min(m);
        let (cols, rows) = (cut(cols, self.x.m), cut(rows, self.y.m));
        if cols.is_empty() || rows.is_empty() || self.x.n == 0 || self.y.n == 0 {
            return (0..0, 0..0);
        }
        let columns = reach(self.x, &cols, rules);
        // The weight index — after the row flip (item 1): in the stream — n − 1 − k.
        let n = self.x.n;
        let columns = match self.reverse_row {
            true => n - columns.end..n - columns.start,
            false => columns,
        };
        (reach(self.y, &rows, rules), columns)
    }
}

/// A filter of the visible part of the output: input rows are fed in stream order
/// ([`Filter::push`]), ready output rows are handed out in ascending number.
#[derive(Debug)]
pub struct Filter {
    spec: FilterSpec,
    rows: Range<u32>,
    x: Arc<Along>,
    y: Taps,
    /// Input rows needed by the visible output rows.
    needs: Range<u32>,
    /// Input row samples (numbers in the stream) that the weights of the visible columns touch.
    columns: Range<u32>,
    /// Rows in the ring: the largest window of axis y.
    cap: usize,
    ring: Vec<u8>,
    wide: Vec<i32>,
    next: u32,
    out: Vec<u16>,
    rules: FilterRules,
    /// Multiplications of weights by samples: of the pass along the rows and of that down the
    /// columns.
    along: u64,
    down: u64,
    /// The weights of both axes as their windows count them.
    weights: u64,
    limit_work: u64,
    memory: u64,
}

/// The columns whose sums over the rows are made at once.
const SUMS: usize = 64;

/// [`Filter::work`] of so many weights and multiplications.
fn price(weights: u64, along: u64, down: u64) -> u64 {
    (weights.div_ceil(4))
        .saturating_add(along.div_ceil(128))
        .saturating_add(down.div_ceil(8))
}

impl Filter {
    /// A filter of output columns `cols` and rows `rows` (numbers of axes x and y). The memory of
    /// the weights, of the row ring and of the output row — before allocation, no more than
    /// `limits.memory`; the work ([`Filter::work`]) no more than `limits.work`, that of the weights
    /// before they are made.
    pub fn new(
        spec: &FilterSpec,
        cols: Range<u32>,
        rows: Range<u32>,
        rules: &FilterRules,
        limits: &Limits,
    ) -> Result<Filter, Error> {
        let cols = cols.start.min(spec.x.m)..cols.end.min(spec.x.m);
        let rows = rows.start.min(spec.y.m)..rows.end.min(spec.y.m);
        let rx = match spec.depth {
            Depth::Byte => 1.0,
            Depth::Frac => 255.0 / f64::from(FRAC_ONE),
        };
        let ry = match spec.target {
            Target::Image => f64::from(FRAC_ONE) / 255.0,
            Target::Mask => 1.0,
        };
        let mut filter = Filter {
            spec: *spec,
            rows: rows.clone(),
            x: Arc::default(),
            y: Taps::default(),
            needs: 0..0,
            columns: 0..0,
            cap: 0,
            ring: Vec::new(),
            wide: Vec::new(),
            next: rows.end,
            out: Vec::new(),
            rules: *rules,
            along: 0,
            down: 0,
            weights: 0,
            limit_work: limits.work,
            memory: 0,
        };
        if cols.is_empty() || rows.is_empty() || spec.x.n == 0 || spec.y.n == 0 {
            return Ok(filter);
        }
        let weights = [(spec.x, &cols), (spec.y, &rows)]
            .map(|(axis, outputs)| counts(axis, outputs.clone(), rules).0);
        filter.weights = weights[0].saturating_add(weights[1]);
        check("work", filter.work(), limits.work)?;
        let taps = Taps::new(spec.x, rx, cols.clone(), rules, limits.memory)?;
        let (needs, columns) = spec.reads(&cols, &rows, rules);
        filter.x = Arc::new(Along::new(&taps, spec, &cols, &columns, limits.memory)?);
        drop(taps);
        filter.columns = columns;
        let left = limits.memory.saturating_sub(filter.x.memory());
        filter.y = Taps::new(spec.y, ry, rows.clone(), rules, left)?;
        let left = left.saturating_sub(filter.y.memory());
        let mut cap = 0usize;
        for i in rows.clone() {
            if let Some((a, b)) = filter.y.span(i) {
                cap = cap.max((b - a) as usize + 1);
            }
        }
        let stride = cols.len() as u64 * spec.components as u64;
        let cell = if rules.byte_between { 1 } else { 4 };
        let need = (cap as u64)
            .saturating_mul(stride)
            .saturating_mul(cell)
            .saturating_add(stride.saturating_mul(2));
        check("memory", need, left)?;
        let slots = cap * stride as usize;
        if rules.byte_between {
            reserve(&mut filter.ring, slots)?;
            filter.ring.resize(slots, 0);
        } else {
            reserve(&mut filter.wide, slots)?;
            filter.wide.resize(slots, 0);
        }
        reserve(&mut filter.out, stride as usize)?;
        filter.out.resize(stride as usize, 0);
        filter.needs = needs;
        filter.cap = cap;
        filter.next = rows.start;
        filter.memory = filter.x.memory() + filter.y.memory() + need;
        Ok(filter)
    }

    /// Bytes of filter memory.
    pub fn memory(&self) -> u64 {
        self.memory
    }

    /// Work, in units of tens of nanoseconds: a quarter of the weights of both axes, of which one
    /// takes 4 to 8 ns to make, and of the multiplications of weights by samples, a 128th of
    /// those along the rows, of which one costs under half a nanosecond, and an eighth of those
    /// down the columns, each rounded up for the filter.
    pub fn work(&self) -> u64 {
        price(self.weights, self.along, self.down)
    }

    /// Input rows that affect the visible output rows; [`Filter::push`] skips the others.
    pub fn needs(&self) -> Range<u32> {
        self.needs.clone()
    }

    /// Samples of an input row (numbers in the stream) that the weights of the visible output
    /// columns touch: [`Filter::push_planes`] and [`Filter::push_window`] take only them.
    ///
    pub fn columns(&self) -> Range<u32> {
        self.columns.clone()
    }

    /// All visible output rows have been handed out.
    pub fn done(&self) -> bool {
        self.next >= self.rows.end
    }

    /// Count `along` and `down` more multiplications, within the limit of the work.
    fn charge(&mut self, along: u64, down: u64) -> Result<(), Error> {
        let along = self.along.saturating_add(along);
        let down = self.down.saturating_add(down);
        check("work", price(self.weights, along, down), self.limit_work)?;
        (self.along, self.down) = (along, down);
        Ok(())
    }

    /// Input row `j` (rows in stream order): by components, n·components numbers (item 1). Ready
    /// output rows go to `emit(row number, columns × components of numbers)`.
    pub fn push(
        &mut self,
        j: u32,
        row: &[u16],
        mut emit: impl FnMut(u32, &[u16]),
    ) -> Result<(), Error> {
        self.push_window(j, 0, row, |i, out| {
            emit(i, out);
            ControlFlow::Continue(())
        })
    }

    /// As [`Filter::push`], but `row` holds the samples from number `start` of the row (by
    /// components); samples outside `row` are 0. A break of `emit` ends the push: the output rows
    /// after that one are not made (one input row of a large enlargement gives many), and the
    /// filter is of no further use.
    pub fn push_window(
        &mut self,
        j: u32,
        start: u32,
        row: &[u16],
        emit: impl FnMut(u32, &[u16]) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        if !self.needs.contains(&j) {
            return Ok(());
        }
        let comps = self.spec.components;
        let width = self.columns.len();
        if comps == 1 && start == self.columns.start && row.len() == width {
            return self.push_planes(j, row, emit);
        }
        let mut planes = Vec::new();
        reserve(&mut planes, width * comps)?;
        for comp in 0..comps {
            planes.extend(self.columns.clone().map(|k| {
                k.checked_sub(start)
                    .and_then(|k| row.get(k as usize * comps + comp))
                    .copied()
                    .unwrap_or(0)
            }));
        }
        self.push_planes(j, &planes, emit)
    }

    /// As [`Filter::push_window`], the row by components: the samples of [`Filter::columns`] of
    /// component 0, then those of component 1 and so on; samples past the end of `planes` are 0.
    pub fn push_planes(
        &mut self,
        j: u32,
        planes: &[u16],
        emit: impl FnMut(u32, &[u16]) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        if !self.needs.contains(&j) {
            return Ok(());
        }
        self.charge(self.x.cost(), 0)?;
        let slot = self.slot(j);
        if self.rules.byte_between {
            self.x
                .row(planes, self.ring.get_mut(slot).unwrap_or_default());
        } else {
            let out = self.wide.get_mut(slot).unwrap_or_default();
            for (comp, sums) in self.x.by_component(planes) {
                let cells = out.iter_mut().skip(comp).step_by(self.spec.components);
                for (cell, a) in cells.zip(sums) {
                    *cell = a;
                }
            }
        }
        self.down(j, emit)
    }

    /// The pass along the rows, to be made apart from the filter: on other threads.
    pub fn along(&self) -> Arc<Along> {
        Arc::clone(&self.x)
    }

    /// As [`Filter::push_planes`], the row being what [`Along::row`] made of it (with
    /// [`FilterRules::byte_between`]). The work is counted here, at the same row.
    pub fn push_made(
        &mut self,
        j: u32,
        made: &[u8],
        emit: impl FnMut(u32, &[u16]) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        if !self.needs.contains(&j) {
            return Ok(());
        }
        self.charge(self.x.cost(), 0)?;
        let slot = self.slot(j);
        let cells = self.ring.get_mut(slot).unwrap_or_default();
        for (cell, &v) in cells.iter_mut().zip(made) {
            *cell = v;
        }
        self.down(j, emit)
    }

    /// The place of the needed row `j` in the ring.
    fn slot(&self, j: u32) -> Range<usize> {
        let at = (j - self.needs.start) as usize % self.cap * self.x.len();
        at..at + self.x.len()
    }

    /// The pass down the columns: the output rows whose last input row is `j`.
    fn down(
        &mut self,
        j: u32,
        mut emit: impl FnMut(u32, &[u16]) -> ControlFlow<()>,
    ) -> Result<(), Error> {
        let stride = self.x.len();
        let max = match self.spec.target {
            Target::Image => i64::from(FRAC_ONE),
            Target::Mask => 255,
        };
        while self.next < self.rows.end {
            let i = self.next;
            match self.y.span(i) {
                Some((_, hi)) if hi > j => break,
                _ => {}
            }
            let count = self.y.of(i).len();
            self.charge(0, (count * stride) as u64)?;
            let taps = self.y.of(i);
            // The rows of the weights a chunk of columns at a time: the place of a row in the ring
            // is found once for a chunk, and the sums of a chunk are a loop over plain slices.
            for (n, cells) in self.out.chunks_mut(SUMS).enumerate() {
                let mut sums = [0i64; SUMS];
                for &(jj, q) in taps {
                    let q = i64::from(q);
                    let from = (jj - self.needs.start) as usize % self.cap * stride + n * SUMS;
                    let row = from..from + cells.len();
                    if self.rules.byte_between {
                        let row = self.ring.get(row).unwrap_or_default();
                        for (sum, &u) in sums.iter_mut().zip(row) {
                            *sum += i64::from(u) * q;
                        }
                    } else {
                        let row = self.wide.get(row).unwrap_or_default();
                        for (sum, &u) in sums.iter_mut().zip(row) {
                            *sum += i64::from(u) * q;
                        }
                    }
                }
                for (cell, a) in cells.iter_mut().zip(sums) {
                    let v = if self.rules.byte_between {
                        (a + 2048) >> 12
                    } else {
                        (a + (1 << 23)) >> 24
                    };
                    *cell = v.clamp(0, max) as u16;
                }
            }
            self.next += 1;
            if emit(i, &self.out).is_break() {
                break;
            }
        }
        Ok(())
    }
}

/// Blending of `ImageMask` coverage (item 7): a = 0 — the pixel is not touched, a = 255 — the fill
/// value `color`; otherwise a′ = a + ⌊a/128⌋, new = ⌊(old·256 + (C − old)·a′) / 256⌋ — in 16-bit
/// plate values.
pub fn blend(old: u16, color: u16, a: u8) -> u16 {
    match a {
        0 => old,
        255 => color,
        _ => {
            let a = i64::from(a) + i64::from(a >> 7);
            let (old, color) = (i64::from(old), i64::from(color));
            ((old * 256 + (color - old) * a) >> 8).clamp(0, 65535) as u16
        }
    }
}
