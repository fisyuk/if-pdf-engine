//! Class 'anti-aliasing edge': the anti-aliased CMYK or RGB composite of the side against the
//! gs reference with `-dGraphicsAlphaBits=4 -dTextAlphaBits=4`.
//!
//! Thresholds — the starting ones the maintainer approved, changed only by his decision:
//!
//! - an edge pixel is one where, in at least one of the rasters, the range of the 3 × 3
//!   neighbourhood (max − min) is ≥ 16 in at least one channel;
//! - on an edge, |Δ| ≤ 64 per channel is accepted when the difference of the 3 × 3 window sum is ≤
//!   192 per channel;
//! - inside — ±1, as without anti-aliasing;
//! - everything else is 'real';
//! - the sign test is the same as for plates: for the pixels accepted on an edge, the sign of the
//!   sum of the channel differences; a connected (8 neighbours) group of 13 pixels or more and the
//!   whole raster fail it when |n₊ − n₋| > 3√n + 2. The test is computed and written to the result,
//!   but does not affect the verdict: simple anti-aliasing (R6) deliberately does not repeat the gs
//!   table and gives a difference of one sign on a straight edge.
//!
//!
//!
//! [`compare_aa_units`] — the same class for a page of `gsref run` with the recipe `aa 4`.
//!
//! [`AaResult::excuse`] accepts the real pixels that are also real in another comparison at the
//! same place (gs against itself).
//!
//! Rasters — channels per pixel in a row (C, M, Y, K or R, G, B), rows from top to bottom; windows
//! at the raster border are cropped.

use crate::classes::{Marks, Presence, Region, UnitResult, UnitResults};
use crate::{Bits, COMPOSITE, Rendered, Samples, Verdict, composite_hash, plane_hash};

/// Thresholds of the class.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AaThresholds {
    /// Range of the window 3 × 3 from which a pixel is an edge.
    pub range: u32,
    /// The largest |Δ| of a channel on an edge.
    pub edge: u32,
    /// The largest difference of the 3 × 3 window sum of a channel on an edge.
    pub window: u32,
    /// The largest |Δ| of a channel inside.
    pub inside: u32,
}

impl Default for AaThresholds {
    fn default() -> Self {
        AaThresholds {
            range: 16,
            edge: 64,
            window: 192,
            inside: 1,
        }
    }
}

/// A group of pixels accepted on an edge that fails the sign test.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SignGroup {
    /// Frame: the top-left and bottom-right pixels, inclusive.
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    /// Pixels '+' (the side is greater by the channel sum) and '−'.
    pub plus: u64,
    pub minus: u64,
}

/// Sign test of the pixels accepted on an edge.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SignTest {
    /// Over the whole raster: '+', '−' and the failure.
    pub plus: u64,
    pub minus: u64,
    pub whole_fails: bool,
    /// Groups of 13 pixels or more and those of them that failed.
    pub groups: u64,
    pub failed: u64,
    /// The first failed groups in row order.
    pub first_failed: Vec<SignGroup>,
}

impl SignTest {
    /// Failure: the whole raster or at least one group.
    pub fn fails(&self) -> bool {
        self.whole_fails || self.failed > 0
    }
}

/// Sign skew greater than 3√n + 2.
fn skewed(plus: u64, minus: u64) -> bool {
    let n = (plus + minus) as f64;
    plus.abs_diff(minus) as f64 > 3.0 * n.sqrt() + 2.0
}

/// The smallest group of the sign test.
const GROUP: u64 = 13;

/// Result of the raster comparison.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AaResult {
    pub width: u32,
    pub height: u32,
    /// The sizes of the sides are equal.
    pub size_equal: bool,
    pub n: u64,
    /// Pixels that differ.
    pub diff: u64,
    /// Inside: |Δ| not greater than `inside`.
    pub inside: u64,
    /// On an edge within the thresholds.
    pub edge: u64,
    /// Real ones.
    pub real: u64,
    /// The largest |Δ| among the real ones.
    pub real_maxd: u32,
    /// The largest |Δ| among those accepted on an edge.
    pub edge_maxd: u32,
    /// All real ones in row order: x, y, |Δ|.
    pub real_at: Vec<(u32, u32, u32)>,
    /// Real ones accepted by [`AaResult::excuse`].
    pub excused: u64,
    /// Sign test of the pixels accepted on an edge (does not affect the verdict, M1).
    pub sign: SignTest,
}

impl AaResult {
    /// The first `n` real ones.
    pub fn first_real(&self, n: usize) -> &[(u32, u32, u32)] {
        self.real_at
            .get(..self.real_at.len().min(n))
            .unwrap_or_default()
    }

    /// Real pixels that are also real in `by` at the same place are accepted (`excused`); the
    /// others stay real. For the rule 'gs diverges from itself': `by` is the comparison of the two
    /// gs references of the same page.
    ///
    pub fn excuse(&self, by: &AaResult) -> AaResult {
        let (w, h) = (self.width as usize, self.height as usize);
        let at = |x: u32, y: u32| ((x as usize) < w).then(|| y as usize * w + x as usize);
        let mut mask = vec![false; w * h];
        for &(x, y, _) in &by.real_at {
            if let Some(m) = at(x, y).and_then(|i| mask.get_mut(i)) {
                *m = true;
            }
        }
        let (gone, kept): (Vec<_>, Vec<_>) = self
            .real_at
            .iter()
            .partition(|&&(x, y, _)| at(x, y).and_then(|i| mask.get(i).copied()).unwrap_or(false));
        AaResult {
            real: kept.len() as u64,
            real_maxd: kept.iter().map(|&(_, _, d)| d).max().unwrap_or(0),
            real_at: kept,
            excused: self.excused + gone.len() as u64,
            ..self.clone()
        }
    }

    /// 'match' — only equal; 'match within tolerance' — without real ones; otherwise 'divergence'.
    pub fn verdict(&self) -> Verdict {
        if !self.size_equal || self.real > 0 {
            Verdict::Divergence
        } else if self.diff == 0 {
            Verdict::Match
        } else {
            Verdict::Tolerance
        }
    }
}

/// Compare the raster of the side `side` (`side_w × side_h`) with the reference `reference` (`ref_w
/// × ref_h`), `channels` channels per pixel. Different sizes — 'divergence', the classes are
/// counted over the common part.
pub fn compare_aa(
    side: (&[u8], u32, u32),
    reference: (&[u8], u32, u32),
    channels: usize,
    t: &AaThresholds,
) -> AaResult {
    let (a, aw, ah) = side;
    let (b, bw, bh) = reference;
    let (w, h) = (aw.min(bw), ah.min(bh));
    let mut result = AaResult {
        width: w,
        height: h,
        size_equal: (aw, ah) == (bw, bh),
        n: u64::from(w) * u64::from(h),
        ..AaResult::default()
    };
    let ch = channels.max(1);
    // Sign of those accepted on an edge: 1 — '+', −1 — '−', 0 — none.
    let mut signs = vec![0i8; w as usize * h as usize];
    let at = |data: &[u8], stride: u32, x: u32, y: u32, c: usize| -> u32 {
        let i = (y as usize * stride as usize + x as usize) * ch + c;
        data.get(i).map_or(0, |&v| u32::from(v))
    };
    // Range and sum of the 3 × 3 window of a channel.
    let window = |data: &[u8], stride: u32, x: u32, y: u32, c: usize| -> (u32, u32) {
        let (mut lo, mut hi, mut sum) = (u32::MAX, 0, 0);
        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                let v = at(data, stride, xx, yy, c);
                lo = lo.min(v);
                hi = hi.max(v);
                sum += v;
            }
        }
        (hi - lo, sum)
    };
    for y in 0..h {
        for x in 0..w {
            let delta = (0..ch)
                .map(|c| at(a, aw, x, y, c).abs_diff(at(b, bw, x, y, c)))
                .max()
                .unwrap_or(0);
            if delta == 0 {
                continue;
            }
            result.diff += 1;
            if delta <= t.inside {
                result.inside += 1;
                continue;
            }
            let mut edge = false;
            let mut sums_ok = true;
            for c in 0..ch {
                let (ra, sa) = window(a, aw, x, y, c);
                let (rb, sb) = window(b, bw, x, y, c);
                edge = edge || ra >= t.range || rb >= t.range;
                sums_ok = sums_ok && sa.abs_diff(sb) <= t.window;
            }
            if edge && delta <= t.edge && sums_ok {
                result.edge += 1;
                result.edge_maxd = result.edge_maxd.max(delta);
                let sum: i64 = (0..ch)
                    .map(|c| i64::from(at(a, aw, x, y, c)) - i64::from(at(b, bw, x, y, c)))
                    .sum();
                if let Some(s) = signs.get_mut(y as usize * w as usize + x as usize) {
                    *s = sum.signum() as i8;
                }
            } else {
                result.real += 1;
                result.real_maxd = result.real_maxd.max(delta);
                result.real_at.push((x, y, delta));
            }
        }
    }
    result.sign = sign_test(&signs, w, h);
    result
}

/// Sign test by the sign map `w × h`: the whole raster and connected (8 neighbours) groups.
fn sign_test(signs: &[i8], w: u32, h: u32) -> SignTest {
    let (w, h) = (w as usize, h as usize);
    let mut test = SignTest {
        plus: signs.iter().filter(|&&s| s > 0).count() as u64,
        minus: signs.iter().filter(|&&s| s < 0).count() as u64,
        ..SignTest::default()
    };
    test.whole_fails = skewed(test.plus, test.minus);
    let mut seen = vec![false; signs.len()];
    let mut stack = Vec::new();
    let sign = |i: usize| signs.get(i).copied().unwrap_or(0);
    for start in 0..signs.len() {
        match seen.get_mut(start) {
            Some(s) if sign(start) != 0 && !*s => *s = true,
            _ => continue,
        }
        stack.push(start);
        let mut group = SignGroup {
            x0: (start % w) as u32,
            y0: (start / w) as u32,
            x1: (start % w) as u32,
            y1: (start / w) as u32,
            ..SignGroup::default()
        };
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            if sign(i) > 0 {
                group.plus += 1;
            } else {
                group.minus += 1;
            }
            group.x0 = group.x0.min(x as u32);
            group.y0 = group.y0.min(y as u32);
            group.x1 = group.x1.max(x as u32);
            group.y1 = group.y1.max(y as u32);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if let Some(s) = seen.get_mut(j)
                        && sign(j) != 0
                        && !*s
                    {
                        *s = true;
                        stack.push(j);
                    }
                }
            }
        }
        if group.plus + group.minus < GROUP {
            continue;
        }
        test.groups += 1;
        if skewed(group.plus, group.minus) {
            test.failed += 1;
            if test.first_failed.len() < 8 {
                test.first_failed.push(group);
            }
        }
    }
    test
}

/// Compare a page with the class 'anti-aliasing edge' (`gsref run` with the recipe `aa 4`): the
/// units are RGB (of `png16m`) and the CMYK composite (of `tiffsep`), if both sides have them;
/// plates are not compared — in gs AA4 they are anti-aliased, on the side they are not. The result
/// of a unit is as [`AaResult::verdict`]: those accepted on an edge are 'shift' (`shift`, signs by
/// the sign of the sum of the channel differences), inside — 'rounding', real ones — with regions
/// (8 neighbours). The sign test is a mark [`Marks::aa_sign`]: it does not affect the result. No
/// common unit — the refusal `side.kind`; different bit depth — `side.bits`; the raster does not
/// agree with the header — `side.format`.
///
pub fn compare_aa_units(side: &Rendered, reference: &Rendered, t: &AaThresholds) -> UnitResults {
    let mut results = UnitResults {
        refusal: None,
        side_size: (side.width, side.height),
        ref_size: (reference.width, reference.height),
        width: side.width.min(reference.width),
        height: side.height.min(reference.height),
        size_equal: (side.width, side.height) == (reference.width, reference.height),
        plates_equal: true,
        units: Vec::new(),
    };
    if side.bits != reference.bits || side.bits != Bits::Eight {
        results.refusal = Some("side.bits");
        return results;
    }
    if side.check().is_err() || reference.check().is_err() {
        results.refusal = Some("side.format");
        return results;
    }
    if let (Some(own), Some(theirs)) = (rgb(side), rgb(reference)) {
        let r = compare_aa(
            (&own, side.width, side.height),
            (&theirs, reference.width, reference.height),
            3,
            t,
        );
        let hashes = |x: &Rendered| {
            x.rgb
                .iter()
                .flatten()
                .map(|p| plane_hash(x.width, x.height, x.bits, p))
                .collect()
        };
        results
            .units
            .push(unit(b"RGB", &r, hashes(side), hashes(reference)));
    }
    if let (Some(own), Some(theirs)) = (&side.composite, &reference.composite) {
        let r = compare_aa(
            (&own.cmyk, own.width, own.height),
            (&theirs.cmyk, theirs.width, theirs.height),
            4,
            t,
        );
        results.size_equal &= (own.width, own.height) == (theirs.width, theirs.height);
        results.units.push(unit(
            COMPOSITE,
            &r,
            vec![composite_hash(own)],
            vec![composite_hash(theirs)],
        ));
    }
    if results.units.is_empty() {
        results.refusal = Some("side.kind");
    }
    results
}

/// RGB by pixels of three 8-bit channels.
fn rgb(r: &Rendered) -> Option<Vec<u8>> {
    let planes = r.rgb.as_ref()?;
    let channels: Vec<&[u8]> = planes
        .iter()
        .map(|p| match &p.ink {
            Samples::U8(v) => Some(v.as_slice()),
            Samples::U16(_) => None,
        })
        .collect::<Option<_>>()?;
    let [red, green, blue] = channels.as_slice() else {
        return None;
    };
    Some(
        red.iter()
            .zip(*green)
            .zip(*blue)
            .flat_map(|((&r, &g), &b)| [r, g, b])
            .collect(),
    )
}

/// Report unit from the result of the class.
fn unit(
    name: &[u8],
    r: &AaResult,
    hash_side: Vec<[u8; 32]>,
    hash_ref: Vec<[u8; 32]>,
) -> UnitResult {
    let regions = regions(r);
    UnitResult {
        name: name.to_vec(),
        presence: Presence::Both,
        n: r.n,
        diff: r.diff,
        rounding: r.inside,
        shift: r.edge,
        shift_plus: r.sign.plus,
        shift_minus: r.sign.minus,
        page_bias: false,
        biased_groups: Vec::new(),
        real: r.real,
        real_comps: regions.len() as u64,
        real_big: regions.iter().map(|g| g.area as u64).max().unwrap_or(0),
        real_maxd: r.real_maxd,
        ink_ours: 0,
        ink_ref: 0,
        marks: Marks {
            aa_sign: Some(r.sign.clone()),
            ..Marks::default()
        },
        regions: {
            let mut top = regions;
            top.sort_by(|a, b| b.area.cmp(&a.area).then(a.bbox.cmp(&b.bbox)));
            top.truncate(8);
            top
        },
        hash_side,
        hash_ref,
        smooth: Vec::new(),
    }
}

/// Regions of real pixels (8 neighbours) by [`AaResult::real_at`], in row order.
fn regions(r: &AaResult) -> Vec<Region> {
    let (w, h) = (r.width as usize, r.height as usize);
    let mut delta = vec![0u32; w * h];
    for &(x, y, d) in &r.real_at {
        if let Some(cell) = delta.get_mut(y as usize * w + x as usize) {
            *cell = d.max(1);
        }
    }
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..delta.len() {
        if delta.get(start).copied().unwrap_or(0) == 0 {
            continue;
        }
        let mut region = Region {
            bbox: [
                (start % w) as u32,
                (start / w) as u32,
                (start % w) as u32,
                (start / w) as u32,
            ],
            area: 0,
            max_delta: 0,
            ink_delta: 0,
        };
        stack.push(start);
        let first = delta.get(start).copied().unwrap_or(0);
        region.max_delta = first;
        if let Some(cell) = delta.get_mut(start) {
            *cell = 0;
        }
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            region.area += 1;
            region.bbox[0] = region.bbox[0].min(x as u32);
            region.bbox[1] = region.bbox[1].min(y as u32);
            region.bbox[2] = region.bbox[2].max(x as u32);
            region.bbox[3] = region.bbox[3].max(y as u32);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if let Some(cell) = delta.get_mut(j)
                        && *cell > 0
                    {
                        region.max_delta = region.max_delta.max(*cell);
                        *cell = 0;
                        stack.push(j);
                    }
                }
            }
        }
        out.push(region);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(values: &[u8]) -> Vec<u8> {
        values.to_vec()
    }

    /// The approved thresholds: edge — range ≥ 16; on an edge |Δ| ≤ 64 and window ≤ 192; inside ±1.
    #[test]
    fn classes() {
        let t = AaThresholds::default();
        // A step 0 | 255 in a 3 × 1 row: an edge. The side shifts the halftone by 64.
        let reference = gray(&[0, 128, 255]);
        let side = gray(&[0, 192, 255]);
        let r = compare_aa((&side, 3, 1), (&reference, 3, 1), 1, &t);
        assert_eq!(
            (r.diff, r.edge, r.real, r.verdict()),
            (1, 1, 0, Verdict::Tolerance)
        );
        // |Δ| 65 on an edge — real.
        let side = gray(&[0, 193, 255]);
        let r = compare_aa((&side, 3, 1), (&reference, 3, 1), 1, &t);
        assert_eq!((r.real, r.real_maxd), (1, 65));
        // Flat field: ±1 — inside, ±2 — real (window range 2 < 16).
        let flat = gray(&[100; 9]);
        let mut one = flat.clone();
        one[4] = 101;
        let r = compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!((r.inside, r.real, r.verdict()), (1, 0, Verdict::Tolerance));
        one[4] = 102;
        assert_eq!(compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t).real, 1);
        // A range of 16 on the side makes the pixel an edge.
        one[4] = 116;
        let r = compare_aa((&one, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!((r.edge, r.real), (1, 0));
        // Window: three pixels of 64 in one row of the window — 192, the fourth — 256.
        let reference = gray(&[0, 0, 0, 255, 255, 255, 0, 0, 0]);
        let side = gray(&[64, 64, 64, 255, 255, 255, 0, 0, 0]);
        let r = compare_aa((&side, 3, 3), (&reference, 3, 3), 1, &t);
        assert_eq!((r.edge, r.real), (3, 0));
        // Six pixels of 64 in the window — 384 > 192: real, although |Δ| ≤ 64 and it is an edge.
        let reference = gray(&[0, 0, 0, 0, 0, 0, 255, 255, 255]);
        let side = gray(&[64, 64, 64, 64, 64, 64, 255, 255, 255]);
        let r = compare_aa((&side, 3, 3), (&reference, 3, 3), 1, &t);
        assert!(r.real > 0 && r.real_maxd == 64, "{r:?}");
        // Equal rasters — 'match'; a different size — 'divergence'.
        let r = compare_aa((&flat, 3, 3), (&flat, 3, 3), 1, &t);
        assert_eq!(r.verdict(), Verdict::Match);
        let r = compare_aa((&flat, 3, 3), (&flat[..6], 3, 2), 1, &t);
        assert_eq!(r.verdict(), Verdict::Divergence);
    }

    /// Vertical edge 0 | x | 255 in `rows` rows: the side gives `mid(y)` in the middle, the
    /// reference — 128.
    fn edge_column(rows: u32, mid: impl Fn(u32) -> u8) -> (Vec<u8>, Vec<u8>) {
        let side = (0..rows).flat_map(|y| [0, mid(y), 255]).collect();
        let reference = (0..rows).flat_map(|_| [0, 128, 255]).collect();
        (side, reference)
    }

    /// Sign test: a group of 13 or more accepted on an edge of one sign fails it, an equal number
    /// of signs does not, a group of 12 is not a group; it does not affect the verdict (M1).
    ///
    #[test]
    fn sign_test() {
        let t = AaThresholds::default();
        // 20 rows, '+32' everywhere: group 20, |20 − 0| > 3√20 + 2.
        let (side, reference) = edge_column(20, |_| 160);
        let r = compare_aa((&side, 3, 20), (&reference, 3, 20), 1, &t);
        assert_eq!((r.edge, r.real, r.verdict()), (20, 0, Verdict::Tolerance));
        assert_eq!(
            (r.sign.plus, r.sign.minus, r.sign.groups, r.sign.failed),
            (20, 0, 1, 1)
        );
        assert!(r.sign.whole_fails && r.sign.fails());
        let g = r.sign.first_failed[0];
        assert_eq!(
            (g.x0, g.y0, g.x1, g.y1, g.plus, g.minus),
            (1, 0, 1, 19, 20, 0)
        );
        // Signs alternate: 10 and 10 — no skew.
        let (side, reference) = edge_column(20, |y| if y % 2 == 0 { 160 } else { 96 });
        let r = compare_aa((&side, 3, 20), (&reference, 3, 20), 1, &t);
        assert_eq!((r.sign.plus, r.sign.minus, r.sign.groups), (10, 10, 1));
        assert!(!r.sign.fails());
        // 12 rows of one sign: no group, over the raster 12 ≤ 3√12 + 2.
        let (side, reference) = edge_column(12, |_| 160);
        let r = compare_aa((&side, 3, 12), (&reference, 3, 12), 1, &t);
        assert_eq!((r.sign.plus, r.sign.groups), (12, 0));
        assert!(!r.sign.fails());
    }

    /// M2: a real pixel is accepted only if it is also real in another comparison at the same
    /// place.
    #[test]
    fn excuse_by_pixel() {
        let t = AaThresholds::default();
        let flat = gray(&[100; 15]);
        let mut side = flat.clone();
        side[6] = 105; // (1, 1)
        side[8] = 105; // (3, 1)
        let ours = compare_aa((&side, 5, 3), (&flat, 5, 3), 1, &t);
        assert_eq!(ours.real_at, [(1, 1, 5), (3, 1, 5)]);
        // In the other comparison only (1, 1) is real.
        let mut other = flat.clone();
        other[6] = 90;
        let by = compare_aa((&other, 5, 3), (&flat, 5, 3), 1, &t);
        let r = ours.excuse(&by);
        assert_eq!(
            (r.real, r.excused, r.real_at.clone()),
            (1, 1, vec![(3, 1, 5)])
        );
        assert_eq!(r.verdict(), Verdict::Divergence);
        // Real at both places — 'match within tolerance'.
        other[8] = 90;
        let by = compare_aa((&other, 5, 3), (&flat, 5, 3), 1, &t);
        let r = ours.excuse(&by);
        assert_eq!((r.real, r.excused, r.diff), (0, 2, 2));
        assert_eq!(r.verdict(), Verdict::Tolerance);
        // Real at another place does not accept.
        let mut elsewhere = flat.clone();
        elsewhere[12] = 90;
        let by = compare_aa((&elsewhere, 5, 3), (&flat, 5, 3), 1, &t);
        assert_eq!(ours.excuse(&by).real, 2);
    }

    fn rgb_page(w: u32, h: u32, pixels: &[[u8; 3]]) -> Rendered {
        let plane = |k: usize, name: &[u8]| crate::Plane {
            name: name.to_vec(),
            ink: Samples::U8(pixels.iter().map(|p| p[k]).collect()),
        };
        Rendered {
            width: w,
            height: h,
            bits: Bits::Eight,
            plates: Vec::new(),
            rgb: Some(vec![plane(0, b"R"), plane(1, b"G"), plane(2, b"B")]),
            composite: None,
        }
    }

    /// A page by the class (`gsref run`, `aa 4`): the result of the RGB unit is as in
    /// [`compare_aa`] on the same samples; the sign test is a mark, it does not fail the result;
    /// real ones — by regions; no common unit — `side.kind`.
    #[test]
    fn units_follow_compare_aa() {
        let t = AaThresholds::default();
        // Edge 0 | 128 | 255 in 20 rows; the side is +32 everywhere — the sign fails.
        let reference: Vec<[u8; 3]> = (0..20).flat_map(|_| [[0; 3], [128; 3], [255; 3]]).collect();
        let side: Vec<[u8; 3]> = (0..20).flat_map(|_| [[0; 3], [160; 3], [255; 3]]).collect();
        let r = compare_aa_units(&rgb_page(3, 20, &side), &rgb_page(3, 20, &reference), &t);
        assert_eq!(r.units.len(), 1);
        let u = &r.units[0];
        assert_eq!((u.diff, u.shift, u.real), (20, 20, 0));
        assert!(u.marks.aa_sign.as_ref().is_some_and(SignTest::fails));
        assert_eq!(r.verdict(), Verdict::Tolerance);
        let flat = |v: &[[u8; 3]]| v.iter().flatten().copied().collect::<Vec<u8>>();
        let direct = compare_aa((&flat(&side), 3, 20), (&flat(&reference), 3, 20), 3, &t);
        assert_eq!(direct.verdict(), r.verdict());
        // Two real pixels side by side and one apart: two regions.
        let mut real = reference.clone();
        real[0] = [100; 3];
        real[3] = [100; 3];
        real[30] = [100; 3];
        let r = compare_aa_units(&rgb_page(3, 20, &real), &rgb_page(3, 20, &reference), &t);
        let u = &r.units[0];
        assert_eq!((u.real, u.real_comps, u.real_big), (3, 2, 2));
        assert_eq!(r.verdict(), Verdict::Divergence);
        // Equal — 'match'; a different size — 'divergence'; without a common unit — a refusal.
        let same = compare_aa_units(
            &rgb_page(3, 20, &reference),
            &rgb_page(3, 20, &reference),
            &t,
        );
        assert_eq!(same.verdict(), Verdict::Match);
        let short = compare_aa_units(
            &rgb_page(3, 19, &reference[..57]),
            &rgb_page(3, 20, &reference),
            &t,
        );
        assert_eq!(short.verdict(), Verdict::Divergence);
        let mut plates = rgb_page(3, 20, &reference);
        plates.rgb = None;
        plates.plates = vec![crate::Plane {
            name: b"Black".to_vec(),
            ink: Samples::U8(vec![0; 60]),
        }];
        let r = compare_aa_units(&plates, &rgb_page(3, 20, &reference), &t);
        assert_eq!(r.refusal, Some("side.kind"));
    }

    /// Channels: |Δ| is the largest over channels; an edge is by any channel.
    #[test]
    fn channels() {
        let t = AaThresholds::default();
        let reference = [0, 0, 0, 0, 0, 0, 128, 0, 0, 255, 0, 0];
        let side = [0, 0, 0, 0, 0, 0, 128, 2, 0, 255, 0, 0];
        let r = compare_aa((&side, 4, 1), (&reference, 4, 1), 3, &t);
        assert_eq!((r.diff, r.edge, r.real), (1, 1, 0));
    }
}
