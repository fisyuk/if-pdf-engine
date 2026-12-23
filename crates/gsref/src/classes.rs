//! Classes of raster difference and the page result (R9).
//!
//! The unit of comparison is each plate separately; RGB — a tuple of three channels; the CMYK
//! composite — a tuple of four channels, if both sides gave it. A is the side, B is the reference.
//! The top-left corner min(w) × min(h) is compared; the neighbours of a pixel are taken inside this
//! common part, as in the method §5.
use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::aa::SignTest;
use crate::smooth::{
    INTERPOLATE, Levels, SMOOTH_SHADE, SMOOTH_SHADE_PER, SMOOTH_SHADE_SPOT, Smooth, SmoothStats,
    Source,
};
use crate::{Bits, Composite, Plane, Rendered, Samples, composite_hash, plane_hash};

/// The unit name 'composite': always the last in [`UnitResults::units`].
pub const COMPOSITE: &[u8] = b"CMYK";

/// Thresholds of the classes. The numbers are the starting ones the maintainer
/// approved; a change is the maintainer's decision. The threshold is in device
/// units for both bit depths.
#[derive(Clone, Debug, PartialEq)]
pub struct Thresholds {
    /// Tolerance of the page size, pixels.
    pub size: u32,
    /// Rounding: the largest |Δ| over channels is not greater than this.
    pub rounding: u32,
    /// Edge shift: the radius of the neighbourhood (Chebyshev distance).
    pub shift_radius: u32,
    /// Sign test: the smallest group of shifts.
    pub sign_group: usize,
    /// Sign test: an error when |n₊ − n₋| > `sign_k`·√n + `sign_c`.
    pub sign_k: f64,
    pub sign_c: f64,
    /// Mark 'systematic rounding': a region of one sign of this many pixels.
    pub rounding_region: usize,
    /// Mark 'colourant': |ΣA − ΣB| / max(ΣB, 1) is greater than this share.
    pub ink: f64,
    /// Mark 'scattered skew': the radius of the group (neighbourhood 5×5 — 2).
    pub scatter_radius: u32,
    /// 16-bit counter: pixels with `rounding` < |Δ| ≤ this.
    pub wide16: u32,
    /// 'Smooth colour' of shadings: (T, 257·T), T is [`SMOOTH_SHADE`].
    pub smooth_shade: Levels,
    /// Tolerance of shadings: pixels of M above the threshold — not more than one per this many
    /// pixels of M of the source, otherwise they are all 'real' ([`SMOOTH_SHADE_PER`]); 0 — no
    /// tolerance.
    pub smooth_shade_per: u64,
    /// Blob of shadings in the tolerance: a connected set of candidates (a single one is a blob of
    /// 1 pixel) larger than this many pixels is an error, all candidates of the source are 'real'
    /// ([`SMOOTH_SHADE_SPOT`]); 0 — any candidate is an error.
    pub smooth_shade_spot: u64,
    /// 'Smooth colour' of `/Interpolate`: [`INTERPOLATE`], no tolerance.
    pub interpolate: Levels,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            size: 0,
            rounding: 1,
            shift_radius: 1,
            sign_group: 13,
            sign_k: 3.0,
            sign_c: 2.0,
            rounding_region: 64,
            ink: 0.001,
            scatter_radius: 2,
            wide16: 257,
            smooth_shade: Levels::of_eight(SMOOTH_SHADE),
            smooth_shade_per: SMOOTH_SHADE_PER,
            smooth_shade_spot: SMOOTH_SHADE_SPOT,
            interpolate: INTERPOLATE,
        }
    }
}

impl Thresholds {
    /// Threshold of the 'smooth colour' of a source.
    pub fn smooth(&self, source: Source) -> Levels {
        match source {
            Source::Shade | Source::Patch => self.smooth_shade,
            Source::Interpolate => self.interpolate,
        }
    }

    /// Tolerance of the 'smooth colour' of a source: one pixel above the threshold per this many
    /// pixels of M. The tolerance exists only for shadings; for a new source it is 0 (no tolerance)
    /// until there is a decision.
    ///
    pub fn smooth_per(&self, source: Source) -> u64 {
        if matches!(source, Source::Shade | Source::Patch) {
            self.smooth_shade_per
        } else {
            0
        }
    }

    /// The largest blob of candidates in the tolerance of a source: for shadings —
    /// [`Self::smooth_shade_spot`]; a new source has no tolerance ([`Self::smooth_per`] is 0), the
    /// bound is not needed.
    pub fn smooth_spot(&self, source: Source) -> u64 {
        if matches!(source, Source::Shade | Source::Patch) {
            self.smooth_shade_spot
        } else {
            0
        }
    }

    pub(crate) fn biased(&self, plus: usize, minus: usize) -> bool {
        let n = (plus + minus) as f64;
        (plus.abs_diff(minus) as f64) > self.sign_k * n.sqrt() + self.sign_c
    }
}

/// A group of 'shift' pixels and its signs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Group {
    pub size: usize,
    pub plus: usize,
    pub minus: usize,
}

/// An 8-connected region of real differences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    /// Frame: x0, y0, x1, y1 inclusive.
    pub bbox: [u32; 4],
    pub area: usize,
    /// The largest |Δ| over channels.
    pub max_delta: u32,
    /// Σ(A − B) of the colourant over the region.
    pub ink_delta: i64,
}

/// Marks: they do not change the result.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Marks {
    /// Regions of rounding of one sign of `rounding_region` pixels or more.
    pub systematic_rounding: usize,
    /// Groups with a skew over the neighbourhood `scatter_radius`.
    pub scattered_bias: usize,
    /// The difference of the colourant over the unit is greater than the threshold.
    pub ink: bool,
    /// For 16 bit: pixels with 1 < |Δ| ≤ 257.
    pub wide16: Option<u64>,
    /// Sign test of the class 'anti-aliasing edge' (`crate::aa`): only in the report; `None` —
    /// a comparison without anti-aliasing.
    pub aa_sign: Option<SignTest>,
}

/// Whose unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    Both,
    /// Only on the side: the reference is taken as empty.
    SideOnly,
    /// Only on the reference: the side is taken as empty.
    ReferenceOnly,
}

/// Result of one unit of comparison (a plate or RGB).
#[derive(Clone, Debug, PartialEq)]
pub struct UnitResult {
    /// Plate name or `RGB`.
    pub name: Vec<u8>,
    pub presence: Presence,
    pub n: u64,
    pub diff: u64,
    pub rounding: u64,
    pub shift: u64,
    pub shift_plus: u64,
    pub shift_minus: u64,
    /// Skew of shifts over the whole unit.
    pub page_bias: bool,
    /// Groups with a skew (sign test), in traversal order.
    pub biased_groups: Vec<Group>,
    pub real: u64,
    pub real_comps: u64,
    pub real_big: u64,
    pub real_maxd: u32,
    pub ink_ours: u64,
    pub ink_ref: u64,
    pub marks: Marks,
    /// Up to 8 largest real regions.
    pub regions: Vec<Region>,
    /// Hashes of the planes of the side and of the reference (for RGB — three).
    pub hash_side: Vec<[u8; 32]>,
    pub hash_ref: Vec<[u8; 32]>,
    /// 'Smooth colour' by sources that have M pixels in the common part; without a mask — empty.
    ///
    pub smooth: Vec<SmoothStats>,
}

impl UnitResult {
    /// Class error: real or a systematic shift.
    pub fn is_error(&self) -> bool {
        self.real > 0 || self.page_bias || !self.biased_groups.is_empty()
    }
}

/// Result of comparing a page at one resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitResults {
    /// Side refusal before the comparison (`side.bits`, `side.format`).
    pub refusal: Option<&'static str>,
    pub side_size: (u32, u32),
    pub ref_size: (u32, u32),
    /// The common part.
    pub width: u32,
    pub height: u32,
    pub size_equal: bool,
    pub plates_equal: bool,
    pub units: Vec<UnitResult>,
}

impl UnitResults {
    /// Page result: 'match', 'match within tolerance', 'divergence' or 'side refusal'.
    pub fn verdict(&self) -> Verdict {
        if self.refusal.is_some() {
            Verdict::SideRefusal
        } else if !self.size_equal
            || !self.plates_equal
            || self.units.iter().any(UnitResult::is_error)
        {
            Verdict::Divergence
        } else if self.units.iter().all(|u| u.diff == 0) {
            Verdict::Match
        } else {
            Verdict::Tolerance
        }
    }
}

/// Page result. The order is from worst to best.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Verdict {
    Divergence,
    /// 'Review': the single-pass reference differs from the gs bands outside the 'edge shift'
    /// without a sign of loss — the reference is in question, no result is given.
    Review,
    SideRefusal,
    NoReference,
    /// Reference 'gs bands': not compared, outside 'no reference' (N5).
    Banded,
    NotReady,
    /// 'By decision': the side substituted a non-embedded CID font with its own TTF, and its
    /// render is byte-equal to the twin reference — gs with the same TTF (`-sCIDFSubstFont`). The
    /// difference from the reference is a font choice, not an error; worse than 'by the
    /// standard': explained by a decision, not by a rule of the standard.
    ///
    Decision,
    /// Compared, not byte-equal, and the side drew by the standard where gs does otherwise
    /// (`DpiResult::by_standard` > 0): the difference is explained, not a 'divergence'.
    ///
    Standard,
    /// 'Checked against gs bands': the reference is the gs bands (the single-pass one is over
    /// the budget or incomplete), the side with it is 'match' or 'match within tolerance' with
    /// a sign test; 'match' is impossible on such pages.
    Bands,
    Tolerance,
    Match,
}

impl Verdict {
    pub fn code(self) -> &'static str {
        match self {
            Self::Divergence => "divergence",
            Self::Review => "review",
            Self::SideRefusal => "side_refusal",
            Self::NoReference => "no_reference",
            Self::Banded => "banded",
            Self::NotReady => "not_ready",
            Self::Decision => "decision",
            Self::Standard => "standard",
            Self::Bands => "bands",
            Self::Tolerance => "tolerance",
            Self::Match => "match",
        }
    }

    /// Result by the code [`Self::code`].
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.code() == code)
    }

    pub fn russian(self) -> &'static str {
        match self {
            Self::Divergence => "расхождение",
            Self::Review => "разбор",
            Self::SideRefusal => "отказ стороны",
            Self::NoReference => "нет эталона",
            Self::Banded => "gs полосами",
            Self::NotReady => "не умеем",
            Self::Decision => "по решению",
            Self::Standard => "по стандарту",
            Self::Bands => "сверено с полосами gs",
            Self::Tolerance => "совпал с допуском",
            Self::Match => "совпал",
        }
    }

    pub const ALL: [Self; 11] = [
        Self::Divergence,
        Self::Review,
        Self::SideRefusal,
        Self::NoReference,
        Self::Banded,
        Self::NotReady,
        Self::Decision,
        Self::Standard,
        Self::Bands,
        Self::Tolerance,
        Self::Match,
    ];

    /// The worst result over the resolutions.
    pub fn worst(verdicts: impl IntoIterator<Item = Self>) -> Option<Self> {
        verdicts.into_iter().min()
    }
}

// ---------- units ----------

struct Channel<'a> {
    side: Cow<'a, Samples>,
    side_width: u32,
    reference: Cow<'a, Samples>,
    ref_width: u32,
}

struct Unit<'a> {
    name: Vec<u8>,
    presence: Presence,
    channels: Vec<Channel<'a>>,
    hash_side: Vec<[u8; 32]>,
    hash_ref: Vec<[u8; 32]>,
}

/// Compare the raster of the side with the reference.
pub fn compare(side: &Rendered, reference: &Rendered, t: &Thresholds) -> UnitResults {
    compare_masked(side, reference, None, t)
}

/// [`compare`] with the 'smooth colour' mask of the side (`crate::smooth`).
pub(crate) fn compare_masked(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    let results = compare_whole(side, reference, smooth, t);
    // The stream on the same page gives the same totals and windows.
    //
    #[cfg(test)]
    stream::oracle(side, reference, smooth, t, &results);
    results
}

/// The whole path of [`compare_masked`].
fn compare_whole(
    side: &Rendered,
    reference: &Rendered,
    smooth: Option<&Smooth>,
    t: &Thresholds,
) -> UnitResults {
    let side_size = (side.width, side.height);
    let ref_size = (reference.width, reference.height);
    let width = side.width.min(reference.width);
    let height = side.height.min(reference.height);
    let mut results = UnitResults {
        refusal: None,
        side_size,
        ref_size,
        width,
        height,
        size_equal: side.width.abs_diff(reference.width) <= t.size
            && side.height.abs_diff(reference.height) <= t.size,
        plates_equal: true,
        units: Vec::new(),
    };
    if side.bits != reference.bits {
        results.refusal = Some("side.bits");
        return results;
    }
    if side.check().is_err() || reference.check().is_err() || smooth.is_some_and(|m| !m.fits(side))
    {
        results.refusal = Some("side.format");
        return results;
    }
    // The mask is in the coordinates of the side: the same common part is taken.
    let inside = smooth.map(|m| crop(&m.sources, side.width, width, height));
    let units = pair_units(side, reference);
    results.plates_equal = units.iter().all(|u| u.presence == Presence::Both);
    results.units = units
        .into_iter()
        .map(|unit| classify(unit, width, height, side.bits, t, inside.as_deref()))
        .collect();
    if let (Some(own), Some(theirs)) = (&side.composite, &reference.composite) {
        let unit = composite_unit(own, theirs);
        // The side mask is also for the composite (part 3): its raster is in the pixels of the
        // plates of the side.
        let mask = inside.as_deref().filter(|_| own.width == side.width);
        results
            .units
            .push(classify(unit, width, height, Bits::Eight, t, mask));
    }
    results
}

/// Unit 'composite': the channels C, M, Y, K of the side and of the reference; the sign is by the Σ
/// of the colourant (R14).
fn composite_unit<'a>(side: &Composite, reference: &Composite) -> Unit<'a> {
    let split = |c: &Composite| -> [Samples; 4] {
        let mut planes: [Vec<u8>; 4] = Default::default();
        for plane in &mut planes {
            plane.reserve_exact(c.cmyk.len() / 4);
        }
        for pixel in c.cmyk.as_chunks::<4>().0 {
            for (plane, &v) in planes.iter_mut().zip(pixel) {
                plane.push(v);
            }
        }
        planes.map(Samples::U8)
    };
    let channels = split(side)
        .into_iter()
        .zip(split(reference))
        .map(|(own, theirs)| Channel {
            side: Cow::Owned(own),
            side_width: side.width,
            reference: Cow::Owned(theirs),
            ref_width: reference.width,
        })
        .collect();
    Unit {
        name: COMPOSITE.to_vec(),
        presence: Presence::Both,
        channels,
        hash_side: vec![composite_hash(side)],
        hash_ref: vec![composite_hash(reference)],
    }
}

fn pair_units<'a>(side: &'a Rendered, reference: &'a Rendered) -> Vec<Unit<'a>> {
    let hash = |r: &Rendered, p: &Plane| plane_hash(r.width, r.height, r.bits, p);
    let blank = |r: &Rendered| Cow::Owned(Samples::blank(r.bits, r.area() as usize));
    let mut used = vec![false; side.plates.len()];
    let mut units = Vec::new();
    for plate in &reference.plates {
        let found = side
            .plates
            .iter()
            .enumerate()
            .position(|(k, p)| !used.get(k).copied().unwrap_or(true) && p.name == plate.name);
        let (presence, side_ink, hash_side) = match found {
            Some(k) => {
                if let Some(slot) = used.get_mut(k) {
                    *slot = true;
                }
                match side.plates.get(k) {
                    Some(own) => (
                        Presence::Both,
                        Cow::Borrowed(&own.ink),
                        vec![hash(side, own)],
                    ),
                    None => (Presence::ReferenceOnly, blank(side), Vec::new()),
                }
            }
            None => (Presence::ReferenceOnly, blank(side), Vec::new()),
        };
        units.push(Unit {
            name: plate.name.clone(),
            presence,
            channels: vec![Channel {
                side: side_ink,
                side_width: side.width,
                reference: Cow::Borrowed(&plate.ink),
                ref_width: reference.width,
            }],
            hash_side,
            hash_ref: vec![hash(reference, plate)],
        });
    }
    for (plate, _) in side.plates.iter().zip(&used).filter(|(_, used)| !**used) {
        units.push(Unit {
            name: plate.name.clone(),
            presence: Presence::SideOnly,
            channels: vec![Channel {
                side: Cow::Borrowed(&plate.ink),
                side_width: side.width,
                reference: blank(reference),
                ref_width: reference.width,
            }],
            hash_side: vec![hash(side, plate)],
            hash_ref: Vec::new(),
        });
    }
    let rgb_channels = |r: &'a Rendered| r.rgb.as_ref();
    match (rgb_channels(side), rgb_channels(reference)) {
        (None, None) => {}
        (own, theirs) => {
            let presence = match (own, theirs) {
                (Some(_), Some(_)) => Presence::Both,
                (Some(_), None) => Presence::SideOnly,
                _ => Presence::ReferenceOnly,
            };
            let mut channels = Vec::new();
            for k in 0..3 {
                let pick = |r: &'a Rendered, planes: Option<&'a Vec<Plane>>| match planes
                    .and_then(|p| p.get(k))
                {
                    Some(plane) => Cow::Borrowed(&plane.ink),
                    None => blank(r),
                };
                channels.push(Channel {
                    side: pick(side, own),
                    side_width: side.width,
                    reference: pick(reference, theirs),
                    ref_width: reference.width,
                });
            }
            let hashes = |r: &Rendered, planes: Option<&Vec<Plane>>| {
                planes
                    .map(|p| p.iter().map(|plane| hash(r, plane)).collect())
                    .unwrap_or_default()
            };
            units.push(Unit {
                name: b"RGB".to_vec(),
                presence,
                channels,
                hash_side: hashes(side, own),
                hash_ref: hashes(reference, theirs),
            });
        }
    }
    units
}

/// A raster sample.
trait Sample: Copy + Eq {
    fn value(self) -> u32;
}

impl Sample for u8 {
    fn value(self) -> u32 {
        u32::from(self)
    }
}

impl Sample for u16 {
    fn value(self) -> u32 {
        u32::from(self)
    }
}

/// The common part of a plane: rows of `width` samples.
fn crop<T: Copy>(values: &[T], stride: u32, width: u32, height: u32) -> Cow<'_, [T]> {
    let (stride, width, height) = (stride as usize, width as usize, height as usize);
    if stride == width {
        return Cow::Borrowed(values.get(..width * height).unwrap_or(values));
    }
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        if let Some(row) = values.get(y * stride..y * stride + width) {
            out.extend_from_slice(row);
        }
    }
    Cow::Owned(out)
}

pub(crate) const EQUAL: u8 = 0;
pub(crate) const ROUND_PLUS: u8 = 1;
pub(crate) const ROUND_MINUS: u8 = 2;
pub(crate) const SHIFT_PLUS: u8 = 3;
pub(crate) const SHIFT_MINUS: u8 = 4;
pub(crate) const REAL: u8 = 5;
/// Inside M: 1 ≤ |Δ| ≤ the threshold of the source, or above the threshold within the
/// tolerance.
pub(crate) const SMOOTH: u8 = 6;
/// Inside M above the threshold — until the decision on the tolerance.
pub(crate) const ABOVE: u8 = 7;
/// 'Shift', 'smooth shift' on the edge of the M of patches and 'crack' in the tolerance: without a
/// sign test.
pub(crate) const EDGE_SHIFT: u8 = 8;
/// A 'crack' of the side — until the decision on the tolerance.
pub(crate) const CRACK: u8 = 9;

/// Mask of the common part: a source per pixel.
type Inside<'a> = Option<&'a [Option<Source>]>;

fn classify(
    unit: Unit<'_>,
    width: u32,
    height: u32,
    bits: Bits,
    t: &Thresholds,
    inside: Inside<'_>,
) -> UnitResult {
    let mut result = UnitResult {
        name: unit.name,
        presence: unit.presence,
        n: u64::from(width) * u64::from(height),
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
        hash_side: unit.hash_side,
        hash_ref: unit.hash_ref,
        smooth: Vec::new(),
    };
    match bits {
        Bits::Eight => {
            let planes: Vec<(&[u8], u32, &[u8], u32)> = unit
                .channels
                .iter()
                .map(|c| match (c.side.as_ref(), c.reference.as_ref()) {
                    (Samples::U8(a), Samples::U8(b)) => {
                        (a.as_slice(), c.side_width, b.as_slice(), c.ref_width)
                    }
                    _ => (&[][..], c.side_width, &[][..], c.ref_width),
                })
                .collect();
            run(&planes, width, height, bits, t, inside, &mut result);
        }
        Bits::Sixteen => {
            let planes: Vec<(&[u16], u32, &[u16], u32)> = unit
                .channels
                .iter()
                .map(|c| match (c.side.as_ref(), c.reference.as_ref()) {
                    (Samples::U16(a), Samples::U16(b)) => {
                        (a.as_slice(), c.side_width, b.as_slice(), c.ref_width)
                    }
                    _ => (&[][..], c.side_width, &[][..], c.ref_width),
                })
                .collect();
            run(&planes, width, height, bits, t, inside, &mut result);
        }
    }
    result
}

/// Samples of the unit in the common part: by channel A and B.
struct Data<'a, T: Clone> {
    a: Vec<Cow<'a, [T]>>,
    b: Vec<Cow<'a, [T]>>,
}

impl<T: Sample> Data<'_, T> {
    fn at(plane: &[T], i: usize) -> u32 {
        plane.get(i).map_or(0, |v| v.value())
    }

    /// The tuple A at `i` equals the tuple B at `j`.
    fn a_eq_b(&self, i: usize, j: usize) -> bool {
        self.a
            .iter()
            .zip(&self.b)
            .all(|(a, b)| a.get(i) == b.get(j))
    }

    fn ink_a(&self, i: usize) -> u64 {
        self.a.iter().map(|p| u64::from(Self::at(p, i))).sum()
    }

    fn ink_b(&self, i: usize) -> u64 {
        self.b.iter().map(|p| u64::from(Self::at(p, i))).sum()
    }

    fn max_delta(&self, i: usize) -> u32 {
        self.cross_delta(i, i)
    }

    /// The largest |A(i) − B(j)| over channels.
    fn cross_delta(&self, i: usize, j: usize) -> u32 {
        self.a
            .iter()
            .zip(&self.b)
            .map(|(a, b)| Self::at(a, i).abs_diff(Self::at(b, j)))
            .max()
            .unwrap_or(0)
    }
}

/// Pixel position in the common part: x, y.
pub(crate) type Pos = (usize, usize);

/// A unit around a pixel: samples of A and B and the mask in coordinates of the common
/// part. The whole path reads whole planes, the stream its held rows.
pub(crate) trait Window {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// Tuple A at `p` equals tuple B at `q`.
    fn a_eq_b(&self, p: Pos, q: Pos) -> bool;
    /// Largest per-channel |A(p) − B(q)|.
    fn cross_delta(&self, p: Pos, q: Pos) -> u32;
    /// Ink of A and of B at `p`.
    fn ink(&self, p: Pos) -> (u64, u64);
    /// The unit is compared with a mask.
    fn masked(&self) -> bool;
    /// Mask source at `p`.
    fn mask(&self, p: Pos) -> Option<Source>;
}

/// Parameters of the pixel rule.
pub(crate) struct Rule<'a> {
    pub(crate) t: &'a Thresholds,
    pub(crate) bits: Bits,
    /// Radius of the window, `shift_radius`.
    pub(crate) r: isize,
}

/// Counts of a unit outside [`UnitResult`]: pixels with `rounding` < |Δ| ≤ `wide16`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Extra {
    pub(crate) wide: u64,
}

/// The class of one pixel over its window of radius r: one rule for the whole path and
/// the stream. Counts go to `result`, `extra` and `smooth`; the source is the M source
/// of `ABOVE` and the owner of `CRACK`.
#[inline]
pub(crate) fn pixel<W: Window>(
    win: &W,
    p: Pos,
    rule: &Rule<'_>,
    smooth: &mut BTreeMap<Source, SmoothStats>,
    result: &mut UnitResult,
    extra: &mut Extra,
) -> (u8, Option<Source>) {
    let (ink_a, ink_b) = win.ink(p);
    result.ink_ours += ink_a;
    result.ink_ref += ink_b;
    // Equal tuples outside M: the common case, kept inline.
    if (!win.masked() || win.mask(p).is_none()) && win.a_eq_b(p, p) {
        return (EQUAL, None);
    }
    differing(win, p, rule, smooth, result, extra, (ink_a, ink_b))
}

/// [`pixel`] past the equal tuples outside M.
#[inline(never)]
fn differing<W: Window>(
    win: &W,
    p: Pos,
    rule: &Rule<'_>,
    smooth: &mut BTreeMap<Source, SmoothStats>,
    result: &mut UnitResult,
    extra: &mut Extra,
    (ink_a, ink_b): (u64, u64),
) -> (u8, Option<Source>) {
    let (t, bits, r) = (rule.t, rule.bits, rule.r);
    let (w, h) = (win.width() as isize, win.height() as isize);
    let (x, y) = (p.0 as isize, p.1 as isize);
    let at = |xx: isize, yy: isize| -> Option<Pos> {
        (xx >= 0 && yy >= 0 && xx < w && yy < h).then_some((xx as usize, yy as usize))
    };
    // Edge of the M of sources with an edge (patches 6–7, decision 2026-11-28, (1)): pixels whose
    // window of the shift radius has both an M pixel of this source and a pixel outside it.
    let on_edge = || -> Option<Source> {
        if win.masked() {
            edge_at(win, x, y, r)
        } else {
            None
        }
    };
    // Neighbours of A and B within the shift radius: A(i) among B and B(i) among A.
    let shifted = || -> bool {
        let (mut found_a, mut found_b) = (false, false);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let Some(q) = at(x + dx, y + dy) else {
                    continue;
                };
                found_a = found_a || win.a_eq_b(p, q);
                found_b = found_b || win.a_eq_b(q, p);
                if found_a && found_b {
                    return true;
                }
            }
        }
        false
    };
    // 'Smooth shift' on the edge of the M of patches: as 'shift', but the samples of the neighbour
    // of the other side differ by not more than the threshold `limit`.
    //
    let smooth_shifted = |limit: u32| -> bool {
        let (mut found_a, mut found_b) = (false, false);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let Some(q) = at(x + dx, y + dy) else {
                    continue;
                };
                found_a = found_a || win.cross_delta(p, q) <= limit;
                found_b = found_b || win.cross_delta(q, p) <= limit;
                if found_a && found_b {
                    return true;
                }
            }
        }
        false
    };
    let limit = |owner: Source| t.smooth(owner).at(bits);
    // A pixel of the M of patches (a source with an edge).
    let patch = |q: Pos| -> Option<Source> { win.mask(q).filter(|s| s.edge()) };
    // 'Crack' of the side at patches: a pixel outside M, both of whose neighbours in one of the
    // four directions are in the M of patches (a gap of exactly 1 pixel); the sample of the
    // reference is explained (not more than the threshold) by the neighbour of the side from the M
    // of patches. Such pixels are candidates for the tolerance together with 'above the threshold'
    // (decisions 2026-11-29 on (A)).
    //
    let crack = || -> Option<Source> {
        let owner = [(1, 0), (0, 1), (1, 1), (1, -1)]
            .iter()
            .find_map(|&(dx, dy)| {
                let p = patch(at(x - dx, y - dy)?)?;
                patch(at(x + dx, y + dy)?)?;
                Some(p)
            })?;
        let lim = limit(owner);
        for dy in -r..=r {
            for dx in -r..=r {
                let Some(q) = at(x + dx, y + dy).filter(|&q| q != p) else {
                    continue;
                };
                if patch(q).is_some() && win.cross_delta(q, p) <= lim {
                    return Some(owner);
                }
            }
        }
        None
    };
    // Inside M: 'equal', 'smooth colour' (|Δ| ≤ T) and 'above the threshold' — in the tolerance or
    // 'real' (decision 2026-11-28, (B)); on the edge of the M of patches above the threshold —
    // first 'shift' without a sign test (decision 2026-11-28, (1)).
    if let Some(source) = win.mask(p) {
        let equal = win.a_eq_b(p, p);
        let delta = if equal { 0 } else { win.cross_delta(p, p) };
        if stats(smooth, source, t, bits).note(delta) {
            result.diff += 1;
            return (SMOOTH, None);
        }
        if equal {
            return (EQUAL, None);
        }
        result.diff += 1;
        return match on_edge() {
            Some(owner) if shifted() => {
                stats(smooth, owner, t, bits).edge_shift += 1;
                (EDGE_SHIFT, None)
            }
            Some(owner) if smooth_shifted(limit(owner)) => {
                stats(smooth, owner, t, bits).edge_smooth += 1;
                (EDGE_SHIFT, None)
            }
            _ => {
                stats(smooth, source, t, bits).above += 1;
                (ABOVE, Some(source))
            }
        };
    }
    if win.a_eq_b(p, p) {
        return (EQUAL, None);
    }
    result.diff += 1;
    let delta = win.cross_delta(p, p);
    if delta > t.rounding && delta <= t.wide16 {
        extra.wide += 1;
    }
    let plus = ink_a > ink_b;
    if delta <= t.rounding {
        result.rounding += 1;
        return (if plus { ROUND_PLUS } else { ROUND_MINUS }, None);
    }
    if shifted() {
        if let Some(owner) = on_edge() {
            stats(smooth, owner, t, bits).edge_shift += 1;
            (EDGE_SHIFT, None)
        } else {
            result.shift += 1;
            if plus {
                result.shift_plus += 1;
                (SHIFT_PLUS, None)
            } else {
                result.shift_minus += 1;
                (SHIFT_MINUS, None)
            }
        }
    } else if let Some(owner) = on_edge().filter(|&o| smooth_shifted(limit(o))) {
        stats(smooth, owner, t, bits).edge_smooth += 1;
        (EDGE_SHIFT, None)
    } else if let Some(owner) = crack() {
        stats(smooth, owner, t, bits).edge_crack += 1;
        (CRACK, Some(owner))
    } else {
        result.real += 1;
        result.real_maxd = result.real_maxd.max(delta);
        (REAL, None)
    }
}

/// Edge of the M of sources with an edge ([`Source::edge`]): a pixel of the common part has in the
/// window of radius `r` (itself included) both an M pixel of this source and a pixel outside it.
/// The value is the source of the edge; pixels beyond the common part are not counted.
fn edge_at<W: Window>(win: &W, x: isize, y: isize, r: isize) -> Option<Source> {
    let (w, h) = (win.width() as isize, win.height() as isize);
    let (mut owner, mut outside) = (None, false);
    for dy in -r..=r {
        for dx in -r..=r {
            let (xx, yy) = (x + dx, y + dy);
            if xx < 0 || yy < 0 || xx >= w || yy >= h {
                continue;
            }
            match win.mask((xx as usize, yy as usize)) {
                Some(source) if source.edge() => owner = owner.or(Some(source)),
                _ => outside = true,
            }
        }
    }
    if outside { owner } else { None }
}

/// The whole path's [`Window`]: cropped planes and mask of the common part.
struct Whole<'a, 'b, T: Clone> {
    data: &'a Data<'b, T>,
    inside: Inside<'a>,
    w: usize,
    h: usize,
}

impl<T: Sample> Window for Whole<'_, '_, T> {
    fn width(&self) -> usize {
        self.w
    }

    fn height(&self) -> usize {
        self.h
    }

    fn a_eq_b(&self, p: Pos, q: Pos) -> bool {
        self.data.a_eq_b(p.1 * self.w + p.0, q.1 * self.w + q.0)
    }

    fn cross_delta(&self, p: Pos, q: Pos) -> u32 {
        self.data
            .cross_delta(p.1 * self.w + p.0, q.1 * self.w + q.0)
    }

    fn ink(&self, p: Pos) -> (u64, u64) {
        let i = p.1 * self.w + p.0;
        (self.data.ink_a(i), self.data.ink_b(i))
    }

    fn masked(&self) -> bool {
        self.inside.is_some()
    }

    fn mask(&self, p: Pos) -> Option<Source> {
        self.inside
            .and_then(|m| m.get(p.1 * self.w + p.0).copied().flatten())
    }
}

fn run<T: Sample>(
    planes: &[(&[T], u32, &[T], u32)],
    width: u32,
    height: u32,
    bits: Bits,
    t: &Thresholds,
    inside: Inside<'_>,
    result: &mut UnitResult,
) {
    let data = Data {
        a: planes
            .iter()
            .map(|(a, aw, _, _)| crop(a, *aw, width, height))
            .collect(),
        b: planes
            .iter()
            .map(|(_, _, b, bw)| crop(b, *bw, width, height))
            .collect(),
    };
    let (w, h) = (width as usize, height as usize);
    let mut class = vec![EQUAL; w * h];
    let mut extra = Extra::default();
    let mut smooth: BTreeMap<Source, SmoothStats> = BTreeMap::new();
    let win = Whole {
        data: &data,
        inside,
        w,
        h,
    };
    let rule = Rule {
        t,
        bits,
        r: t.shift_radius as isize,
    };
    let mut cracks: Vec<(usize, Source)> = Vec::new();
    for (y, row) in class.chunks_mut(w.max(1)).enumerate() {
        for (x, slot) in row.iter_mut().enumerate() {
            let (c, source) = pixel(&win, (x, y), &rule, &mut smooth, result, &mut extra);
            *slot = c;
            if let (CRACK, Some(owner)) = (c, source) {
                cracks.push((y * w + x, owner));
            }
        }
    }
    let wide = extra.wide;
    if bits == Bits::Sixteen {
        result.marks.wide16 = Some(wide);
    }
    // Tolerance. The candidates are 'above the threshold' (inside the M of their source) and
    // 'cracks' (the source of the patches whose gap it is); other pixels outside M are judged by
    // their own class, they are never candidates. The share is over all candidates (single ones
    // and in blobs): more than one per `per` pixels of the M of the source — all candidates of the
    // source are 'real'. A blob is an 8-connected set of candidates of one source, a single
    // candidate is a blob of 1 pixel; a blob larger than `smooth_spot` pixels also makes all of
    // them 'real'; otherwise — 'smooth colour' and 'crack'.
    //
    let decided = |s: &SmoothStats| -> bool {
        let per = t.smooth_per(s.source);
        let count = s.above + s.edge_crack;
        count > 0 && (per == 0 || count.saturating_mul(per) > s.mask)
    };
    // Sources with candidates whose result is not decided by the share: only their blobs are
    // searched. For decided ones (no tolerance, or the share is exceeded) all candidates are 'real'
    // anyway — the traversal is not needed, their `spots` and `spot_max` stay 0.
    let open: Vec<Source> = smooth
        .values()
        .filter(|s| s.above + s.edge_crack > 0 && !decided(s))
        .map(|s| s.source)
        .collect();
    if !open.is_empty() {
        let mut candidates: Vec<Option<Source>> = vec![None; class.len()];
        for (i, (c, slot)) in class.iter().zip(candidates.iter_mut()).enumerate() {
            if *c == ABOVE {
                *slot = inside
                    .and_then(|m| m.get(i).copied().flatten())
                    .filter(|s| open.contains(s));
            }
        }
        for &(i, owner) in &cracks {
            if let Some(slot) = candidates.get_mut(i)
                && open.contains(&owner)
            {
                *slot = Some(owner);
            }
        }
        components(
            w,
            h,
            &candidates,
            1,
            |c| c.is_some(),
            |a, b| a == b,
            |members| {
                let source = members
                    .first()
                    .and_then(|&i| candidates.get(i).copied().flatten());
                if let Some(s) = source.and_then(|s| smooth.get_mut(&s)) {
                    s.spots += u64::from(members.len() >= 2);
                    s.spot_max = s.spot_max.max(members.len() as u64);
                }
            },
        );
    }
    for s in smooth.values_mut() {
        let count = s.above + s.edge_crack;
        s.over = count > 0 && (decided(s) || s.spot_max > t.smooth_spot(s.source));
    }
    for &(i, owner) in &cracks {
        let over = smooth.get(&owner).is_some_and(|s| s.over);
        if let Some(slot) = class.get_mut(i) {
            if over {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(data.max_delta(i));
                *slot = REAL;
            } else {
                *slot = EDGE_SHIFT;
            }
        }
    }
    if smooth.values().any(|s| s.above > 0) {
        for (i, slot) in class.iter_mut().enumerate() {
            if *slot != ABOVE {
                continue;
            }
            let over = inside
                .and_then(|m| m.get(i).copied().flatten())
                .and_then(|source| smooth.get(&source))
                .is_some_and(|s| s.over);
            if over {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(data.max_delta(i));
                *slot = REAL;
            } else {
                *slot = SMOOTH;
            }
        }
    }
    result.smooth = smooth.into_values().collect();
    result.page_bias = t.biased(result.shift_plus as usize, result.shift_minus as usize);

    let is_shift = |c: u8| c == SHIFT_PLUS || c == SHIFT_MINUS;
    let count = |members: &[usize]| {
        let plus = members
            .iter()
            .filter(|&&i| class.get(i) == Some(&SHIFT_PLUS))
            .count();
        Group {
            size: members.len(),
            plus,
            minus: members.len() - plus,
        }
    };
    let mut groups = Vec::new();
    components(
        w,
        h,
        &class,
        1,
        is_shift,
        |_, _| true,
        |members| {
            let group = count(members);
            if group.size >= t.sign_group && t.biased(group.plus, group.minus) {
                groups.push(group);
            }
        },
    );
    result.biased_groups = groups;
    let mut scattered = 0;
    components(
        w,
        h,
        &class,
        t.scatter_radius as usize,
        is_shift,
        |_, _| true,
        |members| {
            let group = count(members);
            if group.size >= t.sign_group && t.biased(group.plus, group.minus) {
                scattered += 1;
            }
        },
    );
    result.marks.scattered_bias = scattered;
    let mut systematic = 0;
    components(
        w,
        h,
        &class,
        1,
        |c| c == ROUND_PLUS || c == ROUND_MINUS,
        |a, b| a == b,
        |members| {
            if members.len() >= t.rounding_region {
                systematic += 1;
            }
        },
    );
    result.marks.systematic_rounding = systematic;

    let mut regions = Vec::new();
    components(
        w,
        h,
        &class,
        1,
        |c| c == REAL,
        |_, _| true,
        |members| {
            let mut bbox = [u32::MAX, u32::MAX, 0, 0];
            let mut max_delta = 0;
            let mut ink_delta = 0i64;
            for &i in members {
                let (x, y) = ((i % w) as u32, (i / w) as u32);
                bbox = [
                    bbox[0].min(x),
                    bbox[1].min(y),
                    bbox[2].max(x),
                    bbox[3].max(y),
                ];
                max_delta = max_delta.max(data.max_delta(i));
                ink_delta += data.ink_a(i) as i64 - data.ink_b(i) as i64;
            }
            regions.push(Region {
                bbox,
                area: members.len(),
                max_delta,
                ink_delta,
            });
        },
    );
    result.real_comps = regions.len() as u64;
    result.real_big = regions.iter().map(|r| r.area as u64).max().unwrap_or(0);
    // The largest first; at equal area — in traversal order.
    regions.sort_by_key(|r| std::cmp::Reverse(r.area));
    regions.truncate(8);
    result.regions = regions;
    let ink_ref = result.ink_ref as f64;
    result.marks.ink = (result.ink_ours.abs_diff(result.ink_ref) as f64) / ink_ref.max(1.0) > t.ink;
}

/// Count of the 'smooth colour' of a source in the unit; the threshold is by the bit depth of the
/// raster.
pub(crate) fn stats<'m>(
    map: &'m mut BTreeMap<Source, SmoothStats>,
    source: Source,
    t: &Thresholds,
    bits: Bits,
) -> &'m mut SmoothStats {
    map.entry(source)
        .or_insert_with(|| SmoothStats::new(source, t.smooth(source).at(bits)))
}

/// Connected regions of pixels with `member(class)`: neighbours are in the neighbourhood `radius`
/// (Chebyshev distance), pairs — when `same(class, class)`. The traversal is in pixel order,
/// `visit` receives the pixels of a region.
fn components<C: Copy>(
    w: usize,
    h: usize,
    class: &[C],
    radius: usize,
    member: impl Fn(C) -> bool,
    same: impl Fn(C, C) -> bool,
    mut visit: impl FnMut(&[usize]),
) {
    let mut seen = vec![false; class.len()];
    let mut stack = Vec::new();
    let mut members = Vec::new();
    let r = radius as isize;
    for start in 0..class.len() {
        let Some(&c) = class.get(start) else { continue };
        if !member(c) || seen.get(start).copied().unwrap_or(true) {
            continue;
        }
        members.clear();
        stack.push(start);
        if let Some(s) = seen.get_mut(start) {
            *s = true;
        }
        while let Some(i) = stack.pop() {
            members.push(i);
            let Some(&ci) = class.get(i) else { continue };
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for dy in -r..=r {
                for dx in -r..=r {
                    let (xx, yy) = (x + dx, y + dy);
                    if xx < 0 || yy < 0 || xx >= w as isize || yy >= h as isize {
                        continue;
                    }
                    let j = yy as usize * w + xx as usize;
                    let Some(&cj) = class.get(j) else { continue };
                    if member(cj) && same(ci, cj) && !seen.get(j).copied().unwrap_or(true) {
                        if let Some(s) = seen.get_mut(j) {
                            *s = true;
                        }
                        stack.push(j);
                    }
                }
            }
        }
        members.sort_unstable();
        visit(&members);
    }
}

pub(crate) mod spool;
pub mod stream;

#[cfg(test)]
mod tests;
