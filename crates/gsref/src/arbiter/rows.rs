//! The arbiter by row bands: [`check_rows`] equals [`super::check`] read through two row
//! sources, and [`Mix`] is the reference by plates, a row source equal to `mix(bands,
//! intact(single, bands, check))`.
use super::{Arbitration, PlaneCheck, in_window_all, intact, mix};
use crate::classes::stream::RowSource;
use crate::read::ReadError;
use crate::read::rows::Band;
use crate::{Bits, Plane, Rendered, Samples};

/// Rows of one read of each source by [`check_rows`].
pub const CHECK_BAND: u32 = 64;

/// [`super::check`] by bands of [`CHECK_BAND`] rows with a margin of 1 row: the windows of
/// the plane rule are 3 × 3.
pub fn check_rows(
    single: &mut impl RowSource,
    bands: &mut impl RowSource,
) -> Result<Arbitration, ReadError> {
    let size_equal = (single.width(), single.height()) == (bands.width(), bands.height());
    let (sn, bn) = (single.names(), bands.names());
    let find = |names: &[Vec<u8>], name: &[u8]| names.iter().position(|n| n == name);
    let mut out = Arbitration {
        size_equal,
        ..Arbitration::default()
    };
    out.extra = sn.iter().filter(|n| find(&bn, n).is_none()).count();
    // Plate of the bands and of the single pass.
    let mut pairs = Vec::new();
    for (index, name) in bn.iter().enumerate() {
        match find(&sn, name) {
            None => out.missing += 1,
            Some(k) if size_equal => pairs.push((index, k)),
            Some(_) => {}
        }
    }
    let mut checks: Vec<PlaneCheck> = pairs
        .iter()
        .map(|&(index, _)| PlaneCheck {
            index,
            ..PlaneCheck::default()
        })
        .collect();
    if single.bits() != bands.bits() {
        for c in &mut checks {
            c.diff = 1;
        }
    } else if !pairs.is_empty() {
        let (w, h) = (bands.width() as usize, bands.height());
        let (mut a, mut b) = (Band::new(), Band::new());
        let mut y0 = 0;
        while y0 < h {
            let y1 = (y0 + CHECK_BAND).min(h);
            let (s, e) = (y0.saturating_sub(1), (y1 + 1).min(h));
            single.read(s, e - s, &mut a)?;
            bands.read(s, e - s, &mut b)?;
            let (bh, r0, r1) = ((e - s) as usize, (y0 - s) as usize, (y1 - s) as usize);
            for (c, &(index, k)) in checks.iter_mut().zip(&pairs) {
                match (a.planes.get(k), b.planes.get(index)) {
                    (Some(Samples::U8(a)), Some(Samples::U8(b))) => {
                        rows(a, b, (w, bh), (r0, r1), c);
                    }
                    (Some(Samples::U16(a)), Some(Samples::U16(b))) => {
                        rows(a, b, (w, bh), (r0, r1), c);
                    }
                    _ => c.diff = c.diff.max(1),
                }
            }
            y0 = y1;
        }
    }
    out.planes = checks.into_iter().filter(|c| c.diff > 0).collect();
    Ok(out)
}

/// Bytes [`check_rows`] holds itself at most: a band of [`CHECK_BAND`] rows and its margins
/// of each source (`Vec` capacity up to twice the length); the sources' own bytes are not
/// included.
pub fn check_bound(single: &impl RowSource, bands: &impl RowSource) -> u64 {
    let one = |s: &dyn Fn() -> (u32, Bits, usize, bool)| {
        let (width, bits, planes, composite) = s();
        let depth = u64::from(bits.depth() / 8).max(1);
        let row = u64::from(width) * (planes as u64 * depth + if composite { 4 } else { 0 });
        2 * u64::from(CHECK_BAND + 2) * row
    };
    one(&|| {
        (
            single.width(),
            single.bits(),
            single.names().len(),
            single.has_composite(),
        )
    }) + one(&|| {
        (
            bands.width(),
            bands.bits(),
            bands.names().len(),
            bands.has_composite(),
        )
    })
}

/// Rows `r0..r1` of a band of `bh` rows, `w` wide, by the rule of the whole-plane check.
fn rows<T: Copy + Eq + Default>(
    a: &[T],
    b: &[T],
    (w, bh): (usize, usize),
    (r0, r1): (usize, usize),
    out: &mut PlaneCheck,
) {
    if w == 0 || bh == 0 {
        return;
    }
    let zero = T::default();
    let in_window = |p: &[T], x: usize, y: usize, v: T| -> bool {
        for yy in y.saturating_sub(1)..=(y + 1).min(bh - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                if p.get(yy * w + xx) == Some(&v) {
                    return true;
                }
            }
        }
        false
    };
    let flat = |p: &[T], x: usize, y: usize| -> bool {
        let Some(&v) = p.get(y * w + x) else {
            return false;
        };
        v == zero || in_window_all(p, x, y, w, bh, v)
    };
    for y in r0..r1 {
        let (Some(ra), Some(rb)) = (a.get(y * w..(y + 1) * w), b.get(y * w..(y + 1) * w)) else {
            continue;
        };
        if ra == rb {
            continue;
        }
        for (x, (&va, &vb)) in ra.iter().zip(rb).enumerate() {
            if va == vb {
                continue;
            }
            out.diff += 1;
            if in_window(a, x, y, vb) && in_window(b, x, y, va) {
                out.shift += 1;
                continue;
            }
            out.flat_single += u64::from(flat(a, x, y));
            out.flat_bands += u64::from(flat(b, x, y));
        }
    }
}

/// The reference by plates as a row source (D8): rows of `bands` with the plates
/// `intact` keeps taken from `single`; the composite is that of the bands.
pub struct Mix<A, B> {
    single: A,
    bands: B,
    /// For each plate of the bands: the plate of the single pass that replaces it.
    from_single: Vec<Option<usize>>,
    replaced: u32,
    tmp: Band,
}

impl<A: RowSource, B: RowSource> Mix<A, B> {
    /// Which plate replaces which is found by `intact` and `mix` themselves on 1 × 1 stubs
    /// with a marker sample per plate of the single pass.
    pub fn new(single: A, bands: B, check: &Arbitration) -> Self {
        let stub = |names: Vec<Vec<u8>>, bits: Bits, marked: bool| Rendered {
            width: 1,
            height: 1,
            bits,
            plates: names
                .into_iter()
                .enumerate()
                .map(|(k, name)| {
                    let marker = if marked { k + 1 } else { 0 };
                    let ink = match bits {
                        Bits::Eight => Samples::U8(vec![marker.min(255) as u8]),
                        Bits::Sixteen => Samples::U16(vec![marker.min(65535) as u16]),
                    };
                    Plane { name, ink }
                })
                .collect(),
            rgb: None,
            composite: None,
        };
        let single_stub = stub(single.names(), single.bits(), true);
        let mut bands_stub = stub(bands.names(), bands.bits(), false);
        let kept = intact(single_stub, &bands_stub, check);
        let replaced = mix(&mut bands_stub, kept);
        let from_single = bands_stub
            .plates
            .iter()
            .map(|p| {
                let marker = match &p.ink {
                    Samples::U8(v) => v.first().map_or(0, |&m| usize::from(m)),
                    Samples::U16(v) => v.first().map_or(0, |&m| usize::from(m)),
                };
                marker.checked_sub(1)
            })
            .collect();
        Self {
            single,
            bands,
            from_single,
            replaced,
            tmp: Band::new(),
        }
    }

    /// Plates taken from the single pass: the count `mix` returns.
    pub fn replaced(&self) -> u32 {
        self.replaced
    }

    /// Bytes of the buffer of single-pass rows.
    pub fn held_bytes(&self) -> u64 {
        self.tmp
            .planes
            .iter()
            .map(|p| match p {
                Samples::U8(v) => v.capacity() as u64,
                Samples::U16(v) => v.capacity() as u64 * 2,
            })
            .sum::<u64>()
            + self
                .tmp
                .composite
                .as_ref()
                .map_or(0, |c| c.capacity() as u64)
    }
}

impl<A: RowSource, B: RowSource> RowSource for Mix<A, B> {
    fn width(&self) -> u32 {
        self.bands.width()
    }

    fn height(&self) -> u32 {
        self.bands.height()
    }

    fn bits(&self) -> Bits {
        self.bands.bits()
    }

    fn names(&self) -> Vec<Vec<u8>> {
        self.bands.names()
    }

    fn has_composite(&self) -> bool {
        self.bands.has_composite()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        self.bands.read(y, n, band)?;
        if self.from_single.iter().all(Option::is_none) {
            return Ok(());
        }
        self.single.read(y, n, &mut self.tmp)?;
        for (slot, from) in band.planes.iter_mut().zip(&self.from_single) {
            if let Some(plane) = from.and_then(|k| self.tmp.planes.get(k)) {
                slot.clone_from(plane);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
