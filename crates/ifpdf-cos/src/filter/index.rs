//! The Flate restart index (design "Points", "The build"): a decode of a one-link
//! `/FlateDecode` chain that also records restart points, and a decode that resumes from one.
//!
//! Deflate blocks follow each other bit-packed, and a back-reference reaches at most 32 KiB back
//! (RFC 1951 §3.2.3, §3.2.5), so an inflater restarts at a block boundary from the input offset,
//! the unread bits of the byte before it and the last 32 KiB of output. A predictor works per row
//! (ISO 32000-2 §7.4.4.4): at a row boundary PNG needs the row before (RFC 2083 §6), TIFF 2
//! nothing. A point therefore also holds the first predicted row that starts at or after it and,
//! for PNG, the row reconstructed before that one.
//!
//! The memory a build holds is charged as it takes points: a forged `/Columns` makes a row, and so
//! each PNG prior row, as long as the data, so the points sharing a row share its prior row, the
//! points stop at [`CAP`], and a spacing below the 32 KiB window is refused (overlapping windows
//! would outgrow the data).
use std::sync::Arc;

use super::flate::{self, Adler, Tail, UNREADABLE};
use super::predictor::{Predictor, PredictorKind, Unpredict};
use super::zran::{Inflater, WINDOW};
use super::{Fault, Work, charge_read, charged};
use crate::error::{Error, Warning, limit, malformed};

/// The output buffer of one round: that of `flate::inflate_with`, so `append` sees the same calls.
const BUFFER: usize = 8192;

/// A build that reaches it takes no more points; the decode goes on as without them (the gap rule
/// then drops the index unless the last point is within 2·`span` of the end).
///
///
const CAP: u64 = 16 << 20;

/// A restart point.
#[derive(Clone, Debug)]
struct Point {
    /// The output offset of the block boundary.
    out: u64,
    /// The offset in the deflate data (after the 2-byte zlib header) of the first byte not read.
    input: usize,
    /// The unread bits of the byte before `input` (0 to 7) and their value.
    bits: u8,
    value: u8,
    /// The last ≤ 32 KiB of output before `out`; empty for the stream start.
    window: Box<[u8]>,
    /// The first predicted row that starts at or after `out`.
    row: u64,
    /// PNG: the row reconstructed before `row` (empty: zeros, the stream start), one allocation
    /// shared by the points of one `row`.
    prior: Arc<[u8]>,
}

/// The restart points of one stream's data, for [`resume`]. Built by [`decode_indexed`].
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct FlateIndex {
    points: Vec<Point>,
    predictor: Option<Predictor>,
    /// The bytes of one image row in the output.
    row_bytes: usize,
    /// The bytes of one predicted row in the data (the PNG tag byte included).
    stride: u64,
    /// The whole predicted rows of the data.
    rows: u64,
    /// The predictor passed an incomplete last row (rule P, `Work::set_tail`).
    tail: bool,
}

impl FlateIndex {
    /// The whole rows the data holds.
    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// Whether an incomplete last row was passed after the whole rows (rule P).
    pub fn tail(&self) -> bool {
        self.tail
    }

    /// The memory the index holds: windows, PNG rows (a shared row once) and the points.
    pub fn bytes(&self) -> u64 {
        let mut sum = size_of::<Self>() as u64;
        let mut previous: Option<&Arc<[u8]>> = None;
        for p in &self.points {
            let shared = previous.is_some_and(|q| Arc::ptr_eq(q, &p.prior));
            let prior = if shared { 0 } else { p.prior.len() };
            sum = sum.saturating_add((size_of::<Point>() + p.window.len() + prior) as u64);
            previous = Some(&p.prior);
        }
        sum
    }

    /// The number of the first row the latest point at or before row `row` serves.
    pub fn point_row(&self, row: u64) -> u64 {
        self.point(row).map_or(0, |p| p.row)
    }

    fn point(&self, row: u64) -> Option<&Point> {
        self.points.iter().rev().find(|p| p.row <= row)
    }
}

/// Where the points of a build go, with the bytes.
trait Sink {
    fn bytes(&mut self, block: &[u8]);
    /// Takes a point; `false`: it is refused, and no more are wanted.
    fn point(&mut self, point: Point) -> bool;
}

/// [`super::decode_predicted_with`] for the chain of one `/FlateDecode` (with or without a
/// predictor) that records restart points at deflate block ends: a point at the first block end
/// at least `span` output bytes after the previous one. `append`, the result, `Work::left` and
/// `Work::fault` are those of the decode without points. The index comes with an `Ok` result
/// when the data hold a whole row of `row_bytes` and no gap between points, or after the last,
/// exceeds 2·`span`; `None` too when a predictor's row is not `row_bytes` or `span` is below the
/// 32 KiB window (no point is taken then). The points stop at [`CAP`] bytes held, never an error.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn decode_indexed(
    data: &[u8],
    predictor: Option<Predictor>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
    adler32: bool,
    row_bytes: usize,
    span: u64,
) -> Result<(Vec<Warning>, Option<FlateIndex>), Error> {
    let start = work.left;
    let mut read = 0;
    let result = decode_points(
        data, predictor, budget, work, append, adler32, row_bytes, span, &mut read,
    );
    charge_read(work, start, read);
    result
}

/// [`decode_indexed`] without the charge for `read`, the bytes of `data` up to the furthest one
/// looked at.
#[allow(clippy::too_many_arguments)]
fn decode_points(
    data: &[u8],
    predictor: Option<Predictor>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
    adler32: bool,
    row_bytes: usize,
    span: u64,
    read: &mut usize,
) -> Result<(Vec<Warning>, Option<FlateIndex>), Error> {
    let unpredict = predictor.map(|p| Unpredict::new(p, budget)).transpose()?;
    let png = predictor.is_some_and(|p| p.kind == PredictorKind::Png);
    let stride = row_bytes as u64 + u64::from(png);
    let fits = predictor.is_none_or(|p| p.row_bytes() == row_bytes as u64);
    let indexing = fits && span >= WINDOW as u64;
    let mut taker = Taker {
        append,
        unpredict,
        png,
        stride: stride.max(1),
        pushed: 0,
        points: Vec::new(),
        pending: 0,
        held: size_of::<FlateIndex>() as u64,
    };
    let single = work.partial;
    let mut warnings = Vec::new();
    let spacing = if indexing { span } else { u64::MAX };
    let result = charged(budget, work, |cap, produced| {
        let inflated = inflate_points(data, cap, &mut taker, single, adler32, spacing, read);
        *produced = usize::try_from(taker.pushed).unwrap_or(usize::MAX);
        warnings.extend(inflated?);
        Ok(())
    });
    if let Err(error) = result {
        if single && flate::data_error(&error, data) {
            work.fault = Some(Fault::Inflate);
        }
        return Err(error);
    }
    let mut tail = false;
    if let Some(unpredict) = taker.unpredict.as_mut() {
        if let Some(error) = unpredict.error.take() {
            if single && error.message == super::predictor::TAG_5 {
                work.fault = Some(Fault::PngTag);
            }
            return Err(error);
        }
        if work.tail
            && let Some(warning) = unpredict.tail(&mut taker.append)?
        {
            warnings.push(warning);
            tail = true;
        }
    }
    let rows = taker.pushed / taker.stride;
    let mut points = taker.points;
    points.retain(|p| p.row < rows);
    let gaps = points
        .windows(2)
        .filter_map(|pair| Some(pair.get(1)?.out - pair.first()?.out))
        .chain(points.last().map(|p| taker.pushed - p.out));
    let index = (indexing && rows > 0 && gaps.into_iter().all(|gap| gap <= span.saturating_mul(2)))
        .then_some(FlateIndex {
            points,
            predictor,
            row_bytes,
            stride: taker.stride,
            rows,
            tail,
        });
    Ok((warnings, index))
}

/// The sink of [`decode_indexed`]: the bytes go to the predictor or `append`, a PNG point takes
/// its prior row when the predictor completes the row before the point's first row (one copy for
/// the points of one row), and a point is taken while the bytes held stay within [`CAP`].
struct Taker<A: FnMut(&[u8])> {
    append: A,
    unpredict: Option<Unpredict>,
    png: bool,
    stride: u64,
    /// The output bytes passed on so far.
    pushed: u64,
    points: Vec<Point>,
    /// The first point whose PNG prior row is not taken yet.
    pending: usize,
    /// The bytes the index holds so far, as [`FlateIndex::bytes`] counts them: the prior rows of
    /// PNG points are charged when the point is taken, before they are copied.
    held: u64,
}

impl<A: FnMut(&[u8])> Taker<A> {
    fn push(&mut self, block: &[u8]) {
        self.pushed += block.len() as u64;
        match self.unpredict.as_mut() {
            Some(unpredict) => unpredict.push(block, &mut self.append),
            None => (self.append)(block),
        }
    }
}

impl<A: FnMut(&[u8])> Sink for Taker<A> {
    fn bytes(&mut self, mut block: &[u8]) {
        while self.png
            && let Some(row) = self.points.get(self.pending).map(|p| p.row)
        {
            let Some((head, tail)) = usize::try_from(row * self.stride - self.pushed)
                .ok()
                .and_then(|at| block.split_at_checked(at))
            else {
                break;
            };
            self.push(head);
            block = tail;
            let prior: Arc<[u8]> = match self.unpredict.as_ref() {
                Some(unpredict) if row > 0 => Arc::from(unpredict.prior()),
                _ => Arc::from([]),
            };
            while let Some(point) = self.points.get_mut(self.pending).filter(|p| p.row == row) {
                point.prior = Arc::clone(&prior);
                self.pending += 1;
            }
        }
        self.push(block);
    }

    fn point(&mut self, mut point: Point) -> bool {
        point.row = point.out.div_ceil(self.stride);
        let shared = self.points.last().is_some_and(|p| p.row == point.row);
        let prior = if self.png && point.row > 0 && !shared {
            self.stride - 1
        } else {
            0
        };
        let cost = (size_of::<Point>() + point.window.len()) as u64 + prior;
        if self.held.saturating_add(cost) > CAP {
            return false;
        }
        self.held += cost;
        self.points.push(point);
        true
    }
}

/// `flate::inflate_with` over the zlib C API, with points: the same 8192-byte output calls (a
/// call that stops at a block end goes on into the rest of the buffer), the budget test after
/// each, the bytes before a data error with `partial`, the no-progress truncation, the adler32
/// sum and the tail of `flate::finish`. A point is due `span` bytes after the previous: a call's
/// output ends there, and while one is due the inflater stops at block ends. A point the sink
/// refuses ends the points. `read` as there.
fn inflate_points(
    data: &[u8],
    budget: usize,
    sink: &mut impl Sink,
    partial: bool,
    adler32: bool,
    mut span: u64,
    read: &mut usize,
) -> Result<Vec<Warning>, Error> {
    *read = data.len().min(2);
    let Some((header, body)) = data.split_first_chunk::<2>() else {
        return Ok(vec![flate::truncated()]);
    };
    let [cmf, flg] = *header;
    if !flate::valid_header(cmf, flg) {
        return Err(malformed(UNREADABLE));
    }
    let mut inflater = Inflater::new().ok_or_else(|| malformed(UNREADABLE))?;
    let mut buffer = [0; BUFFER];
    let mut adler = Adler::default();
    let mut input = 0usize;
    let mut out = 0u64;
    let mut last = 0u64;
    let start = sink.point(Point {
        out: 0,
        input: 0,
        bits: 0,
        value: 0,
        window: Box::default(),
        row: 0,
        prior: Arc::from([]),
    });
    if !start {
        span = u64::MAX;
    }
    loop {
        let previous_in = input;
        let mut filled = 0;
        let mut end = false;
        let mut failed = false;
        loop {
            // Until a point is due, the call's output ends where it becomes due.
            let made = out + filled as u64 - last;
            let due = made >= span;
            let room = BUFFER - filled;
            let room = match usize::try_from(span - made.min(span)) {
                Ok(until) if !due => room.min(until),
                _ => room,
            };
            let rest = body.get(input..).ok_or_else(|| malformed(UNREADABLE))?;
            let space = buffer
                .get_mut(filled..filled + room)
                .ok_or_else(|| malformed(UNREADABLE))?;
            let step = inflater.run(rest, space, due);
            input += step.used;
            *read = 2 + input;
            filled += step.wrote;
            if step.failed {
                failed = true;
                break;
            }
            if step.end {
                end = true;
                break;
            }
            if due && step.block_end {
                let value = match step.bits {
                    0 => 0,
                    bits => input
                        .checked_sub(1)
                        .and_then(|at| body.get(at))
                        .map_or(0, |byte| byte >> (8 - bits)),
                };
                let window = inflater.window().ok_or_else(|| malformed(UNREADABLE))?;
                last = out + filled as u64;
                let taken = sink.point(Point {
                    out: last,
                    input,
                    bits: step.bits,
                    value,
                    window: window.into_boxed_slice(),
                    row: 0,
                    prior: Arc::from([]),
                });
                if !taken {
                    span = u64::MAX;
                }
            }
            if filled == BUFFER || (step.used == 0 && step.wrote == 0) {
                break;
            }
        }
        let total = out + filled as u64;
        let block = buffer.get(..filled).ok_or_else(|| malformed(UNREADABLE))?;
        if failed {
            if partial {
                // Over the budget the limit is reported, as for whole data.
                if total > budget as u64 {
                    return Err(limit("FlateDecode budget exceeded"));
                }
                sink.bytes(block);
            }
            return Err(malformed(UNREADABLE));
        }
        if total > budget as u64 {
            return Err(limit("FlateDecode budget exceeded"));
        }
        adler.update(block);
        sink.bytes(block);
        out = total;
        if end {
            let rest = body.get(input..).ok_or_else(|| malformed(UNREADABLE))?;
            let sum = adler.value().to_be_bytes();
            return flate::finish(rest, sum, Tail::Padded, adler32, read);
        }
        if input == previous_in && filled == 0 {
            return Ok(vec![flate::truncated()]);
        }
    }
}

/// The rows of `data` (the stream's whole zlib data, as indexed) from row `from` on, inflated
/// from the latest point at or before it: whole rows of the index's row bytes, numbered from
/// `from`, until `row` answers `false` or the whole rows end. An error is a data error: the
/// decode that built the index read the data whole.
#[doc(hidden)]
pub fn resume(
    data: &[u8],
    index: &FlateIndex,
    from: u64,
    mut row: impl FnMut(u64, &[u8]) -> bool,
) -> Result<(), Error> {
    let body = data.get(2..).ok_or_else(|| malformed(UNREADABLE))?;
    let point = index.point(from).ok_or_else(|| malformed(UNREADABLE))?;
    let mut inflater = Inflater::new().ok_or_else(|| malformed(UNREADABLE))?;
    inflater
        .restart(point.bits, point.value, &point.window)
        .ok_or_else(|| malformed(UNREADABLE))?;
    let mut unpredict = index
        .predictor
        .map(|p| Unpredict::resume(p, &point.prior))
        .transpose()?;
    // The bytes before the point's first row, then the rows before `from`: skipped, except that
    // a PNG predictor reconstructs them (each row reads the one before).
    let mut skip = point.row * index.stride - point.out;
    if unpredict.is_none() {
        skip += (from - point.row) * index.stride;
    }
    let mut y = if unpredict.is_none() { from } else { point.row };
    let mut go = true;
    let mut partial: Vec<u8> = Vec::new();
    let mut input = point.input;
    let mut buffer = [0; BUFFER];
    while go && y < index.rows {
        let rest = body.get(input..).ok_or_else(|| malformed(UNREADABLE))?;
        let step = inflater.run(rest, &mut buffer, false);
        if step.failed {
            return Err(malformed(UNREADABLE));
        }
        input += step.used;
        let mut block = buffer.get(..step.wrote).unwrap_or_default();
        let dropped = skip.min(block.len() as u64);
        skip -= dropped;
        block = block.get(dropped as usize..).unwrap_or_default();
        match unpredict.as_mut() {
            Some(unpredict) => {
                unpredict.push(block, &mut |bytes: &[u8]| {
                    if go && y >= from && y < index.rows {
                        go = row(y, bytes);
                    }
                    y += 1;
                });
                if let Some(error) = unpredict.error.take() {
                    return Err(error);
                }
            }
            None => {
                while go && y < index.rows && !block.is_empty() {
                    let take = (index.row_bytes - partial.len()).min(block.len());
                    let (head, tail) = block.split_at(take);
                    block = tail;
                    if partial.is_empty() && take == index.row_bytes {
                        go = row(y, head);
                    } else {
                        partial.extend_from_slice(head);
                        if partial.len() < index.row_bytes {
                            continue;
                        }
                        go = row(y, &partial);
                        partial.clear();
                    }
                    y += 1;
                }
            }
        }
        if step.end || (step.used == 0 && step.wrote == 0) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
