//! A colour key — `/Mask` as an array (`research/24` §5.3).

use std::sync::{Arc, OnceLock};

use crate::numbers::sample;
use crate::{Error, not_ready, repair};

/// A prepared key: the sample ranges before `/Decode` by component.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorKey {
    ranges: Vec<(u32, u32)>,
    bits: u8,
    /// 16 bits: comparison with the `frac` of the sample (a gs bug, §5.3); the rollback compares
    /// with the sample.
    frac16: bool,
    /// A coded key ([`ColorKey::coded`]): the pixels it hides, set by the decoder. A clone shares
    /// them, so a key taken before the decode has them after it.
    hidden: Option<Arc<OnceLock<Hidden>>>,
}

/// The pixels of a codestream that a coded key hides, a bit each, and the place of a pixel in the
/// output of the decoder.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Hidden {
    bits: Vec<u8>,
    width: usize,
    height: usize,
    /// Bits of an output row and of a pixel in it.
    line: u64,
    pixel: u64,
}

impl Hidden {
    /// Of `width` × `height` pixels, none hidden: ⌈`width`/8⌉ · `height` bytes, within the limits
    /// by the caller (`jpx::Size::mask`). `line` and `pixel` as in the fields.
    pub fn new(width: usize, height: usize, line: u64, pixel: u64) -> Hidden {
        Hidden {
            bits: vec![0; width.div_ceil(8).saturating_mul(height)],
            width,
            height,
            line,
            pixel,
        }
    }

    pub fn hide(&mut self, x: usize, y: usize) {
        if let Some(byte) = self.bits.get_mut(y * self.width.div_ceil(8) + x / 8) {
            *byte |= 0x80 >> (x % 8);
        }
    }

    /// Whether the pixel at `bit` of the output is hidden. The dictionary cuts the output into its
    /// own rows, so a pixel is found by its place in the stream; past the codestream there is none.
    fn at(&self, bit: u64) -> bool {
        let (Some(y), Some(x)) = (
            bit.checked_div(self.line),
            bit.checked_rem(self.line)
                .and_then(|bit| bit.checked_div(self.pixel)),
        ) else {
            return false;
        };
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            return false;
        };
        x < self.width
            && y < self.height
            && self
                .bits
                .get(y * self.width.div_ceil(8) + x / 8)
                .is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0)
    }
}

/// The key pair (min, max) in units of `bits` bits (the pdfi preparation, §5.3): fractional →
/// (int64)(v + 0.5) (M16); for 1-bit Indexed — the first number out of range cancels the key, the
/// second — 1 (M24); for 1 bit — a pair with a number out of range: different ones cancel the key,
/// equal ones are taken & 1 (M19, M20); otherwise — v & (2^bits − 1) (M15). `None` — the key is
/// cancelled. Shared by the native path and JPX precision p (`jpx::key_numbers`; short review of
/// the JPX precision fixes, item 2). The numbers are non-negative and not NaN (checked by
/// [`ColorKey::new`]).
pub(crate) fn pair_of(lo: f64, hi: f64, bits: u8, indexed: bool) -> Option<(u64, u64)> {
    let max = (1u64 << bits.clamp(1, 31)) - 1;
    let whole = |v: f64| -> u64 {
        if v.fract() != 0.0 {
            (v + 0.5) as i64 as u64
        } else {
            v as u64
        }
    };
    let (mut lo, mut hi) = (whole(lo), whole(hi));
    if bits == 1 && indexed {
        if lo > max {
            return None;
        }
        if hi > max {
            hi = 1;
        }
    } else if bits == 1 {
        if lo > max || hi > max {
            if lo != hi {
                return None;
            }
            lo &= 1;
            hi &= 1;
        }
    } else {
        lo &= max;
        hi &= max;
    }
    Some((lo, hi))
}

/// The pairs of `/Mask` for `components` of `bits(c)` bits each ([`pair_of`]); `None` — the key has
/// no effect: shorter than 2·n, min > max, cancelled by the 1-bit rule.
#[allow(clippy::type_complexity)]
fn pairs_of(
    numbers: &[f64],
    components: usize,
    bits: impl Fn(usize) -> u8,
    indexed: bool,
) -> Result<Option<Vec<(u64, u64)>>, Error> {
    if numbers.len() < 2 * components {
        return Ok(None);
    }
    if numbers.len() > 2 * components {
        return Err(not_ready("/Mask is longer than 2·n"));
    }
    if numbers.iter().any(|v| v.is_nan() || *v < 0.0) {
        return Err(repair("/Mask with a negative number: not drawn"));
    }
    let mut ranges = Vec::with_capacity(components);
    for (c, pair) in numbers.chunks(2).enumerate() {
        let (Some(&lo), Some(&hi)) = (pair.first(), pair.get(1)) else {
            return Ok(None);
        };
        let Some(range) = pair_of(lo, hi, bits(c), indexed) else {
            return Ok(None);
        };
        ranges.push(range);
    }
    // M14: min > max for some component — no key.
    Ok((!ranges.iter().any(|(lo, hi)| lo > hi)).then_some(ranges))
}

impl ColorKey {
    /// The key from the numbers of `/Mask` (the pdfi preparation, §5.3). `Ok(None)` means the key
    /// has no effect (shorter than 2·n, min > max, cancelled by the 1-bit rule). `frac16` is the gs
    /// 16-bit rule.
    pub fn new(
        numbers: &[f64],
        bits: u8,
        components: usize,
        indexed: bool,
        frac16: bool,
    ) -> Result<Option<ColorKey>, Error> {
        let Some(mut ranges) = pairs_of(numbers, components, |_| bits, indexed)? else {
            return Ok(None);
        };
        if bits == 16 && frac16 {
            // §5.3: the number k → (int16)(8·k), extended to an unsigned 32-bit.
            let wide = |k: u64| u64::from((k as u32).wrapping_mul(8) as u16 as i16 as i32 as u32);
            for range in &mut ranges {
                *range = (wide(range.0), wide(range.1));
            }
        }
        Ok(Some(ColorKey {
            ranges: ranges
                .into_iter()
                .map(|(lo, hi)| (lo as u32, hi as u32))
                .collect(),
            bits,
            frac16,
            hidden: None,
        }))
    }

    /// The key of a JPX image whose samples in the row are no longer the coded ones (ISO 32000-1
    /// §8.9.6.4 compares the numbers before any conversion): the numbers are in units of the
    /// `precisions`, at most 31 bits. The decoder compares ([`ColorKey::covers`]) and keeps the
    /// pixels ([`ColorKey::set_hidden`]). `None` as for [`ColorKey::new`].
    pub(crate) fn coded(
        numbers: &[f64],
        precisions: &[u8],
        bits: u8,
    ) -> Result<Option<ColorKey>, Error> {
        let precision = |c: usize| precisions.get(c).copied().unwrap_or(bits);
        let ranges = pairs_of(numbers, precisions.len(), precision, false)?;
        Ok(ranges.map(|ranges| ColorKey {
            ranges: ranges
                .into_iter()
                .map(|(lo, hi)| (lo as u32, hi as u32))
                .collect(),
            bits,
            frac16: false,
            hidden: Some(Arc::default()),
        }))
    }

    /// The coded `values` of a pixel are all in their ranges.
    pub(crate) fn covers(&self, values: impl Iterator<Item = u32>) -> bool {
        self.ranges
            .iter()
            .zip(values)
            .all(|(&(lo, hi), v)| (lo..=hi).contains(&v))
    }

    /// The pixels a coded key hides, once per opened image: a second decode finds the same ones.
    pub(crate) fn set_hidden(&self, hidden: Hidden) {
        if let Some(cell) = &self.hidden {
            let _ = cell.set(hidden);
        }
    }

    /// The key is compared with the coded values of a JPX image, not with the row: only
    /// [`ColorKey::hides_at`] answers, and two pixels of equal samples may differ.
    pub fn is_coded(&self) -> bool {
        self.hidden.is_some()
    }

    /// Pixel `x` of the row `y` of the dictionary's image is not painted, for every kind of key.
    pub fn hides_at(&self, row: &[u8], x: u32, y: u32) -> bool {
        let Some(cell) = &self.hidden else {
            return self.hides(row, x);
        };
        cell.get().is_some_and(|hidden| {
            let start = u64::from(y).saturating_mul(row.len() as u64 * 8);
            hidden.at(start.saturating_add(u64::from(x).saturating_mul(hidden.pixel)))
        })
    }

    /// Pixel `x` of the row is not painted: each component is in its range (M13, M23). Not for a
    /// coded key: [`ColorKey::hides_at`].
    pub fn hides(&self, row: &[u8], x: u32) -> bool {
        let comps = self.ranges.len();
        self.ranges.iter().enumerate().all(|(c, &(lo, hi))| {
            let v = sample(row, x as usize * comps + c, self.bits);
            let v = if self.bits == 16 && self.frac16 {
                (32760 * (v + 1)) >> 16
            } else {
                v
            };
            (lo..=hi).contains(&v)
        })
    }
}
