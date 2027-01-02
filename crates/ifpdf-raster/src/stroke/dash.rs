//! Dash (§10): the initial state by phase (§10.1), the gs fine dash (§10.2) — only the count of
//! divergence, the dashes are drawn by the standard; splitting a subpath into dashes with a carry
//! across the start of a closed one (§10.3), position accuracy (§10.4), 'segment dashes' (§10.5),
//! the dash count estimate (§10.6). The dashes go to the stroker as a stream; the carry — by a
//! repeated walk of the subpath, without a copy.

use super::charge;
use super::geom::{Matrix, P, fma, len, sub, trunc};
use super::grid::Line;
use super::walk::{Replay, Step, Stream, Walker};
use super::{Cap, Dash, Kind};
use crate::limits::Error;

/// The initial dash state (§10.1). The array is not copied: its length is written off by the caller
/// in `stroke_segments` before parsing.
#[derive(Clone, Debug)]
pub(crate) struct Pattern<'a> {
    a: &'a [f32],
    /// The period: Λ, for an odd array — 2Λ (§10.6).
    period: f64,
    idx: usize,
    ink: bool,
    rem: f32,
}

/// `v − ⌊q⌋·p` with merging (§0.1: 'the initial dash phase').
fn reduce(v: f64, q: f64, p: f64) -> f64 {
    fma(-q.floor(), p, v)
}

/// The passes over the elements item 4 of §10.1 may take (see `Pattern::new`).
const PASSES: usize = 4;

/// §10.1 item 4 from index 0 with the remainder `r` and the ink `ink`: the index, the ink and the
/// remainder where it stops (`Ok`), or where it stood after `PASSES` passes (`Err`).
fn pass(a: &[f32], mut r: f32, mut ink: bool) -> Result<(usize, bool, f32), (usize, bool, f32)> {
    let n = a.len();
    let mut i = 0usize;
    for _ in 0..PASSES * n {
        let ai = a.get(i).copied().unwrap_or(0.0);
        let d = r - ai;
        if !(d >= 0.0 && (d > 0.0 || ai != 0.0)) {
            return Ok((i, ink, r));
        }
        r = d;
        ink = !ink;
        i = (i + 1) % n;
    }
    Err((i, ink, r))
}

impl<'a> Pattern<'a> {
    /// The array as read by gs (elements ≥ 0, sum > 0 — checked by the interpreter) and the phase.
    pub(crate) fn new(dash: &Dash<'a>) -> Option<Pattern<'a>> {
        let a = dash.array;
        let n = a.len();
        if n == 0 {
            return None;
        }
        let mut lam = 0.0f32;
        for v in a {
            lam += *v;
        }
        if lam.is_nan() || lam <= 0.0 || lam.is_infinite() {
            return None;
        }
        let phi = dash.phase;
        let mut ink = true;
        // Items 1–3: the period (for an odd one — doubled), the remainder twice; the second
        // quotient — in f32.
        let p = if n % 2 == 1 {
            2.0 * f64::from(lam)
        } else {
            f64::from(lam)
        };
        let r1 = reduce(phi, phi / p, p) as f32;
        let q2 = f64::from((f64::from(r1) / p) as f32);
        let mut r = reduce(f64::from(r1), q2, p) as f32;
        if n % 2 == 1 && r >= lam {
            r -= lam;
            ink = false;
        }
        // Item 4: a pass over the elements. A remainder below two periods ends it within
        // `PASSES` passes; a larger one comes only from a phase beyond the precision of items 1–3
        // (|φ| ≳ 2⁷⁷·P), where a step below half an f32 unit of the remainder never ends the pass
        // (`[0 0.0075] -3.96e29 d`). There the pass starts again from the phase reduced exactly,
        // `φ mod P` (ISO 32000-2 8.4.3.6: the phase is the distance into the pattern), so the
        // pass ends in time proportional to the array, not to the phase.
        let (i, ink, r) = match pass(a, r, ink) {
            Ok(state) => state,
            Err(_) => {
                let mut r = phi.rem_euclid(p) as f32;
                let mut ink = true;
                if n % 2 == 1 && r >= lam {
                    r -= lam;
                    ink = false;
                }
                pass(a, r, ink).unwrap_or_else(|state| state)
            }
        };
        let ai = a.get(i).copied().unwrap_or(0.0);
        Some(Pattern {
            period: p,
            idx: i,
            ink,
            rem: -(r - ai),
            a,
        })
    }

    /// §10.2: in gs a fine dash is a solid stroke. Here only for counting divergences: by ISO
    /// 32000-1 §8.4.3.6 the dashes are drawn at any length (§13; the standard overrides gs).
    ///
    pub(crate) fn small(&self, m: &Matrix, hw: f32) -> bool {
        let max = self.a.iter().copied().fold(0.0f32, f32::max);
        let mut g = 128.0f32;
        if hw > 1.0 {
            g /= hw;
        }
        let d = m.det.abs() * (max * max);
        d * 65_536.0 < g * g
    }

    /// At most what the transitions on `n` segments of `length` in sum are charged
    /// ([`Dasher::step`]).
    pub(crate) fn most(&self, length: f64, n: f64) -> f64 {
        let size = self.a.len() as f64;
        length / self.period * size + n * (size + 2.0)
    }

    fn element(&self, i: usize) -> f64 {
        f64::from(self.a.get(i).copied().unwrap_or(0.0))
    }
}

/// The dash before the stroker: takes the segments of a subpath, gives the dashes.
pub(crate) struct Dasher<'d, 'w, 'a> {
    pattern: &'d Pattern<'d>,
    matrix: Matrix,
    cap: Cap,
    limit: u64,
    walker: &'d mut Walker<'w, 'a>,
    // Subpath.
    start: P,
    closed: bool,
    wrap: bool,
    idx: usize,
    ink: bool,
    rem: f64,
    suppress: bool,
    cur: P,
    nonzero: bool,
    /// The first segment of the subpath is to come.
    fresh: bool,
    /// [`Step::over`] of the last segment.
    over: i64,
    /// A segment waiting for the next one: the 'last' will become known later.
    pending: Option<Step>,
    // Dash.
    active: bool,
    segments: u64,
    /// The second carry pass has ended.
    done: bool,
}

impl<'d, 'w, 'a> Dasher<'d, 'w, 'a> {
    pub(crate) fn new(
        pattern: &'d Pattern<'d>,
        matrix: Matrix,
        cap: Cap,
        limit: u64,
        walker: &'d mut Walker<'w, 'a>,
    ) -> Self {
        Dasher {
            pattern,
            matrix,
            cap,
            limit,
            walker,
            start: (0, 0),
            closed: false,
            wrap: false,
            idx: 0,
            ink: true,
            rem: 0.0,
            suppress: false,
            cur: (0, 0),
            nonzero: false,
            fresh: false,
            over: 0,
            pending: None,
            active: false,
            segments: 0,
            done: false,
        }
    }

    fn reset(&mut self) {
        self.idx = self.pattern.idx;
        self.ink = self.pattern.ink;
        self.rem = f64::from(self.pattern.rem);
        self.cur = self.start;
    }

    /// The start of a dash at `p`.
    fn move_to(&mut self, p: P, closed: bool) -> Result<(), Error> {
        if self.active {
            self.walker.end()?;
        }
        self.walker.begin(p, closed);
        self.active = true;
        self.segments = 0;
        Ok(())
    }

    /// A dash segment: the first segment of each dash is 'first' (§10.3).
    fn line_to(
        &mut self,
        p: P,
        tan: Option<P>,
        (nf, line): (bool, Option<Line>),
    ) -> Result<(), Error> {
        if !self.active {
            self.move_to(p, false)?;
        }
        let nf = nf && self.segments > 0;
        self.segments += 1;
        self.walker.segment(p, nf, tan, line)
    }

    /// A segment to `e` (§10.3 items 1–4); `true` — the second carry pass has ended.
    fn step(
        &mut self,
        Step {
            e,
            nf,
            close,
            line,
            over,
        }: Step,
        last: bool,
        second: bool,
    ) -> Result<bool, Error> {
        let of = (nf, line);
        let u = sub(e, self.cur);
        let length = if u == (0, 0) {
            // Item 1: a zero segment — only with round caps (and the closing one of a non-zero
            // subpath).
            if self.cap != Cap::Round && !(close && self.nonzero) {
                return Ok(false);
            }
            0.0
        } else {
            self.nonzero = true;
            let v = self.matrix.inverse(u.0 as f64, u.1 as f64);
            len(v.0, v.1) / 256.0
        };
        // §10.6: transitions on a segment — before generation.
        let n = self.pattern.a.len() as f64;
        let estimate = (length / self.pattern.period).ceil() * n + 2.0;
        let estimate = if estimate.is_finite() {
            estimate.min(u64::MAX as f64) as u64
        } else {
            u64::MAX
        };
        charge(
            "stroke_segments",
            &mut self.walker.spent.segments,
            estimate,
            self.limit,
        )?;
        // A dash that begins or ends on the segment is cut there; a closed subpath that begins with
        // one goes on through its start.
        let fresh = std::mem::take(&mut self.fresh);
        if length > self.rem || fresh && self.ink && (!self.wrap || second) {
            self.walker.tell(over);
        }
        self.over = over;
        let mut left = length;
        let mut x = self.cur;
        let size = self.pattern.a.len();
        // Item 3: a strict `left > rem`, the step is dropped separately.
        while left > self.rem {
            let fr = self.rem / length;
            let point = (
                x.0.saturating_add(trunc(u.0 as f64 * fr)),
                x.1.saturating_add(trunc(u.1 as f64 * fr)),
            );
            if self.ink {
                if !self.suppress {
                    let step = (point.0 - x.0).unsigned_abs() + (point.1 - x.1).unsigned_abs();
                    self.line_to(point, (step < 128).then_some(u), of)?;
                }
            } else {
                self.move_to(point, false)?;
            }
            x = point;
            left -= self.rem;
            self.ink = !self.ink;
            if !self.ink {
                if second {
                    return Ok(true);
                }
                self.suppress = false;
            }
            self.idx = (self.idx + 1) % size;
            self.rem = self.pattern.element(self.idx);
        }
        // Item 4: the element remainder — in `double`.
        self.rem -= left;
        if self.ink {
            if !self.suppress {
                let step = (e.0 - x.0).unsigned_abs() + (e.1 - x.1).unsigned_abs();
                let tan = (step < 128 && u != (0, 0)).then_some(u);
                self.line_to(e, tan, of)?;
            }
        } else {
            self.move_to(e, false)?;
            if self.rem < 1.0 / 256.0 && (last || self.rem == 0.0) {
                if last {
                    // A zero dash at the end of a subpath — from the point X (3360758).
                    let step = (e.0 - x.0).unsigned_abs() + (e.1 - x.1).unsigned_abs();
                    let tan = (step < 128 && u != (0, 0)).then_some(u);
                    self.line_to(e, tan, of)?;
                } else if self.pattern.element((self.idx + 1) % size) == 0.0 {
                    self.line_to(e, Some(u), of)?;
                    self.idx = (self.idx + 2) % size;
                    self.ink = false;
                    self.rem = self.pattern.element(self.idx);
                    self.move_to(e, false)?;
                } else if self.idx == 0 && size >= 3 {
                    // The index stays (ISO 32000-1 §8.4.3.6: the array goes in order). gs has an
                    // error here: the index becomes n − 1, and the next one taken is a[0] instead
                    // of a[1] (§10.3 item 4, §13). The standard overrides gs — count; in gs mode
                    // — as gs.
                    if self.walker.gs() {
                        self.idx = size - 1;
                    } else {
                        self.walker.mark_differs(Kind::Dash);
                    }
                }
            }
        }
        self.cur = e;
        Ok(false)
    }

    /// A segment waiting for the next one; the second pass — up to the first gap.
    fn take(&mut self, next: Option<Step>, second: bool) -> Result<(), Error> {
        if self.done {
            return Ok(());
        }
        let previous = match next {
            Some(next) => self.pending.replace(next),
            None => self.pending.take(),
        };
        if let Some(p) = previous
            && self.step(p, next.is_none(), second)?
        {
            self.done = true;
        }
        Ok(())
    }
}

impl Stream for Dasher<'_, '_, '_> {
    fn open(&mut self, start: P, closed: bool) {
        self.start = start;
        self.closed = closed;
        self.pending = None;
        self.nonzero = false;
        self.fresh = true;
        self.over = 0;
        self.done = false;
        self.active = false;
        self.reset();
        self.wrap = self.ink && closed;
        self.suppress = self.wrap;
        // Without a carry a subpath begins with a dash (or a gap) from the first point.
        if !self.wrap {
            self.walker.begin(start, false);
            self.active = true;
            self.segments = 0;
        }
    }

    fn push(&mut self, step: Step) -> Result<(), Error> {
        self.take(Some(step), false)
    }

    fn charge(&mut self, need: u64, limit: u64) -> Result<(), Error> {
        charge(
            "stroke_segments",
            &mut self.walker.spent.segments,
            need,
            limit,
        )
    }

    fn left(&self, limit: u64) -> u64 {
        limit.saturating_sub(self.walker.spent.segments)
    }

    fn close(&mut self, replay: &mut Replay<'_>) -> Result<(), Error> {
        self.take(None, false)?;
        if self.ink && !self.wrap {
            self.walker.tell(self.over);
        }
        if self.wrap {
            // Carry: the second pass from the start finishes the dash up to the first gap; with no
            // dashes in the first pass the subpath is one closed dash. After a gap at its end the
            // dash at its start is cut there.
            self.fresh = !self.ink;
            self.reset();
            self.suppress = false;
            if !self.active {
                self.move_to(self.start, true)?;
            }
            replay(&mut |step| self.take(Some(step), true))?;
            self.take(None, true)?;
        }
        if self.active {
            self.active = false;
            self.walker.end()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(a: &[f32], phase: f64) -> Pattern<'_> {
        Pattern::new(&Dash { array: a, phase }).unwrap()
    }

    /// §10.1 item 3: `−1` with `[4 2]` is the same as phase 5.
    #[test]
    fn negative_phase_wraps() {
        let a = pattern(&[4.0, 2.0], -1.0);
        let b = pattern(&[4.0, 2.0], 5.0);
        assert_eq!((a.idx, a.ink, a.rem), (b.idx, b.ink, b.rem));
        assert_eq!((b.idx, b.ink, b.rem), (1, false, 1.0));
    }

    /// §10.1 item 1: an odd array — the period doubles, in the second pass ink and gaps swap
    /// places.
    #[test]
    fn odd_array_doubles_period() {
        let p = pattern(&[3.0], 4.0);
        assert_eq!((p.idx, p.ink, p.rem, p.period), (0, false, 2.0, 6.0));
        // Item 4: a zero element with remainder 0 is kept.
        let p = pattern(&[0.0, 2.0], 0.0);
        assert_eq!((p.idx, p.ink, p.rem), (0, true, 0.0));
    }

    /// The shape of `ifpdf-render` `stroke_robust.rs` `random_strokes` (page 5576 of its seed),
    /// `[0 0.0075] -395696352182308259274090872832 d`: items 1–3 leave the remainder 272297.25,
    /// where a step of 0.0075 is below half an f32 unit, and the pass of item 4 never ended. It
    /// ends within the bound, at the state of the phase given as `φ mod P` directly.
    #[test]
    fn huge_phase_ends() {
        const PHASE: f64 = -395_696_352_182_308_259_274_090_872_832.0;
        const A: [f32; 2] = [0.0, 0.0075];
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let p = pattern(&A, PHASE);
            let _ = tx.send((p.idx, p.ink, p.rem));
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the pass of item 4 ends");
        let p = pattern(&A, PHASE.rem_euclid(f64::from(A[0] + A[1])));
        assert_eq!(got, (p.idx, p.ink, p.rem));
    }

    /// §10.2: Zh49/Zh50 — `det` 0.99999994 gives a solid line for `[0.5 0.5]` at `2 w`, `det` 1 — a
    /// dash; 72 ppi `1 w`: 0.48828125 — solid, 0.5 — a dash.
    #[test]
    fn small_dash_threshold() {
        let ctm = |a: f32, b: f32| Matrix::new(&[a, -b, -b, -a, 0.0, 40.0]);
        let p = pattern(&[0.5, 0.5], 0.0);
        assert!(p.small(&ctm(0.96, 0.28), 1.0));
        assert!(!p.small(&ctm(0.936, 0.352), 1.0));
        let m = Matrix::new(&[1.0, 0.0, 0.0, -1.0, 0.0, 40.0]);
        assert!(pattern(&[0.488_281_25], 0.0).small(&m, 0.5));
        assert!(!pattern(&[0.5], 0.0).small(&m, 0.5));
        // hw > 1: the threshold 0.5/hw.
        assert!(!pattern(&[0.300_781_25], 0.0).small(&m, 2.0));
        assert!(pattern(&[0.246_093_75], 0.0).small(&m, 2.0));
    }
}
