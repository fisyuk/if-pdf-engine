//! Fast path of application (V5 of the diff review of step 4): a non-knockout buffer without
//! overprint. The source alpha is one per span, so the §4 shares are computed once per pixel, and
//! the colour by a loop over the plane, with the mode chosen before the loop; the value of the
//! non-separable mode (§5.3) is computed in advance per pixel, from all channels. Byte for byte
//! equal to the pixel path (`Ctx::mark` → `Ctx::composite`): test `span_equals_pixel` and the A3
//! hashes.

use std::cell::Cell;

use crate::depth::{Depth, Sample};
use crate::mode::{Mode, blend_with, nonsep_differs};
use crate::pixel::Set;
use crate::rules::Rules;
use crate::stack::Ink;

/// Rules with the §3.1 rounding — a constant: the separable modes and the span formulas read from
/// the rules only it and the 16-bit SoftLight rule (O13): with it — this constant, without it
/// 16-bit SoftLight goes by [`softlight13`].
const ROUNDED: Rules = Rules::GS;

/// Scratch vectors of the span: live in `Stack`, grow to the longest span. A pixel is one formula
/// without branches: 'copy of the source' — `a_b = 0`, `r = 65536`; 'colour does not change' — `a_b
/// = 0`, `r = 0` (`L(b, m, 0) = b`); otherwise the backdrop `a_b` and the share `R(aₛ, aᵣ)`.
/// `Ctx::composite` computes the same way, so the result is byte for byte the same.
#[derive(Debug, Default)]
pub(crate) struct Scratch<S> {
    ab: Vec<S>,
    r: Vec<i32>,
    /// Values of the non-separable mode: `n` per pixel.
    beta: Vec<S>,
    bh: Vec<S>,
    sh: Vec<S>,
    /// Pixels of the span where β of SoftLight per the standard and per the gs §16.4 rule differ
    /// (O13), or where an overprint channel after the last drawn one differs (O4).
    diff: Vec<Cell<bool>>,
    /// The step of each pixel of an overprint span ([`overprint`]).
    over: Vec<Over>,
}

/// The step of one pixel of an overprint span, as `Ctx::overprint` takes it.
#[derive(Clone, Copy, Debug, Default)]
enum Over {
    /// The union of the alphas is 0: the colour does not change.
    #[default]
    Keep,
    /// The backdrop alpha is 0: the pixel becomes the source.
    Copy,
    /// The drawn channels — L(b̂, ŝ, r); the undrawn ones scaled by `q` (step 4 of §9.2), `None` —
    /// unchanged.
    Blend { r: i32, q: Option<i32> },
}

/// Whether the object suits the fast path: a non-knockout buffer; overprint included (brief
/// S1-286 P1, D4).
pub(crate) fn fits(knockout: bool) -> bool {
    !knockout
}

/// Complement mask of channel `p` (§2.1): `MAX` for subtractive, 0 for additive.
pub(crate) fn complement<S: Sample>(process: u8, p: usize, rules: &Rules) -> S {
    let subtractive = process == 4 || p >= usize::from(process);
    if subtractive && rules.complement {
        S::MAX
    } else {
        S::default()
    }
}

/// The object on a row span.
pub(crate) struct Span<'a, D: Depth> {
    /// Colour channels.
    pub n: usize,
    /// Process channels.
    pub process: u8,
    /// Start of the span in the buffer row.
    pub fx: usize,
    /// Length of the span.
    pub len: usize,
    /// Start of the span in `Ink::Row`.
    pub lo: usize,
    pub ink: Ink<'a, D>,
    pub alpha: D::S,
    pub shape: D::S,
    pub mode: Mode,
    pub set: Set,
    /// The shape and group-alpha plane, if present.
    pub shape_plane: Option<usize>,
    pub ag_plane: Option<usize>,
    /// Overprint (§9.2): the drawn channels and 'OPM 1 applies' ([`crate::Drawn`]); the mode and
    /// the blend set are then ignored, as by `Ctx::overprint`.
    pub drawn: Option<(&'a [bool], bool)>,
    /// Overprint without step 4 of §9.2 (a nested Type 3 glyph group, gs error O9).
    pub no_scale: bool,
}

/// The counts of a span for `Work`: gs errors O4 and O13, Ts8 points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub o4: u64,
    pub o13: u64,
    pub ts8: u64,
}

/// Apply `span` to the planes of row `planes` (colour, alpha, shape, group alpha). Returns the
/// number of gs error O13 points (SoftLight 16 bits in normal operation, [`softlight13`]), of O4
/// points (overprint at 16 bits, [`overprint`]) and of Ts8 points (non-separable modes per ISO,
/// [`joint_beta`]).
pub(crate) fn mark<D: Depth>(
    planes: &mut [&mut [D::S]],
    span: &Span<'_, D>,
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> Counts {
    if let Some(drawn) = span.drawn {
        let o4 = overprint(planes, span, drawn, rules, scratch);
        extra_planes(planes, span, rules);
        return Counts {
            o4,
            ..Counts::default()
        };
    }
    let (o13, ts8) = mark_blend(planes, span, rules, scratch);
    Counts { o4: 0, o13, ts8 }
}

/// [`mark`] without overprint.
fn mark_blend<D: Depth>(
    planes: &mut [&mut [D::S]],
    span: &Span<'_, D>,
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> (u64, u64) {
    let Span { n, fx, len, .. } = *span;
    let a_s = span.alpha;
    let range = fx..fx + len;
    let count13 = D::SIXTEEN
        && span.mode == Mode::SoftLight
        && span.set != Set::None
        && !rules.gs_softlight16;
    let mut differs13 = 0;
    let mut lum_differs = 0;
    if count13 {
        scratch.diff.clear();
        scratch.diff.resize(len, Cell::new(false));
    }
    if a_s == D::S::MAX && span.mode == Mode::Normal {
        opaque(planes, span);
        extra_planes(planes, span, rules);
        return (0, 0);
    }
    if a_s.get() != 0 {
        scratch.ab.clear();
        scratch.ab.resize(len, D::S::default());
        scratch.r.clear();
        scratch.r.resize(len, 0);
        if let Some(alpha) = planes.get_mut(n).and_then(|p| p.get_mut(range.clone())) {
            for ((a, ab), r) in alpha
                .iter_mut()
                .zip(scratch.ab.iter_mut())
                .zip(scratch.r.iter_mut())
            {
                let a_b = *a;
                if a_b.get() == 0 {
                    *r = D::WHOLE;
                    *a = a_s;
                    continue;
                }
                let a_r = D::union(a_b.get(), a_s.get(), rules);
                if a_r == 0 {
                    *a = D::S::default();
                    continue;
                }
                *ab = a_b;
                *r = D::ratio(a_s.get(), a_r);
                *a = D::S::of(a_r);
            }
        }
        let joint = span.mode.non_separable() && span.set != Set::None;
        if joint {
            lum_differs = joint_beta(planes, span, rules, scratch);
        }
        for p in 0..n {
            let k = complement::<D::S>(span.process, p, rules);
            let beta = match span.set {
                Set::None => false,
                Set::First(m) => p < m,
                Set::All => true,
            };
            let Some(plane) = planes.get_mut(p).and_then(|pl| pl.get_mut(range.clone())) else {
                continue;
            };
            let s = Source {
                ink: span.ink,
                n,
                lo: span.lo,
                p,
            };
            // With the §3.1 rounding rule (always, except rollbacks) — integer formulas without
            // branches: the mode and the rounding are known before the loop, the loop vectorises.
            // The separable modes read the rounding from the rules, and 16-bit SoftLight also the
            // §16.4 rule (`gs_softlight16`): in `ROUNDED` it is on, so 16-bit SoftLight per the
            // standard (`count13`) must go to `softlight13` before the `ROUNDED` branch — the order
            // of the branches keeps operation per ISO.
            // The `mstep_stretch` rollback (16 bits) — also formulas with the rules.
            if count13 && beta {
                if rules.rounding && rules.mstep_stretch {
                    softlight13::<D, true>(plane, &s, k, scratch, rules);
                } else {
                    softlight13::<D, false>(plane, &s, k, scratch, rules);
                }
            } else if rules.rounding && rules.mstep_stretch {
                debug_assert!(
                    !(D::SIXTEEN && span.mode == Mode::SoftLight && beta && !rules.gs_softlight16),
                    "by the standard, SoftLight at 16 bits must not go with ROUNDED (rule §16.4)"
                );
                by_plane::<D, true>(plane, &s, k, scratch, &ROUNDED, span.mode, beta, joint);
            } else {
                by_plane::<D, false>(plane, &s, k, scratch, rules, span.mode, beta, joint);
            }
        }
        if count13 {
            differs13 = scratch.diff.iter().filter(|d| d.get()).count() as u64;
        }
    }
    extra_planes(planes, span, rules);
    (differs13, lum_differs)
}

/// An overprint span (§9.2, brief S1-286 P1, D4): `Ctx::overprint` per pixel — the drawn channels
/// (without spot colourants under OPM 1) composed with the source, the undrawn ones keep
/// 'colourant × alpha' (step 4, off with `no_scale` or the rule `overprint_scale`); at 16 bits gs
/// scales only up to the last drawn channel (O4). Colour and alpha planes; returns the O4 points.
fn overprint<D: Depth>(
    planes: &mut [&mut [D::S]],
    span: &Span<'_, D>,
    (drawn, opm1): (&[bool], bool),
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> u64 {
    let Span { n, fx, len, lo, .. } = *span;
    let a_s = span.alpha.get();
    if a_s == 0 {
        return 0;
    }
    let range = fx..fx + len;
    scratch.over.clear();
    scratch.over.resize(len, Over::Keep);
    if let Some(alpha) = planes.get_mut(n).and_then(|pl| pl.get_mut(range.clone())) {
        for (a, step) in alpha.iter_mut().zip(scratch.over.iter_mut()) {
            let a_b = a.get();
            if a_b == 0 {
                *step = Over::Copy;
                *a = span.alpha;
                continue;
            }
            let a_r = D::union(a_b, a_s, rules);
            if a_r == 0 {
                *a = D::S::default();
                continue;
            }
            let scale = a_b != a_r && rules.overprint_scale && !span.no_scale;
            *step = Over::Blend {
                r: D::ratio(a_s, a_r),
                q: scale.then(|| D::overprint_k(a_b, a_r)),
            };
            *a = D::S::of(a_r);
        }
    }
    let spots_from = usize::from(span.process);
    let is_drawn = |p: usize| drawn.get(p).copied().unwrap_or(false) && !(opm1 && p >= spots_from);
    let last_drawn = (0..n).rfind(|&p| is_drawn(p));
    scratch.diff.clear();
    scratch.diff.resize(len, Cell::new(false));
    for p in 0..n {
        let Some(plane) = planes.get_mut(p).and_then(|pl| pl.get_mut(range.clone())) else {
            continue;
        };
        let k = complement::<D::S>(span.process, p, rules);
        let drawn_p = is_drawn(p);
        let beyond = D::SIXTEEN && last_drawn.is_none_or(|l| p > l);
        for (i, (c, step)) in plane.iter_mut().zip(&scratch.over).enumerate() {
            let sv = match span.ink {
                Ink::Const(v) => v.get(p),
                Ink::Row(v) => v.get((lo + i) * n + p),
            }
            .copied()
            .unwrap_or_default();
            match *step {
                Over::Keep => {}
                Over::Copy => *c = sv,
                Over::Blend { r, .. } if drawn_p => {
                    *c = D::S::of(D::lerp((*c ^ k).get(), (sv ^ k).get(), r, rules)) ^ k;
                }
                Over::Blend { q: Some(q), .. } => {
                    let ink = (*c ^ k ^ D::S::MAX).get();
                    let v = D::S::of(D::overprint_scale(q, ink)) ^ k ^ D::S::MAX;
                    if beyond && rules.gs_overprint_last {
                        continue;
                    }
                    if let Some(flag) = scratch.diff.get(i).filter(|_| beyond && v != *c) {
                        flag.set(true);
                    }
                    *c = v;
                }
                Over::Blend { q: None, .. } => {}
            }
        }
    }
    scratch.diff.iter().filter(|d| d.get()).count() as u64
}

/// An opaque Normal span (aₛ at its maximum, brief S1-286 P1, step 3): every pixel becomes the
/// source with alpha aₛ, as the copy of `Ctx::mark` (§4); colour and alpha planes only.
fn opaque<D: Depth>(planes: &mut [&mut [D::S]], span: &Span<'_, D>) {
    let Span { n, fx, len, lo, .. } = *span;
    let range = fx..fx + len;
    for p in 0..n {
        let Some(plane) = planes.get_mut(p).and_then(|pl| pl.get_mut(range.clone())) else {
            continue;
        };
        match span.ink {
            Ink::Const(v) => plane.fill(v.get(p).copied().unwrap_or_default()),
            Ink::Row(v) => {
                for (i, out) in plane.iter_mut().enumerate() {
                    let at = (lo + i) * n + p;
                    *out = v.get(at).copied().unwrap_or_default();
                }
            }
        }
    }
    if let Some(alpha) = planes.get_mut(n).and_then(|pl| pl.get_mut(range)) {
        alpha.fill(span.alpha);
    }
}

/// The shape and group-alpha planes of a span (step 4 of §4 for a non-knockout buffer): the union
/// with the source shape and alpha, as `Stack::mark` does on the pixel path.
fn extra_planes<D: Depth>(planes: &mut [&mut [D::S]], span: &Span<'_, D>, rules: &Rules) {
    let range = span.fx..span.fx + span.len;
    for (plane, v) in [(span.shape_plane, span.shape), (span.ag_plane, span.alpha)] {
        if let Some(plane) = plane
            .and_then(|p| planes.get_mut(p))
            .and_then(|pl| pl.get_mut(range.clone()))
        {
            for px in plane {
                *px = D::S::of(D::union_plane(px.get(), v.get(), rules));
            }
        }
    }
}

/// 16-bit SoftLight in normal operation (O13): channel `src.p` of the span — β per the standard; a
/// pixel with backdrop alpha > 0 where β per the gs §16.4 rule is different is marked in
/// `scratch.diff` (zeroed by [`mark`]) — like `pixel::differs13` of the pixel path.
fn softlight13<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
) {
    let gs = Rules {
        gs_softlight16: true,
        ..*rules
    };
    let (ab, diff) = (&scratch.ab, &scratch.diff);
    channel::<D, ROUND>(plane, src, k, scratch, rules, |i, b, s| {
        let beta = D::separable(Mode::SoftLight, b.get(), s.get(), rules);
        if ab.get(i).is_some_and(|a| a.get() != 0)
            && beta != D::separable(Mode::SoftLight, b.get(), s.get(), &gs)
            && let Some(d) = diff.get(i)
        {
            d.set(true);
        }
        beta
    });
}

/// Values of the non-separable mode for blended pixels (`a_b > 0`, §5.3): `n` per pixel, on the
/// complemented values of the backdrop and the source — like `Ctx::composite`. Returns the Ts8
/// count — pixels where β per ISO and per the gs rule differ ([`nonsep_differs`]), as in the pixel
/// path.
fn joint_beta<D: Depth>(
    planes: &[&mut [D::S]],
    span: &Span<'_, D>,
    rules: &Rules,
    scratch: &mut Scratch<D::S>,
) -> u64 {
    let mut differs = 0;
    let n = span.n;
    scratch.beta.clear();
    scratch.beta.resize(span.len * n, D::S::default());
    scratch.bh.clear();
    scratch.bh.resize(n, D::S::default());
    scratch.sh.clear();
    scratch.sh.resize(n, D::S::default());
    for (i, (&a_b, out)) in scratch
        .ab
        .iter()
        .zip(scratch.beta.chunks_exact_mut(n.max(1)))
        .enumerate()
    {
        if a_b.get() == 0 {
            continue;
        }
        for (p, (bh, sh)) in scratch.bh.iter_mut().zip(scratch.sh.iter_mut()).enumerate() {
            let k = complement::<D::S>(span.process, p, rules);
            let b = planes
                .get(p)
                .and_then(|pl| pl.get(span.fx + i))
                .copied()
                .unwrap_or_default();
            let s = match span.ink {
                Ink::Const(v) => v.get(p),
                Ink::Row(v) => v.get((span.lo + i) * n + p),
            }
            .copied()
            .unwrap_or_default();
            *bh = b ^ k;
            *sh = s ^ k;
        }
        blend_with::<D>(
            span.mode,
            &scratch.bh,
            &scratch.sh,
            out,
            span.process,
            rules,
        );
        if nonsep_differs::<D>(
            span.mode,
            [&scratch.bh, &scratch.sh, out],
            span.process,
            rules,
        ) {
            differs += 1;
        }
    }
    differs
}

/// Channel `src.p` of the span: the mode is chosen before the loop.
#[allow(clippy::too_many_arguments)]
fn by_plane<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
    mode: Mode,
    beta: bool,
    joint: bool,
) {
    if !beta {
        return channel::<D, ROUND>(plane, src, k, scratch, rules, |_, _, s| s.get());
    }
    if joint {
        let all = &scratch.beta;
        let (n, p) = (src.n, src.p);
        return channel::<D, ROUND>(plane, src, k, scratch, rules, |i, _, _| {
            all.get(i * n + p).copied().unwrap_or_default().get()
        });
    }
    macro_rules! by_mode {
        ($($m:ident),*) => {
            match mode {
                $(Mode::$m => channel::<D, ROUND>(plane, src, k, scratch, rules, |_, b, s| {
                    D::separable(Mode::$m, b.get(), s.get(), rules)
                }),)*
                _ => channel::<D, ROUND>(plane, src, k, scratch, rules, |_, b, s| {
                    D::separable(mode, b.get(), s.get(), rules)
                }),
            }
        };
    }
    by_mode!(
        Normal, Multiply, Screen, Overlay, HardLight, SoftLight, ColorDodge, ColorBurn, Darken,
        Lighten, Difference, Exclusion
    );
}

/// Source values of channel `p`.
struct Source<'a, D: Depth> {
    ink: Ink<'a, D>,
    n: usize,
    lo: usize,
    p: usize,
}

/// One channel of the span: `blend(i, b, s)` — the mode value of pixel `i` on complemented values;
/// for channels outside the blend set — `s` (then `m = s`, §4).
#[inline(always)]
fn channel<D: Depth, const ROUND: bool>(
    plane: &mut [D::S],
    src: &Source<'_, D>,
    k: D::S,
    scratch: &Scratch<D::S>,
    rules: &Rules,
    blend: impl Fn(usize, D::S, D::S) -> i32,
) {
    let one = |i: usize, c: &mut D::S, sv: D::S, a_b: D::S, r: i32| {
        let (bh, sh) = (*c ^ k, sv ^ k);
        let s = sh.get();
        let beta = blend(i, bh, sh);
        let b = bh.get();
        let v = if ROUND {
            D::mark_round(b, s, beta, a_b.get(), r)
        } else {
            D::lerp(b, D::mstep(s, beta, a_b.get(), rules), r, rules)
        };
        *c = D::S::of(v) ^ k;
    };
    let pixels = scratch.ab.iter().zip(&scratch.r);
    match src.ink {
        Ink::Const(v) => {
            let sv = v.get(src.p).copied().unwrap_or_default();
            for (i, (c, (&a_b, &r))) in plane.iter_mut().zip(pixels).enumerate() {
                one(i, c, sv, a_b, r);
            }
        }
        Ink::Row(v) => {
            for (i, (c, (&a_b, &r))) in plane.iter_mut().zip(pixels).enumerate() {
                let sv = v
                    .get((src.lo + i) * src.n + src.p)
                    .copied()
                    .unwrap_or_default();
                one(i, c, sv, a_b, r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16, Depth, Sample};
    use crate::pixel::{Ctx, blended};

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn byte(&mut self) -> u8 {
            // Edges are more frequent: 0 and 255 are special cases of the rule.
            match self.next() % 8 {
                0 => 0,
                1 => 255,
                _ => (self.next() % 256) as u8,
            }
        }
    }

    /// Two paths to one answer: the span fast path and the pixel rule `Ctx::mark` (with shape and
    /// group alpha, as in `Stack::mark`) on random backdrops, sources, modes, blend sets, layouts
    /// and rules — byte for byte equal.
    #[test]
    fn span_equals_pixel() {
        span_vs_pixel::<D8>(0x5120_0b55, 4_000, |rng| rng.byte());
    }

    /// The same at 16 bits (brief S1-30, R2): `mark_round` of the span sets the rounding rigidly,
    /// the pixel path — by the rules. A grey buffer without spot colourants where the O1 branch is
    /// possible (mode not Normal or planes), `Stack::mark` takes the pixel path — such cases are
    /// skipped here.
    #[test]
    fn span_equals_pixel16() {
        span_vs_pixel::<D16>(0x5130_0b16, 4_000, |rng| match rng.next() % 8 {
            0 => 0,
            1 => 65535,
            2 => (rng.next() % 256) as u16 * 257,
            _ => (rng.next() % 65536) as u16,
        });
    }

    /// T3 of brief S1-286 P1: the overprint span against the pixel rule `Ctx::overprint` (with
    /// shape and group alpha, as in `Stack::mark`), byte for byte, with the whole `gs_differs`.
    #[test]
    fn overprint_span_matches_ctx() {
        overprint_against_ctx::<D8>(0x5128_6031, 4_000, |rng| rng.byte());
        overprint_against_ctx::<D16>(0x5128_6016, 4_000, |rng| match rng.next() % 8 {
            0 => 0,
            1 => 65535,
            2 => (rng.next() % 256) as u16 * 257,
            _ => (rng.next() % 65536) as u16,
        });
    }

    fn overprint_against_ctx<D: Depth>(seed: u64, cases: usize, sample: fn(&mut Lcg) -> D::S) {
        let mut rng = Lcg(seed);
        let (mut checked, mut o4_points, mut opm1_spot, mut opaque) = (0, 0, 0, 0);
        for case in 0..cases {
            let mut rules = Rules::GS;
            match case % 6 {
                1 => rules = Rules::ENGINE,
                2 => rules.overprint_scale = false,
                3 => rules.gs_overprint_last = false,
                4 => rules.rounding = false,
                5 => rules.complement = false,
                _ => {}
            }
            let process = [1u8, 3, 4][(rng.next() % 3) as usize];
            let spots = (rng.next() % 3) as usize;
            let n = usize::from(process) + spots;
            let opm1 = process == 4 && rng.next().is_multiple_of(2);
            let reach = if opm1 { usize::from(process) } else { n };
            let mut drawn: Vec<bool> = match rng.next() % 4 {
                0 => vec![true; n],
                _ => (0..n).map(|_| rng.next().is_multiple_of(2)).collect(),
            };
            if !drawn[..reach].iter().any(|&d| d) {
                drawn[(rng.next() % reach as u64) as usize] = true;
            }
            let glyph = rng.next().is_multiple_of(4);
            let mode = if rng.next().is_multiple_of(2) {
                Mode::Normal
            } else {
                Mode::Multiply
            };
            let len = 1 + (rng.next() % 9) as usize;
            let fx = (rng.next() % 3) as usize;
            let width = fx + len + 2;
            let (shape_on, ag_on) = (rng.next().is_multiple_of(2), rng.next().is_multiple_of(2));
            let planes_n = n + 1 + usize::from(shape_on) + usize::from(ag_on);
            let start: Vec<Vec<D::S>> = (0..planes_n)
                .map(|_| (0..width).map(|_| sample(&mut rng)).collect())
                .collect();
            let row_ink = rng.next().is_multiple_of(2);
            let lo = (rng.next() % 2) as usize;
            let ink: Vec<D::S> = (0..(lo + len) * n).map(|_| sample(&mut rng)).collect();
            let alpha = sample(&mut rng);
            let shape = sample(&mut rng);
            // As `Stack::mark`: a 16-bit grey buffer without spot colourants where the O1 branch
            // is possible stays on the pixel path (D4).
            if D::SIXTEEN
                && process == 1
                && spots == 0
                && (mode != Mode::Normal || shape_on || ag_on)
            {
                continue;
            }
            checked += 1;
            opm1_spot += usize::from(opm1 && drawn[usize::from(process)..].contains(&true));
            opaque += usize::from(mode == Mode::Normal && alpha == D::S::MAX);
            let ink_ref = if row_ink {
                Ink::Row(&ink)
            } else {
                Ink::Const(&ink[..n])
            };
            let shape_plane = shape_on.then_some(n + 1);
            let ag_plane = ag_on.then(|| n + 1 + usize::from(shape_on));

            let mut fast = start.clone();
            let k = {
                let mut refs: Vec<&mut [D::S]> =
                    fast.iter_mut().map(|p| p.as_mut_slice()).collect();
                let span = Span {
                    n,
                    process,
                    fx,
                    len,
                    lo,
                    ink: ink_ref,
                    alpha,
                    shape,
                    mode,
                    set: blended(mode, process, spots, false, &rules),
                    shape_plane,
                    ag_plane,
                    drawn: Some((&drawn, opm1)),
                    no_scale: glyph,
                };
                mark::<D>(&mut refs, &span, &rules, &mut Scratch::default())
            };

            let mut slow = start.clone();
            let mut ctx = Ctx::<D>::new(rules, process, spots);
            ctx.planes = shape_on || ag_on;
            ctx.no_scale = glyph;
            for i in 0..len {
                let x = fx + i;
                let mut c: Vec<D::S> = (0..n).map(|p| slow[p][x]).collect();
                let s: Vec<D::S> = match ink_ref {
                    Ink::Const(v) => v.to_vec(),
                    Ink::Row(v) => v[(lo + i) * n..(lo + i + 1) * n].to_vec(),
                };
                let a_new = ctx.overprint(&mut c, slow[n][x], &s, alpha, &drawn, opm1);
                for (p, v) in c.into_iter().enumerate() {
                    slow[p][x] = v;
                }
                slow[n][x] = a_new;
                if let Some(p) = shape_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), shape.get(), &rules));
                }
                if let Some(p) = ag_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), alpha.get(), &rules));
                }
            }
            let at = format!("case {case}: n {n} opm1 {opm1} {drawn:?} glyph {glyph}");
            assert_eq!(fast, slow, "{at}");
            let mut differs = [0u64; crate::work::GS_ERRORS];
            differs[3] = k.o4;
            differs[12] = k.o13;
            assert_eq!(differs, ctx.differs, "{at}: gs_differs");
            assert_eq!(k.ts8, ctx.lum_differs, "{at}: Ts8");
            o4_points += k.o4;
        }
        assert!(checked > cases / 2, "checked {checked}");
        assert!(
            opm1_spot > 0 && opaque > 0,
            "opm1 {opm1_spot}, opaque {opaque}"
        );
        // O4 is a 16-bit error, counted with the gs rule off.
        assert_eq!(o4_points > 0, D::SIXTEEN, "{o4_points} O4 points");
    }

    fn span_vs_pixel<D: Depth>(seed: u64, cases: usize, sample: fn(&mut Lcg) -> D::S) {
        let modes = [
            Mode::Normal,
            Mode::Multiply,
            Mode::Screen,
            Mode::Overlay,
            Mode::HardLight,
            Mode::SoftLight,
            Mode::ColorDodge,
            Mode::ColorBurn,
            Mode::Darken,
            Mode::Lighten,
            Mode::Difference,
            Mode::Exclusion,
            Mode::Hue,
            Mode::Saturation,
            Mode::Color,
            Mode::Luminosity,
            Mode::CompatibleOverprint,
        ];
        let mut rng = Lcg(seed);
        let mut checked = 0;
        let mut counted13 = 0;
        let mut counted_c8 = 0;
        for case in 0..cases {
            let mut rules = Rules::GS;
            if case % 5 == 1 {
                rules.rounding = false;
            }
            if case % 7 == 2 {
                rules.complement = false;
            }
            if case % 3 == 0 {
                rules.spot_normal = false;
            }
            if case % 11 == 3 {
                rules.k_rule = false;
            }
            if case % 13 == 4 {
                rules.luminosity_int = false;
            }
            if case % 17 == 5 {
                rules.mstep_stretch = false;
            }
            if case % 19 == 6 {
                rules = Rules::ENGINE;
            }
            // 16-bit SoftLight per the standard — with the O13 count on both paths.
            if case % 4 == 3 {
                rules.gs_softlight16 = false;
            }
            let process = [1u8, 3, 4][(rng.next() % 3) as usize];
            let spots = (rng.next() % 3) as usize;
            let n = usize::from(process) + spots;
            let mode = modes[(rng.next() % modes.len() as u64) as usize];
            let set = blended(mode, process, spots, false, &rules);
            let len = 1 + (rng.next() % 9) as usize;
            let fx = (rng.next() % 3) as usize;
            let width = fx + len + 2;
            let (shape_on, ag_on) = (rng.next().is_multiple_of(2), rng.next().is_multiple_of(2));
            let planes_n = n + 1 + usize::from(shape_on) + usize::from(ag_on);
            let start: Vec<Vec<D::S>> = (0..planes_n)
                .map(|_| (0..width).map(|_| sample(&mut rng)).collect())
                .collect();
            let row_ink = rng.next().is_multiple_of(2);
            let lo = (rng.next() % 2) as usize;
            let ink: Vec<D::S> = (0..(lo + len) * n).map(|_| sample(&mut rng)).collect();
            let alpha = sample(&mut rng);
            let shape = sample(&mut rng);
            if D::SIXTEEN
                && process == 1
                && spots == 0
                && (mode != Mode::Normal || shape_on || ag_on)
            {
                continue;
            }
            checked += 1;
            let ink_ref = if row_ink {
                Ink::Row(&ink)
            } else {
                Ink::Const(&ink[..n])
            };
            let shape_plane = shape_on.then_some(n + 1);
            let ag_plane = ag_on.then(|| n + 1 + usize::from(shape_on));

            let mut fast = start.clone();
            let (n13, nc8);
            {
                let mut refs: Vec<&mut [D::S]> =
                    fast.iter_mut().map(|p| p.as_mut_slice()).collect();
                let span = Span {
                    n,
                    process,
                    fx,
                    len,
                    lo,
                    ink: ink_ref,
                    alpha,
                    shape,
                    mode,
                    set,
                    shape_plane,
                    ag_plane,
                    drawn: None,
                    no_scale: false,
                };
                let k = mark::<D>(&mut refs, &span, &rules, &mut Scratch::default());
                (n13, nc8) = (k.o13, k.ts8);
                assert_eq!(k.o4, 0, "case {case}: O4 without overprint");
            }

            let mut slow = start.clone();
            let mut ctx = Ctx::<D>::new(rules, process, spots);
            ctx.planes = shape_on || ag_on;
            for i in 0..len {
                let x = fx + i;
                let mut c: Vec<D::S> = (0..n).map(|p| slow[p][x]).collect();
                let s: Vec<D::S> = match ink_ref {
                    Ink::Const(v) => v.to_vec(),
                    Ink::Row(v) => v[(lo + i) * n..(lo + i + 1) * n].to_vec(),
                };
                let a = ctx.mark(&mut c, slow[n][x], &s, alpha, mode, set);
                for (p, v) in c.into_iter().enumerate() {
                    slow[p][x] = v;
                }
                slow[n][x] = a;
                if let Some(p) = shape_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), shape.get(), &rules));
                }
                if let Some(p) = ag_plane {
                    slow[p][x] = D::S::of(D::union_plane(slow[p][x].get(), alpha.get(), &rules));
                }
            }
            assert_eq!(
                fast, slow,
                "case {case}: {mode:?} {set:?} n {n} a {alpha:?}"
            );
            assert_eq!(n13, ctx.differs[12], "case {case}: O13 count");
            counted13 += n13;
            // Ts8 (S1-50): non-separable modes per ISO — chosen by the final rules (case `case % 19
            // == 6` returns `ENGINE` with the gs rule).
            if !rules.luminosity_int {
                assert_eq!(nc8, ctx.lum_differs, "case {case}: Ts8 count");
                counted_c8 += nc8;
            }
        }
        assert!(checked > cases / 2, "checked {checked}");
        // At 16 bits SoftLight per the standard occurs and somewhere differs from gs.
        assert_eq!(counted13 > 0, D::SIXTEEN, "O13 points {counted13}");
        // Non-separable modes per ISO occur and somewhere differ from the gs rule.
        assert!(counted_c8 > 0, "Ts8 points {counted_c8}");
    }
}
