//! The 'lazy arbiter' of the single-pass reference: a single-pass gs frame (`frame=single`)
//! silently loses content on some large pages, while the gs bands (`frame=bands`) are intact but
//! differ from the single-pass one by an edge shift of 1 (§2). The arbiter compares two gs outputs
//! of one page by plates:
//! - differences that are only an 'edge shift' (the pixel value is in the 3 × 3 window of the other
//!   output) — the single-pass one is intact;
//! - **sign of loss** — the plate is missing in the single-pass one or the single-pass one is
//!   'flatter' than the bands: among the pixels outside the shift, the share of zero or flat ones
//!   (3 × 3 window of one value) in it is greater than in the bands by [`FLATTER`] — the
//!   single-pass one is incomplete;
//! - otherwise — 'review': a difference outside the shift without a sign of loss.
//!
//! The composite is not compared: in `tiffsep` it is derived from the plates.
use crate::{Plane, Rendered, Samples};

pub mod rows;

/// The 'flatter' threshold: the share of zero or flat pixels outside the shift in the single-pass
/// output is greater than in the bands by at least this share (measurement `prod-2` at 1200 dpi).
///
pub const FLATTER: f64 = 0.25;

/// A plate: single-pass against bands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlaneCheck {
    /// Plate number in the bands output.
    pub index: usize,
    /// Pixels that differ.
    pub diff: u64,
    /// Of them 'edge shift by 1'.
    pub shift: u64,
    /// Outside the shift: zero or flat ones in the single-pass output and in the bands.
    pub flat_single: u64,
    pub flat_bands: u64,
}

impl PlaneCheck {
    /// Pixels that differ outside the shift.
    pub fn other(&self) -> u64 {
        self.diff - self.shift
    }

    /// The single-pass one is 'flatter' than the bands: the share of zero or flat ones outside the
    /// shift is greater by `margin`.
    pub fn flatter(&self, margin: f64) -> bool {
        let other = self.other();
        other > 0 && (self.flat_single as f64 - self.flat_bands as f64) >= margin * other as f64
    }
}

/// Result of comparing the single-pass output with the bands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arbitration {
    /// Plates of the bands that the single-pass output does not have (by name).
    pub missing: usize,
    /// Plates of the single-pass output that the bands do not have.
    pub extra: usize,
    pub size_equal: bool,
    /// Plates common by name with a difference (those without a difference are not listed).
    pub planes: Vec<PlaneCheck>,
}

/// The arbiter's decision and other reasons for choosing the reference of the result.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    /// Only 'edge shift': the single-pass one is intact, the page result is by it.
    Intact,
    /// Sign of loss: the reference is the bands.
    Incomplete,
    /// A difference outside the shift without a sign of loss: the result is 'review'.
    Unexplained,
    /// The single-pass gs gave a refusal line (`gs.error`): the reference is the bands. Not a
    /// result of [`Arbitration::decision`].
    Error,
    /// The single-pass gs was killed by the watchdog (`gs.memory`): the reference is the bands. Not
    /// a result of [`Arbitration::decision`].
    Memory,
    /// There was a sign, there are no bands ('no reference' for the bands): the result is by the
    /// single-pass one. Not a result of [`Arbitration::decision`].
    NoBands,
}

impl Decision {
    /// All decisions: the order of the report codes.
    pub const ALL: [Self; 6] = [
        Self::Intact,
        Self::Incomplete,
        Self::Unexplained,
        Self::Error,
        Self::Memory,
        Self::NoBands,
    ];

    /// The code in the report and in the per-line results.
    pub fn code(self) -> &'static str {
        match self {
            Self::Intact => "intact",
            Self::Incomplete => "incomplete",
            Self::Unexplained => "unexplained",
            Self::Error => "error",
            Self::Memory => "memory",
            Self::NoBands => "no_bands",
        }
    }

    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.code() == code)
    }

    /// A refusal of the single-pass gs after which the reference is the bands (R8 (g)): `gs.error`
    /// and `gs.memory`. Other codes — 'no reference'.
    pub fn after_single(code: &str) -> Option<Self> {
        match code {
            "gs.error" => Some(Self::Error),
            "gs.memory" => Some(Self::Memory),
            _ => None,
        }
    }

    /// The single-pass one is not fit to be the reference: the reference of the result is the
    /// bands.
    pub fn loses_single(self) -> bool {
        matches!(self, Self::Incomplete | Self::Error | Self::Memory)
    }
}

impl Arbitration {
    pub fn decision(&self, margin: f64) -> Decision {
        if self.missing > 0 {
            return Decision::Incomplete;
        }
        if !self.size_equal || self.extra > 0 {
            return Decision::Unexplained;
        }
        if self.planes.iter().all(|p| p.other() == 0) {
            return Decision::Intact;
        }
        if self.planes.iter().any(|p| p.flatter(margin)) {
            Decision::Incomplete
        } else {
            Decision::Unexplained
        }
    }
}

/// Compare the single-pass output `single` with the bands `bands` by plates (by name).
pub fn check(single: &Rendered, bands: &Rendered) -> Arbitration {
    let mut out = Arbitration {
        size_equal: (single.width, single.height) == (bands.width, bands.height),
        ..Arbitration::default()
    };
    let find = |plates: &[Plane], name: &[u8]| plates.iter().position(|p| p.name == name);
    out.extra = single
        .plates
        .iter()
        .filter(|p| find(&bands.plates, &p.name).is_none())
        .count();
    for (index, plate) in bands.plates.iter().enumerate() {
        let Some(k) = find(&single.plates, &plate.name) else {
            out.missing += 1;
            continue;
        };
        if !out.size_equal {
            continue;
        }
        let Some(other) = single.plates.get(k) else {
            continue;
        };
        let (w, h) = (bands.width as usize, bands.height as usize);
        let check = match (&other.ink, &plate.ink) {
            (Samples::U8(a), Samples::U8(b)) => plane(a, b, w, h),
            (Samples::U16(a), Samples::U16(b)) => plane(a, b, w, h),
            _ => PlaneCheck {
                diff: 1,
                ..PlaneCheck::default()
            },
        };
        if check.diff > 0 {
            out.planes.push(PlaneCheck { index, ..check });
        }
    }
    out
}

/// Whole plates of the single-pass output: the bands have one under the same name and they differ
/// from it by no more than an 'edge shift' — they are compared with the single-pass one (gs bands
/// against the single-pass one shift edges with a sign skew). The plates are carried over from
/// `single`; with different raster sizes — none.
///
pub fn intact(single: Rendered, bands: &Rendered, check: &Arbitration) -> Vec<Plane> {
    if !check.size_equal || single.bits != bands.bits {
        return Vec::new();
    }
    let other = |index: usize| {
        check
            .planes
            .iter()
            .find(|p| p.index == index)
            .map_or(0, PlaneCheck::other)
    };
    let mut plates = single.plates;
    let mut out = Vec::new();
    for (index, plate) in bands.plates.iter().enumerate() {
        if other(index) > 0 {
            continue;
        }
        if let Some(k) = plates.iter().position(|p| p.name == plate.name) {
            out.push(plates.swap_remove(k));
        }
    }
    out
}

/// Reference by plates: the plates of `bands` with names from `kept` are replaced by them (the
/// composite — by that of the bands). The result is the number of replacements.
pub fn mix(bands: &mut Rendered, kept: Vec<Plane>) -> u32 {
    let mut n = 0;
    for plate in kept {
        if let Some(slot) = bands.plates.iter_mut().find(|p| p.name == plate.name) {
            *slot = plate;
            n += 1;
        }
    }
    n
}

/// One plate `a` (single-pass) against `b` (bands), `w × h`.
fn plane<T: Copy + Eq + Default>(a: &[T], b: &[T], w: usize, h: usize) -> PlaneCheck {
    let mut out = PlaneCheck::default();
    if a.len() != w * h || b.len() != w * h {
        out.diff = 1;
        return out;
    }
    let zero = T::default();
    // The value `v` is in the 3 × 3 window around (x, y) of the plane `p`.
    let in_window = |p: &[T], x: usize, y: usize, v: T| -> bool {
        for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                if p.get(yy * w + xx) == Some(&v) {
                    return true;
                }
            }
        }
        false
    };
    // Zero or flat: the 3 × 3 window (within the plane) of one value.
    let flat = |p: &[T], x: usize, y: usize| -> bool {
        let Some(&v) = p.get(y * w + x) else {
            return false;
        };
        v == zero || in_window_all(p, x, y, w, h, v)
    };
    for y in 0..h {
        let (Some(ra), Some(rb)) = (a.get(y * w..(y + 1) * w), b.get(y * w..(y + 1) * w)) else {
            continue;
        };
        if ra == rb {
            continue;
        }
        for x in 0..w {
            let (Some(&va), Some(&vb)) = (ra.get(x), rb.get(x)) else {
                continue;
            };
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
    out
}

/// All samples of the 3 × 3 window around (x, y) (within the plane) are equal to `v`.
pub(crate) fn in_window_all<T: Copy + Eq>(
    p: &[T],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    v: T,
) -> bool {
    for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
        for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
            if p.get(yy * w + xx) != Some(&v) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bits;

    fn page(w: u32, h: u32, plates: &[(&str, Vec<u8>)]) -> Rendered {
        Rendered {
            width: w,
            height: h,
            bits: Bits::Eight,
            plates: plates
                .iter()
                .map(|(name, ink)| Plane {
                    name: name.as_bytes().to_vec(),
                    ink: Samples::U8(ink.clone()),
                })
                .collect(),
            rgb: None,
            composite: None,
        }
    }

    /// A 4 × 6 band with an edge: columns 0–1 — 0, 2–3 — 200.
    fn edge(at: usize) -> Vec<u8> {
        (0..6)
            .flat_map(|_| (0..4).map(move |x| if x < at { 0 } else { 200 }))
            .collect()
    }

    /// Blobs of different colourants: the single-pass one is 'flatter' — its field is flat.
    fn spotted() -> Vec<u8> {
        (0..24).map(|i| [10, 90, 170][i % 3]).collect()
    }

    /// Reference by plates (question 2): whole plates of the single-pass output (only a shift or
    /// equal) — its own, a lost ('flatter') and a missing one — those of the bands.
    #[test]
    fn intact_plates_replace_bands() {
        let bands = page(
            4,
            6,
            &[
                ("Cyan", edge(2)),
                ("Magenta", spotted()),
                ("Yellow", edge(1)),
                ("Black", edge(2)),
            ],
        );
        let single = page(
            4,
            6,
            &[
                ("Black", edge(2)),
                ("Magenta", vec![0; 24]),
                ("Cyan", edge(3)),
            ],
        );
        let a = check(&single, &bands);
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);
        let kept = intact(single.clone(), &bands, &a);
        let names: Vec<&[u8]> = kept.iter().map(|p| p.name.as_slice()).collect();
        assert_eq!(names, [b"Cyan".as_slice(), b"Black"]);
        let mut mixed = bands.clone();
        assert_eq!(mix(&mut mixed, kept), 2);
        assert_eq!(mixed.plates[0], single.plates[2]);
        assert_eq!(mixed.plates[1..3], bands.plates[1..3]);
        assert_eq!(mixed.plates[3], bands.plates[3]);
        // Rasters of different sizes — no plates of the single-pass output.
        let small = page(4, 5, &[("Cyan", edge(3)[..20].to_vec())]);
        assert!(intact(small.clone(), &bands, &check(&small, &bands)).is_empty());
    }

    #[test]
    fn shift_only_is_intact() {
        let bands = page(4, 6, &[("Cyan", edge(2))]);
        let single = page(4, 6, &[("Cyan", edge(3))]);
        let a = check(&single, &bands);
        assert_eq!(a.planes.len(), 1);
        assert_eq!(a.planes[0].diff, 6);
        assert_eq!(a.planes[0].shift, 6);
        assert_eq!(a.decision(FLATTER), Decision::Intact);
        assert_eq!(check(&bands, &bands).decision(FLATTER), Decision::Intact);
        assert!(check(&bands, &bands).planes.is_empty());
    }

    #[test]
    fn missing_plate_or_flat_field_is_loss() {
        let bands = page(4, 6, &[("Cyan", spotted()), ("Die", edge(2))]);
        let lost = page(4, 6, &[("Cyan", spotted())]);
        let a = check(&lost, &bands);
        assert_eq!((a.missing, a.extra), (1, 0));
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);

        // The plate is a flat field where the bands have spots: 'flatter'.
        let flat = page(4, 6, &[("Cyan", vec![0; 24]), ("Die", edge(2))]);
        let a = check(&flat, &bands);
        let p = a.planes[0];
        assert_eq!(p.index, 0);
        assert!(p.other() > 0);
        assert_eq!(p.flat_single, p.other());
        assert_eq!(p.flat_bands, 0);
        assert_eq!(a.decision(FLATTER), Decision::Incomplete);
    }

    /// The 'flatter' threshold is by the share outside the shift: a difference of 0.26 — a loss,
    /// 0.24 — not.
    #[test]
    fn flatter_boundary() {
        let at = |flat_single: u64| PlaneCheck {
            diff: 100,
            flat_single,
            flat_bands: 10,
            ..PlaneCheck::default()
        };
        assert!(at(36).flatter(FLATTER));
        assert!(!at(34).flatter(FLATTER));
        // Without a difference outside the shift there is no 'flatter'.
        let shift = PlaneCheck {
            diff: 5,
            shift: 5,
            flat_single: 5,
            ..PlaneCheck::default()
        };
        assert!(!shift.flatter(0.0));
    }

    /// A refusal of the single-pass gs: the refusal line and the watchdog — the bands; other codes
    /// — 'no reference'. The decision codes are read back.
    #[test]
    fn single_failure_goes_to_bands() {
        assert_eq!(Decision::after_single("gs.error"), Some(Decision::Error));
        assert_eq!(Decision::after_single("gs.memory"), Some(Decision::Memory));
        for code in [
            "gs.exit",
            "gs.timeout",
            "gs.signal",
            "gs.nopage",
            "stand.limit",
        ] {
            assert_eq!(Decision::after_single(code), None, "{code}");
        }
        for d in Decision::ALL {
            assert_eq!(Decision::parse(d.code()), Some(d));
        }
        assert_eq!(Decision::parse("x"), None);
    }

    #[test]
    fn other_difference_without_loss_is_unexplained() {
        // Another colour of the same picture: outside the shift, but not 'flatter'.
        let bands = page(4, 6, &[("Cyan", spotted())]);
        let recolored: Vec<u8> = spotted().iter().map(|v| v + 30).collect();
        let a = check(&page(4, 6, &[("Cyan", recolored)]), &bands);
        assert!(a.planes[0].other() > 0);
        assert_eq!(a.decision(FLATTER), Decision::Unexplained);
        // Another size and an extra plate — also 'review'.
        let wide = page(6, 4, &[("Cyan", spotted())]);
        assert_eq!(
            check(&wide, &bands).decision(FLATTER),
            Decision::Unexplained
        );
        let extra = page(4, 6, &[("Cyan", spotted()), ("Die", edge(2))]);
        assert_eq!(
            check(&extra, &bands).decision(FLATTER),
            Decision::Unexplained
        );
    }
}
