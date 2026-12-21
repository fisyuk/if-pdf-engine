//! Rules for one pixel: application (§4), overprint (§9.2), knockout (§6.5).
//!
//! Channel values are as the buffer stores them: colourant amount for subtractive spaces (CMYK,
//! spot colourants), the value as is for additive process spaces (RGB, Gray). The complemented
//! value is `v ^ inv` per channel: `inv` = `MAX` for subtractive, 0 for additive.

use std::marker::PhantomData;

use crate::depth::{Depth, Sample};
use crate::fixed::Chan;
use crate::mode::{Mode, blend_with, nonsep_differs};
use crate::rules::Rules;
use crate::work::GS_ERRORS;

/// Which channels the mode blends (§4); the others — as Normal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Set {
    /// None (Normal, `CompatibleOverprint` of a group).
    None,
    /// The first `n` (process channels).
    First(usize),
    /// All.
    All,
}

/// The set of blended channels (§4, §5.4, §6.5).
pub(crate) fn blended(mode: Mode, process: u8, spots: usize, knockout: bool, rules: &Rules) -> Set {
    if matches!(mode, Mode::Normal | Mode::CompatibleOverprint) {
        return Set::None;
    }
    if knockout && rules.knockout_spots {
        return Set::All;
    }
    if spots == 0 {
        return Set::All;
    }
    if mode.spot_as_normal() && rules.spot_normal {
        return Set::First(usize::from(process));
    }
    Set::All
}

/// gs error O13 (brief S1-49, landing 1): SoftLight at 16 bits with backdrop alpha `a_b` > 0 and
/// the gs §16.4 rule switched off ([`Rules::gs_softlight16`]) — a point if for a blended channel
/// (the first `first`) β per the standard (`beta`) and per §16.4 differ. An upper bound of pixels
/// where the result differs (at low alpha the β difference may not reach the plates); the span fast
/// path (`span::softlight13`) counts the same way.
fn differs13<D: Depth>(
    [bh, sh, beta]: [&[D::S]; 3],
    mode: Mode,
    a_b: i32,
    first: usize,
    rules: &Rules,
) -> bool {
    if !(D::SIXTEEN && mode == Mode::SoftLight && a_b != 0 && !rules.gs_softlight16) {
        return false;
    }
    let gs = Rules {
        gs_softlight16: true,
        ..*rules
    };
    bh.iter()
        .zip(sh)
        .zip(beta)
        .take(first)
        .any(|((b, s), beta)| {
            D::S::of(D::separable(Mode::SoftLight, b.get(), s.get(), &gs)) != *beta
        })
}

/// Rule environment: the rules, the number of process channels, the complement mask.
pub(crate) struct Ctx<D: Depth> {
    pub rules: Rules,
    pub process: u8,
    pub inv: Chan<D::S>,
    /// The buffer is grey without spot colourants (one process channel): gs error O1 (§19.5).
    pub gray: bool,
    /// The buffer has a group-alpha or shape plane (O1 with Normal).
    pub planes: bool,
    /// Count of points where a gs error would give another value (O1–O13).
    pub differs: [u64; GS_ERRORS],
    /// Count Ts8 (S1-50): points where β of the non-separable mode per ISO and per the gs rule
    /// differ ([`nonsep_differs`]; in `Work` — `luminosity_differs`).
    pub lum_differs: u64,
    /// Knockout by the common rule (16 bits after the mask at the level, `Level::after_mask`).
    pub general_knockout: bool,
    /// Overprint without step 4 of §9.2 (nested Type 3 glyph group, gs error O9).
    pub no_scale: bool,
    bh: Chan<D::S>,
    sh: Chan<D::S>,
    beta: Chan<D::S>,
    _d: PhantomData<D>,
}

impl<D: Depth> Ctx<D> {
    pub fn new(rules: Rules, process: u8, spots: usize) -> Ctx<D> {
        let n = usize::from(process) + spots;
        let mut inv = Chan::new(n);
        for (i, k) in inv.iter_mut().enumerate() {
            let subtractive = process == 4 || i >= usize::from(process);
            if subtractive && rules.complement {
                *k = D::S::MAX;
            }
        }
        Ctx {
            rules,
            process,
            inv,
            gray: D::SIXTEEN && process == 1 && spots == 0,
            planes: false,
            differs: [0; GS_ERRORS],
            lum_differs: 0,
            general_knockout: false,
            no_scale: false,
            bh: Chan::new(n),
            sh: Chan::new(n),
            beta: Chan::new(n),
            _d: PhantomData,
        }
    }

    /// Steps 1–3 of the §4 rule without the replace step: `c` (backdrop, alpha `a_b`) ← source `s`
    /// with alpha `a_s`, mode `mode`, blended channels `set`. `ink` — blending in colourant (fast
    /// path §6.3). Returns the result alpha; at `a_r = 0` the pixel does not change.
    #[allow(clippy::too_many_arguments)]
    pub fn composite(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        ink: bool,
    ) -> D::S {
        self.composite_with(c, a_b, s, a_s, mode, set, ink, false)
    }

    /// [`Ctx::composite`]; `prime` — union of alphas `U′` (fast path under a mask §19.7; at 8 bits
    /// the same as `U`). SoftLight 16 bits in normal operation — with the O13 count
    /// ([`differs13`]), non-separable modes per ISO — with the Ts8 count ([`nonsep_differs`]).
    #[allow(clippy::too_many_arguments)]
    pub fn composite_with(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        ink: bool,
        prime: bool,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        let rules = self.rules;
        let a_r = if prime && rules.union_prime {
            D::union_prime(a_b.get(), a_s.get(), &rules)
        } else {
            D::union(a_b.get(), a_s.get(), &rules)
        };
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let zero: [D::S; 0] = [];
        let inv: &[D::S] = if ink { &zero } else { &self.inv };
        for (i, ((bh, sh), (&cv, &sv))) in self
            .bh
            .iter_mut()
            .zip(self.sh.iter_mut())
            .zip(c.iter().zip(s))
            .enumerate()
        {
            let k = inv.get(i).copied().unwrap_or_default();
            *bh = cv ^ k;
            *sh = sv ^ k;
        }
        if set != Set::None {
            blend_with::<D>(
                mode,
                &self.bh,
                &self.sh,
                &mut self.beta,
                self.process,
                &rules,
            );
        }
        let first = match set {
            Set::None => 0,
            Set::First(n) => n,
            Set::All => usize::MAX,
        };
        let ab = a_b.get();
        if differs13::<D>([&self.bh, &self.sh, &self.beta], mode, ab, first, &rules) {
            self.differs[12] += 1;
        }
        if set != Set::None
            && ab != 0
            && nonsep_differs::<D>(mode, [&self.bh, &self.sh, &self.beta], self.process, &rules)
        {
            self.lum_differs += 1;
        }
        for (i, (out, ((&bh, &sh), &beta))) in c
            .iter_mut()
            .zip(self.bh.iter().zip(&self.sh).zip(&self.beta))
            .enumerate()
        {
            let (b, s) = (bh.get(), sh.get());
            let m = if i < first {
                D::mstep(s, beta.get(), ab, &rules)
            } else {
                s
            };
            let k = inv.get(i).copied().unwrap_or_default();
            *out = D::S::of(D::lerp(b, m, r, &rules)) ^ k;
        }
        D::S::of(a_r)
    }

    /// Applying an object (§4) to a non-knockout buffer. Step 4 (a_g, shape) belongs to the caller.
    /// Returns the new alpha.
    pub fn mark(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if (mode == Mode::Normal && a_s == D::S::MAX) || a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        // O1 (§19.5): a grey buffer without spot colourants at backdrop alpha `MAX` — gs replaces
        // the pixel if the mode is not Normal or the buffer has a group-alpha or shape plane.
        if D::SIXTEEN && self.gray && a_b == D::S::MAX && (mode != Mode::Normal || self.planes) {
            if self.rules.gs_gray_buffer {
                c.copy_from_slice(s);
                return a_s;
            }
            let a = self.composite(c, a_b, s, a_s, mode, set, false);
            if a != a_s || c != s {
                self.differs[0] += 1;
            }
            return a;
        }
        self.composite(c, a_b, s, a_s, mode, set, false)
    }

    /// Application with `CompatibleOverprint` (§9.2): `drawn` — the drawn channels, `opm1` — OPM 1
    /// is in effect in a CMYK group (spot colourants are then not drawn).
    pub fn overprint(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        drawn: &[bool],
        opm1: bool,
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        let rules = self.rules;
        let (ab, a_r) = (a_b.get(), D::union(a_b.get(), a_s.get(), &rules));
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        let scale = ab != a_r && rules.overprint_scale && !self.no_scale;
        let q = D::overprint_k(ab, a_r);
        let is_drawn = |i: usize| drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
        // O4 (§19.12): gs at 16 bits scales the undrawn channels only up to the last drawn one; per
        // the standard — all. Callers do not pass an empty set of drawn channels (the object is not
        // drawn); if it is empty all the same — in gs mode without scaling.
        let last = (0..c.len()).rev().find(|&i| is_drawn(i));
        debug_assert!(last.is_some(), "overprint without drawn channels");
        let after_last = |i: usize| D::SIXTEEN && last.is_none_or(|l| i > l);
        let mut differs = false;
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            let k = self.inv.get(i).copied().unwrap_or_default();
            if is_drawn(i) {
                let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::lerp(b, s, r, &rules)) ^ k;
            } else if scale {
                // In colourant: 'colourant × alpha' is preserved.
                let ink = (*cv ^ k ^ D::S::MAX).get();
                let v = D::S::of(D::overprint_scale(q, ink)) ^ k ^ D::S::MAX;
                if after_last(i) {
                    if rules.gs_overprint_last {
                        continue;
                    }
                    differs |= v != *cv;
                }
                *cv = v;
            }
        }
        if differs {
            self.differs[3] += 1;
        }
        D::S::of(a_r)
    }

    /// Composing group `TK` in `CompatibleOverprint` mode (gs error O8, `research/27` §21.2, item
    /// 4): at `a_b` = 0 — a copy; otherwise aᵣ = U(a_b, aₛ), r = R(aₛ, aᵣ), drawn channels — L(ĉ,
    /// ŝ, r), undrawn ones do not change (β = ĉ), without step m and without step 4 of §9.2.
    pub fn overprint_co(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        (drawn, opm1): (&[bool], bool),
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        if a_b.get() == 0 {
            c.copy_from_slice(s);
            return a_s;
        }
        let rules = self.rules;
        let a_r = D::union(a_b.get(), a_s.get(), &rules);
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            if drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process) {
                let k = self.inv.get(i).copied().unwrap_or_default();
                let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::lerp(b, s, r, &rules)) ^ k;
            }
        }
        D::S::of(a_r)
    }

    /// Composing a nested Type 3 glyph group (`CompatibleOverprint`) onto a knockout parent (gs
    /// error O9, `research/27` §21.2): `c` — the initial backdrop BD with alpha `a_b`; aᵣ = U(a_b,
    /// aₛ), β = ŝ for drawn channels and b̂ for the others, step m for all channels (⌊e(a_b)/2⌋), ĉ
    /// ← L(b̂, m, R(aₛ, aᵣ)).
    pub fn composite_drawn(
        &mut self,
        c: &mut [D::S],
        a_b: D::S,
        s: &[D::S],
        a_s: D::S,
        (drawn, opm1): (&[bool], bool),
    ) -> D::S {
        if a_s.get() == 0 {
            return a_b;
        }
        let rules = self.rules;
        let a_r = D::union(a_b.get(), a_s.get(), &rules);
        if a_r == 0 {
            return D::S::default();
        }
        let r = D::ratio(a_s.get(), a_r);
        let process = usize::from(self.process);
        for (i, (cv, &sv)) in c.iter_mut().zip(s).enumerate() {
            let k = self.inv.get(i).copied().unwrap_or_default();
            let (b, s) = ((*cv ^ k).get(), (sv ^ k).get());
            let is_drawn = drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
            let beta = if is_drawn { s } else { b };
            let m = D::mstep(s, beta, a_b.get(), &rules);
            *cv = D::S::of(D::lerp(b, m, r, &rules)) ^ k;
        }
        D::S::of(a_r)
    }

    /// Application in a knockout group (§6.5). `bd` — the initial backdrop (colourant, alpha),
    /// `None` — an isolated group without a snapshot. Returns `None` if the pixel does not change,
    /// otherwise the new alpha (colour — in `c`). `overprint` — the drawn channels, OPM 1 and
    /// 'fill' ([`crate::Drawn::flat`]).
    #[allow(clippy::too_many_arguments)]
    pub fn knockout(
        &mut self,
        c: &mut [D::S],
        bd: Option<(&[D::S], D::S)>,
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        overprint: Option<(&[bool], bool, bool)>,
    ) -> Option<D::S> {
        let Some((bdc, a_bd)) = bd else {
            if a_s.get() != 0 {
                c.copy_from_slice(s);
            }
            return Some(a_s);
        };
        let rules = self.rules;
        if let Some((drawn, opm1, flat)) = overprint {
            if D::SIXTEEN && rules.knockout_overprint16 && flat {
                let over = Some((drawn, opm1));
                return self.knockout16(c, (bdc, a_bd), s, a_s, Mode::Normal, Set::All, over);
            }
            c.copy_from_slice(bdc);
            return Some(self.overprint(c, a_bd, s, a_s, drawn, opm1));
        }
        if self.general_knockout {
            c.copy_from_slice(bdc);
            return Some(self.mark(c, a_bd, s, a_s, mode, set));
        }
        if mode == Mode::Normal {
            if a_s.get() == 0 {
                c.copy_from_slice(bdc);
                return Some(a_bd);
            }
            if a_s == D::S::MAX {
                c.copy_from_slice(s);
                return Some(D::S::MAX);
            }
            if !rules.knockout_normal {
                c.copy_from_slice(bdc);
                let a = self.composite(c, a_bd, s, a_s, mode, Set::None, false);
                return Some(a);
            }
            let (ab, as_) = (a_bd.get(), a_s.get());
            let a_r = D::knockout_alpha(ab, as_, &rules);
            if a_r == 0 {
                return None;
            }
            for (i, (cv, (&bv, &sv))) in c.iter_mut().zip(bdc.iter().zip(s)).enumerate() {
                let k = self.inv.get(i).copied().unwrap_or_default();
                let (b, s) = ((bv ^ k).get(), (sv ^ k).get());
                *cv = D::S::of(D::knockout_px(b, s, ab, as_, a_r)) ^ k;
            }
            return Some(D::S::of(a_r));
        }
        if D::SIXTEEN {
            return self.knockout16(c, (bdc, a_bd), s, a_s, mode, set, None);
        }
        let a_r = D::union(a_bd.get(), a_s.get(), &rules);
        if a_r == 0 {
            return None;
        }
        c.copy_from_slice(bdc);
        Some(self.composite(c, a_bd, s, a_s, mode, set, false))
    }

    /// Non-Normal knockout at 16 bits (§19.8, §16.5): union `U′`, step m by ⌊a_BD/2⌋ without
    /// stretching, with its own rounding, result modulo 65536. `overprint` — `CompatibleOverprint`
    /// (drawn channels, OPM 1): β — ŝ for drawn, b̂ for the others, step m — for all channels
    /// (`set` = `All`), without step 4 of §9.2 ([`Rules::knockout_overprint16`]). SoftLight in
    /// normal operation (without `overprint`) — with the O13 count ([`differs13`]), non-separable
    /// modes per ISO — with the Ts8 count ([`nonsep_differs`]).
    #[allow(clippy::too_many_arguments)]
    fn knockout16(
        &mut self,
        c: &mut [D::S],
        (bdc, a_bd): (&[D::S], D::S),
        s: &[D::S],
        a_s: D::S,
        mode: Mode,
        set: Set,
        overprint: Option<(&[bool], bool)>,
    ) -> Option<D::S> {
        let rules = self.rules;
        if a_s.get() == 0 {
            if a_bd.get() == 0 {
                return None;
            }
            c.copy_from_slice(bdc);
            return Some(a_bd);
        }
        let a_r = if rules.union_prime {
            D::union_prime(a_bd.get(), a_s.get(), &rules)
        } else {
            D::union(a_bd.get(), a_s.get(), &rules)
        };
        if a_r == 0 {
            return None;
        }
        let r = i64::from(D::ratio(a_s.get(), a_r));
        for (i, ((bh, sh), (&bv, &sv))) in self
            .bh
            .iter_mut()
            .zip(self.sh.iter_mut())
            .zip(bdc.iter().zip(s))
            .enumerate()
        {
            let k = self.inv.get(i).copied().unwrap_or_default();
            *bh = bv ^ k;
            *sh = sv ^ k;
        }
        if let Some((drawn, opm1)) = overprint {
            let process = usize::from(self.process);
            for (i, (beta, (&bh, &sh))) in self
                .beta
                .iter_mut()
                .zip(self.bh.iter().zip(&self.sh))
                .enumerate()
            {
                let is_drawn = drawn.get(i).copied().unwrap_or(false) && !(opm1 && i >= process);
                *beta = if is_drawn { sh } else { bh };
            }
        } else if set != Set::None {
            blend_with::<D>(
                mode,
                &self.bh,
                &self.sh,
                &mut self.beta,
                self.process,
                &rules,
            );
        }
        let first = match set {
            Set::None => 0,
            Set::First(n) => n,
            Set::All => usize::MAX,
        };
        if overprint.is_none() {
            let beta: [&[D::S]; 3] = [&self.bh, &self.sh, &self.beta];
            if differs13::<D>(beta, mode, a_bd.get(), first, &rules) {
                self.differs[12] += 1;
            }
            if set != Set::None
                && a_bd.get() != 0
                && nonsep_differs::<D>(mode, beta, self.process, &rules)
            {
                self.lum_differs += 1;
            }
        }
        let (half, h15) = (
            i64::from(a_bd.get()) >> 1,
            if rules.rounding { 16384 } else { 0 },
        );
        for (i, (out, ((&bh, &sh), &beta))) in c
            .iter_mut()
            .zip(self.bh.iter().zip(&self.sh).zip(&self.beta))
            .enumerate()
        {
            let (b, s) = (i64::from(bh.get()), i64::from(sh.get()));
            let m = if i < first {
                let w = half * (i64::from(beta.get()) - s) + h15;
                s + ((w + (w >> 16)) >> 15)
            } else {
                s
            };
            let v = (b + ((r * (m - b) + h15) >> 15)) & 0xffff;
            let k = self.inv.get(i).copied().unwrap_or_default();
            *out = D::S::of(v as i32) ^ k;
        }
        Some(D::S::of(a_r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depth::{D8, D16};

    /// The standard: work without the gs integer luminosity rule (C8, S1-50).
    const ISO: Rules = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };

    /// β of `mode` on three RGB channels under `rules`.
    fn beta<D: Depth>(mode: Mode, b: &[D::S], s: &[D::S], rules: &Rules) -> Vec<D::S> {
        let mut out = vec![D::S::default(); 3];
        blend_with::<D>(mode, b, s, &mut out, 3, rules);
        out
    }

    /// C8 predicate on the 6⁶ grid of RGB pairs (step max / 5): `nonsep_differs` is true
    /// exactly where the ISO β and the gs β differ, and both answers occur. Returns the
    /// first differing pair.
    fn predicate_is_difference<D: Depth>(mode: Mode) -> ([D::S; 3], [D::S; 3]) {
        let gs = Rules {
            luminosity_int: true,
            ..ISO
        };
        let step = D::S::MAX.get() / 5;
        let (mut first, mut same) = (None, 0u32);
        for k in 0..6i32.pow(6) {
            let d = |i: u32| D::S::of(k / 6i32.pow(i) % 6 * step);
            let (b, s) = ([d(0), d(1), d(2)], [d(3), d(4), d(5)]);
            let iso = beta::<D>(mode, &b, &s, &ISO);
            let differs = iso != beta::<D>(mode, &b, &s, &gs);
            let counted = nonsep_differs::<D>(mode, [&b, &s, iso.as_slice()], 3, &ISO);
            assert_eq!(counted, differs, "{mode:?} {b:?} {s:?}");
            if differs {
                first.get_or_insert((b, s));
            } else {
                same += 1;
            }
        }
        assert!(same > 0, "{mode:?}: ISO and gs never agree");
        first.unwrap_or_else(|| panic!("{mode:?}: ISO and gs never differ"))
    }

    /// Pixel path: a pair whose β differs is counted over full backdrop alpha and not over
    /// zero backdrop alpha, where β does not reach the result (§11.3.6).
    fn counted_over_backdrop<D: Depth>() {
        let (b, s) = predicate_is_difference::<D>(Mode::Hue);
        let (max, zero) = (D::S::MAX, D::S::default());
        for (a_b, want) in [(max, 1), (zero, 0)] {
            let mut ctx = Ctx::<D>::new(ISO, 3, 0);
            let mut c = b;
            ctx.composite_with(&mut c, a_b, &s, max, Mode::Hue, Set::All, false, false);
            assert_eq!(ctx.lum_differs, want, "composite_with, a_b {a_b:?}");
            if D::SIXTEEN {
                let mut ctx = Ctx::<D>::new(ISO, 3, 0);
                let mut c = b;
                ctx.knockout16(&mut c, (&b, a_b), &s, max, Mode::Hue, Set::All, None);
                assert_eq!(ctx.lum_differs, want, "knockout16, a_b {a_b:?}");
            }
        }
    }

    /// C8 count (diff review 1): the predicate is exact on both sides, and backdrop alpha 0
    /// is not counted, at 8 and 16 bits.
    #[test]
    fn c8_count_exact() {
        for mode in [Mode::Hue, Mode::Saturation, Mode::Color, Mode::Luminosity] {
            predicate_is_difference::<D8>(mode);
            predicate_is_difference::<D16>(mode);
        }
        counted_over_backdrop::<D8>();
        counted_over_backdrop::<D16>();
    }

    /// O1 (brief S1-30, R4): a grey buffer without spot colourants, backdrop alpha 1, Multiply. Per
    /// the standard (ISO 32000-1 §11.3.6, in `f64`): c = (1 − αₛ)·b + αₛ·B(b, s), alpha 1; the gs
    /// branch — replacement (s, αₛ). The step where the branches diverge is compared.
    #[test]
    fn gray_buffer_kernel() {
        for (b, s, a_s) in [
            (65535u16, 20000u16, 32768u16),
            (50000, 30000, 19661),
            (40000, 65535, 6554),
        ] {
            let run = |rules: Rules| {
                let mut ctx = Ctx::<D16>::new(rules, 1, 0);
                let mut c = [b];
                let a = ctx.mark(&mut c, 65535, &[s], a_s, Mode::Multiply, Set::All);
                (c[0], a, ctx.differs)
            };
            let (gc, ga, _) = run(Rules::GS);
            assert_eq!((gc, ga), (s, a_s), "gs: replacement");
            let (c, a, d) = run(Rules::ENGINE);
            let (bf, sf, af) = (
                f64::from(b) / 65535.0,
                f64::from(s) / 65535.0,
                f64::from(a_s) / 65535.0,
            );
            let iso = ((1.0 - af) * bf + af * bf * sf) * 65535.0;
            assert_eq!(a, 65535);
            assert!((f64::from(c) - iso).abs() <= 2.0, "{c} against {iso}");
            assert_eq!(d[0], 1);
        }
    }

    /// O4 (R4): undrawn channels when alpha changes — per the standard (§11.7.4.2–3 and §11.3.6)
    /// colourant × alpha is preserved for all: ink_r·α_r = ink_b·α_b; gs at 16 bits — only up to
    /// the last drawn channel.
    #[test]
    fn overprint_scale_kernel() {
        let drawn = [true, false, false, false, false];
        let bg = [10000u16, 30000, 20000, 40000, 50000];
        let ink = [50000u16, 0, 0, 0, 0];
        let run = |rules: Rules| {
            let mut ctx = Ctx::<D16>::new(rules, 4, 1);
            let mut c = bg;
            let a = ctx.overprint(&mut c, 32768, &ink, 45875, &drawn, false);
            (c, a, ctx.differs)
        };
        let (gc, _, _) = run(Rules::GS);
        assert_eq!(&gc[1..], &bg[1..], "gs: nothing is scaled after C");
        let (c, a, d) = run(Rules::ENGINE);
        for i in 1..5 {
            let iso = f64::from(bg[i]) * 32768.0 / f64::from(a);
            assert!(
                (f64::from(c[i]) - iso).abs() <= 1.0,
                "{i}: {} against {iso}",
                c[i]
            );
        }
        assert_eq!(d[3], 1);
    }
}
