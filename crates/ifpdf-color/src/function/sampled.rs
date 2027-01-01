//! Type 0 — sampled (§3.1, F5).
use super::{
    Broken, CALL, Function, Kind, MAX_DIMENSION, NODE, Node, Purse, Quirks, Reader, clamp, product,
};
use crate::Error;
use std::sync::OnceLock;

/// Allowed `/BitsPerSample` (§3.1).
const BITS: [u8; 8] = [1, 2, 4, 8, 12, 16, 24, 32];

/// Inputs at which the working arrays of the computation are on the stack (all: inputs not more
/// than `MAX_DIMENSION`).
const SMALL: usize = MAX_DIMENSION;

/// Inputs up to which `/Order 1` reads the nodes of its cell once for all outputs
/// ([`Sampled::cell`]): 2^4 corners on the stack.
const CELL: usize = 4;

/// Interpolate(x, Domain, Encode) of ISO 32000-2 7.10.2 in `f32`; in `f64` where the width of the
/// domain or the result is no finite `f32`: the standard bounds no `/Domain`. Not a number for a
/// domain of one point.
#[inline]
fn interpolate(x: f32, (d0, d1): (f32, f32), (e0, e1): (f32, f32)) -> f32 {
    let e = (x - d0) * (e1 - e0) / (d1 - d0) + e0;
    if e.is_finite() && (d1 - d0).is_finite() {
        return e;
    }
    let [x, d0, d1, e0, e1] = [x, d0, d1, e0, e1].map(f64::from);
    ((x - d0) * (e1 - e0) / (d1 - d0) + e0) as f32
}

#[derive(Debug)]
pub(super) struct Sampled {
    size: Vec<u32>,
    bits: u8,
    /// Reads per sample ([`Sampled::sample`]): bytes when the width is a multiple of 8, otherwise
    /// bits. One multiplier for the `cost` of the computation, the work of the `Order 3` node check
    /// and the work of the monotonicity question ([`Sampled::monotonic_work`]).
    reads: u8,
    cubic: bool,
    /// `/Encode`: 2·m numbers (by default [0, Size − 1]).
    encode: Vec<f32>,
    /// `/Encode` is given and not equal to the default.
    encode_given: bool,
    /// `/Decode`: 2·n numbers (by default `/Range`).
    decode: Vec<f32>,
    /// `/Range`: 2·n numbers.
    range: Vec<f32>,
    outputs: usize,
    /// Samples packed most significant bits first; the first dimension changes fastest.
    data: Vec<u8>,
    /// The markup for monotonicity ([`Marks`]) — lazily, at the first request; `None` — the markup
    /// did not fit into the remainder of the page-wide limit ([`crate::Converter::monotonic`]): the
    /// answer 'unknown'. It is not part of the function memory estimate; the colour path does not
    /// build it.
    ///
    marks: OnceLock<Option<Marks>>,
}

/// The markup of a sampled function with one input for monotonicity: a request — by binary search,
/// without walking the samples.
#[derive(Debug)]
enum Marks {
    /// `/Order 1`, not more than 8 outputs: the breaks of each output — pairs `(k, p)`, where step
    /// k (from node k − 1 to node k) goes in a different direction than the previous nonzero step
    /// p. In increasing k; p grows too (p ≥ k of the previous pair).
    Turns(Vec<Vec<(u32, u32)>>),
    /// The 'lattice': the cells where the direction is unknown for at least one output (in
    /// increasing order), and the blocks of each output.
    Lattice {
        unknown: Vec<u32>,
        blocks: Vec<Vec<Block>>,
    },
}

/// A block of the 'lattice' for an output: cells `first…=last` in a row, all growing (`up`) or all
/// decreasing; `other` — the number of the first next block of the other direction (or the number
/// of blocks).
#[derive(Clone, Copy, Debug)]
struct Block {
    first: u32,
    last: u32,
    other: u32,
    up: bool,
}

/// The direction of a cell for an output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Way {
    Flat,
    Up,
    Down,
    Unknown,
}

pub(super) fn parse<P: Purse>(
    reader: &mut Reader<'_, P>,
    node: &Node,
    mut base: Function,
) -> Result<Result<Function, Broken>, Error> {
    let Some(range) = base.range.clone() else {
        return Ok(Err(Broken("type 0 function has no /Range")));
    };
    let outputs = range.len() / 2;
    let inputs = base.inputs;
    let Some(size_node) = reader.key(node, b"Size")? else {
        return Ok(Err(Broken("no /Size")));
    };
    if size_node.len() != inputs {
        return Ok(Err(Broken(
            "length of /Size does not match the number of inputs",
        )));
    }
    let mut size = Vec::with_capacity(inputs);
    for index in 0..inputs {
        match reader
            .item(&size_node, index)?
            .as_ref()
            .and_then(Node::object)
        {
            Some(ifpdf_model::Object::Int(value))
                if *value > 0 && *value <= i64::from(u32::MAX) =>
            {
                size.push(*value as u32)
            }
            _ => return Ok(Err(Broken("/Size is not positive integers"))),
        }
    }
    let bits = match reader.integer(node, b"BitsPerSample")? {
        Some(Some(bits)) if BITS.iter().any(|&b| i64::from(b) == bits) => bits as u8,
        _ => return Ok(Err(Broken("invalid /BitsPerSample"))),
    };
    let declared_cubic = match reader.integer(node, b"Order")? {
        None | Some(Some(1)) => false,
        Some(Some(3)) => true,
        _ => return Ok(Err(Broken("/Order is neither 1 nor 3"))),
    };
    // ISO 32000-1 §7.10.2: with `/Size` less than 4 `/Order 3` does not apply. Unambiguous — when
    // it is less than 4 for all inputs: linear; gs counts a cubic, and where it differs from a
    // straight line (there is an input with `/Size` 3) — the oddity `ORDER3_SMALL`. Less than 4 for
    // only some inputs — two readings (does not apply at all or only on these inputs): as gs, a
    // cubic over all inputs, the oddity `ORDER3_MIXED`.
    //
    let small = size.iter().filter(|&&s| s < 4).count();
    let cubic = declared_cubic && small < size.len();
    if declared_cubic && !cubic && size.iter().any(|&s| s >= 3) {
        base.quirks |= Quirks::ORDER3_SMALL;
    }
    if cubic && small > 0 {
        base.quirks |= Quirks::ORDER3_MIXED;
    }
    let default_encode: Vec<f32> = size.iter().flat_map(|&s| [0.0, (s - 1) as f32]).collect();
    let (encode, encode_given) = match reader.numbers(node, b"Encode")? {
        None => (default_encode.clone(), false),
        Some(Some(encode)) if encode.len() == 2 * inputs => {
            let given = encode != default_encode;
            (encode, given)
        }
        Some(_) => return Ok(Err(Broken("invalid /Encode"))),
    };
    let decode = match reader.numbers(node, b"Decode")? {
        None => range.clone(),
        Some(Some(decode)) if decode.len() == 2 * outputs => decode,
        Some(_) => return Ok(Err(Broken("invalid /Decode"))),
    };
    if outputs > MAX_DIMENSION {
        return Ok(Err(Broken("more than 64 outputs")));
    }
    // Bytes needed: ⌊n·bps·∏Size / 8⌋ — the gs check (§3.1); ⌈…⌉ is read.
    let bits_total = product(
        size.iter()
            .map(|&s| u64::from(s))
            .chain([outputs as u64, u64::from(bits)]),
    );
    let Some(bits_total) = bits_total else {
        return Err(Error::Limit {
            what: "function_bytes",
            need: u64::MAX,
            limit: reader.limits.function_bytes as u64,
        });
    };
    let floor = bits_total / 8;
    let ceil = bits_total.div_ceil(8);
    if ceil > reader.limits.function_bytes as u64 {
        return Err(Error::Limit {
            what: "function_bytes",
            need: ceil,
            limit: reader.limits.function_bytes as u64,
        });
    }
    let data = reader.decode(node, ceil as usize, "function_bytes")?;
    if (data.len() as u64) < floor {
        return Ok(Err(Broken("type 0 data is less than needed")));
    }
    if cubic && encode_given {
        base.quirks |= Quirks::ORDER3_ENCODE;
    }
    // The work of the computation: for each output its own walk over 2^m nodes (4^m for `/Order
    // 3`), in each — a sample read: by a byte when the width is a multiple of 8, otherwise by a
    // bit ([`Sampled::sample`]). The estimate — by the declared `/Order` (with a margin at `/Size`
    // < 4). An input of size 1 has the phase 0, which has no second node, or a position that is
    // not a number, with which `eval` walks no nodes at all.
    let wide = size.iter().filter(|&&s| s > 1).count();
    let shift = if declared_cubic { 2 * wide } else { wide };
    let nodes = if shift >= 64 { u64::MAX } else { 1u64 << shift };
    let reads = reads_per_sample(bits);
    base.cost = nodes
        .saturating_mul(outputs as u64)
        .saturating_mul(u64::from(reads) + NODE)
        .saturating_add(CALL);
    base.outputs = outputs;
    let sampled = Sampled {
        size,
        bits,
        reads,
        cubic,
        encode,
        encode_given,
        decode,
        range,
        outputs,
        data,
        marks: OnceLock::new(),
    };
    // A node after `/Decode` outside `/Range` for a cubic — by the standard, gs differently
    // (`ORDER3_DECODE`). The enumeration of samples — at the first computation, its work (sample
    // reads for the outputs where the `/Decode` interval is wider than `/Range`) — in `cost`
    // before it.
    if cubic {
        let nodes = product(sampled.size.iter().map(|&s| u64::from(s))).unwrap_or(u64::MAX);
        let wide = (0..outputs).filter(|&j| sampled.decode_wider(j)).count() as u64;
        base.scan = nodes
            .saturating_mul(wide)
            .saturating_mul(u64::from(reads) + NODE);
    }
    base.memory = sampled.data.capacity()
        + 4 * (sampled.size.len()
            + sampled.encode.len()
            + sampled.decode.len()
            + sampled.range.len());
    base.kind = Kind::Sampled(sampled);
    Ok(Ok(base))
}

/// Reads per sample [`Sampled::sample`]: by a byte when the width is a multiple of 8, otherwise by
/// a bit.
fn reads_per_sample(bits: u8) -> u8 {
    if bits.is_multiple_of(8) {
        bits / 8
    } else {
        bits
    }
}

impl Sampled {
    /// The raw sample j at the node `node` (the linear node number) as float: integers as float
    /// (§3.1 item 5); reads — [`reads_per_sample`]. Bytes beyond the end of the data are zeros.
    fn sample(&self, node: u64, j: usize) -> f32 {
        let bits = u64::from(self.bits);
        let position = (node * self.outputs as u64 + j as u64) * bits;
        let byte = |at: u64| -> u64 {
            usize::try_from(at)
                .ok()
                .and_then(|at| self.data.get(at))
                .copied()
                .map_or(0, u64::from)
        };
        let value = if bits == 8 {
            byte(position / 8)
        } else if bits % 8 == 0 {
            (0..bits / 8).fold(0u64, |acc, k| (acc << 8) | byte(position / 8 + k))
        } else {
            (0..bits).fold(0u64, |acc, bit| {
                let at = position + bit;
                (acc << 1) | ((byte(at / 8) >> (7 - at % 8)) & 1)
            })
        };
        value as f32
    }

    /// The `/Decode` interval of output `j` goes beyond `/Range`: only for such outputs the nodes
    /// are checked for `ORDER3_DECODE`.
    fn decode_wider(&self, j: usize) -> bool {
        let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
        let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
        let r0 = self.range.get(2 * j).copied().unwrap_or(0.0);
        let r1 = self.range.get(2 * j + 1).copied().unwrap_or(0.0);
        !(d0.min(d1) >= r0 && d0.max(d1) <= r1)
    }

    /// There is a node whose value after `/Decode` (as [`Self::decoded`], before clamping) is
    /// outside `/Range` (the oddity `ORDER3_DECODE`): the enumeration of samples — only for the
    /// outputs where the `/Decode` interval goes beyond `/Range` ([`Self::decode_wider`]). Called
    /// at the first computation of the function; the work — in `cost` (`Function::cost`).
    pub(super) fn node_outside_range(&self) -> bool {
        let nodes = self
            .size
            .iter()
            .fold(1u64, |acc, &s| acc.saturating_mul(u64::from(s)));
        let max = ((1u64 << self.bits) - 1) as f64;
        (0..self.outputs).any(|j| {
            if !self.decode_wider(j) {
                return false;
            }
            let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
            let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
            let r0 = f64::from(self.range.get(2 * j).copied().unwrap_or(0.0));
            let r1 = f64::from(self.range.get(2 * j + 1).copied().unwrap_or(0.0));
            (0..nodes).any(|node| {
                let v = f64::from(self.sample(node, j)) * f64::from(d1 - d0) / max + f64::from(d0);
                v < r0 || v > r1
            })
        })
    }

    /// Decoding (§3.1 item 6): v = s·f32(D₁ − D₀)/(2^bps − 1) + D₀ in double, clamping into
    /// `/Range` — also in double.
    fn decoded(&self, s: f32, j: usize) -> f64 {
        let d0 = self.decode.get(2 * j).copied().unwrap_or(0.0);
        let d1 = self.decode.get(2 * j + 1).copied().unwrap_or(0.0);
        let max = ((1u64 << self.bits) - 1) as f64;
        let v = f64::from(s) * f64::from(d1 - d0) / max + f64::from(d0);
        let r0 = f64::from(self.range.get(2 * j).copied().unwrap_or(0.0));
        let r1 = f64::from(self.range.get(2 * j + 1).copied().unwrap_or(0.0));
        if v < r0 {
            r0
        } else if v > r1 {
            r1
        } else {
            v
        }
    }

    pub(super) fn eval(
        &self,
        domain: &[f32],
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), super::Fault> {
        let m = self.size.len();
        // Working arrays on the stack up to `SMALL` inputs, otherwise on the heap: without
        // allocations for the computation of an ordinary function. Up to [`CELL`] inputs the
        // arrays are of that length: the `SMALL` ones are not zeroed per call.
        //
        let mut cell: ([f32; CELL], [u64; CELL], [f32; CELL], [u64; CELL]);
        let mut small: ([f32; SMALL], [u64; SMALL], [f32; SMALL], [u64; SMALL]);
        let mut large: (Vec<f32>, Vec<u64>, Vec<f32>, Vec<u64>);
        let (position, index, phase, strides): (&mut [f32], &mut [u64], &mut [f32], &mut [u64]) =
            if m <= CELL {
                cell = ([0f32; CELL], [0u64; CELL], [0f32; CELL], [0u64; CELL]);
                (
                    cell.0.get_mut(..m).unwrap_or_default(),
                    cell.1.get_mut(..m).unwrap_or_default(),
                    cell.2.get_mut(..m).unwrap_or_default(),
                    cell.3.get_mut(..m).unwrap_or_default(),
                )
            } else if m <= SMALL {
                small = ([0f32; SMALL], [0u64; SMALL], [0f32; SMALL], [0u64; SMALL]);
                (
                    small.0.get_mut(..m).unwrap_or_default(),
                    small.1.get_mut(..m).unwrap_or_default(),
                    small.2.get_mut(..m).unwrap_or_default(),
                    small.3.get_mut(..m).unwrap_or_default(),
                )
            } else {
                large = (vec![0.0; m], vec![0; m], vec![0.0; m], vec![0; m]);
                (&mut large.0, &mut large.1, &mut large.2, &mut large.3)
            };
        // The position for each input in float (§3.1 items 1–4). `/Encode` acts with `/Order 3` too
        // (S1, ISO 32000-1 §7.10.2: eᵢ = Interpolate(xᵢ′, Domain, Encode) at any `/Order`); gs does
        // not take it into account there (§10 F07) — the oddity `ORDER3_ENCODE`.
        for (d, &size) in self.size.iter().enumerate() {
            let e = self.place(domain, input.get(d).copied().unwrap_or(f32::NAN), d, size);
            if let Some(slot) = position.get_mut(d) {
                *slot = e;
            }
        }
        // A position that is not a number (a `/Domain` of one point) makes every output one: each
        // later step multiplies by its phase or by weights of it. The walk would take both branches
        // of that input, and a `/Size` of 1 is not in the price.
        if position.iter().any(|e| e.is_nan()) {
            output
                .iter_mut()
                .take(self.outputs)
                .for_each(|out| *out = f32::NAN);
            return Ok(());
        }
        if self.cubic && m == 2 {
            self.cubic_pair(position, output);
        } else if self.cubic {
            // Interpolation over the raw samples, `Decode` and clamping into `/Range` — after it.
            //
            self.strides(strides);
            for j in 0..self.outputs {
                let s = self.cubic_node(position, strides, 0, 0, j);
                let value = self.decoded(s, j);
                if let Some(out) = output.get_mut(j) {
                    *out = value as f32;
                }
            }
        } else {
            for ((&e, i), phi) in position.iter().zip(index.iter_mut()).zip(phase.iter_mut()) {
                *i = e.floor() as u64;
                *phi = e - *i as f32;
            }
            if m == 2 {
                self.pair(index, phase, output);
            } else if m <= CELL {
                self.strides(strides);
                self.cell(index, phase, strides, output);
            } else {
                self.strides(strides);
                for j in 0..self.outputs {
                    let s = self.linear(index, phase, strides, 0, 0, j);
                    let value = self.decoded(s, j);
                    if let Some(out) = output.get_mut(j) {
                        *out = value as f32;
                    }
                }
            }
        }
        Ok(())
    }

    /// The position of the input `x` among the `size` samples of the dimension `d` (§3.1 items
    /// 1–4).
    #[inline]
    fn place(&self, domain: &[f32], x: f32, d: usize, size: u32) -> f32 {
        let x = clamp(x, domain, d);
        let d0 = domain.get(2 * d).copied().unwrap_or(0.0);
        let d1 = domain.get(2 * d + 1).copied().unwrap_or(0.0);
        let top = (size - 1) as f32;
        if self.encode_given || !self.cubic {
            let a0 = self.encode.get(2 * d).copied().unwrap_or(0.0);
            let a1 = self.encode.get(2 * d + 1).copied().unwrap_or(0.0);
            let e = interpolate(x, (d0, d1), (a0, a1));
            if e < 0.0 {
                0.0
            } else if e >= top {
                top
            } else {
                e
            }
        } else {
            interpolate(x, (d0, d1), (0.0, top))
        }
    }

    /// [`super::Function::extent`] of the table: `None` for no output known. Linear with one
    /// input: the ends of the interval and every sample between them. With more inputs every
    /// sample, and only where the interval is the whole domain. Cubic: only an output whose samples
    /// are all equal, for the curve can pass beyond them.
    pub(super) fn extent(
        &self,
        domain: &[f32],
        interval: &[[f32; 2]],
        steps: &mut u64,
    ) -> Option<Vec<Option<[f32; 2]>>> {
        // Past the data every sample is 0 ([`Self::sample`]): one node there stands for the rest.
        let held = (self.data.len() as u64 * 8)
            .div_ceil((self.outputs as u64 * u64::from(self.bits)).max(1));
        let nodes = product(self.size.iter().map(|&size| u64::from(size)))?;
        let mut out: Vec<Option<[f32; 2]>> = vec![None; self.outputs];
        let (from, to) = match (interval, self.size.as_slice()) {
            ([[a, b]], [size]) if !self.cubic => {
                let (p, q) = (
                    self.place(domain, *a, 0, *size),
                    self.place(domain, *b, 0, *size),
                );
                if !p.is_finite() || !q.is_finite() {
                    return None;
                }
                let mut value = vec![0f32; self.outputs];
                for x in [*a, *b] {
                    self.eval(domain, &[x], &mut value).ok()?;
                    super::join(&mut out, &value);
                }
                (p.min(q).ceil() as u64, p.max(q).floor() as u64)
            }
            _ => {
                let whole = interval.iter().enumerate().all(|(d, [a, b])| {
                    let (lo, hi) = (domain.get(2 * d), domain.get(2 * d + 1));
                    lo.is_some_and(|lo| a <= lo) && hi.is_some_and(|hi| b >= hi)
                });
                if !whole && !self.cubic {
                    return None;
                }
                (0, nodes.saturating_sub(1))
            }
        };
        let last = to.min(held).min(nodes.saturating_sub(1));
        if from <= last {
            let work = (last - from + 1)
                .saturating_mul(self.outputs as u64)
                .saturating_mul(u64::from(self.reads));
            *steps = steps.checked_sub(work)?;
            let mut value = vec![0f32; self.outputs];
            for node in from..=last {
                for (j, slot) in value.iter_mut().enumerate() {
                    let raw = self.sample(node, j);
                    let differs = self.cubic && raw != self.sample(0, j);
                    *slot = if differs {
                        f32::NAN
                    } else {
                        self.decoded(raw, j) as f32
                    };
                }
                super::join(&mut out, &value);
            }
        } else if from <= to {
            // Every node of the interval lies past the data.
            let zero: Vec<f32> = (0..self.outputs)
                .map(|j| self.decoded(0.0, j) as f32)
                .collect();
            super::join(&mut out, &zero);
        }
        if self.cubic {
            for slot in &mut out {
                *slot = slot.filter(|[lo, hi]| lo == hi);
            }
        }
        Some(out)
    }

    /// Sound check that `eval` cannot fault and always yields finite outputs for any finite input:
    /// `domain` has positive finite width on every dimension, position scaling and
    /// `/Decode`/`/Range` differences do not overflow or produce `NaN`.
    pub(super) fn fault_free(&self, domain: &[f32]) -> bool {
        let m = self.size.len();
        if domain.len() < 2 * m
            || self.encode.len() < 2 * m
            || self.decode.len() < 2 * self.outputs
            || self.range.len() < 2 * self.outputs
        {
            return false;
        }
        for (d, &size) in self.size.iter().enumerate() {
            let (Some(&d0), Some(&d1)) = (domain.get(2 * d), domain.get(2 * d + 1)) else {
                return false;
            };
            let span = d1 - d0;
            if !d0.is_finite() || !d1.is_finite() || span <= 0.0 || !span.is_finite() {
                return false;
            }
            if self.encode_given || !self.cubic {
                let (Some(&a0), Some(&a1)) = (self.encode.get(2 * d), self.encode.get(2 * d + 1))
                else {
                    return false;
                };
                let enc_span = a1 - a0;
                if !a0.is_finite()
                    || !a1.is_finite()
                    || !enc_span.is_finite()
                    || !(span * enc_span).is_finite()
                {
                    return false;
                }
            } else if !(span * ((size - 1) as f32)).is_finite() {
                return false;
            }
        }
        for j in 0..self.outputs {
            let (Some(&dec0), Some(&dec1), Some(&r0), Some(&r1)) = (
                self.decode.get(2 * j),
                self.decode.get(2 * j + 1),
                self.range.get(2 * j),
                self.range.get(2 * j + 1),
            ) else {
                return false;
            };
            if !dec0.is_finite()
                || !dec1.is_finite()
                || !(dec1 - dec0).is_finite()
                || !r0.is_finite()
                || !r1.is_finite()
            {
                return false;
            }
        }
        true
    }

    /// [`Sampled::cubic_node`] of every output for two inputs: its recursion written out. Per input
    /// once per call: the nodes of its level with the clamp and its step ([`Sampled::cubic_axis`]);
    /// per output: the inner level along the second input at each node of the first, each rounded to
    /// `f32`, then the outer level, then [`Sampled::decoded`]. The same nodes, samples, expressions
    /// and roundings, so the same values.
    fn cubic_pair(&self, position: &[f32], output: &mut [f32]) {
        let (outer, first) = self.cubic_axis(position, 0);
        let (inner, second) = self.cubic_axis(position, 1);
        // The stride of the first input is 1, of the second the size of the first.
        let stride = self.size.first().copied().map_or(1, u64::from);
        let mut nodes = [[0u64; 4]; 4];
        for (row, &k0) in nodes.iter_mut().zip(&outer).take(first.count()) {
            for (node, &k1) in row.iter_mut().zip(&inner).take(second.count()) {
                *node = k0 + k1 * stride;
            }
        }
        for j in 0..self.outputs {
            let mut along = [0f32; 4];
            for (value, row) in along.iter_mut().zip(&nodes).take(first.count()) {
                let mut f = [0f32; 4];
                for (sample, &node) in f.iter_mut().zip(row).take(second.count()) {
                    *sample = self.sample(node, j);
                }
                *value = second.apply(f);
            }
            let value = self.decoded(first.apply(along), j);
            if let Some(out) = output.get_mut(j) {
                *out = value as f32;
            }
        }
    }

    /// One level of [`Sampled::cubic_node`] at input `d` without its samples: the node indices it
    /// reads along `d` (clamped into `/Size`) and the step that combines their values.
    fn cubic_axis(&self, position: &[f32], d: usize) -> ([u64; 4], Step) {
        let size = i64::from(self.size.get(d).copied().unwrap_or(1));
        let e = position.get(d).copied().unwrap_or(0.0);
        let i = e.floor() as i64;
        let phi = e - i as f32;
        let at = |k: i64| -> u64 { k.clamp(0, size - 1) as u64 };
        if phi == 0.0 {
            return ([at(i), 0, 0, 0], Step::Node);
        }
        if size == 2 {
            return ([at(0), at(1), 0, 0], Step::Line(phi));
        }
        let (k, x) = if i == 0 {
            ([at(0), at(0), at(1), at(2)], phi + 1.0)
        } else if i == size - 2 {
            ([at(i + 1), at(i + 1), at(i), at(i - 1)], 2.0 - phi)
        } else {
            ([at(i - 1), at(i), at(i + 1), at(i + 2)], phi + 1.0)
        };
        (k, Step::Keys(keys_weights(f64::from(x))))
    }

    /// [`Sampled::linear`] of every output for two inputs: its recursion written out, the same
    /// nodes, samples and roundings.
    fn pair(&self, index: &[u64], phase: &[f32], output: &mut [f32]) {
        let i0 = index.first().copied().unwrap_or(0);
        let i1 = index.get(1).copied().unwrap_or(0);
        let p0 = phase.first().copied().unwrap_or(0.0);
        let p1 = phase.get(1).copied().unwrap_or(0.0);
        // The stride of the first input is 1, of the second the size of the first.
        let stride = self.size.first().copied().map_or(1, u64::from);
        let along = |base: u64, j: usize| -> f32 {
            let t0 = self.sample(base + i1 * stride, j);
            if p1 == 0.0 {
                return t0;
            }
            let t1 = self.sample(base + (i1 + 1) * stride, j);
            (t1 - t0).mul_add(p1, t0)
        };
        for j in 0..self.outputs {
            let s0 = along(i0, j);
            let s = if p0 == 0.0 {
                s0
            } else {
                let s1 = along(i0 + 1, j);
                (s1 - s0).mul_add(p0, s0)
            };
            let value = self.decoded(s, j);
            if let Some(out) = output.get_mut(j) {
                *out = value as f32;
            }
        }
    }

    /// [`Sampled::linear`] of every output for at most [`CELL`] inputs: the nodes of the cell
    /// once, then per output the steps of the recursion in its order: the last input first, a
    /// dimension with φ = 0 keeps s₀ and reads no s₁, s₀ + (s₁ − s₀)·φ in one rounding. The same
    /// nodes, samples and roundings, so the same values.
    fn cell(&self, index: &[u64], phase: &[f32], strides: &[u64], output: &mut [f32]) {
        let m = index.len().min(CELL);
        // The corners `b` whose bits are inputs with φ ≠ 0: the leaves the recursion reads.
        let live = phase
            .iter()
            .take(m)
            .enumerate()
            .fold(
                0usize,
                |acc, (d, &phi)| if phi == 0.0 { acc } else { acc | (1 << d) },
            );
        let corners = 1usize << m;
        let mut nodes = [0u64; 1 << CELL];
        for (b, node) in nodes.iter_mut().enumerate().take(corners) {
            if b & !live != 0 {
                continue;
            }
            *node = (0..m).fold(0u64, |base, d| {
                let i = index.get(d).copied().unwrap_or(0) + ((b >> d) & 1) as u64;
                base + i * strides.get(d).copied().unwrap_or(0)
            });
        }
        let mut values = [0f32; 1 << CELL];
        for j in 0..self.outputs {
            for (b, (value, &node)) in values.iter_mut().zip(&nodes).enumerate().take(corners) {
                if b & !live == 0 {
                    *value = self.sample(node, j);
                }
            }
            for d in (0..m).rev() {
                let phi = phase.get(d).copied().unwrap_or(0.0);
                if phi == 0.0 {
                    continue;
                }
                for b in 0..(1usize << d) {
                    if b & !live != 0 {
                        continue;
                    }
                    let s0 = values.get(b).copied().unwrap_or(0.0);
                    let s1 = values.get(b | (1 << d)).copied().unwrap_or(0.0);
                    if let Some(slot) = values.get_mut(b) {
                        *slot = (s1 - s0).mul_add(phi, s0);
                    }
                }
            }
            let value = self.decoded(values.first().copied().unwrap_or(0.0), j);
            if let Some(out) = output.get_mut(j) {
                *out = value as f32;
            }
        }
    }

    /// The node step along each dimension: the product of the `/Size` of the lower ones. Once per
    /// computation: at every node of the recursion it was a factor of the inputs in its price.
    ///
    fn strides(&self, strides: &mut [u64]) {
        let mut step = 1u64;
        for (slot, &size) in strides.iter_mut().zip(&self.size) {
            *slot = step;
            step = step.saturating_mul(u64::from(size));
        }
    }

    /// `/Order 1` (§3.1 item 5): first along the last input, the first — last; a dimension with φ =
    /// 0 is skipped; s₀ + (s₁ − s₀)·φ — one rounding (the reference FMA).
    fn linear(
        &self,
        index: &[u64],
        phase: &[f32],
        strides: &[u64],
        d: usize,
        base: u64,
        j: usize,
    ) -> f32 {
        if d == index.len() {
            return self.sample(base, j);
        }
        let i = index.get(d).copied().unwrap_or(0);
        let stride = strides.get(d).copied().unwrap_or(0);
        let s0 = self.linear(index, phase, strides, d + 1, base + i * stride, j);
        let phi = phase.get(d).copied().unwrap_or(0.0);
        if phi == 0.0 {
            return s0;
        }
        let s1 = self.linear(index, phase, strides, d + 1, base + (i + 1) * stride, j);
        (s1 - s0).mul_add(phi, s0)
    }

    /// `/Order 3`: dimensions from the first (outer); at each level — the raw samples as `f32`,
    /// the level result — `f32`; `φ = 0` — without interpolation; `/Size 2` (occurs only for some
    /// inputs, [`Quirks::ORDER3_MIXED`]) — a straight line in `f32`; otherwise the Keys cubic `a =
    /// −0.5` ([`keys`]) at the point `φ + 1` by (s₋₁, s₀, s₁, s₂), for the first cell — (s₀, s₀,
    /// s₁, s₂), for the last — at the point `2 − φ` by (s₁, s₁, s₀, s₋₁).
    ///
    fn cubic_node(&self, position: &[f32], strides: &[u64], d: usize, base: u64, j: usize) -> f32 {
        if d == position.len() {
            return self.sample(base, j);
        }
        let size = i64::from(self.size.get(d).copied().unwrap_or(1));
        let e = position.get(d).copied().unwrap_or(0.0);
        let i = e.floor() as i64;
        let phi = e - i as f32;
        let stride = strides.get(d).copied().unwrap_or(0);
        let at = |k: i64| -> f32 {
            let k = k.clamp(0, size - 1) as u64;
            self.cubic_node(position, strides, d + 1, base + k * stride, j)
        };
        if phi == 0.0 {
            return at(i);
        }
        if size == 2 {
            let (s0, s1) = (at(0), at(1));
            // One rounding, as for `/Order 1` (the reference FMA; here — to be measured).
            return (s1 - s0).mul_add(phi, s0);
        }
        let (f, x) = if i == 0 {
            ([at(0), at(0), at(1), at(2)], phi + 1.0)
        } else if i == size - 2 {
            ([at(i + 1), at(i + 1), at(i), at(i - 1)], 2.0 - phi)
        } else {
            ([at(i - 1), at(i), at(i + 1), at(i + 2)], phi + 1.0)
        };
        keys(f.map(f64::from), f64::from(x)) as f32
    }
}

impl Sampled {
    /// The 'lattice' rule: `/Order 3`, several inputs or more than 8 outputs.
    pub(super) fn lattice(&self) -> bool {
        self.cubic || self.size.len() != 1 || self.outputs > 8
    }

    /// Monotonicity on a segment `a` → `b`: one input — by the markup ([`Marks`]; without it —
    /// unknown), `/Order 1` and not more than 8 outputs — by the samples of whole cells, the
    /// 'lattice' — by cells (§21.7 item 3); two `/Order 1` inputs (kind F1) — §22.1 items 2–6
    /// ([`Self::two_inputs`]); others with several inputs — unknown for all.
    ///
    pub(super) fn monotonic(
        &self,
        domain: &[f32],
        a: &[f32],
        b: &[f32],
        budget: &mut usize,
        decided: &mut bool,
    ) -> Result<super::Monotonic, super::Fault> {
        let m = self.size.len();
        let cells = self.windows(domain, a, b);
        if let ([x, y], false) = (&cells[..], self.cubic) {
            return Ok(self.two_inputs(*x, *y));
        }
        let [(w0, w1)] = cells[..] else {
            // Several inputs — a 'lattice' (types 1, 4–7, part 3): 'unknown' for all.
            return Ok(if m >= 32 { u32::MAX } else { (1u32 << m) - 1 });
        };
        let Some(marks) = self.marks(budget, decided) else {
            return Ok(1);
        };
        Ok(u32::from(match marks {
            Marks::Turns(turns) => Self::turns_between(turns, w0, w1),
            Marks::Lattice { unknown, blocks } => self.lattice_between(unknown, blocks, w0, w1),
        }))
    }

    /// The input windows (§22.1 item 2): w0 ≤ w1 by `/Encode`, clamping into [0, Size − 1],
    /// noise snapping.
    fn windows(&self, domain: &[f32], a: &[f32], b: &[f32]) -> Vec<(f32, f32)> {
        let m = self.size.len();
        let mut cells = Vec::with_capacity(m);
        for (j, &size) in self.size.iter().enumerate() {
            let d0 = domain.get(2 * j).copied().unwrap_or(0.0);
            let d1 = domain.get(2 * j + 1).copied().unwrap_or(0.0);
            let (lo, hi) = (d0.min(d1), d1.max(d0));
            let x0 = a.get(j).copied().unwrap_or(d0).clamp(lo, hi);
            let x1 = b.get(j).copied().unwrap_or(d0).clamp(lo, hi);
            let e0 = self.encode.get(2 * j).copied().unwrap_or(0.0);
            let e1 = self.encode.get(2 * j + 1).copied().unwrap_or(0.0);
            let top = (size - 1) as f32;
            let w = |x: f32| -> f32 { interpolate(x, (d0, d1), (e0, e1)).clamp(0.0, top) };
            let (mut w0, mut w1) = (w(x0), w(x1));
            if w0 > w1 {
                std::mem::swap(&mut w0, &mut w1);
            }
            let eps = (1e-6 * f64::from((e1 - e0).abs())) as f32;
            if (w0 + 1.0).floor() - w0 < eps {
                w0 = w0.floor() + 1.0;
            }
            if w1 - w1.floor() < eps {
                w1 = w1.floor();
            }
            if w0 > w1 {
                w0 = w1;
            }
            cells.push((w0, w1));
        }
        cells
    }

    /// The kind of a sampled function for shading readiness.
    pub(super) fn tables(&self) -> super::Tables {
        super::Tables {
            cubic: self.cubic,
            cubic_encode: self.cubic && self.encode_given,
            wide: self.outputs > 8,
        }
    }

    /// The work of the monotonicity question: for two `/Order 1` inputs — by the queried inputs
    /// rows × cells × guides × outputs × 4 cell nodes × the price of a sample, as in the `cost` of
    /// the computation; otherwise 0 (one input answers by the markup, its memory is under the
    /// `cache` limit).
    pub(super) fn monotonic_work(&self, domain: &[f32], a: &[f32], b: &[f32]) -> u64 {
        if self.cubic {
            return 0;
        }
        let [x, y] = self.windows(domain, a, b)[..] else {
            return 0;
        };
        let spans = Spans::of(x, y);
        let mut work = 0u64;
        for d in [Input::X, Input::Y] {
            let (span, cross) = spans.along(d);
            if span.zero {
                continue;
            }
            let guides = if cross.zero { 1 } else { 2 };
            work = work.saturating_add(
                cross
                    .count()
                    .saturating_mul(span.count())
                    .saturating_mul(guides)
                    .saturating_mul(self.outputs as u64)
                    .saturating_mul(4)
                    .saturating_mul(u64::from(self.reads) + NODE),
            );
        }
        work
    }

    /// Two inputs, `/Order 1` (kind F1): the outputs in order, in each — inputs 0 and 1; inputs of
    /// nonzero length are queried; the input bit is set if at least one row is non-monotonic
    /// ([`Self::row_monotonic`]). The enumeration ends when the bits of both inputs are set.
    ///
    fn two_inputs(&self, x: (f32, f32), y: (f32, f32)) -> super::Monotonic {
        let spans = Spans::of(x, y);
        let mut mask = 0u32;
        for k in 0..self.outputs {
            for d in [Input::X, Input::Y] {
                let bit = d.bit();
                let (span, cross) = spans.along(d);
                if mask & bit != 0 || span.zero {
                    continue;
                }
                // No rows (the cross input has zero length at the node) — monotonic.
                if cross.empty() {
                    continue;
                }
                if (cross.first..=cross.last).any(|row| !self.row_monotonic(k, d, &spans, row)) {
                    mask |= bit;
                }
            }
            if mask == 3 {
                break;
            }
        }
        mask
    }

    /// The row `row` (a cell of the cross input) by input `d` and output `k` (§22.1 item 5): cells
    /// along `d` in increasing order, for each — the code of each guide (up to the first code 3),
    /// the guide codes — OR over the cells. Early exit — when both guides have exactly 'grows'
    /// (with one guide it does not happen; for 'decreases' there is none). Non-monotonic if some
    /// guide has both 1 and 2 or has 3.
    fn row_monotonic(&self, k: usize, d: Input, spans: &Spans, row: u64) -> bool {
        let (span, cross) = spans.along(d);
        let two = !cross.zero;
        let (mut first, mut second) = (0u8, 0u8);
        for cell in span.first..=span.last {
            let (xc, yc) = match d {
                Input::X => (cell, row),
                Input::Y => (row, cell),
            };
            let (a, b) = self.cell_codes(k, d, spans, xc, yc);
            first |= a;
            if two && a != 3 {
                second |= b;
            }
            if two && first == 1 && second == 1 {
                return true;
            }
        }
        first != 3 && !(two && second == 3)
    }

    /// The codes of the guides along input `d` in the cell (`xc`, `yc`) for output `k` (§22.1 item
    /// 6, `Order 1`): the poles are the nodes after `/Decode` and clamping (item 3); narrowing to a
    /// part of the cell — by the input whose part is nonzero and not the whole cell, first by input
    /// 1, then by 0; the guides are the lines of poles along `d` (with a zero length of the cross
    /// input there is one — the first, the line of its node ⌊w⌋, without interpolation). Code: 1 —
    /// grows, 2 — decreases (the difference is greater than 10⁻¹³), otherwise 0.
    fn cell_codes(&self, k: usize, d: Input, spans: &Spans, xc: u64, yc: u64) -> (u8, u8) {
        let width = u64::from(self.size.first().copied().unwrap_or(1));
        let node = |x: u64, y: u64| self.decoded(self.sample(y * width + x, k), k);
        // q_ab: a — the node along x, b — along y.
        let (mut q00, mut q01) = (node(xc, yc), node(xc, yc + 1));
        let (mut q10, mut q11) = (node(xc + 1, yc), node(xc + 1, yc + 1));
        let lerp = |q0: f64, q1: f64, s: f64| (1.0 - s).mul_add(q0, s * q1);
        let narrow = |(s0, s1): (f64, f64)| s0 != s1 && (s0, s1) != (0.0, 1.0);
        let py = spans.y.part(yc);
        if narrow(py) {
            (q00, q01) = (lerp(q00, q01, py.0), lerp(q00, q01, py.1));
            (q10, q11) = (lerp(q10, q11, py.0), lerp(q10, q11, py.1));
        }
        let px = spans.x.part(xc);
        if narrow(px) {
            (q00, q10) = (lerp(q00, q10, px.0), lerp(q00, q10, px.1));
            (q01, q11) = (lerp(q01, q11, px.0), lerp(q01, q11, px.1));
        }
        let code = |p0: f64, p1: f64| -> u8 {
            if p1 - p0 > 1e-13 {
                1
            } else if p0 - p1 > 1e-13 {
                2
            } else {
                0
            }
        };
        match d {
            Input::X => (code(q00, q10), code(q01, q11)),
            Input::Y => (code(q00, q01), code(q10, q11)),
        }
    }

    /// The markup — at the first request: the first pass counts the bytes (vectors with their
    /// headers), and if they are more than the remainder of `budget` — `None` forever; otherwise
    /// they are subtracted from the remainder, the second pass fills the vectors of the needed
    /// capacity. `decided` is set by that first request, refused or not.
    fn marks(&self, budget: &mut usize, decided: &mut bool) -> Option<&Marks> {
        let heads = (self.outputs + 2).saturating_mul(std::mem::size_of::<Vec<u32>>());
        let mut take = |bytes: usize| -> bool {
            let bytes = bytes.saturating_add(heads);
            if bytes > *budget {
                return false;
            }
            *budget -= bytes;
            true
        };
        self.marks
            .get_or_init(|| {
                *decided = true;
                if self.lattice() {
                    let (unknown, blocks) = self.lattice_marks(None);
                    let bytes = unknown.saturating_mul(4).saturating_add(
                        blocks
                            .iter()
                            .sum::<usize>()
                            .saturating_mul(std::mem::size_of::<Block>()),
                    );
                    if !take(bytes) {
                        return None;
                    }
                    let mut out = (
                        Vec::with_capacity(unknown),
                        blocks.iter().map(|&n| Vec::with_capacity(n)).collect(),
                    );
                    self.lattice_marks(Some(&mut out));
                    let (unknown, blocks) = out;
                    Some(Marks::Lattice { unknown, blocks })
                } else {
                    let counts = self.find_turns(None);
                    let bytes = counts
                        .iter()
                        .sum::<usize>()
                        .saturating_mul(std::mem::size_of::<(u32, u32)>());
                    if !take(bytes) {
                        return None;
                    }
                    let mut turns: Vec<Vec<(u32, u32)>> =
                        counts.iter().map(|&n| Vec::with_capacity(n)).collect();
                    self.find_turns(Some(&mut turns));
                    Some(Marks::Turns(turns))
                }
            })
            .as_ref()
    }

    /// `/Order 1`, one input: nodes `⌊w0⌋…⌈w1⌉` whole; non-monotonic if the output has a break (k,
    /// p) with p > i0 and k ≤ i1 — the first such by binary search (p grows).
    fn turns_between(turns: &[Vec<(u32, u32)>], w0: f32, w1: f32) -> bool {
        let i0 = w0.floor() as u64;
        let i1 = w1.ceil() as u64;
        if i1.saturating_sub(i0) <= 1 {
            return false;
        }
        turns.iter().any(|list| {
            let at = list.partition_point(|&(_, p)| u64::from(p) <= i0);
            list.get(at).is_some_and(|&(k, _)| u64::from(k) <= i1)
        })
    }

    /// The direction of the cell `[k, k + 1]` for output `j` on its part `[s0, s1]` (§21.7 item 3):
    /// Bézier poles over the raw samples — for `/Order 3` (one input, so `/Size` is not less than 4)
    /// the tangents of the Keys cubic `a = −0.5`, `p1 = (a·n₋₁ + 3n₀ − a·n₁)/3`, `p2 = (−a·n₀ + 3n₁ +
    /// a·n₂)/3` (at the edge the node is repeated), otherwise thirds of the segment; narrowing — by
    /// de Casteljau subdivision. Constant — the poles are equal with the tolerance 1e-13; grows or
    /// decreases — the poles are ordered non-strictly; otherwise — unknown.
    ///
    fn cell_way(&self, k: i64, j: usize, s0: f64, s1: f64) -> Way {
        let [q0, q1, q2, q3] = narrow(self.cell_poles(k, j), s0, s1);
        if [q1, q2, q3].iter().all(|v| (v - q0).abs() <= 1e-13) {
            Way::Flat
        } else if q0 <= q1 && q1 <= q2 && q2 <= q3 {
            Way::Up
        } else if q0 >= q1 && q1 >= q2 && q2 >= q3 {
            Way::Down
        } else {
            Way::Unknown
        }
    }

    /// The Bézier poles of the cell `[k, k + 1]` for output `j` in raw samples
    /// ([`Self::cell_way`]).
    fn cell_poles(&self, k: i64, j: usize) -> [f64; 4] {
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let node = |k: i64| f64::from(self.sample(k.clamp(0, size - 1) as u64, j));
        let (p0, p3) = (node(k), node(k + 1));
        let (p1, p2) = if self.cubic {
            let a = -0.5;
            (
                (a * node(k - 1) + 3.0 * p0 - a * p3) / 3.0,
                (-a * p0 + 3.0 * p3 + a * node(k + 2)) / 3.0,
            )
        } else {
            (p0 + (p3 - p0) / 3.0, p0 + 2.0 * (p3 - p0) / 3.0)
        };
        [p0, p1, p2, p3]
    }

    /// The markup of a 'lattice' with one input by whole cells; with `out` — fill. The number of
    /// 'unknown' cells and the number of blocks of each output.
    fn lattice_marks(
        &self,
        mut out: Option<&mut (Vec<u32>, Vec<Vec<Block>>)>,
    ) -> (usize, Vec<usize>) {
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let mut unknown = 0usize;
        let mut blocks = vec![0usize; self.outputs];
        let mut open: Vec<Option<Block>> = vec![None; self.outputs];
        for k in 0..(size - 1).max(0) {
            let cell = k as u32;
            let mut any_unknown = false;
            for (j, (slot, count)) in open.iter_mut().zip(blocks.iter_mut()).enumerate() {
                let way = self.cell_way(k, j, 0.0, 1.0);
                any_unknown |= way == Way::Unknown;
                let up = match way {
                    Way::Up => Some(true),
                    Way::Down => Some(false),
                    Way::Flat | Way::Unknown => None,
                };
                if let Some(block) = slot.as_mut()
                    && Some(block.up) == up
                {
                    block.last = cell;
                    continue;
                }
                if let Some(done) = slot.take() {
                    *count += 1;
                    if let Some(list) = out.as_deref_mut().and_then(|o| o.1.get_mut(j)) {
                        list.push(done);
                    }
                }
                *slot = up.map(|up| Block {
                    first: cell,
                    last: cell,
                    other: 0,
                    up,
                });
            }
            if any_unknown {
                unknown += 1;
                if let Some(o) = out.as_deref_mut() {
                    o.0.push(cell);
                }
            }
        }
        for (j, (slot, count)) in open.into_iter().zip(blocks.iter_mut()).enumerate() {
            if let Some(done) = slot {
                *count += 1;
                if let Some(list) = out.as_deref_mut().and_then(|o| o.1.get_mut(j)) {
                    list.push(done);
                }
            }
        }
        if let Some(o) = out {
            for list in &mut o.1 {
                let len = list.len() as u32;
                // The next block: direction, number, its `other`.
                let mut next: Option<(bool, u32, u32)> = None;
                for (i, block) in list.iter_mut().enumerate().rev() {
                    block.other = match next {
                        None => len,
                        Some((up, at, _)) if up != block.up => at,
                        Some((_, _, other)) => other,
                    };
                    next = Some((block.up, i as u32, block.other));
                }
            }
        }
        (unknown, blocks)
    }

    /// A 'lattice' with one input on the segment `w0…w1` (§21.7 item 3): the two extreme cells
    /// are narrowed to their part ([`Self::cell_way`]), the cells between them — by the markup
    /// with binary search. `true` — non-monotonic: unknown or the output has both growth and
    /// decrease.
    fn lattice_between(&self, unknown: &[u32], blocks: &[Vec<Block>], w0: f32, w1: f32) -> bool {
        if w0 >= w1 {
            return false;
        }
        let size = i64::from(self.size.first().copied().unwrap_or(1));
        let first = w0.floor() as i64;
        let last = (w1.ceil() as i64).min(size - 1) - 1;
        if last < first {
            return false;
        }
        let (w0, w1) = (f64::from(w0), f64::from(w1));
        // The cells between the extreme ones — whole.
        let middle = (last - first >= 2).then(|| ((first + 1) as u32, (last - 1) as u32));
        if let Some((a, b)) = middle {
            let at = unknown.partition_point(|&k| k < a);
            if unknown.get(at).is_some_and(|&k| k <= b) {
                return true;
            }
        }
        let mut ends = vec![(first, w0 - first as f64, w1 - first as f64)];
        if last > first {
            ends.push((last, w0 - last as f64, w1 - last as f64));
        }
        for j in 0..self.outputs {
            let (mut up, mut down) = (false, false);
            for &(k, s0, s1) in &ends {
                let (s0, s1) = (s0.max(0.0), s1.min(1.0));
                if s1 <= s0 {
                    continue;
                }
                match self.cell_way(k, j, s0, s1) {
                    Way::Flat => {}
                    Way::Up => up = true,
                    Way::Down => down = true,
                    Way::Unknown => return true,
                }
            }
            if let (Some((a, b)), Some(list)) = (middle, blocks.get(j)) {
                let at = list.partition_point(|block| block.last < a);
                if let Some(block) = list.get(at).filter(|block| block.first <= b) {
                    if block.up {
                        up = true;
                    } else {
                        down = true;
                    }
                    if list.get(block.other as usize).is_some_and(|o| o.first <= b) {
                        return true;
                    }
                }
            }
            if up && down {
                return true;
            }
        }
        false
    }

    /// The breaks of the outputs by the decoded samples of nodes: the number of pairs of each
    /// output; with `out` — also the pairs themselves by outputs.
    fn find_turns(&self, mut out: Option<&mut Vec<Vec<(u32, u32)>>>) -> Vec<usize> {
        let nodes = self.size.first().copied().unwrap_or(0);
        let mut counts = vec![0usize; self.outputs];
        for (j, count) in counts.iter_mut().enumerate() {
            let mut previous = self.decoded(self.sample(0, j), j);
            // The direction and node of the last nonzero step.
            let mut last: Option<(bool, u32)> = None;
            for node in 1..nodes {
                let value = self.decoded(self.sample(u64::from(node), j), j);
                let up = if value > previous {
                    true
                } else if value < previous {
                    false
                } else {
                    previous = value;
                    continue;
                };
                previous = value;
                if let Some((was, p)) = last
                    && was != up
                {
                    *count += 1;
                    if let Some(list) = out.as_deref_mut().and_then(|o| o.get_mut(j)) {
                        list.push((node, p));
                    }
                }
                last = Some((up, node));
            }
        }
        counts
    }
}

/// The input of a sampled function with two inputs (kind F1): x is input 0, y is input 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
    X,
    Y,
}

impl Input {
    /// A bit of the monotonicity mask.
    fn bit(self) -> u32 {
        match self {
            Input::X => 1,
            Input::Y => 2,
        }
    }
}

/// The cells of both inputs.
struct Spans {
    x: Span,
    y: Span,
}

impl Spans {
    fn of(x: (f32, f32), y: (f32, f32)) -> Spans {
        Spans {
            x: Span::of(x),
            y: Span::of(y),
        }
    }

    /// Input `d` and the one cross to it.
    fn along(&self, d: Input) -> (&Span, &Span) {
        match d {
            Input::X => (&self.x, &self.y),
            Input::Y => (&self.y, &self.x),
        }
    }
}

/// The cells of one input on the window `[w0, w1]`: j = ⌊w0⌋ … ⌈w1⌉ − 1, the part [max(w0 − j, 0),
/// min(w1 − j, 1)]; zero length: at a node — no cells, otherwise one ⌊w⌋ with S0 = S1.
///
struct Span {
    first: u64,
    last: u64,
    w0: f64,
    w1: f64,
    /// Zero length (w0 = w1).
    zero: bool,
}

impl Span {
    fn of((w0, w1): (f32, f32)) -> Span {
        let zero = w0 == w1;
        let first = w0.floor() as u64;
        let last = if zero {
            first
        } else {
            (w1.ceil() as u64).saturating_sub(1).max(first)
        };
        Span {
            first,
            last,
            w0: f64::from(w0),
            w1: f64::from(w1),
            zero,
        }
    }

    /// No cells: zero length at a whole w.
    fn empty(&self) -> bool {
        self.zero && self.w0 == self.w0.floor()
    }

    fn count(&self) -> u64 {
        if self.empty() {
            0
        } else {
            self.last - self.first + 1
        }
    }

    /// The part of the cell `j`.
    fn part(&self, j: u64) -> (f64, f64) {
        let j = j as f64;
        ((self.w0 - j).max(0.0), (self.w1 - j).min(1.0))
    }
}

/// The step of one level of [`Sampled::cubic_node`].
#[derive(Clone, Copy, Debug)]
enum Step {
    /// `φ = 0`: the value of the node line.
    Node,
    /// A two-node input: the straight line between nodes 0 and 1 at `φ`, one rounding.
    Line(f32),
    /// The Keys cubic: its weights ([`keys_weights`]) at the point of the cell.
    Keys([f64; 4]),
}

impl Step {
    /// The node values the step reads.
    fn count(self) -> usize {
        match self {
            Step::Node => 1,
            Step::Line(_) => 2,
            Step::Keys(_) => 4,
        }
    }

    /// The level value by the values `f` at its nodes (the first [`Step::count`] of them).
    fn apply(self, f: [f32; 4]) -> f32 {
        let [s0, s1, ..] = f;
        match self {
            Step::Node => s0,
            Step::Line(phi) => (s1 - s0).mul_add(phi, s0),
            Step::Keys(w) => keys_sum(w, f.map(f64::from)) as f32,
        }
    }
}

/// The Keys cubic with `a = −0.5` at the point `x` ∈ [1, 2] by the values at nodes 0, 1, 2,
/// 3, in `f64`.
fn keys(f: [f64; 4], x: f64) -> f64 {
    keys_sum(keys_weights(x), f)
}

/// The weights of [`keys`] at the point `x`: of nodes 0, 1, 2, 3.
fn keys_weights(x: f64) -> [f64; 4] {
    let a = -0.5;
    let near = |d: f64| (a + 2.0) * d * d * d - (a + 3.0) * d * d + 1.0;
    let far = |d: f64| a * d * d * d - 5.0 * a * d * d + 8.0 * a * d - 4.0 * a;
    [far(x), near(x - 1.0), near(2.0 - x), far(3.0 - x)]
}

/// The sum of [`keys`] by the weights `w`, in the order of nodes 0, 1, 2, 3.
fn keys_sum(w: [f64; 4], f: [f64; 4]) -> f64 {
    w[0] * f[0] + w[1] * f[1] + w[2] * f[2] + w[3] * f[3]
}

/// The poles of the part `[s0, s1]` of a Bézier curve with poles `p` (de Casteljau subdivision).
fn narrow(p: [f64; 4], s0: f64, s1: f64) -> [f64; 4] {
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    // The poles of the parts [0, t] and [t, 1].
    let split = |p: [f64; 4], t: f64| -> ([f64; 4], [f64; 4]) {
        let [a, b, c, d] = p;
        let (ab, bc, cd) = (lerp(a, b, t), lerp(b, c, t), lerp(c, d, t));
        let (abc, bcd) = (lerp(ab, bc, t), lerp(bc, cd, t));
        let m = lerp(abc, bcd, t);
        ([a, ab, abc, m], [m, bcd, cd, d])
    };
    let head = split(p, s1).0;
    if s1 > 0.0 {
        split(head, s0 / s1).1
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::{OnceLock, Sampled, Way};

    /// A table with one input, 8 bits, `Range` and `Decode` [0 1] for each output.
    fn table(samples: &[u8], outputs: usize, cubic: bool) -> Sampled {
        let n = samples.len() / outputs;
        Sampled {
            size: vec![n as u32],
            bits: 8,
            reads: 1,
            cubic,
            encode: vec![0.0, (n - 1) as f32],
            encode_given: false,
            decode: [0.0, 1.0].repeat(outputs),
            range: [0.0, 1.0].repeat(outputs),
            outputs,
            data: samples.to_vec(),
            marks: OnceLock::new(),
        }
    }

    /// A table with two inputs `size`, 8 bits, `/Order 3`, `Range` and `Decode` [0 1] for each of
    /// `outputs` outputs; the samples from a fixed generator.
    fn table2(size: [u32; 2], outputs: usize) -> Sampled {
        let mut state = 0x5119_9002u64;
        let n = (size[0] * size[1]) as usize * outputs;
        let data = (0..n)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 56) as u8
            })
            .collect();
        Sampled {
            size: size.to_vec(),
            bits: 8,
            reads: 1,
            cubic: true,
            encode: vec![0.0, (size[0] - 1) as f32, 0.0, (size[1] - 1) as f32],
            encode_given: false,
            decode: [0.0, 1.0].repeat(outputs),
            range: [0.0, 1.0].repeat(outputs),
            outputs,
            data,
            marks: OnceLock::new(),
        }
    }

    /// The position of `x` on input `d` by the position loop of [`Sampled::eval`] for an `/Order 3`
    /// table without `/Encode`.
    fn position(f: &Sampled, domain: &[f32], x: f32, d: usize) -> f32 {
        let x = super::clamp(x, domain, d);
        let (d0, d1) = (domain[2 * d], domain[2 * d + 1]);
        (x - d0) * (f.size[d] - 1) as f32 / (d1 - d0)
    }

    /// `Sampled::eval` of a two-input `/Order 3` table, the path written out, gives the bits of the
    /// recursion `Sampled::cubic_node` on the same positions, then `Sampled::decoded`; a NaN output
    /// stays NaN. Inputs: a 41 × 41 grid over the domain widened by 10 % on each side, and NaN on
    /// each input. Tables: the first, inner and last cells (`[4 4]`, `[7 5]`), a two-node input on
    /// either side (`[5 2]`, `[2 5]`), and a position above the top node at the end of a non-unit
    /// domain (the general branch with clamped indices).
    #[test]
    fn cubic_pair_equals_recursion() {
        let unit = [0.0, 1.0, 0.0, 1.0];
        let over = [4.391_491_4_f32, 8.209_722, 0.0, 1.0];
        let tables = [
            ([4, 4], unit),
            ([7, 5], unit),
            ([5, 2], unit),
            ([2, 5], unit),
            ([4, 4], over),
        ];
        let e = position(&table2([4, 4], 1), &over, over[1], 0);
        assert!(e > 3.0, "no overshoot: {e}");
        for (size, domain) in tables {
            for outputs in [1, 4] {
                let f = table2(size, outputs);
                let mut strides = [0; 2];
                f.strides(&mut strides);
                let grid = |d: usize| -> Vec<f32> {
                    let (lo, hi) = (domain[2 * d], domain[2 * d + 1]);
                    let w = hi - lo;
                    (0..=40)
                        .map(|k| lo - 0.1 * w + 1.2 * w * k as f32 / 40.0)
                        .chain([f32::NAN])
                        .collect()
                };
                for x in grid(0) {
                    for y in grid(1) {
                        let mut got = vec![0f32; outputs];
                        assert!(f.eval(&domain, &[x, y], &mut got).is_ok());
                        let p = [position(&f, &domain, x, 0), position(&f, &domain, y, 1)];
                        for (j, &g) in got.iter().enumerate() {
                            let want = f.decoded(f.cubic_node(&p, &strides, 0, 0, j), j) as f32;
                            if want.is_nan() {
                                assert!(g.is_nan(), "{size:?} {outputs} ({x}, {y}) {j}: {g}");
                            } else {
                                assert_eq!(
                                    g.to_bits(),
                                    want.to_bits(),
                                    "{size:?} {outputs} ({x}, {y}) {j}: {g} against {want}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A walk over all the cells touched by the segment — each narrowed to its part.
    fn scan(f: &Sampled, w0: f32, w1: f32) -> bool {
        if w0 >= w1 {
            return false;
        }
        let size = i64::from(f.size[0]);
        let (k0, k1) = (w0.floor() as i64, (w1.ceil() as i64).min(size - 1));
        (0..f.outputs).any(|j| {
            let (mut up, mut down) = (false, false);
            for k in k0..k1 {
                let s0 = (f64::from(w0) - k as f64).max(0.0);
                let s1 = (f64::from(w1) - k as f64).min(1.0);
                if s1 <= s0 {
                    continue;
                }
                match f.cell_way(k, j, s0, s1) {
                    Way::Flat => {}
                    Way::Up => up = true,
                    Way::Down => down = true,
                    Way::Unknown => return true,
                }
            }
            up && down
        })
    }

    /// The poles of cells 0–3 by item 7 (in raw samples — the numbers of the description × 255) and
    /// the answers of the 'draft' — all cells are computed (there is no pole cache with stubs, R2).
    ///
    #[test]
    fn order3_example_poles_and_answers() {
        let f = table(&[0, 200, 100, 50, 255], 1, true);
        let want = [
            [0.0, 0.130719, 0.718954, 0.784314],
            [0.784314, 0.849673, 0.490196, 0.392157],
            [0.392157, 0.294118, 0.094771, 0.196078],
            [0.196078, 0.297386, 0.866013, 1.0],
        ];
        for (k, w) in want.iter().enumerate() {
            let p = f.cell_poles(k as i64, 0);
            for (a, b) in p.iter().zip(w) {
                assert!((a / 255.0 - b).abs() < 1e-6, "cell {k}: {p:?}");
            }
        }
        let mut budget = usize::MAX;
        let mut ask =
            |x0: f32, x1: f32| f.monotonic(&[0.0, 1.0], &[x0], &[x1], &mut budget, &mut false);
        // [0, 1]: cell 1 — the poles are not ordered (code 3).
        assert_eq!(ask(0.0, 1.0), Ok(1));
        // [0.3; 0.6] and [0.3; 0.7]: cell 1 on [0.2; 1] and cell 2 on [0; 0.4] or [0; 0.8] decrease
        // — monotonic (in gs with an empty cache — non-monotonic, item 13).
        assert_eq!(ask(0.3, 0.6), Ok(0));
        assert_eq!(ask(0.3, 0.7), Ok(0));
    }

    /// A 'lattice' with one input: the answer by the markup — the extreme cells by narrowing, the
    /// middle by binary search — is the same as the walk over all cells. Samples 0…3 give constant
    /// cells inside blocks and overshoots of the cubic.
    ///
    #[test]
    fn lattice_marks_match_scan() {
        let mut state = 0x5119_0031u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };
        let mut checked = [0usize; 2];
        for round in 0..200 {
            let (outputs, cubic) = if round % 2 == 0 {
                (1, true)
            } else {
                (9, false)
            };
            let n = 2 + (next() % 40) as usize;
            let samples: Vec<u8> = (0..n * outputs).map(|_| (next() % 4) as u8).collect();
            let f = table(&samples, outputs, cubic);
            assert!(f.lattice());
            let Some(super::Marks::Lattice { unknown, blocks }) =
                f.marks(&mut { usize::MAX }, &mut false)
            else {
                panic!("the 'lattice' markup");
            };
            let top = (n - 1) as f32;
            for _ in 0..200 {
                let pick = |r: u32| {
                    if r.is_multiple_of(3) {
                        (r / 3 % n as u32) as f32
                    } else {
                        (r % 10_000) as f32 / 10_000.0 * top
                    }
                };
                let (a, b) = (pick(next()), pick(next()));
                let (w0, w1) = (a.min(b), a.max(b));
                let want = scan(&f, w0, w1);
                assert_eq!(
                    f.lattice_between(unknown, blocks, w0, w1),
                    want,
                    "samples {samples:?}, outputs {outputs}, {w0}…{w1}"
                );
                checked[usize::from(want)] += 1;
            }
        }
        assert!(checked.iter().all(|&c| c > 1000), "{checked:?}");
    }
}
