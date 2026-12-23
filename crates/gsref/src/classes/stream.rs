//! Comparison by row bands.
//!
//! The side pushes its rows in order ([`Comparator::push`]); the comparator reads the
//! reference itself through a [`RowSource`]. Row y is classified by the one pixel rule of
//! the whole path once side, mask and reference hold rows up to min(y + m, h − 1): m = r
//! for data and max(r, 1) for the mask, r = `shift_radius`. Totals equal those of
//! [`super::compare`] and `compare_smooth` on the same page.
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

/// Prefix of spool file names (D5): `gsref-spool-<pid>-<n>`.
pub use super::spool::PREFIX as SPOOL_PREFIX;
use super::spool::{BUFFER, Record, Spool};
use super::{
    ABOVE, COMPOSITE, CRACK, EQUAL, Extra, Group, Marks, Pos, Presence, REAL, ROUND_MINUS,
    ROUND_PLUS, Region, Rule, SHIFT_MINUS, SHIFT_PLUS, Thresholds, UnitResult, UnitResults, Window,
    pixel,
};
use crate::read::rows::{Band, CompositeHasher, PageRows, PlaneHasher};
use crate::read::{ReadError, ReadErrorKind};
use crate::smooth::{SmoothStats, Source};
use crate::{Bits, Rendered, Samples};

/// The reference read by rows in any order (D6).
pub trait RowSource {
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    fn bits(&self) -> Bits;
    /// Plane names in the order of the band's planes.
    fn names(&self) -> Vec<Vec<u8>>;
    /// The band carries the 8-bit CMYK composite.
    fn has_composite(&self) -> bool;
    /// Rows `y..y + n` of all planes (and the composite) into `band`.
    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError>;
}

impl<S: RowSource + ?Sized> RowSource for &mut S {
    fn width(&self) -> u32 {
        (**self).width()
    }

    fn height(&self) -> u32 {
        (**self).height()
    }

    fn bits(&self) -> Bits {
        (**self).bits()
    }

    fn names(&self) -> Vec<Vec<u8>> {
        (**self).names()
    }

    fn has_composite(&self) -> bool {
        (**self).has_composite()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        (**self).read(y, n, band)
    }
}

impl RowSource for PageRows {
    fn width(&self) -> u32 {
        PageRows::width(self)
    }

    fn height(&self) -> u32 {
        PageRows::height(self)
    }

    fn bits(&self) -> Bits {
        PageRows::bits(self)
    }

    fn names(&self) -> Vec<Vec<u8>> {
        PageRows::names(self).map(<[u8]>::to_vec).collect()
    }

    fn has_composite(&self) -> bool {
        self.composite().is_some()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        PageRows::read(self, y, n, band)
    }
}

fn unreadable(message: impl Into<String>) -> ReadError {
    ReadError {
        kind: ReadErrorKind::Unreadable,
        message: message.into(),
    }
}

/// A whole [`Rendered`] as a row source: tests and small pages. RGB is not read.
#[derive(Clone, Copy, Debug)]
pub struct RenderedRows<'a>(pub &'a Rendered);

/// Rows `y..y + n` of a plane `w` samples wide into `out`.
fn copy_rows(src: &Samples, w: usize, y: usize, n: usize, out: &mut Samples) {
    let range = y * w..(y + n) * w;
    match (src, out) {
        (Samples::U8(src), Samples::U8(out)) => {
            out.clear();
            out.extend_from_slice(src.get(range).unwrap_or_default());
        }
        (Samples::U16(src), Samples::U16(out)) => {
            out.clear();
            out.extend_from_slice(src.get(range).unwrap_or_default());
        }
        (src, out) => {
            *out = Samples::blank(src.bits(), 0);
            copy_rows(src, w, y, n, out);
        }
    }
}

impl RowSource for RenderedRows<'_> {
    fn width(&self) -> u32 {
        self.0.width
    }

    fn height(&self) -> u32 {
        self.0.height
    }

    fn bits(&self) -> Bits {
        self.0.bits
    }

    fn names(&self) -> Vec<Vec<u8>> {
        self.0.plates.iter().map(|p| p.name.clone()).collect()
    }

    fn has_composite(&self) -> bool {
        self.0.composite.is_some()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        let page = self.0;
        if n == 0 || u64::from(y) + u64::from(n) > u64::from(page.height) {
            return Err(unreadable(format!(
                "rows {y}+{n} outside height {}",
                page.height
            )));
        }
        let (w, y, n) = (page.width as usize, y as usize, n as usize);
        band.planes.truncate(page.plates.len());
        while band.planes.len() < page.plates.len() {
            band.planes.push(Samples::blank(page.bits, 0));
        }
        for (slot, plate) in band.planes.iter_mut().zip(&page.plates) {
            copy_rows(&plate.ink, w, y, n, slot);
        }
        band.composite = page.composite.as_ref().map(|c| {
            let mut rows = band.composite.take().unwrap_or_default();
            rows.clear();
            rows.extend_from_slice(c.cmyk.get(y * w * 4..(y + n) * w * 4).unwrap_or_default());
            rows
        });
        (band.y, band.rows) = (y as u32, n as u32);
        Ok(())
    }
}

/// What the side streams (D2): plates in this name order, the 8-bit CMYK composite and the
/// mask of side width if present.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Head {
    pub width: u32,
    pub height: u32,
    pub bits: Bits,
    pub names: Vec<Vec<u8>>,
    pub composite: bool,
    pub mask: bool,
}

/// Rows of one push: each plate `rows × width` samples, the composite `rows × width × 4`
/// bytes (C, M, Y, K by pixel), the mask `rows × width`.
#[derive(Clone, Copy, Debug)]
pub struct Rows<'a> {
    pub rows: u32,
    pub plates: &'a [Samples],
    pub composite: Option<&'a [u8]>,
    pub mask: Option<&'a [Option<Source>]>,
}

/// Why the stream stops (D9); refusals of the side are results, not errors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamError {
    /// Rows out of order, a gap, a repeat, extra rows, `finish` before the last row.
    Order(String),
    /// The reference source failed.
    Read(ReadError),
    /// The spool cannot be created, written or read back, or it is broken.
    Spool(String),
    /// The spool went over its byte limit.
    SpoolLimit(u64),
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Order(message) => write!(f, "rows out of order: {message}"),
            Self::Read(error) => write!(f, "reference rows: {}", error.message),
            Self::Spool(message) => write!(f, "spool: {message}"),
            Self::SpoolLimit(max) => write!(f, "spool over {max} bytes"),
        }
    }
}

impl std::error::Error for StreamError {}

/// Settings of a comparator.
#[derive(Clone, Debug)]
pub struct Options {
    pub thresholds: Thresholds,
    /// Rows of one reference read (`n` of [`bound`]), at least 1.
    pub band: u32,
    /// Folder of the spool files (D5), created if missing; the caller owns it.
    pub spool_dir: PathBuf,
    /// Byte limit of all spools of the comparator.
    pub spool_max: u64,
}

// ---------- components by rows (D4) ----------

/// Sums of a component, merged on union.
pub(crate) trait Acc: Copy {
    fn merge(&mut self, other: &Self);
}

#[derive(Clone, Copy, Debug)]
struct Node<A> {
    parent: u32,
    /// Smallest pixel index (y · width + x).
    first: u64,
    last_row: u32,
    acc: A,
}

/// Union-find nodes with reuse of freed labels.
#[derive(Debug)]
struct Forest<A> {
    nodes: Vec<Node<A>>,
    free: Vec<u32>,
    /// Labels merged into another in the current row; freed after relabelling.
    dead: Vec<u32>,
}

impl<A: Acc> Forest<A> {
    fn alloc(&mut self, node: Node<A>) -> u32 {
        if let Some(label) = self.free.pop() {
            let mut node = node;
            node.parent = label;
            if let Some(slot) = self.nodes.get_mut(label as usize) {
                *slot = node;
            }
            label
        } else {
            let label = self.nodes.len() as u32;
            let mut node = node;
            node.parent = label;
            self.nodes.push(node);
            label
        }
    }

    fn find(&mut self, mut label: u32) -> u32 {
        let mut root = label;
        while let Some(node) = self.nodes.get(root as usize) {
            if node.parent == root {
                break;
            }
            root = node.parent;
        }
        while label != root {
            let Some(node) = self.nodes.get_mut(label as usize) else {
                break;
            };
            label = std::mem::replace(&mut node.parent, root);
        }
        root
    }

    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let Some(other) = self.nodes.get(rb as usize).copied() else {
            return;
        };
        if let Some(root) = self.nodes.get_mut(ra as usize) {
            root.first = root.first.min(other.first);
            root.last_row = root.last_row.max(other.last_row);
            root.acc.merge(&other.acc);
        }
        if let Some(node) = self.nodes.get_mut(rb as usize) {
            node.parent = ra;
        }
        self.dead.push(rb);
    }
}

/// Members of a held row: x, label, kind.
type Member = (u32, u32, u8);

/// Components by rows (D4): links by Chebyshev distance `radius`, pairs of equal kind. A
/// component closes when its last `radius` rows hold none of its pixels and leaves the
/// table, which does not grow with the page height.
#[derive(Debug)]
pub(crate) struct Labels<A> {
    radius: u32,
    width: u64,
    /// Rows within `radius` of the next one that have members: row, members by x.
    rows: VecDeque<(u32, Vec<Member>)>,
    spare: Vec<Vec<Member>>,
    forest: Forest<A>,
    /// Roots of open components.
    open: Vec<u32>,
    cursors: Vec<usize>,
}

impl<A: Acc> Labels<A> {
    pub(crate) fn new(radius: u32, width: u32) -> Self {
        Self {
            radius,
            width: u64::from(width),
            rows: VecDeque::new(),
            spare: Vec::new(),
            forest: Forest {
                nodes: Vec::new(),
                free: Vec::new(),
                dead: Vec::new(),
            },
            open: Vec::new(),
            cursors: Vec::new(),
        }
    }

    /// Close components that row `y` cannot reach; `closed` gets the smallest pixel index
    /// and the sums.
    fn close_before(&mut self, y: u32, closed: &mut impl FnMut(u64, A)) {
        let r = self.radius;
        while self
            .rows
            .front()
            .is_some_and(|(ry, _)| u64::from(*ry) + u64::from(r) < u64::from(y))
        {
            if let Some((_, mut members)) = self.rows.pop_front() {
                members.clear();
                self.spare.push(members);
            }
        }
        let forest = &mut self.forest;
        self.open.retain(|&label| {
            let Some(node) = forest.nodes.get(label as usize).copied() else {
                return false;
            };
            if u64::from(node.last_row) + u64::from(r) < u64::from(y) {
                closed(node.first, node.acc);
                forest.free.push(label);
                false
            } else {
                true
            }
        });
    }

    /// Members of row `y` by increasing x: x, kind, sums of the pixel. Rows come in
    /// increasing order.
    pub(crate) fn row(
        &mut self,
        y: u32,
        members: &[(u32, u8, A)],
        closed: &mut impl FnMut(u64, A),
    ) {
        self.close_before(y, closed);
        if members.is_empty() {
            return;
        }
        let r = self.radius;
        let mut current = self.spare.pop().unwrap_or_default();
        current.clear();
        self.cursors.clear();
        self.cursors.resize(self.rows.len(), 0);
        for &(x, kind, acc) in members {
            let label = self.forest.alloc(Node {
                parent: 0,
                first: u64::from(y) * self.width + u64::from(x),
                last_row: y,
                acc,
            });
            self.open.push(label);
            for ((_, held), cursor) in self.rows.iter().zip(self.cursors.iter_mut()) {
                while held
                    .get(*cursor)
                    .is_some_and(|m| u64::from(m.0) + u64::from(r) < u64::from(x))
                {
                    *cursor += 1;
                }
                let mut k = *cursor;
                while let Some(&(xx, other, other_kind)) = held.get(k) {
                    if u64::from(xx) > u64::from(x) + u64::from(r) {
                        break;
                    }
                    if other_kind == kind {
                        self.forest.union(label, other);
                    }
                    k += 1;
                }
            }
            for &(xx, other, other_kind) in current.iter().rev() {
                if u64::from(xx) + u64::from(r) < u64::from(x) {
                    break;
                }
                if other_kind == kind {
                    self.forest.union(label, other);
                }
            }
            current.push((x, label, kind));
        }
        // Every held label becomes its root; merged labels are then unreferenced.
        for member in self.rows.iter_mut().flat_map(|(_, m)| m.iter_mut()) {
            member.1 = self.forest.find(member.1);
        }
        for member in &mut current {
            member.1 = self.forest.find(member.1);
        }
        let forest = &mut self.forest;
        self.open
            .retain(|&l| forest.nodes.get(l as usize).is_some_and(|n| n.parent == l));
        forest.free.append(&mut forest.dead);
        self.rows.push_back((y, current));
    }

    /// Close every open component.
    pub(crate) fn finish(&mut self, closed: &mut impl FnMut(u64, A)) {
        self.close_before(u32::MAX, closed);
        // Rows near `u32::MAX` are not pages; close what is left anyway.
        for label in std::mem::take(&mut self.open) {
            if let Some(node) = self.forest.nodes.get(label as usize) {
                closed(node.first, node.acc);
            }
        }
        self.rows.clear();
        self.forest.nodes.clear();
        self.forest.free.clear();
    }

    /// Bytes held: the label table, held rows and buffers.
    pub(crate) fn held_bytes(&self) -> u64 {
        let member = std::mem::size_of::<Member>() as u64;
        let rows: u64 = self
            .rows
            .iter()
            .map(|(_, m)| m.capacity() as u64 * member)
            .sum::<u64>()
            + self
                .spare
                .iter()
                .map(|m| m.capacity() as u64 * member)
                .sum::<u64>();
        rows + self.forest.nodes.capacity() as u64 * std::mem::size_of::<Node<A>>() as u64
            + (self.forest.free.capacity()
                + self.forest.dead.capacity()
                + self.open.capacity()
                + self.cursors.capacity()) as u64
                * 8
    }
}

/// Size and plus count of a shift group.
#[derive(Clone, Copy, Debug, Default)]
struct Shifts {
    size: usize,
    plus: usize,
}

impl Acc for Shifts {
    fn merge(&mut self, other: &Self) {
        self.size += other.size;
        self.plus += other.plus;
    }
}

/// Size of a component.
#[derive(Clone, Copy, Debug, Default)]
struct Size(u64);

impl Acc for Size {
    fn merge(&mut self, other: &Self) {
        self.0 += other.0;
    }
}

/// A spot of tolerance candidates: size and source.
#[derive(Clone, Copy, Debug)]
struct Spot {
    size: u64,
    source: Source,
}

impl Acc for Spot {
    fn merge(&mut self, other: &Self) {
        self.size += other.size;
    }
}

// ---------- held rows ----------

/// Rows of one channel cropped to the common width, from row `first`.
#[derive(Debug, Default)]
struct Held<T> {
    first: u32,
    data: Vec<T>,
}

impl<T: Copy + Default> Held<T> {
    fn at(&self, w: usize, (x, y): Pos) -> T {
        let Some(row) = y.checked_sub(self.first as usize) else {
            return T::default();
        };
        self.data.get(row * w + x).copied().unwrap_or_default()
    }

    /// Drop rows before `y`.
    fn keep_from(&mut self, w: usize, y: u32) {
        if y > self.first {
            let rows = (y - self.first) as usize;
            let cut = (rows * w).min(self.data.len());
            self.data.drain(..cut);
            self.first = y;
        }
    }

    fn held_bytes(&self) -> u64 {
        (self.data.capacity() * std::mem::size_of::<T>()) as u64
    }
}

/// Where a unit channel takes its samples: a held plane or zeros.
#[derive(Clone, Copy, Debug)]
enum Chan {
    Held(usize),
    Blank,
}

/// The [`Window`] of one unit over the held rows.
struct UnitWin<'a> {
    a: &'a [Chan],
    b: &'a [Chan],
    side: &'a [Held<u16>],
    reference: &'a [Held<u16>],
    mask: Option<&'a Held<Option<Source>>>,
    w: usize,
    h: usize,
}

impl UnitWin<'_> {
    fn value(planes: &[Held<u16>], chan: Chan, w: usize, p: Pos) -> u32 {
        match chan {
            Chan::Held(k) => planes.get(k).map_or(0, |held| u32::from(held.at(w, p))),
            Chan::Blank => 0,
        }
    }

    fn a(&self, chan: Chan, p: Pos) -> u32 {
        Self::value(self.side, chan, self.w, p)
    }

    fn b(&self, chan: Chan, p: Pos) -> u32 {
        Self::value(self.reference, chan, self.w, p)
    }
}

impl Window for UnitWin<'_> {
    fn width(&self) -> usize {
        self.w
    }

    fn height(&self) -> usize {
        self.h
    }

    fn a_eq_b(&self, p: Pos, q: Pos) -> bool {
        self.a
            .iter()
            .zip(self.b)
            .all(|(&a, &b)| self.a(a, p) == self.b(b, q))
    }

    fn cross_delta(&self, p: Pos, q: Pos) -> u32 {
        self.a
            .iter()
            .zip(self.b)
            .map(|(&a, &b)| self.a(a, p).abs_diff(self.b(b, q)))
            .max()
            .unwrap_or(0)
    }

    fn ink(&self, p: Pos) -> (u64, u64) {
        let a = self.a.iter().map(|&c| u64::from(self.a(c, p))).sum();
        let b = self.b.iter().map(|&c| u64::from(self.b(c, p))).sum();
        (a, b)
    }

    fn masked(&self) -> bool {
        self.mask.is_some()
    }

    fn mask(&self, p: Pos) -> Option<Source> {
        self.mask.and_then(|m| m.at(self.w, p))
    }
}

// ---------- units ----------

/// Index of a side plate and a reference plane in the unit, for hashes.
#[derive(Clone, Copy, Debug)]
enum Hashed {
    Plate(Option<usize>, Option<usize>),
    Composite,
}

/// Sums of a real region (phase 2).
#[derive(Clone, Copy, Debug)]
struct Area {
    bbox: [u32; 4],
    area: usize,
    max_delta: u32,
    ink_delta: i64,
}

impl Acc for Area {
    fn merge(&mut self, other: &Self) {
        self.bbox = [
            self.bbox[0].min(other.bbox[0]),
            self.bbox[1].min(other.bbox[1]),
            self.bbox[2].max(other.bbox[2]),
            self.bbox[3].max(other.bbox[3]),
        ];
        self.area += other.area;
        self.max_delta = self.max_delta.max(other.max_delta);
        self.ink_delta += other.ink_delta;
    }
}

struct UnitState {
    result: UnitResult,
    hashed: Hashed,
    bits: Bits,
    a: Vec<Chan>,
    b: Vec<Chan>,
    extra: Extra,
    smooth: BTreeMap<Source, SmoothStats>,
    shift: Labels<Shifts>,
    scatter: Labels<Shifts>,
    round: Labels<Size>,
    spots: Labels<Spot>,
    biased: Vec<(u64, Group)>,
    scattered: usize,
    systematic: usize,
    /// Differing pixels (D5); created at the first one.
    spool: Option<Spool>,
}

impl UnitState {
    fn new(name: Vec<u8>, presence: Presence, a: Vec<Chan>, b: Vec<Chan>, n: u64, w: u32) -> Self {
        Self {
            result: UnitResult {
                name,
                presence,
                n,
                diff: 0,
                rounding: 0,
                shift: 0,
                shift_plus: 0,
                shift_minus: 0,
                page_bias: false,
                biased_groups: Vec::new(),
                real: 0,
                real_comps: 0,
                real_big: 0,
                real_maxd: 0,
                ink_ours: 0,
                ink_ref: 0,
                marks: Marks::default(),
                regions: Vec::new(),
                hash_side: Vec::new(),
                hash_ref: Vec::new(),
                smooth: Vec::new(),
            },
            hashed: Hashed::Composite,
            bits: Bits::Eight,
            a,
            b,
            extra: Extra::default(),
            smooth: BTreeMap::new(),
            shift: Labels::new(1, w),
            scatter: Labels::new(1, w),
            round: Labels::new(1, w),
            spots: Labels::new(1, w),
            biased: Vec::new(),
            scattered: 0,
            systematic: 0,
            spool: None,
        }
    }

    fn held_bytes(&self) -> u64 {
        self.shift.held_bytes()
            + self.scatter.held_bytes()
            + self.round.held_bytes()
            + self.spots.held_bytes()
            + self.spool.as_ref().map_or(0, Spool::held_bytes)
    }
}

/// Members of one row by labeler, reused from row to row.
#[derive(Debug, Default)]
struct RowMembers {
    shift: Vec<(u32, u8, Shifts)>,
    round: Vec<(u32, u8, Size)>,
    spots: Vec<(u32, u8, Spot)>,
}

/// The result of a finished stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Streamed {
    pub results: UnitResults,
    /// Windows of the largest real regions, as `report::windows` gives them (D7).
    pub windows: Vec<crate::report::Window>,
    /// Bytes written to the spools of all units.
    pub spool_bytes: u64,
    /// Largest [`Comparator::held_bytes`] seen, phase 2 included.
    pub peak_held: u64,
}

fn spool_error(error: std::io::Error) -> StreamError {
    StreamError::Spool(error.to_string())
}

/// The spool folder and its byte limit, the bytes written.
struct SpoolBudget {
    dir: PathBuf,
    max: u64,
    bytes: u64,
}

/// A page compared by row bands (D2): the side pushes, the comparator reads the reference.
pub struct Comparator<S: RowSource> {
    head: Head,
    ref_head: Head,
    source: S,
    t: Thresholds,
    band_rows: u32,
    results: UnitResults,
    /// Common part.
    w: usize,
    h: u32,
    /// Margin of held rows: max(r, 1) with a mask, r without.
    margin: u32,
    next: u32,
    classified: u32,
    side: Vec<Held<u16>>,
    mask: Option<Held<Option<Source>>>,
    reference: Vec<Held<u16>>,
    ref_next: u32,
    band: Band,
    side_hash: Vec<Option<PlaneHasher>>,
    side_composite_hash: Option<CompositeHasher>,
    ref_hash: Vec<Option<PlaneHasher>>,
    ref_composite_hash: Option<CompositeHasher>,
    units: Vec<UnitState>,
    members: RowMembers,
    spool: SpoolBudget,
    peak: u64,
}

impl Head {
    /// The shape of a reference source as a head (no mask).
    pub fn of(source: &impl RowSource) -> Self {
        Self {
            width: source.width(),
            height: source.height(),
            bits: source.bits(),
            names: source.names(),
            composite: source.has_composite(),
            mask: false,
        }
    }
}

/// Upper estimate of [`Comparator::held_bytes`] (D10) for a side with `head` against a
/// reference shaped `reference`, reference bands of `n` rows; the output
/// (`biased_groups`) is not included.
pub fn bound(head: &Head, reference: &Head, n: u32, t: &Thresholds) -> u64 {
    let n = u64::from(n.max(1));
    let m = u64::from(t.shift_radius.max(1));
    let w = u64::from(head.width.min(reference.width));
    let composite = head.composite && reference.composite;
    let extra = if composite { 4 } else { 0 };
    // Held rows: a chunk of n side rows, n reference rows read ahead, margins on both sides;
    // `Vec` capacity at most twice the length.
    let rows = 2 * n + 2 * m + 2;
    let planes = head.names.len() as u64 + reference.names.len() as u64 + 2 * extra;
    let held = 2 * rows * w * 2 * planes;
    let mask = if head.mask {
        2 * rows * w * std::mem::size_of::<Option<Source>>() as u64
    } else {
        0
    };
    let depth = u64::from(reference.bits.depth() / 8).max(1);
    let band = 2 * n * u64::from(reference.width) * (reference.names.len() as u64 * depth + extra);
    let units = head.names.len() as u64 + reference.names.len() as u64 + 1;
    let per_unit = Labels::<Shifts>::bound(1, w)
        + Labels::<Shifts>::bound(u64::from(t.scatter_radius), w)
        + Labels::<Size>::bound(1, w)
        + Labels::<Spot>::bound(1, w)
        + Labels::<Area>::bound(1, w)
        + 2 * BUFFER as u64
        + 64;
    let members = 2 * w * 3 * 24;
    held + mask + band + units * per_unit + members
}

impl<A: Acc> Labels<A> {
    /// Upper estimate of [`Labels::held_bytes`] for `radius` and `width`.
    fn bound(radius: u64, width: u64) -> u64 {
        let slots = (radius + 2) * width;
        2 * slots
            * (std::mem::size_of::<Member>() as u64 + std::mem::size_of::<Node<A>>() as u64 + 32)
    }
}

impl<S: RowSource> Comparator<S> {
    /// A comparator of a side with `head` against `source`. A side of another bit depth
    /// is refused (`side.bits`) before any row.
    pub fn new(head: Head, source: S, options: Options) -> Self {
        let t = options.thresholds;
        let ref_head = Head::of(&source);
        let (ref_w, ref_h) = (ref_head.width, ref_head.height);
        let (w, h) = (head.width.min(ref_w), head.height.min(ref_h));
        let mut results = UnitResults {
            refusal: None,
            side_size: (head.width, head.height),
            ref_size: (ref_w, ref_h),
            width: w,
            height: h,
            size_equal: head.width.abs_diff(ref_w) <= t.size
                && head.height.abs_diff(ref_h) <= t.size,
            plates_equal: true,
            units: Vec::new(),
        };
        if head.bits != ref_head.bits {
            results.refusal = Some("side.bits");
        }
        let r = t.shift_radius;
        let margin = if head.mask { r.max(1) } else { r };
        let names = &ref_head.names;
        let composite = head.composite && ref_head.composite;
        let plates = head.names.len();
        let mut units = Vec::new();
        let n = u64::from(w) * u64::from(h);
        if results.refusal.is_none() {
            let mut used = vec![false; plates];
            for (j, name) in names.iter().enumerate() {
                let found = head
                    .names
                    .iter()
                    .enumerate()
                    .position(|(k, p)| !used.get(k).copied().unwrap_or(true) && p == name);
                if let Some(slot) = found.and_then(|k| used.get_mut(k)) {
                    *slot = true;
                }
                let (presence, a) = match found {
                    Some(k) => (Presence::Both, Chan::Held(k)),
                    None => (Presence::ReferenceOnly, Chan::Blank),
                };
                let mut unit =
                    UnitState::new(name.clone(), presence, vec![a], vec![Chan::Held(j)], n, w);
                unit.hashed = Hashed::Plate(found, Some(j));
                unit.bits = head.bits;
                units.push(unit);
            }
            for (k, name) in head.names.iter().enumerate() {
                if used.get(k).copied().unwrap_or(true) {
                    continue;
                }
                let mut unit = UnitState::new(
                    name.clone(),
                    Presence::SideOnly,
                    vec![Chan::Held(k)],
                    vec![Chan::Blank],
                    n,
                    w,
                );
                unit.hashed = Hashed::Plate(Some(k), None);
                unit.bits = head.bits;
                units.push(unit);
            }
            results.plates_equal = units.iter().all(|u| u.result.presence == Presence::Both);
            if composite {
                let a = (0..4).map(|c| Chan::Held(plates + c)).collect();
                let b = (0..4).map(|c| Chan::Held(names.len() + c)).collect();
                units.push(UnitState::new(
                    COMPOSITE.to_vec(),
                    Presence::Both,
                    a,
                    b,
                    n,
                    w,
                ));
            }
            for unit in &mut units {
                unit.scatter = Labels::new(t.scatter_radius, w);
            }
        }
        let side_planes = plates + if composite { 4 } else { 0 };
        let ref_planes = names.len() + if composite { 4 } else { 0 };
        Self {
            side_hash: head
                .names
                .iter()
                .map(|name| Some(PlaneHasher::new(name, head.width, head.height, head.bits)))
                .collect(),
            side_composite_hash: composite.then(|| CompositeHasher::new(head.width, head.height)),
            ref_hash: names
                .iter()
                .map(|name| Some(PlaneHasher::new(name, ref_w, ref_h, ref_head.bits)))
                .collect(),
            ref_composite_hash: composite.then(|| CompositeHasher::new(ref_w, ref_h)),
            mask: head.mask.then(Held::default),
            head,
            ref_head,
            source,
            band_rows: options.band.max(1),
            results,
            w: w as usize,
            h,
            margin,
            next: 0,
            classified: 0,
            side: (0..side_planes).map(|_| Held::default()).collect(),
            reference: (0..ref_planes).map(|_| Held::default()).collect(),
            ref_next: 0,
            band: Band::new(),
            units,
            members: RowMembers::default(),
            spool: SpoolBudget {
                dir: options.spool_dir,
                max: options.spool_max,
                bytes: 0,
            },
            peak: 0,
            t,
        }
    }

    /// The side refusal, if any; pushes after it are ignored.
    pub fn refusal(&self) -> Option<&'static str> {
        self.results.refusal
    }

    /// Upper estimate of [`Self::held_bytes`]: [`bound`] of this head and reference.
    pub fn bound(&self) -> u64 {
        bound(&self.head, &self.ref_head, self.band_rows, &self.t)
    }

    /// Bytes written to the spools so far.
    pub fn spool_bytes(&self) -> u64 {
        self.spool.bytes
    }

    fn refuse(&mut self, code: &'static str) {
        self.results.refusal = Some(code);
        self.results.units.clear();
        self.units.clear();
        self.side.clear();
        self.reference.clear();
        self.mask = None;
    }

    /// Rows `y0..y0 + rows.rows` of the side, in order (D2). They are taken by chunks of
    /// the reference band, so held rows do not depend on the push size.
    pub fn push(&mut self, y0: u32, rows: &Rows<'_>) -> Result<(), StreamError> {
        if y0 != self.next {
            return Err(StreamError::Order(format!(
                "rows from {y0}, expected {}",
                self.next
            )));
        }
        if rows.rows == 0 {
            return Err(StreamError::Order(format!("no rows at {y0}")));
        }
        if u64::from(y0) + u64::from(rows.rows) > u64::from(self.head.height) {
            return Err(StreamError::Order(format!(
                "rows {y0}+{} past height {}",
                rows.rows, self.head.height
            )));
        }
        if self.results.refusal.is_some() {
            self.next = y0 + rows.rows;
            return Ok(());
        }
        let (sw, n) = (self.head.width as usize, rows.rows as usize);
        let area = sw * n;
        let format_ok = rows.plates.len() == self.head.names.len()
            && rows
                .plates
                .iter()
                .all(|p| p.len() == area && p.bits() == self.head.bits)
            && rows.composite.is_some() == self.head.composite
            && rows.composite.is_none_or(|c| c.len() == area * 4)
            && rows.mask.is_some() == self.head.mask
            && rows.mask.is_none_or(|m| m.len() == area);
        if !format_ok {
            self.next = y0 + rows.rows;
            self.refuse("side.format");
            return Ok(());
        }
        for (hasher, plate) in self.side_hash.iter_mut().zip(rows.plates) {
            if let Some(hasher) = hasher {
                hasher.update(plate);
            }
        }
        if let (Some(hasher), Some(cmyk)) = (&mut self.side_composite_hash, rows.composite) {
            hasher.update(cmyk);
        }
        let w = self.w;
        let chunk = self.band_rows as usize;
        let mut start = 0;
        while start < n {
            let end = (start + chunk).min(n);
            let common_end = (self.h.saturating_sub(y0) as usize).min(end);
            for (held, plate) in self.side.iter_mut().zip(rows.plates) {
                for row in start..common_end {
                    let range = row * sw..row * sw + w;
                    match plate {
                        Samples::U8(v) => held.data.extend(
                            v.get(range)
                                .unwrap_or_default()
                                .iter()
                                .map(|&s| u16::from(s)),
                        ),
                        Samples::U16(v) => held
                            .data
                            .extend_from_slice(v.get(range).unwrap_or_default()),
                    }
                }
            }
            if self.side_composite_hash.is_some()
                && let Some(cmyk) = rows.composite
            {
                let plates = self.head.names.len();
                for c in 0..4 {
                    if let Some(held) = self.side.get_mut(plates + c) {
                        for row in start..common_end {
                            let at = row * sw * 4;
                            held.data.extend(
                                cmyk.get(at..at + w * 4)
                                    .unwrap_or_default()
                                    .iter()
                                    .skip(c)
                                    .step_by(4)
                                    .map(|&s| u16::from(s)),
                            );
                        }
                    }
                }
            }
            if let (Some(held), Some(mask)) = (&mut self.mask, rows.mask) {
                for row in start..common_end {
                    held.data
                        .extend_from_slice(mask.get(row * sw..row * sw + w).unwrap_or_default());
                }
            }
            self.next = y0 + end as u32;
            self.advance()?;
            start = end;
        }
        Ok(())
    }

    /// Classify every row the held rows allow, then drop rows no longer needed.
    fn advance(&mut self) -> Result<(), StreamError> {
        let ready = if self.next >= self.h {
            self.h
        } else {
            self.next.saturating_sub(self.margin)
        };
        if ready <= self.classified {
            return Ok(());
        }
        let need = ready.saturating_add(self.t.shift_radius).min(self.h);
        self.read_reference(need)?;
        self.peak = self.peak.max(self.held_bytes());
        for y in self.classified..ready {
            self.classify_row(y)?;
        }
        self.classified = ready;
        self.peak = self.peak.max(self.held_bytes());
        let keep = ready.saturating_sub(self.t.shift_radius.max(1));
        let w = self.w;
        for held in self.side.iter_mut().chain(self.reference.iter_mut()) {
            held.keep_from(w, keep);
        }
        if let Some(mask) = &mut self.mask {
            mask.keep_from(w, keep);
        }
        Ok(())
    }

    /// Read reference rows up to `upto` (exclusive) by bands; rows past the common part
    /// only feed the hashes.
    fn read_reference(&mut self, upto: u32) -> Result<(), StreamError> {
        let ref_h = self.ref_head.height;
        let rw = self.ref_head.width as usize;
        while self.ref_next < upto.min(ref_h) {
            let y = self.ref_next;
            let n = self.band_rows.min(ref_h - y);
            self.source
                .read(y, n, &mut self.band)
                .map_err(StreamError::Read)?;
            let (w, nn) = (self.w, n as usize);
            let planes = self.band.planes.len();
            let wrong = planes != self.ref_hash.len()
                || self.band.planes.iter().any(|p| p.len() != rw * nn)
                || (self.ref_composite_hash.is_some()
                    && self
                        .band
                        .composite
                        .as_ref()
                        .is_none_or(|c| c.len() != rw * nn * 4));
            if wrong {
                return Err(StreamError::Read(unreadable(format!(
                    "band {y}+{n} of another size than the source"
                ))));
            }
            for (hasher, plane) in self.ref_hash.iter_mut().zip(&self.band.planes) {
                if let Some(hasher) = hasher {
                    hasher.update(plane);
                }
            }
            if let (Some(hasher), Some(cmyk)) = (&mut self.ref_composite_hash, &self.band.composite)
            {
                hasher.update(cmyk);
            }
            let common = (self.h.saturating_sub(y) as usize).min(nn);
            for (held, plane) in self.reference.iter_mut().zip(&self.band.planes) {
                for row in 0..common {
                    let range = row * rw..row * rw + w;
                    match plane {
                        Samples::U8(v) => held.data.extend(
                            v.get(range)
                                .unwrap_or_default()
                                .iter()
                                .map(|&s| u16::from(s)),
                        ),
                        Samples::U16(v) => held
                            .data
                            .extend_from_slice(v.get(range).unwrap_or_default()),
                    }
                }
            }
            if self.ref_composite_hash.is_some()
                && let Some(cmyk) = &self.band.composite
            {
                for c in 0..4 {
                    if let Some(held) = self.reference.get_mut(planes + c) {
                        for row in 0..common {
                            let at = row * rw * 4;
                            held.data.extend(
                                cmyk.get(at..at + w * 4)
                                    .unwrap_or_default()
                                    .iter()
                                    .skip(c)
                                    .step_by(4)
                                    .map(|&s| u16::from(s)),
                            );
                        }
                    }
                }
            }
            self.ref_next = y + n;
        }
        Ok(())
    }

    fn classify_row(&mut self, y: u32) -> Result<(), StreamError> {
        let t = &self.t;
        let (w, h) = (self.w, self.h as usize);
        let members = &mut self.members;
        let budget = &mut self.spool;
        for unit in &mut self.units {
            let win = UnitWin {
                a: &unit.a,
                b: &unit.b,
                side: &self.side,
                reference: &self.reference,
                mask: self.mask.as_ref(),
                w,
                h,
            };
            let rule = Rule {
                t,
                bits: unit.bits,
                r: t.shift_radius as isize,
            };
            members.shift.clear();
            members.round.clear();
            members.spots.clear();
            for x in 0..w {
                let p = (x, y as usize);
                let (class, source) = pixel(
                    &win,
                    p,
                    &rule,
                    &mut unit.smooth,
                    &mut unit.result,
                    &mut unit.extra,
                );
                if class == EQUAL {
                    continue;
                }
                let mut delta = [0i32; 4];
                for ((slot, &a), &b) in delta.iter_mut().zip(&unit.a).zip(&unit.b) {
                    *slot = win.a(a, p) as i32 - win.b(b, p) as i32;
                }
                let spool = match &mut unit.spool {
                    Some(spool) => spool,
                    None => unit
                        .spool
                        .insert(Spool::create(&budget.dir, unit.a.len()).map_err(spool_error)?),
                };
                let record = Record {
                    index: y as u64 * w as u64 + x as u64,
                    class,
                    source,
                    delta,
                };
                budget.bytes += spool.write(&record).map_err(spool_error)?;
                if budget.bytes > budget.max {
                    return Err(StreamError::SpoolLimit(budget.max));
                }
                let x = x as u32;
                match class {
                    SHIFT_PLUS | SHIFT_MINUS => members.shift.push((
                        x,
                        0,
                        Shifts {
                            size: 1,
                            plus: usize::from(class == SHIFT_PLUS),
                        },
                    )),
                    ROUND_PLUS | ROUND_MINUS => members.round.push((x, class, Size(1))),
                    ABOVE | CRACK => {
                        if let Some(source) = source {
                            members
                                .spots
                                .push((x, source as u8, Spot { size: 1, source }));
                        }
                    }
                    _ => {}
                }
            }
            let (group, biased) = (&mut unit.biased, t);
            unit.shift.row(y, &members.shift, &mut |first, g: Shifts| {
                if g.size >= biased.sign_group && biased.biased(g.plus, g.size - g.plus) {
                    group.push((
                        first,
                        Group {
                            size: g.size,
                            plus: g.plus,
                            minus: g.size - g.plus,
                        },
                    ));
                }
            });
            let scattered = &mut unit.scattered;
            unit.scatter.row(y, &members.shift, &mut |_, g: Shifts| {
                if g.size >= t.sign_group && t.biased(g.plus, g.size - g.plus) {
                    *scattered += 1;
                }
            });
            let systematic = &mut unit.systematic;
            unit.round.row(y, &members.round, &mut |_, s: Size| {
                if s.0 >= t.rounding_region as u64 {
                    *systematic += 1;
                }
            });
            let smooth = &mut unit.smooth;
            unit.spots.row(y, &members.spots, &mut |_, s: Spot| {
                if let Some(stats) = smooth.get_mut(&s.source) {
                    stats.spots += u64::from(s.size >= 2);
                    stats.spot_max = stats.spot_max.max(s.size);
                }
            });
        }
        Ok(())
    }

    /// Bytes of the working state (D10): held rows, the reference band, labels, open
    /// components and spool buffers; not the output (`biased_groups`).
    pub fn held_bytes(&self) -> u64 {
        let held: u64 = self
            .side
            .iter()
            .chain(&self.reference)
            .map(Held::held_bytes)
            .sum();
        let mask = self.mask.as_ref().map_or(0, Held::held_bytes);
        let band: u64 = self
            .band
            .planes
            .iter()
            .map(|p| match p {
                Samples::U8(v) => v.capacity() as u64,
                Samples::U16(v) => v.capacity() as u64 * 2,
            })
            .sum::<u64>()
            + self
                .band
                .composite
                .as_ref()
                .map_or(0, |c| c.capacity() as u64);
        let members = (self.members.shift.capacity() * std::mem::size_of::<(u32, u8, Shifts)>()
            + self.members.round.capacity() * std::mem::size_of::<(u32, u8, Size)>()
            + self.members.spots.capacity() * std::mem::size_of::<(u32, u8, Spot)>())
            as u64;
        held + mask + band + members + self.units.iter().map(UnitState::held_bytes).sum::<u64>()
    }

    /// Finish after the last side row: the remaining reference rows feed the hashes, then
    /// phase 2 and the totals of every unit. Spools are removed on return.
    pub fn finish(mut self) -> Result<Streamed, StreamError> {
        if self.next != self.head.height {
            return Err(StreamError::Order(format!(
                "finish after {} of {} rows",
                self.next, self.head.height
            )));
        }
        if self.results.refusal.is_some() {
            return Ok(Streamed {
                results: self.results,
                windows: Vec::new(),
                spool_bytes: 0,
                peak_held: self.peak,
            });
        }
        self.advance()?;
        let ref_h = self.ref_head.height;
        self.read_reference(ref_h)?;
        let side_hash: Vec<Option<[u8; 32]>> = self
            .side_hash
            .iter_mut()
            .map(|h| h.take().map(PlaneHasher::finish))
            .collect();
        let ref_hash: Vec<Option<[u8; 32]>> = self
            .ref_hash
            .iter_mut()
            .map(|h| h.take().map(PlaneHasher::finish))
            .collect();
        let composite_hashes = (
            self.side_composite_hash.take().map(CompositeHasher::finish),
            self.ref_composite_hash.take().map(CompositeHasher::finish),
        );
        let t = self.t.clone();
        let base = self.held_bytes();
        let (w, h) = (self.w, self.h);
        for k in 0..self.units.len() {
            let Some(unit) = self.units.get_mut(k) else {
                continue;
            };
            match unit.hashed {
                Hashed::Plate(k, j) => {
                    unit.result.hash_side = k
                        .and_then(|k| side_hash.get(k).copied().flatten())
                        .into_iter()
                        .collect();
                    unit.result.hash_ref = j
                        .and_then(|j| ref_hash.get(j).copied().flatten())
                        .into_iter()
                        .collect();
                }
                Hashed::Composite => {
                    unit.result.hash_side = composite_hashes.0.into_iter().collect();
                    unit.result.hash_ref = composite_hashes.1.into_iter().collect();
                }
            }
            let phase2 = finish_unit(unit, &t, w, h)?;
            self.peak = self.peak.max(base + phase2);
            let result = unit.result.clone();
            self.results.units.push(result);
        }
        let windows = self.windows()?;
        self.peak = self.peak.max(self.held_bytes());
        // The spools go when the comparator finishes.
        self.units.clear();
        Ok(Streamed {
            results: self.results,
            windows,
            spool_bytes: self.spool.bytes,
            peak_held: self.peak,
        })
    }
}

/// Totals of a unit after its last row: tolerance by source, phase 2 (D5), groups and
/// marks. Returns the bytes phase 2 held at most.
fn finish_unit(unit: &mut UnitState, t: &Thresholds, w: usize, h: u32) -> Result<u64, StreamError> {
    let (biased, scattered, systematic, smooth) = (
        &mut unit.biased,
        &mut unit.scattered,
        &mut unit.systematic,
        &mut unit.smooth,
    );
    unit.shift.finish(&mut |first, g: Shifts| {
        if g.size >= t.sign_group && t.biased(g.plus, g.size - g.plus) {
            biased.push((
                first,
                Group {
                    size: g.size,
                    plus: g.plus,
                    minus: g.size - g.plus,
                },
            ));
        }
    });
    unit.scatter.finish(&mut |_, g: Shifts| {
        if g.size >= t.sign_group && t.biased(g.plus, g.size - g.plus) {
            *scattered += 1;
        }
    });
    unit.round.finish(&mut |_, s: Size| {
        if s.0 >= t.rounding_region as u64 {
            *systematic += 1;
        }
    });
    unit.spots.finish(&mut |_, s: Spot| {
        if let Some(stats) = smooth.get_mut(&s.source) {
            stats.spots += u64::from(s.size >= 2);
            stats.spot_max = stats.spot_max.max(s.size);
        }
    });
    // Spots were sought for every source; the whole path seeks them only for sources the
    // share leaves open, so decided ones keep 0 (D3).
    let decided = |s: &SmoothStats| -> bool {
        let per = t.smooth_per(s.source);
        let count = s.above + s.edge_crack;
        count > 0 && (per == 0 || count.saturating_mul(per) > s.mask)
    };
    for s in unit.smooth.values_mut() {
        let count = s.above + s.edge_crack;
        if decided(s) {
            s.spots = 0;
            s.spot_max = 0;
        }
        s.over = count > 0 && (decided(s) || s.spot_max > t.smooth_spot(s.source));
    }
    let held = phase2(unit, w, h)?;
    let result = &mut unit.result;
    if unit.bits == Bits::Sixteen {
        result.marks.wide16 = Some(unit.extra.wide);
    }
    result.smooth = std::mem::take(&mut unit.smooth).into_values().collect();
    result.page_bias = t.biased(result.shift_plus as usize, result.shift_minus as usize);
    unit.biased.sort_by_key(|(first, _)| *first);
    result.biased_groups = unit.biased.iter().map(|(_, g)| *g).collect();
    result.marks.scattered_bias = unit.scattered;
    result.marks.systematic_rounding = unit.systematic;
    let ink_ref = result.ink_ref as f64;
    result.marks.ink = (result.ink_ours.abs_diff(result.ink_ref) as f64) / ink_ref.max(1.0) > t.ink;
    Ok(held)
}

/// Phase 2 (D5): `ABOVE` and `CRACK` of a source with `over` become real; real pixels
/// gather into regions of radius 1. Returns the bytes held at most.
fn phase2(unit: &mut UnitState, w: usize, h: u32) -> Result<u64, StreamError> {
    let Some(spool) = &mut unit.spool else {
        return Ok(0);
    };
    let channels = unit.a.len();
    let smooth = &unit.smooth;
    let result = &mut unit.result;
    let mut labels = Labels::<Area>::new(1, w as u32);
    let mut members: Vec<(u32, u8, Area)> = Vec::new();
    let mut top: Vec<(u64, Region)> = Vec::new();
    let (mut count, mut big) = (0u64, 0u64);
    let mut close = |first: u64, a: Area| {
        count += 1;
        big = big.max(a.area as u64);
        top.push((
            first,
            Region {
                bbox: a.bbox,
                area: a.area,
                max_delta: a.max_delta,
                ink_delta: a.ink_delta,
            },
        ));
        if top.len() > 64 {
            top.sort_by_key(|(first, r)| (std::cmp::Reverse(r.area), *first));
            top.truncate(8);
        }
    };
    let mut peak = 0u64;
    let limit = w as u64 * u64::from(h);
    let mut reader = spool.reader(limit).map_err(spool_error)?;
    let mut row: Option<u32> = None;
    while let Some(record) = reader.next_record().map_err(spool_error)? {
        let over = |s: Option<Source>| s.and_then(|s| smooth.get(&s)).is_some_and(|s| s.over);
        let real = record.class == REAL
            || ((record.class == ABOVE || record.class == CRACK) && over(record.source));
        if !real {
            continue;
        }
        let (max_delta, ink_delta) = record.sums(channels);
        if record.class != REAL {
            result.real += 1;
            result.real_maxd = result.real_maxd.max(max_delta);
        }
        let (x, y) = (
            (record.index % w as u64) as u32,
            (record.index / w as u64) as u32,
        );
        if row != Some(y) {
            if let Some(ry) = row {
                labels.row(ry, &members, &mut close);
                peak = peak.max(labels.held_bytes());
            }
            members.clear();
            row = Some(y);
        }
        members.push((
            x,
            0,
            Area {
                bbox: [x, y, x, y],
                area: 1,
                max_delta,
                ink_delta,
            },
        ));
    }
    if let Some(ry) = row {
        labels.row(ry, &members, &mut close);
    }
    peak = peak.max(labels.held_bytes());
    labels.finish(&mut close);
    drop(reader);
    top.sort_by_key(|(first, r)| (std::cmp::Reverse(r.area), *first));
    top.truncate(8);
    result.real_comps = count;
    result.real_big = big;
    result.regions = top.into_iter().map(|(_, r)| r).collect();
    let buffers = (members.capacity() * std::mem::size_of::<(u32, u8, Area)>()) as u64
        + BUFFER as u64
        + 64 * std::mem::size_of::<(u64, Region)>() as u64;
    Ok(peak + buffers)
}

/// Stream a whole side against a whole reference by bands of `bands()` rows (tests, the
/// oracle of D11).
#[cfg(test)]
pub(crate) fn stream_rendered(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&crate::smooth::Smooth>,
    options: Options,
    bands: &mut dyn FnMut() -> u32,
) -> Result<Streamed, StreamError> {
    let head = Head {
        width: side.width,
        height: side.height,
        bits: side.bits,
        names: side.plates.iter().map(|p| p.name.clone()).collect(),
        composite: side.composite.is_some(),
        mask: smooth.is_some(),
    };
    let mut comparator = Comparator::new(head, RenderedRows(reference), options);
    let w = side.width as usize;
    // A mask or a composite of another size than the side: rows of a wrong length, so the
    // stream refuses `side.format` as the whole path does.
    let mask_fits = smooth.is_none_or(|m| m.fits(side));
    let composite_fits = side
        .composite
        .as_ref()
        .is_none_or(|c| (c.width, c.height) == (side.width, side.height));
    let mut y = 0;
    while y < side.height {
        let n = bands().clamp(1, side.height - y);
        let (y0, y1) = (y as usize, (y + n) as usize);
        let plates: Vec<Samples> = side
            .plates
            .iter()
            .map(|p| {
                let mut rows = Samples::blank(side.bits, 0);
                copy_rows(&p.ink, w, y0, n as usize, &mut rows);
                rows
            })
            .collect();
        let rows = Rows {
            rows: n,
            plates: &plates,
            composite: side.composite.as_ref().map(|c| {
                c.cmyk
                    .get(y0 * w * 4..y1 * w * 4)
                    .filter(|_| composite_fits)
                    .unwrap_or_default()
            }),
            mask: smooth.map(|m| {
                m.sources
                    .get(y0 * w..y1 * w)
                    .filter(|_| mask_fits)
                    .unwrap_or_default()
            }),
        };
        comparator.push(y, &rows)?;
        y += n;
    }
    comparator.finish()
}

/// The oracle of D11: the stream on the page of a whole comparison, bands 1, 7, 64 and a
/// seeded random sequence (pages over 10⁶ pixels: 64 and random), must give the same
/// totals and the windows of `report::windows`.
#[cfg(test)]
pub(crate) fn oracle(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&crate::smooth::Smooth>,
    t: &Thresholds,
    whole: &UnitResults,
) {
    if side.rgb.is_some() || reference.rgb.is_some() || reference.check().is_err() {
        eprintln!("gsref oracle: page skipped");
        return;
    }
    let windows = crate::report::windows(side, reference, whole);
    let dir = std::env::temp_dir().join(format!("gsref-oracle-{}", std::process::id()));
    let mut rng = tests::Rng::new((u64::from(side.width) << 32) | u64::from(side.height));
    let kinds: &[u32] = if side.area() > 1_000_000 {
        &[64, 0]
    } else {
        &[1, 7, 64, 0]
    };
    for &kind in kinds {
        let mut bands = || {
            if kind == 0 {
                rng.range(1, 40) as u32
            } else {
                kind
            }
        };
        let options = Options {
            thresholds: t.clone(),
            band: if kind == 0 { 13 } else { kind },
            spool_dir: dir.clone(),
            spool_max: 1 << 30,
        };
        let streamed = stream_rendered(side, reference, smooth, options, &mut bands)
            .unwrap_or_else(|e| panic!("gsref oracle: {e}"));
        assert_eq!(
            streamed.results, *whole,
            "gsref oracle: totals, bands {kind}"
        );
        assert_eq!(
            streamed.windows, windows,
            "gsref oracle: windows, bands {kind}"
        );
    }
    eprintln!("gsref oracle: page checked");
}

#[path = "windows.rs"]
mod windows;

#[cfg(test)]
#[path = "stream_tests.rs"]
pub(crate) mod tests;
