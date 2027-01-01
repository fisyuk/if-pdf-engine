//! Replacement functions of shadings: the kind of a function by the file record (types 0, 2, 3,
//! 4), 'identically zero' by kind, the composition of a shading function f and a tint transform g
//! by one type 4 program. Junctions are folded into one list of pieces (the input of each — a
//! chain 'clamp by `/Domain`, `/Encode`' of the same numbers as in the evaluator), a piece is
//! selected by a balanced `ifelse` tree; an input on the boundary — the right piece (§7.10.4, as
//! `ifpdf-color`). A brace depth over 10 or a number that cannot be written in not more than 16
//! characters — the sampled path (`Fail::Sample`); a program over 1 MB (an estimate before
//! unfolding or the record) or unfolding links over 2^20 — `pdf.limit` (`Fail::Limit`).
//!
//! A shared node (one function as a part of many junctions) is walked once: 'has a sampled
//! function', 'identically zero' and the number of outputs are counted at construction
//! (`Shape::stitch`); the unfolding shares the path of a piece by `Rc` links, without copies, and
//! spends the estimate of the program length before the record.
//!
use std::rc::Rc;

use crate::Error;
use crate::plan::Budget;

/// Kind of a function by the file record.
#[derive(Debug)]
pub(crate) enum Shape {
    Exp {
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        c0: Vec<f32>,
        c1: Vec<f32>,
        n: f32,
    },
    Stitch {
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        parts: Vec<Rc<Shape>>,
        bounds: Vec<f32>,
        encode: Vec<f32>,
        /// Information by parts — at construction, once per node.
        facts: Facts,
    },
    Calc {
        domain: Vec<f32>,
        range: Vec<f32>,
        /// Tokens between the outer braces.
        body: Vec<Vec<u8>>,
    },
    /// Type 0: the domain only.
    Sampled { domain: [f32; 2] },
}

/// Junction information by parts, computed at construction (the parts are already built nodes,
/// their information is ready): the walk of a shared node is not repeated.
#[derive(Debug)]
pub(crate) struct Facts {
    sampled: bool,
    /// 'Identically zero' of the outputs `0..OUTPUTS`.
    zeros: Vec<Zero>,
    /// Outputs of the first part; `None` — unknown (tabular).
    outputs: Option<usize>,
}

/// The function has not more outputs (as in the evaluator of `ifpdf-color`, `MAX_DIMENSION`).
pub(crate) const OUTPUTS: usize = 64;

/// A channel identically zero: yes, no, unprovable (type 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zero {
    Yes,
    No,
    Unknown,
}

impl Zero {
    /// Both zero (mixing, composition of parts).
    pub(crate) fn and(self, other: Zero) -> Zero {
        match (self, other) {
            (Zero::No, _) | (_, Zero::No) => Zero::No,
            (Zero::Unknown, _) | (_, Zero::Unknown) => Zero::Unknown,
            _ => Zero::Yes,
        }
    }
}

fn permits_zero(range: Option<&Vec<f32>>, j: usize) -> bool {
    match range {
        Some(range) => match (range.get(2 * j), range.get(2 * j + 1)) {
            (Some(lo), Some(hi)) => *lo <= 0.0 && 0.0 <= *hi,
            _ => true,
        },
        None => true,
    }
}

impl Shape {
    /// Output `j` is identically zero — by kind (R14): type 2 — `C0`, `C1`; type 3 — in all parts;
    /// type 4 — unprovable; type 0 — the sampled path, the output table decides.
    pub(crate) fn zero(&self, j: usize) -> Zero {
        match self {
            Shape::Exp { range, c0, c1, .. } => {
                let zero = c0.get(j).copied().unwrap_or(0.0) == 0.0
                    && c1.get(j).copied().unwrap_or(0.0) == 0.0
                    && permits_zero(range.as_ref(), j);
                if zero { Zero::Yes } else { Zero::No }
            }
            // An output beyond `OUTPUTS` is 'no': a mistake is possible only toward 'keep the
            // channel'.
            Shape::Stitch { facts, .. } => facts.zeros.get(j).copied().unwrap_or(Zero::No),
            Shape::Calc { .. } => Zero::Unknown,
            Shape::Sampled { .. } => Zero::No,
        }
    }

    pub(crate) fn domain(&self) -> [f32; 2] {
        match self {
            Shape::Exp { domain, .. } | Shape::Stitch { domain, .. } => *domain,
            Shape::Calc { domain, .. } => [
                domain.first().copied().unwrap_or(0.0),
                domain.get(1).copied().unwrap_or(1.0),
            ],
            Shape::Sampled { domain } => *domain,
        }
    }

    /// There is a tabular function (the sampled path).
    pub(crate) fn sampled(&self) -> bool {
        match self {
            Shape::Sampled { .. } => true,
            Shape::Stitch { facts, .. } => facts.sampled,
            _ => false,
        }
    }

    /// Number of outputs by the record; `None` — tabular (the evaluator decides).
    pub(crate) fn outputs(&self) -> Option<usize> {
        match self {
            Shape::Exp { c0, .. } => Some(c0.len()),
            Shape::Stitch { facts, .. } => facts.outputs,
            Shape::Calc { range, .. } => Some(range.len() / 2),
            Shape::Sampled { .. } => None,
        }
    }

    /// Junction: information by parts — once, the parts are already built (each one's information
    /// is ready), so a shared node is not walked again.
    pub(crate) fn stitch(
        domain: [f32; 2],
        range: Option<Vec<f32>>,
        parts: Vec<Rc<Shape>>,
        bounds: Vec<f32>,
        encode: Vec<f32>,
    ) -> Shape {
        let zeros = (0..OUTPUTS)
            .map(|j| {
                let mut all = Zero::Yes;
                for part in &parts {
                    all = all.and(part.zero(j));
                    if all == Zero::No {
                        return Zero::No;
                    }
                }
                if permits_zero(range.as_ref(), j) {
                    all
                } else {
                    Zero::No
                }
            })
            .collect();
        let facts = Facts {
            sampled: parts.iter().any(|p| p.sampled()),
            zeros,
            outputs: parts.first().and_then(|p| p.outputs()),
        };
        Shape::Stitch {
            domain,
            range,
            parts,
            bounds,
            encode,
            facts,
        }
    }
}

/// Tokens of a type 4 program: braces, the rest — up to a separator; `%` comments — skipped.
pub(crate) fn tokens(program: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut current = Vec::new();
    let mut comment = false;
    for &byte in program {
        if comment {
            comment = !matches!(byte, b'\n' | b'\r');
            continue;
        }
        let space = matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'\0');
        if space || matches!(byte, b'{' | b'}' | b'%') {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            if matches!(byte, b'{' | b'}') {
                out.push(vec![byte]);
            }
            comment = byte == b'%';
        } else {
            current.push(byte);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Why the composition is not written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    /// The sampled path: type 0, brace depth over 10, a number that cannot be written.
    Sample,
    /// `pdf.limit`: the reason — a program over 1 MB (the record or the estimate before unfolding),
    /// unfolding links over 2^20.
    Limit(&'static str),
    /// `pdf.limit`: the compositions of the plan together, by its work budget.
    Budget(Error),
}

/// The brace depth limit of gs 10.08.0.
pub(crate) const DEPTH: usize = 10;
/// The program length limit (R15).
pub(crate) const PROGRAM: usize = 1 << 20;
/// Junction unfolding links (R15): the path memory — a link per part, without copies.
const LINKS: usize = 1 << 20;
/// Lower estimate of the record of one level of a piece path, bytes: clamping by `/Domain` — 16
/// tokens `dup a lt { pop a } if dup b gt { pop b } if`, not shorter than 43 bytes, and `/Encode`.
const LEVEL_BYTES: usize = 40;

/// Program record: tokens separated by a space, brace depth, length limit.
#[derive(Default)]
pub(crate) struct Writer {
    pub(crate) out: Vec<u8>,
    level: usize,
    pub(crate) depth: usize,
}

impl Writer {
    pub(crate) fn tok(&mut self, token: &[u8]) -> Result<(), Fail> {
        if !self.out.is_empty() {
            self.out.push(b' ');
        }
        self.out.extend_from_slice(token);
        if self.out.len() > PROGRAM {
            return Err(Fail::Limit(WRITTEN));
        }
        Ok(())
    }

    pub(crate) fn open(&mut self) -> Result<(), Fail> {
        self.level += 1;
        self.depth = self.depth.max(self.level);
        self.tok(b"{")
    }

    pub(crate) fn close(&mut self) -> Result<(), Fail> {
        self.level = self.level.saturating_sub(1);
        self.tok(b"}")
    }

    pub(crate) fn num(&mut self, value: f32) -> Result<(), Fail> {
        let text = number(value).ok_or(Fail::Sample)?;
        self.tok(text.as_bytes())
    }

    fn int(&mut self, value: usize) -> Result<(), Fail> {
        self.tok(value.to_string().as_bytes())
    }

    /// The value on top is in [lo, hi].
    fn clip(&mut self, lo: f32, hi: f32) -> Result<(), Fail> {
        for (bound, op) in [(lo, b"lt"), (hi, b"gt")] {
            self.tok(b"dup")?;
            self.num(bound)?;
            self.tok(op)?;
            self.open()?;
            self.tok(b"pop")?;
            self.num(bound)?;
            self.close()?;
            self.tok(b"if")?;
        }
        Ok(())
    }

    /// The top `pairs.len() / 2` values — each into its own pair (in order from the bottom).
    fn clip_all(&mut self, pairs: &[f32]) -> Result<(), Fail> {
        let count = pairs.len() / 2;
        for pair in pairs.chunks(2).take(count) {
            if count > 1 {
                self.int(count)?;
                self.tok(b"-1")?;
                self.tok(b"roll")?;
            }
            if let [lo, hi] = pair {
                self.clip(*lo, *hi)?;
            }
        }
        Ok(())
    }

    /// Remove the value at depth `depth` from the top.
    fn remove(&mut self, depth: usize) -> Result<(), Fail> {
        if depth > 0 {
            self.int(depth + 1)?;
            self.tok(b"-1")?;
            self.tok(b"roll")?;
        }
        self.tok(b"pop")
    }
}

/// A program number: an integer (|v| < 2^31) — without a point, otherwise — the shortest form of an
/// f32 or fixed point; not longer than 16 characters, otherwise `None`.
pub fn number(value: f32) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = if value.fract() == 0.0 && value.abs() < 2_147_483_647.0 {
        (value as i64).to_string()
    } else {
        let short = format!("{value}");
        let short = if short.contains('.') {
            short
        } else {
            format!("{short}.0")
        };
        if short.len() <= 16 {
            short
        } else {
            let whole =
                (value.trunc() as i64).to_string().len() + usize::from(value < 0.0 && value > -1.0);
            let decimals = 16usize.checked_sub(whole + 1)?;
            let fixed = format!("{value:.decimals$}");
            let fixed = fixed.trim_end_matches('0');
            if fixed.ends_with('.') {
                format!("{fixed}0")
            } else {
                fixed.to_string()
            }
        }
    };
    (text.len() <= 16).then_some(text)
}

/// Shading function f: one (n outputs), an array of n functions 1 → 1, none (a mesh without
/// `/Function`: the value t is the input of g).
pub(crate) enum FSpec {
    Single(Rc<Shape>),
    Array(Vec<Rc<Shape>>),
    Identity,
}

impl FSpec {
    pub(crate) fn sampled(&self) -> bool {
        match self {
            FSpec::Single(shape) => shape.sampled(),
            FSpec::Array(list) => list.iter().any(|s| s.sampled()),
            FSpec::Identity => false,
        }
    }
}

/// Tint transform g: Separation/DeviceN — one; NChannel — mixing R9.
pub(crate) enum GSpec {
    Tint(Rc<Shape>),
    Mix(Vec<MixPart>),
}

pub(crate) enum MixPart {
    Process(usize),
    Spot(Rc<Shape>),
    Skip,
}

impl GSpec {
    /// Channel k (0..4 for CMYK) is identically zero — by parsing, for the trace of the conversion
    /// ([`crate::convert`], `trace_of`): the process part of the mixing is an input component, not
    /// a zero.
    pub(crate) fn zero(&self, k: usize) -> Zero {
        match self {
            GSpec::Tint(g) => g.zero(k),
            GSpec::Mix(parts) => {
                let mut all = Zero::Yes;
                for part in parts {
                    let part = match part {
                        MixPart::Process(kk) if *kk == k => Zero::No,
                        MixPart::Spot(g) => g.zero(k),
                        _ => Zero::Yes,
                    };
                    all = all.and(part);
                }
                all
            }
        }
    }

    pub(crate) fn sampled(&self) -> bool {
        match self {
            GSpec::Tint(g) => g.sampled(),
            GSpec::Mix(parts) => parts
                .iter()
                .any(|p| matches!(p, MixPart::Spot(g) if g.sampled())),
        }
    }
}

/// A link of the path of a piece: a junction (its `/Range`), clamping by its `/Domain` and
/// `/Encode` of the chosen part; `up` — the outer link. Links are shared by pieces: the path is not
/// copied per piece.
struct Link {
    up: Option<Rc<Link>>,
    stitch: Rc<Shape>,
    clip: (f32, f32),
    /// `b0 b1 e0 e1`.
    encode: [f32; 4],
    levels: usize,
}

/// A junction piece: the start by input x, the path (the inner link), the leaf.
struct Piece {
    start: f64,
    link: Option<Rc<Link>>,
    leaf: Rc<Shape>,
}

/// Unfolding: the pieces, the rest of the program estimate, the number of links.
struct Flat {
    pieces: Vec<Piece>,
    /// The rest of the program length estimate, bytes: a piece writes its whole path, a path level
    /// is not less than `LEVEL_BYTES`.
    left: usize,
    links: usize,
}

/// The reason of `pdf.limit` at the record.
const WRITTEN: &str = "type 4 composition program exceeds 1 MB";
/// The reason of `pdf.limit` by the estimate before unfolding.
const ESTIMATED: &str =
    "the estimate of the type 4 composition program before expansion exceeds 1 MB";

/// x' = clamp(a + b·x, lo, hi) — the input of the current level as a function of x.
#[derive(Clone, Copy)]
struct Map {
    a: f64,
    b: f64,
    lo: f64,
    hi: f64,
}

impl Map {
    fn at(&self, x: f64) -> f64 {
        (self.a + self.b * x).clamp(self.lo, self.hi)
    }
}

/// Pieces of the junction `shape` on [lo, hi) by x.
fn flatten(
    shape: &Rc<Shape>,
    span: (f64, f64),
    map: Map,
    link: Option<&Rc<Link>>,
    flat: &mut Flat,
) -> Result<(), Fail> {
    let Shape::Stitch {
        domain: [d0, d1],
        parts,
        bounds,
        encode,
        ..
    } = &**shape
    else {
        let levels = link.map_or(0, |l| l.levels);
        let cost = levels.saturating_mul(LEVEL_BYTES);
        if cost > flat.left {
            return Err(Fail::Limit(ESTIMATED));
        }
        flat.left -= cost;
        flat.pieces.push(Piece {
            start: span.0,
            link: link.cloned(),
            leaf: Rc::clone(shape),
        });
        return Ok(());
    };
    let (d0, d1) = (f64::from(*d0), f64::from(*d1));
    // Input after clamping by `/Domain`.
    let (mut lo, mut hi) = (map.lo.max(d0), map.hi.min(d1));
    if lo > hi {
        let v = if map.hi < d0 { d0 } else { d1 };
        lo = v;
        hi = v;
    }
    let clipped = Map { lo, hi, ..map };
    let k = parts.len();
    if k == 0 {
        // The construction refuses earlier (`inks.malformed`); here — without pieces.
        return Ok(());
    }
    let bound = |j: usize| -> f64 {
        if j == 0 {
            d0
        } else if j >= k {
            d1
        } else {
            bounds.get(j - 1).map_or(d1, |b| f64::from(*b))
        }
    };
    // Iterating over the parts is the work of unfolding: all k parts are in the link count before
    // the loop; the recursion links are in it too (not more than k).
    flat.links = flat.links.saturating_add(k);
    if flat.links > LINKS {
        return Err(Fail::Limit(
            "more than 2^20 links of the stitching expansion",
        ));
    }
    // Pieces by x: (start, end, part number).
    let mut list: Vec<(f64, f64, usize)> = Vec::new();
    if clipped.b == 0.0 || lo == hi {
        let v = clipped.at(0.0);
        let j = (1..k).find(|&j| v < bound(j)).map_or(k - 1, |j| j - 1);
        list.push((span.0, span.1, j));
    } else {
        let pre = |c: f64| -> f64 {
            if c <= lo {
                if clipped.b > 0.0 {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }
            } else if c > hi {
                if clipped.b > 0.0 {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            } else {
                (c - clipped.a) / clipped.b
            }
        };
        for j in 0..k {
            let from = if j == 0 {
                f64::NEG_INFINITY
            } else {
                pre(bound(j))
            };
            let to = if j + 1 == k {
                f64::INFINITY
            } else {
                pre(bound(j + 1))
            };
            let (from, to) = if clipped.b > 0.0 {
                (from, to)
            } else {
                (to, from)
            };
            let (from, to) = (from.max(span.0), to.min(span.1));
            // An empty piece at the end — only at a finite end (the piece (+∞, +∞) led the
            // function into sampling).
            if from < to
                || (from == to
                    && to == span.1
                    && span.1.is_finite()
                    && j + 1 == k
                    && clipped.b > 0.0)
            {
                list.push((from, to, j));
            }
        }
        if clipped.b < 0.0 {
            list.reverse();
        }
    }
    for (from, to, j) in list {
        let (b0, b1) = (bound(j), bound(j + 1));
        let e0 = f64::from(encode.get(2 * j).copied().unwrap_or(0.0));
        let e1 = f64::from(encode.get(2 * j + 1).copied().unwrap_or(0.0));
        let child = if b1 == b0 {
            Map {
                a: e0,
                b: 0.0,
                lo: e0,
                hi: e0,
            }
        } else {
            let s = (e1 - e0) / (b1 - b0);
            let (p, q) = (e0 + (lo - b0) * s, e0 + (hi - b0) * s);
            Map {
                a: e0 + (clipped.a - b0) * s,
                b: clipped.b * s,
                lo: p.min(q),
                hi: p.max(q),
            }
        };
        let Some(part) = parts.get(j) else {
            continue;
        };
        let next = Rc::new(Link {
            up: link.cloned(),
            stitch: Rc::clone(shape),
            clip: (d0 as f32, d1 as f32),
            encode: [b0 as f32, b1 as f32, e0 as f32, e1 as f32],
            levels: link.map_or(0, |l| l.levels) + 1,
        });
        flatten(part, (from, to), child, Some(&next), flat)?;
    }
    Ok(())
}

/// Leaf (type 2 or 4): inputs on top, outputs instead of them.
fn leaf(w: &mut Writer, shape: &Rc<Shape>) -> Result<(), Fail> {
    match &**shape {
        Shape::Exp {
            domain,
            range,
            c0,
            c1,
            n,
        } => {
            w.clip(domain[0], domain[1])?;
            if *n != 1.0 {
                w.num(*n)?;
                w.tok(b"exp")?;
            }
            let m = c0.len();
            for j in 0..m {
                if m > 1 {
                    if j == 0 {
                        w.tok(b"dup")?;
                    } else {
                        w.int(j)?;
                        w.tok(b"index")?;
                    }
                }
                let a = c0.get(j).copied().unwrap_or(0.0);
                let d = c1.get(j).copied().unwrap_or(0.0) - a;
                if d == 0.0 {
                    w.tok(b"pop")?;
                    w.num(a)?;
                } else {
                    w.num(d)?;
                    w.tok(b"mul")?;
                    w.num(a)?;
                    w.tok(b"add")?;
                }
                if let Some(range) = range
                    && let (Some(lo), Some(hi)) = (range.get(2 * j), range.get(2 * j + 1))
                {
                    w.clip(*lo, *hi)?;
                }
            }
            if m > 1 {
                w.remove(m)?;
            }
            Ok(())
        }
        Shape::Calc {
            domain,
            range,
            body,
        } => {
            w.clip_all(domain)?;
            for token in body {
                match token.as_slice() {
                    b"{" => w.open()?,
                    b"}" => w.close()?,
                    other => w.tok(other)?,
                }
            }
            w.clip_all(range)
        }
        // A junction is unfolded before its leaves are written.
        Shape::Stitch { .. } | Shape::Sampled { .. } => Err(Fail::Sample),
    }
}

/// A function with one input: a junction — a list of pieces and an `ifelse` tree, otherwise — a
/// leaf.
/// The unfolding estimate — the rest of the program limit after what is already written. The links
/// and the bytes are spent from `budget`, a refusal of the record too: it is asked for again by the
/// next shading.
fn one(w: &mut Writer, shape: &Rc<Shape>, budget: &mut Budget) -> Result<(), Fail> {
    let start = w.out.len();
    let written = pieces(w, shape, budget);
    let new = w.out.get(start..).unwrap_or_default();
    budget.name(new).map_err(Fail::Budget)?;
    written
}

fn pieces(w: &mut Writer, shape: &Rc<Shape>, budget: &mut Budget) -> Result<(), Fail> {
    let Shape::Stitch { .. } = &**shape else {
        return leaf(w, shape);
    };
    let all = Map {
        a: 0.0,
        b: 1.0,
        lo: f64::NEG_INFINITY,
        hi: f64::INFINITY,
    };
    let mut flat = Flat {
        pieces: Vec::new(),
        left: PROGRAM.saturating_sub(w.out.len()),
        links: 0,
    };
    flatten(
        shape,
        (f64::NEG_INFINITY, f64::INFINITY),
        all,
        None,
        &mut flat,
    )?;
    budget.spend(flat.links).map_err(Fail::Budget)?;
    tree(w, &flat.pieces)
}

fn tree(w: &mut Writer, pieces: &[Piece]) -> Result<(), Fail> {
    match pieces {
        [] => Err(Fail::Sample),
        [piece] => {
            // The path goes from the inner link to the outer one; steps are written outer first.
            let mut path: Vec<&Link> = Vec::new();
            let mut at = piece.link.as_deref();
            while let Some(link) = at {
                path.push(link);
                at = link.up.as_deref();
            }
            for link in path.iter().rev() {
                w.clip(link.clip.0, link.clip.1)?;
                let [b0, b1, e0, e1] = link.encode;
                if b1 == b0 {
                    w.tok(b"pop")?;
                    w.num(e0)?;
                } else {
                    w.num(b0)?;
                    w.tok(b"sub")?;
                    w.num(e1 - e0)?;
                    w.tok(b"mul")?;
                    w.num(b1 - b0)?;
                    w.tok(b"div")?;
                    w.num(e0)?;
                    w.tok(b"add")?;
                }
            }
            leaf(w, &piece.leaf)?;
            // The `/Range` of junctions — inner first.
            for link in &path {
                if let Shape::Stitch {
                    range: Some(range), ..
                } = &*link.stitch
                {
                    w.clip_all(range)?;
                }
            }
            Ok(())
        }
        _ => {
            let mid = pieces.len() / 2;
            let (left, right) = pieces.split_at(mid);
            let start = right.first().map_or(0.0, |p| p.start);
            w.tok(b"dup")?;
            w.num(start as f32)?;
            w.tok(b"lt")?;
            w.open()?;
            tree(w, left)?;
            w.close()?;
            w.open()?;
            tree(w, right)?;
            w.close()?;
            w.tok(b"ifelse")
        }
    }
}

/// Body of the composition (without outer braces): t clamped by `domain`, f, g. The output — the
/// components of the alternate (for NChannel — C, M, Y, K).
pub(crate) fn compose(
    f: &FSpec,
    g: &GSpec,
    domain: [f32; 2],
    budget: &mut Budget,
) -> Result<Writer, Fail> {
    if f.sampled() || g.sampled() {
        return Err(Fail::Sample);
    }
    // Outer braces — level 1 (written by `finish`).
    let mut w = Writer {
        level: 1,
        depth: 1,
        ..Writer::default()
    };
    w.clip(domain[0], domain[1])?;
    match f {
        FSpec::Single(shape) => one(&mut w, shape, budget)?,
        FSpec::Array(list) => {
            let n = list.len();
            for (j, shape) in list.iter().enumerate() {
                if j == 0 {
                    w.tok(b"dup")?;
                } else {
                    w.int(j)?;
                    w.tok(b"index")?;
                }
                one(&mut w, shape, budget)?;
            }
            w.remove(n)?;
        }
        FSpec::Identity => {}
    }
    match g {
        GSpec::Tint(shape) => one(&mut w, shape, budget)?,
        GSpec::Mix(parts) => mix(&mut w, parts, budget)?,
    }
    if w.depth > DEPTH {
        return Err(Fail::Sample);
    }
    Ok(w)
}

/// Mixing R9 by components: c_k = 1 − Π(1 − contribution), contributions clamped to [0, 1].
fn mix(w: &mut Writer, parts: &[MixPart], budget: &mut Budget) -> Result<(), Fail> {
    let n = parts.len();
    for k in 0..4 {
        w.tok(b"1")?;
        for (i, part) in parts.iter().enumerate() {
            let at = (n - 1 - i) + 1 + k;
            match part {
                MixPart::Process(kk) if *kk == k => {
                    w.int(at)?;
                    w.tok(b"index")?;
                }
                MixPart::Spot(g) => {
                    w.int(at)?;
                    w.tok(b"index")?;
                    one(w, g, budget)?;
                    if k != 0 {
                        w.tok(b"4")?;
                        w.int(4 - k)?;
                        w.tok(b"roll")?;
                    }
                    for _ in 0..3 {
                        w.tok(b"pop")?;
                    }
                }
                _ => continue,
            }
            w.clip(0.0, 1.0)?;
            for token in [&b"1"[..], b"exch", b"sub", b"mul"] {
                w.tok(token)?;
            }
        }
        for token in [&b"1"[..], b"exch", b"sub"] {
            w.tok(token)?;
        }
    }
    w.int(n + 4)?;
    w.tok(b"4")?;
    w.tok(b"roll")?;
    for _ in 0..n {
        w.tok(b"pop")?;
    }
    Ok(())
}

/// The whole program: `{ body [projection onto the mask channels] }`; mask `None` — all outputs.
pub(crate) fn finish(body: &Writer, mask: Option<u8>) -> Result<Vec<u8>, Fail> {
    let mut w = Writer::default();
    w.tok(b"{")?;
    w.out.push(b' ');
    w.out.extend_from_slice(&body.out);
    if let Some(mask) = mask {
        for k in (0..4).rev() {
            if mask & (1 << k) == 0 {
                let above = (k + 1..4).filter(|j| mask & (1 << j) != 0).count();
                w.remove(above)?;
            }
        }
    }
    w.tok(b"}")?;
    if w.out.len() > PROGRAM {
        return Err(Fail::Limit(WRITTEN));
    }
    Ok(w.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_fit_sixteen() {
        assert_eq!(number(0.5).as_deref(), Some("0.5"));
        assert_eq!(number(-3.0).as_deref(), Some("-3"));
        assert_eq!(number(3e9).as_deref(), Some("3000000000.0"));
        let tiny = number(1.234_567_8e-10).expect("entry");
        assert!(tiny.len() <= 16 && tiny.contains('.'), "{tiny}");
        assert_eq!(number(f32::NAN), None);
        assert_eq!(number(1e20), None);
    }

    /// The bound of one composition does not add up over the shadings of a file, the work budget
    /// of the plan does: by the links of the junctions, also where the program cannot be written,
    /// and by the bytes of a program without junctions.
    #[test]
    fn compositions_spend_the_budget_of_the_plan() {
        let exp = |c0: Vec<f32>| {
            Rc::new(Shape::Exp {
                domain: [0.0, 1.0],
                range: None,
                c1: vec![0.5; c0.len()],
                c0,
                n: 1.0,
            })
        };
        let unwritable = 1e20;
        assert_eq!(number(unwritable), None);
        let stitched = Rc::new(Shape::stitch(
            [0.0, 1.0],
            None,
            vec![exp(vec![unwritable]); 20],
            (1..20).map(|k| k as f32 / 20.0).collect(),
            [0.0, 1.0].repeat(20),
        ));
        let most = usize::try_from(crate::plan::RULES_WORK).expect("a size");
        for (f, g, fits) in [
            (FSpec::Single(Rc::clone(&stitched)), stitched, false),
            (FSpec::Identity, exp(vec![0.25; OUTPUTS]), true),
        ] {
            let g = GSpec::Tint(g);
            let mut budget = Budget::default();
            let alone = compose(&f, &g, [0.0, 1.0], &mut budget);
            assert_eq!(alone.is_ok(), fits);
            let mut budget = Budget::default();
            budget.spend(most - 5).expect("work");
            match compose(&f, &g, [0.0, 1.0], &mut budget) {
                Err(Fail::Budget(error)) => assert_eq!(error.code, "pdf.limit"),
                other => panic!("no limit: {:?}", other.map(|w| w.out.len())),
            }
        }
    }

    #[test]
    fn tokens_skip_comments() {
        let list = tokens(b"{ 1 add % comment {\n dup{pop}if }");
        let text: Vec<&[u8]> = list.iter().map(Vec::as_slice).collect();
        assert_eq!(
            text,
            vec![
                &b"{"[..],
                b"1",
                b"add",
                b"dup",
                b"{",
                b"pop",
                b"}",
                b"if",
                b"}"
            ]
        );
    }
}
