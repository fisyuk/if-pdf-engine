//! Stroke adjust (§5.2, §5.3) and the 'gradient from strokes' recognizer (§5.4).

use super::geom::{P, rhu};

/// The recognizer memory: the source ends, the transverse vector and the vector of the last segment
/// before adjustment and the adjusted ones (§5.4).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Memory {
    o: P,
    e: P,
    p: P,
    u: P,
    ao: P,
    ae: P,
    pa: P,
    /// After the record there was a fill, an image or text.
    pub(crate) before_event: bool,
}

impl Memory {
    /// The segment is drawn elsewhere than [`apply`] put it.
    pub(crate) fn redrawn(&mut self, o: P, e: P, p: P) {
        (self.ao, self.ae, self.pa) = (o, e, p);
    }
}

/// A point component by axis: 0 — x, 1 — y.
fn get(p: P, axis: usize) -> i64 {
    if axis == 0 { p.0 } else { p.1 }
}

fn set(p: &mut P, axis: usize, v: i64) {
    if axis == 0 {
        p.0 = v;
    } else {
        p.1 = v;
    }
}

/// The segment to which the adjustment applies: the ends and the transverse vector change.
pub(crate) struct Target<'a> {
    pub(crate) o: &'a mut P,
    pub(crate) e: &'a mut P,
    pub(crate) p: &'a mut P,
    pub(crate) u: P,
}

/// Adjustment of a segment that reached §5.1 (not thin, with stroke adjust on): the recognizer,
/// then §5.2 and §5.3 (`single` — the segment is the only one in an open or zero subpath).
/// `expansion` — the F2 correction of the fill in `fixed`: 1 px for a piece, 0 for the polygon of a
/// thin segment under transparency. Returns the new memory; `fired` — the recognizer fired by the
/// memory recorded before the fill, image or text.
pub(crate) fn apply(
    mut t: Target<'_>,
    flat: bool,
    memory: Option<Memory>,
    single: bool,
    expansion: i64,
    fired: &mut bool,
) -> Option<Memory> {
    let p = *t.p;
    // §5.1: a slanted transverse vector is not adjusted and erases the memory.
    if !(p.0 == 0 || p.1 == 0) {
        return None;
    }
    if flat
        && let Some(memory) = memory
        && memory.u == t.u
        && recognize(&t, &memory)
    {
        *fired = memory.before_event;
        shift(&mut t, &memory);
        return Some(Memory {
            o: *t.o,
            e: *t.e,
            p: *t.p,
            u: t.u,
            ao: *t.o,
            ae: *t.e,
            pa: *t.p,
            before_event: false,
        });
    }
    let (o0, e0, p0) = (*t.o, *t.e, *t.p);
    // §5.2: the adjustment axis is y for a 'horizontal' one (|p.x| ≤ |p.y|), otherwise x.
    let (axis, w) = if p.0.abs() <= p.1.abs() {
        (1, p.1)
    } else {
        (0, p.0)
    };
    let w2 = rhu(2 * w.abs());
    // Item 1: the half-width along the axis is less than ¼ px — the component becomes 0.
    if w2 == 0 && w != 0 {
        set(t.p, axis, 0);
    }
    let (to, te) = (get(*t.o, axis), get(*t.e, axis));
    if to == te {
        // Item 2: T = W2 + F2 — odd: the pixel middle, even — the boundary.
        let big = w2 + expansion;
        let v = if (big >> 8) & 1 == 1 {
            (to & !255) + 128
        } else {
            rhu(to)
        };
        set(t.o, axis, v);
        set(t.e, axis, v);
        if single {
            along(&mut *t.o, &mut *t.e, 1 - axis, w, flat, expansion);
        }
    }
    if !flat {
        return None;
    }
    Some(Memory {
        o: o0,
        e: e0,
        p: p0,
        u: t.u,
        ao: *t.o,
        ae: *t.e,
        pa: *t.p,
        before_event: false,
    })
}

/// §5.3: adjustment along the only segment of no more than 1 px.
fn along(o: &mut P, e: &mut P, axis: usize, w: i64, flat: bool, expansion: i64) {
    let (a, b) = (get(*o, axis), get(*e, axis));
    let len = (b - a).abs();
    if len > 256 {
        return;
    }
    let mid = (a + b) / 2;
    let (whole, half) = if flat {
        let whole = rhu(len).max(256);
        (whole, whole / 2)
    } else {
        (rhu(len + 2 * w.abs() + expansion), rhu(len) / 2)
    };
    let center = if (whole >> 8) & 1 == 1 {
        (mid & !255) + 128
    } else {
        mid & !255
    };
    if a <= b {
        set(o, axis, center - half);
        set(e, axis, center + half);
    } else {
        set(o, axis, center + half);
        set(e, axis, center - half);
    }
}

/// The firing conditions of §5.4 items 1–4 and the edge shift; the adjustment 5.2–5.3 is then not
/// done.
fn recognize(t: &Target<'_>, m: &Memory) -> bool {
    let (o, e, p, u) = (*t.o, *t.e, *t.p, t.u);
    let wide = |v: i64| i128::from(v);
    // Item 1: the ends on the same lines, across the direction.
    if wide(o.0 - m.o.0) * wide(u.0) != wide(o.1 - m.o.1) * wide(u.1) {
        return false;
    }
    if wide(e.0 - m.e.0) * wide(u.0) != wide(e.1 - m.e.1) * wide(u.1) {
        return false;
    }
    // Item 2: touching.
    let (sx, sy) = ((p.0 + m.p.0).abs(), (p.1 + m.p.1).abs());
    let d = [
        (o.0 - m.o.0).abs(),
        (o.1 - m.o.1).abs(),
        (e.0 - m.e.0).abs(),
        (e.1 - m.e.1).abs(),
    ];
    let [d0, d1, d2, d3] = d;
    if !(d0 <= sx && d1 <= sy && d2 <= sx && d3 <= sy) {
        return false;
    }
    // Item 3: a small overlap.
    if !(d0 >= sx / 2 && d1 >= sy / 2 && d2 >= sx / 2 && d3 >= sy / 2) {
        return false;
    }
    // Item 4: the adjustment broke the touching.
    let (ax, ay) = ((p.0 + m.pa.0).abs(), (p.1 + m.pa.1).abs());
    !((o.0 - m.ao.0).abs() <= ax
        && (o.1 - m.ao.1).abs() <= ay
        && (e.0 - m.ae.0).abs() <= ax
        && (e.1 - m.ae.1).abs() <= ay)
}

/// The edge shift after firing (§5.4): touching on the left — `+(s − dw)/2`, on the right — `p −=
/// (s_o + dw)/2`, the ends `+= (s + dw)/2`; division with truncation towards zero.
fn shift(t: &mut Target<'_>, m: &Memory) {
    let (o, e, p) = (*t.o, *t.e, *t.p);
    let dw = (m.pa.0 - m.p.0, m.pa.1 - m.p.1);
    let so = (m.ao.0 - m.o.0, m.ao.1 - m.o.1);
    let se = (m.ae.0 - m.e.0, m.ae.1 - m.e.1);
    let left = o.0 < m.o.0 || (o.0 == m.o.0 && o.1 < m.o.1);
    if left {
        let dp = ((so.0 - dw.0) / 2, (so.1 - dw.1) / 2);
        let de = ((se.0 - dw.0) / 2, (se.1 - dw.1) / 2);
        *t.p = (p.0 + dp.0, p.1 + dp.1);
        *t.o = (o.0 + dp.0, o.1 + dp.1);
        *t.e = (e.0 + de.0, e.1 + de.1);
    } else {
        let dp = ((so.0 + dw.0) / 2, (so.1 + dw.1) / 2);
        let de = ((se.0 + dw.0) / 2, (se.1 + dw.1) / 2);
        *t.p = (p.0 - dp.0, p.1 - dp.1);
        *t.o = (o.0 + dp.0, o.1 + dp.1);
        *t.e = (e.0 + de.0, e.1 + de.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjust(o: P, e: P, p: P, flat: bool, single: bool) -> (P, P, P) {
        let (mut o, mut e, mut p) = (o, e, p);
        let u = (e.0 - o.0, e.1 - o.1);
        let mut fired = false;
        apply(
            Target {
                o: &mut o,
                e: &mut e,
                p: &mut p,
                u,
            },
            flat,
            None,
            single,
            256,
            &mut fired,
        );
        (o, e, p)
    }

    /// §5.2: a centre line at 72 ppi paints `round½↑(W) + 1` pixels: 1 pt (W2 = 256, T = 2 px) — a
    /// pixel boundary; 1.5 pt (W2 = 512, T = 3) — the middle.
    #[test]
    fn transversal_snaps_by_parity() {
        let (o, e, _) = adjust((2600, 500), (2600, 5000), (128, 0), true, false);
        assert_eq!((o.0, e.0), (2560, 2560));
        let (o, _, _) = adjust((2600, 500), (2600, 5000), (192, 0), true, false);
        assert_eq!(o.0, 2560 + 128);
        // An almost axial one (ends at different x) is not shifted.
        let (o, e, _) = adjust((2600, 500), (2601, 5000), (128, 0), true, false);
        assert_eq!((o.0, e.0), (2600, 2601));
        // Item 1: a half-width below ¼ px is zeroed.
        let (_, _, p) = adjust((2600, 500), (2601, 5000), (63, 0), true, false);
        assert_eq!(p, (0, 0));
    }

    /// §5.3, 72 ppi, `2 w`: `0 J` 10 → 10.3 — column 10 (piece [10, 11)); `1 J` — a circle with
    /// centre 10.5.
    #[test]
    fn longitudinal_examples() {
        let (o, e, _) = adjust((2560, 2560), (2637, 2560), (0, -256), true, true);
        assert_eq!((o.0, e.0), (2560, 2816));
        let (o, e, _) = adjust((2560, 2560), (2637, 2560), (0, -256), false, true);
        assert_eq!((o.0, e.0), (2688, 2688));
        // Longer than 1 px — no longitudinal adjustment.
        let (o, e, _) = adjust((2560, 2560), (2563 + 256, 2560), (0, -256), true, true);
        assert_eq!((o.0, e.0), (2560, 2819));
    }
}
