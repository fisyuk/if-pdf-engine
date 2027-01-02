//! No gs.
//!

use std::ops::ControlFlow;

use super::place::{
    Dda, Edge, SkewRoute, SpanRoute, ceil_div, parallelogram, quad_cells, quad_holds,
};
use super::*;
use crate::region::PixelRect;
use crate::stroke::cpu_time;

/// A deterministic xorshift.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1) as u64) as i64
    }
}

// ---------------------------------------------------------------- brute force §2.4–2.6

/// The step whose interval contains the centre of the cell `x`, by brute force over all steps.
fn brute_step(dda: &Dda, x: i64, edge: Edge) -> Option<i64> {
    let c = 256 * x + 128;
    (0..dda.n).find(|&k| {
        let (a, b) = (dda.at(k), dda.at(k + 1));
        let (lo, hi) = (a.min(b), a.max(b));
        match edge {
            Edge::Low => lo <= c && c < hi,
            Edge::High => lo < c && c <= hi,
        }
    })
}

#[test]
fn dda_steps_match_brute_force() {
    let mut rng = Rng(0x5EED_1717);
    for _ in 0..4000 {
        let n = rng.range(1, 12);
        let d = rng.range(-3000, 3000);
        let base = rng.range(-2000, 2000);
        let dda = Dda { base, d, n };
        for edge in [Edge::Low, Edge::High] {
            let (lo, hi) = (base.min(base + d) / 256 - 3, base.max(base + d) / 256 + 3);
            for x in lo..=hi {
                let want = brute_step(&dda, x, edge);
                assert_eq!(dda.step_at(x, edge), want, "{dda:?} {edge:?} x = {x}");
                if let Some(k) = want {
                    let (x0, x1) = dda.cells(k, edge);
                    assert!(
                        x0 <= x && x < x1,
                        "{dda:?} {edge:?} k = {k}: {x0}..{x1} ∌ {x}"
                    );
                }
            }
            // The cells of all steps — the union of the cells of the steps.
            let (a0, a1) = dda.all(edge);
            for x in lo..=hi {
                assert_eq!((a0..a1).contains(&x), brute_step(&dda, x, edge).is_some());
            }
        }
    }
}

/// §2.4: the floor is honest also at a negative extent; the DDA is exactly ⌊k·D/N⌋.
#[test]
fn dda_floor_is_honest() {
    let dda = Dda {
        base: 0,
        d: -300,
        n: 4,
    };
    let got: Vec<i64> = (0..=4).map(|k| dda.at(k)).collect();
    assert_eq!(got, [0, -75, -150, -225, -300]);
    let dda = Dda {
        base: 10,
        d: -7,
        n: 3,
    };
    // ⌊−7/3⌋ = −3, ⌊−14/3⌋ = −5.
    assert_eq!((dda.at(1), dda.at(2)), (7, 5));
    assert_eq!(ceil_div(-7, 2), -3);
}

/// The branches the random tests draw from.
const BRANCHES: [Branch; 4] = [Branch::Mono, Branch::Color, Branch::Frac, Branch::Composite];

//
//
fn along_by_table(p: &Placement, branch: Branch) -> Edge {
    let landscape = p.orientation == Orientation::Landscape;
    let (along, _) = p.axes();
    let on_centre = |k: i64| along.at(k).rem_euclid(256) == 128;
    if p.context == Context::Centres && (on_centre(0) || on_centre(along.n)) {
        return Edge::Low;
    }
    match branch {
        Branch::Mono => Edge::Low,
        Branch::Color => Edge::High,
        Branch::Frac if landscape => Edge::Low,
        Branch::Frac => Edge::High,
        Branch::Composite if landscape => Edge::High,
        Branch::Composite => Edge::Low,
    }
}

/// Placement pixels by brute force: for each pixel of the page — the sample whose intervals on both
/// axes contain the centre (by `Dda::at`, without `step_at` and `cells`).
fn brute_ortho(p: &Placement, page: &PixelRect) -> Vec<(i32, i32, u32, u32)> {
    let (along, across) = p.axes();
    let mut out = Vec::new();
    for y in page.y0..page.y1 {
        for x in page.x0..page.x1 {
            let (a, c) = match p.orientation {
                Orientation::Landscape => (i64::from(y), i64::from(x)),
                _ => (i64::from(x), i64::from(y)),
            };
            if let (Some(i), Some(j)) = (
                brute_step(&along, a, p.along),
                brute_step(&across, c, Edge::Low),
            ) {
                out.push((x, y, i as u32, j as u32));
            }
        }
    }
    out.sort();
    out
}

fn spans_of(p: &Placement, page: &PixelRect) -> Vec<(i32, i32, u32, u32)> {
    let mut out = Vec::new();
    for j in 0..p.height {
        p.row_spans(j, page, u64::MAX, |y, x0, x1, i| {
            for x in x0..x1 {
                out.push((x, y, i, j));
            }
        })
        .unwrap();
    }
    out.sort();
    out
}

fn random_ctm(rng: &mut Rng, skew: bool) -> [f32; 6] {
    let v =
        |rng: &mut Rng, lo: i64, hi: i64, den: i64| (rng.range(lo, hi) as f64 / den as f64) as f32;
    let (a, b, c, d) = if skew {
        (
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
            v(rng, -40, 40, 8),
        )
    } else if rng.next().is_multiple_of(2) {
        (v(rng, -48, 48, 8), 0.0, 0.0, v(rng, -48, 48, 8))
    } else {
        (0.0, v(rng, -48, 48, 8), v(rng, -48, 48, 8), 0.0)
    };
    [a, b, c, d, v(rng, -64, 128, 16), v(rng, -64, 128, 16)]
}

#[test]
fn ortho_spans_match_brute_force() {
    let mut rng = Rng(0xD0_17);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    let mut checked = 0;
    for _ in 0..3000 {
        let ctm = random_ctm(&mut rng, false);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = BRANCHES[(rng.next() % 4) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let p = Placement::new(&ctm, w, h, branch, kind, Context::Page, &Rules::default());
        if p.orientation == Orientation::Skew {
            continue;
        }
        checked += 1;
        assert_eq!(p.along, along_by_table(&p, branch), "{ctm:?} {branch:?}");
        assert_eq!(
            spans_of(&p, &page),
            brute_ortho(&p, &page),
            "{ctm:?} {w}×{h} {branch:?}"
        );
        // All painted pixels are inside bounds().
        let b = p.bounds();
        for (x, y, _, _) in spans_of(&p, &page) {
            assert!(x >= b.x0 && x < b.x1 && y >= b.y0 && y < b.y1);
        }
    }
    assert!(checked > 2500);
}

/// Shift of the placement by an integer number of pixels: the placement samples with the shift
/// are the same as without it, offset by (dx, dy), for straight and slanted placements, and far
/// from the origin (|X| ≥ 2¹⁶).
#[test]
fn offset_shifts_placement_exactly() {
    let mut rng = Rng(0x5149);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    let mut slanted = 0;
    for n in 0..600 {
        let ctm = random_ctm(&mut rng, n % 3 == 0);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = BRANCHES[(rng.next() % 4) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let p = Placement::new(&ctm, w, h, branch, kind, Context::Page, &Rules::default());
        let want = spans_of(&p, &page);
        // A slanted sample of `Composite` holds the centres moved by 1/256 to the right that lie
        // in its parallelogram of any other branch, whose origin is not moved.
        if p.orientation == Orientation::Skew && branch == Branch::Composite {
            let rules = Rules::default();
            let plates = Placement::new(&ctm, w, h, Branch::Color, kind, Context::Page, &rules);
            let mut by_hand = Vec::new();
            for (j, i) in (0..h).flat_map(|j| (0..w).map(move |i| (j, i))) {
                let quad = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)]
                    .map(|(i, j)| plates.corner(i, j));
                for (y, x) in
                    (page.y0..page.y1).flat_map(|y| (page.x0..page.x1).map(move |x| (y, x)))
                {
                    let at = (256 * i128::from(x) + 129, 256 * i128::from(y) + 128);
                    if brute_inside(&quad, at.0, at.1) {
                        by_hand.push((x, y, i, j));
                    }
                }
            }
            by_hand.sort();
            assert_eq!(want, by_hand, "{ctm:?} {w}×{h}");
            slanted += 1;
        }
        for (dx, dy) in [(3, -5), (70_001, 90_003)] {
            let q = p.clone().with_offset(dx, dy);
            let seen = PixelRect {
                x0: page.x0 + dx,
                y0: page.y0 + dy,
                x1: page.x1 + dx,
                y1: page.y1 + dy,
            };
            let got: Vec<_> = spans_of(&q, &seen)
                .into_iter()
                .map(|(x, y, i, j)| (x - dx, y - dy, i, j))
                .collect();
            assert_eq!(got, want, "{ctm:?} {w}×{h} ({dx}, {dy})");
            let (b, c) = (p.bounds(), q.bounds());
            assert_eq!(
                (c.x0 - dx, c.y0 - dy, c.x1 - dx, c.y1 - dy),
                (b.x0, b.y0, b.x1, b.y1)
            );
        }
    }
    assert!(slanted > 20, "{slanted}");
}

/// A parallelogram pixel by brute force (§2.6): the centre (xc, yc) with y_min ≤ yc < y_max inside
/// the closed parallelogram p0 + s·a + t·b (s, t ∈ [0, 1]) and stays inside when shifted right by
/// an infinitesimal — that is X_l ≤ xc < X_r. Exact in integers.
fn brute_inside(quad: &[(i64, i64); 4], xc: i128, yc: i128) -> bool {
    let p0 = (i128::from(quad[0].0), i128::from(quad[0].1));
    let a = (i128::from(quad[1].0) - p0.0, i128::from(quad[1].1) - p0.1);
    let b = (i128::from(quad[3].0) - p0.0, i128::from(quad[3].1) - p0.1);
    let det = a.0 * b.1 - a.1 * b.0;
    if det == 0 {
        return false;
    }
    let ys = quad.iter().map(|p| i128::from(p.1));
    let (ymin, ymax) = (ys.clone().min().unwrap(), ys.max().unwrap());
    if !(ymin <= yc && yc < ymax) {
        return false;
    }
    let sg = det.signum();
    let (dx, dy) = (xc - p0.0, yc - p0.1);
    let s = (dx * b.1 - dy * b.0) * sg;
    let t = (a.0 * dy - a.1 * dx) * sg;
    let (ds, dt) = (b.1 * sg, -a.1 * sg);
    let full = det.abs();
    let lower = |v: i128, dv: i128| v > 0 || (v == 0 && dv >= 0);
    let upper = |v: i128, dv: i128| v < full || (v == full && dv <= 0);
    lower(s, ds) && upper(s, ds) && lower(t, dt) && upper(t, dt)
}

#[test]
fn parallelograms_match_brute_force() {
    let mut rng = Rng(0xFA11_0717);
    let page = PixelRect {
        x0: -6,
        y0: -6,
        x1: 12,
        y1: 12,
    };
    for case in 0..6000 {
        // Corners on the 1/256 grid and on multiples of 128 (centres) — to catch ties.
        let grid = if case % 2 == 0 { 1 } else { 128 };
        let p0 = (
            rng.range(-512, 1536) / grid * grid,
            rng.range(-512, 1536) / grid * grid,
        );
        let a = (
            rng.range(-900, 900) / grid * grid,
            rng.range(-900, 900) / grid * grid,
        );
        let b = (
            rng.range(-900, 900) / grid * grid,
            rng.range(-900, 900) / grid * grid,
        );
        let quad = [
            p0,
            (p0.0 + a.0, p0.1 + a.1),
            (p0.0 + a.0 + b.0, p0.1 + a.1 + b.1),
            (p0.0 + b.0, p0.1 + b.1),
        ];
        let mut got = Vec::new();
        parallelogram(&quad, &page, |y, x0, x1| {
            for x in x0..x1 {
                got.push((x, y));
            }
        });
        got.sort();
        let mut want = Vec::new();
        for y in page.y0..page.y1 {
            for x in page.x0..page.x1 {
                if brute_inside(&quad, 256 * i128::from(x) + 128, 256 * i128::from(y) + 128) {
                    want.push((x, y));
                }
            }
        }
        want.sort();
        // For a degenerate one (area 0) brute force is empty; the trapezoid rule too.
        assert_eq!(got, want, "{quad:?}");
    }
}

/// Neighbouring slant parallelograms share their sides exactly: each pixel gets at most one sample
/// (§2.6).
#[test]
fn skew_samples_do_not_overlap() {
    let mut rng = Rng(0x5_1717);
    let page = PixelRect {
        x0: -16,
        y0: -16,
        x1: 32,
        y1: 32,
    };
    for _ in 0..400 {
        let ctm = random_ctm(&mut rng, true);
        let (w, h) = (rng.range(1, 6) as u32, rng.range(1, 6) as u32);
        let p = Placement::new(
            &ctm,
            w,
            h,
            Branch::Mono,
            Kind::Image,
            Context::Page,
            &Rules::default(),
        );
        let all = spans_of(&p, &page);
        let mut pixels: Vec<(i32, i32)> = all.iter().map(|q| (q.0, q.1)).collect();
        pixels.dedup();
        assert_eq!(pixels.len(), all.len(), "{ctm:?} {w}×{h}");
    }
}

// ---------------------------------------------------------------- cases of §9

/// The CTM of one `cm` on the page base matrix (§2.1): [s 0 0 −s 0 Hpx] in float32, s =
/// f32(ppi/72), Hpx = ⌊H·ppi/72 + 0.5⌋ (H in float32); CTM = (f32(a·s), f32(−b·s), f32(c·s),
/// f32(−d·s), f32(e·s), f32(−f·s + Hpx)), a…f — float32.
fn page_ctm(cm: [f64; 6], height: f64, ppi: f64) -> [f32; 6] {
    let s = f64::from((ppi / 72.0) as f32);
    let hpx = (f64::from(height as f32) * ppi / 72.0 + 0.5).floor();
    let [a, b, c, d, e, f] = cm.map(|v| f64::from(v as f32));
    [
        (a * s) as f32,
        (-b * s) as f32,
        (c * s) as f32,
        (-d * s) as f32,
        (e * s) as f32,
        (-f * s + hpx) as f32,
    ]
}

fn pixels(side: f64, ppi: f64) -> i32 {
    (f64::from(side as f32) * ppi / 72.0 + 0.5).floor() as i32
}

/// cm 'rotation α, scale s, shift (tx ty)' (§9, 'How to read').
fn rot(deg: f64, s: f64, tx: f64, ty: f64) -> [f64; 6] {
    let (sin, cos) = deg.to_radians().sin_cos();
    [s * cos, s * sin, -s * sin, s * cos, tx, ty]
}

/// The `/Mask` of the case: width, height, bits by rows (1 masks out), `/Decode [1 0]`.
struct MaskOf {
    w: u32,
    h: u32,
    bits: &'static str,
    inverted: bool,
}

/// A §9 case: an image w × h, the plate value at each sample by rows (`plate`), the branch, the
/// kind, cm, the page, ppi, the expected 'x… y…: rows'.
struct Case {
    id: &'static str,
    w: u32,
    h: u32,
    plate: &'static [u8],
    branch: Branch,
    kind: Kind,
    cm: [f64; 6],
    page: (f64, f64),
    ppi: f64,
    mask: Option<MaskOf>,
    expect: &'static str,
}

const G: Branch = Branch::Mono;
const C: Branch = Branch::Color;
const F: Branch = Branch::Frac;
const I: Kind = Kind::Image;
const S: Kind = Kind::Stencil;

#[allow(clippy::too_many_arguments)]
fn case(
    id: &'static str,
    w: u32,
    h: u32,
    plate: &'static [u8],
    branch: Branch,
    kind: Kind,
    cm: [f64; 6],
    page: (f64, f64),
    expect: &'static str,
) -> Case {
    Case {
        id,
        w,
        h,
        plate,
        branch,
        kind,
        cm,
        page,
        ppi: 72.0,
        mask: None,
        expect,
    }
}

/// A range '0–3' or '5'.
fn range(text: &str) -> (i32, i32) {
    match text.split_once('–') {
        Some((a, b)) => (a.parse().unwrap(), b.parse().unwrap()),
        None => {
            let v = text.parse().unwrap();
            (v, v)
        }
    }
}

/// The expected plate of the page: 'x0–1 y0–1: DF 9F / 5F 1F' or 'empty'.
fn expected(text: &str, width: i32, height: i32) -> Vec<u8> {
    let mut plate = vec![0u8; (width * height) as usize];
    if text == "пусто" {
        return plate;
    }
    let (head, rows) = text.split_once(": ").unwrap();
    let (xs, ys) = head.split_once(' ').unwrap();
    let ((x0, _), (y0, _)) = (range(&xs[1..]), range(&ys[1..]));
    for (dy, row) in rows.split(" / ").enumerate() {
        for (dx, token) in row.split(' ').enumerate() {
            let v = if token == ".." {
                0
            } else {
                u8::from_str_radix(token, 16).unwrap()
            };
            plate[((y0 + dy as i32) * width + x0 + dx as i32) as usize] = v;
        }
    }
    plate
}

/// The plate of our placement: a pixel takes the value of its sample; for `/Mask` — if the mask
/// sample at its centre opens it (§5.2).
fn rendered(c: &Case, rules: &Rules) -> Vec<u8> {
    let (width, height) = (pixels(c.page.0, c.ppi), pixels(c.page.1, c.ppi));
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: width,
        y1: height,
    };
    let ctm = page_ctm(c.cm, c.page.1, c.ppi);
    let mut open = vec![true; (width * height) as usize];
    if let Some(m) = &c.mask {
        open.fill(false);
        let bits: Vec<bool> = m
            .bits
            .chars()
            .filter(|ch| *ch != '/')
            .map(|ch| ch == '1')
            .collect();
        let p = Placement::new(
            &ctm,
            m.w,
            m.h,
            Branch::Mono,
            Kind::Mask {
                width: c.w,
                height: c.h,
            },
            Context::Page,
            rules,
        );
        for j in 0..m.h {
            p.row_spans(j, &page, u64::MAX, |y, x0, x1, i| {
                let closed = bits[(j * m.w + i) as usize] != m.inverted;
                for x in x0..x1 {
                    open[(y * width + x) as usize] = !closed;
                }
            })
            .unwrap();
        }
    }
    let p = Placement::new(&ctm, c.w, c.h, c.branch, c.kind, Context::Page, rules);
    let mut plate = vec![0u8; (width * height) as usize];
    for j in 0..c.h {
        p.row_spans(j, &page, u64::MAX, |y, x0, x1, i| {
            for x in x0..x1 {
                let at = (y * width + x) as usize;
                if open[at] {
                    plate[at] = c.plate[(j * c.w + i) as usize];
                }
            }
        })
        .unwrap();
    }
    plate
}

/// The §9 cases of groups A, B, R and the masks M8–M12 (plate values — 255 − v for gray, v for CMYK
/// and colourants, FF for a painted mask sample).
fn cases() -> Vec<Case> {
    let gray2 = &[0xBF, 0x3F];
    let k2 = &[0x40, 0xC0];
    let r2 = [2.0, 0.0, 0.0, 1.0, 0.5, 0.0];
    let land = [0.0, -2.0, 1.0, 0.0, 0.0, 2.5];
    let quad = &[0xDF, 0x9F, 0x5F, 0x1F];
    let mut all = vec![
        case("A1", 2, 1, gray2, G, I, r2, (3.0, 1.0), "x0–1 y0: BF 3F"),
        case("A2", 2, 1, k2, C, I, r2, (3.0, 1.0), "x1–2 y0: 40 C0"),
        case("A3", 2, 1, gray2, F, I, r2, (3.0, 1.0), "x1–2 y0: BF 3F"),
        case(
            "A4",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            r2,
            (3.0, 1.0),
            "x1–2 y0: 3F BF",
        ),
        case("A5", 2, 1, &[0xFF, 0x00], G, I, r2, (3.0, 1.0), "x0 y0: FF"),
        case("A6", 2, 1, &[0x00, 0xFF], G, S, r2, (3.0, 1.0), "x1 y0: FF"),
        case(
            "A7",
            2,
            1,
            &[0xBB, 0x33],
            G,
            I,
            r2,
            (3.0, 1.0),
            "x0–1 y0: BB 33",
        ),
        case(
            "A8",
            2,
            1,
            &[0x32, 0x82],
            G,
            I,
            r2,
            (3.0, 1.0),
            "x0–1 y0: 32 82",
        ),
        case("A9", 2, 1, k2, G, I, r2, (3.0, 1.0), "x0–1 y0: 40 C0"),
        case("A10", 2, 1, k2, C, I, r2, (3.0, 1.0), "x1–2 y0: 40 C0"),
        case("A11", 2, 1, gray2, G, I, r2, (3.0, 1.0), "x0–1 y0: BF 3F"),
        case(
            "A12",
            2,
            1,
            gray2,
            G,
            I,
            land,
            (1.0, 3.0),
            "x0 y0–1: BF / 3F",
        ),
        case("A13", 2, 1, k2, C, I, land, (1.0, 3.0), "x0 y1–2: 40 / C0"),
        case(
            "A14",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            land,
            (1.0, 3.0),
            "x0 y0–1: 3F / BF",
        ),
        case(
            "A15",
            1,
            2,
            gray2,
            G,
            I,
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.5],
            (1.0, 3.0),
            "x0 y0–1: BF / 3F",
        ),
        case(
            "A16",
            1,
            2,
            k2,
            C,
            I,
            [1.0, 0.0, 0.0, 2.0, 0.0, 0.5],
            (1.0, 3.0),
            "x0 y0–1: 40 / C0",
        ),
        case(
            "A17",
            1,
            2,
            gray2,
            G,
            I,
            [1.0, 0.0, 0.0, -2.0, 0.0, 2.5],
            (1.0, 3.0),
            "x0 y0–1: 3F / BF",
        ),
        case(
            "A18",
            2,
            1,
            gray2,
            G,
            I,
            [-2.0, 0.0, 0.0, 1.0, 2.5, 0.0],
            (3.0, 1.0),
            "x0–1 y0: 3F BF",
        ),
        case(
            "A19",
            2,
            1,
            k2,
            C,
            I,
            [-2.0, 0.0, 0.0, 1.0, 2.5, 0.0],
            (3.0, 1.0),
            "x1–2 y0: C0 40",
        ),
        case(
            "A20",
            4,
            1,
            &[0xEF, 0xAF, 0x6F, 0x2F],
            G,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.5, 0.0],
            (5.0, 1.0),
            "x0–3 y0: EF AF 6F 2F",
        ),
        case(
            "A21",
            4,
            1,
            &[0x10, 0x50, 0x90, 0xD0],
            C,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.5, 0.0],
            (5.0, 1.0),
            "x1–4 y0: 10 50 90 D0",
        ),
        case(
            "A22",
            4,
            1,
            &[0xEF, 0xAF, 0x6F, 0x2F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: AF 2F",
        ),
        case(
            "A23",
            4,
            1,
            &[0x10, 0x50, 0x90, 0xD0],
            C,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: 10 90",
        ),
        case(
            "A24",
            6,
            1,
            &[0xEF, 0xCF, 0xAF, 0x8F, 0x6F, 0x4F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: CF 6F",
        ),
        case(
            "A25",
            2,
            1,
            gray2,
            G,
            I,
            [6.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (6.0, 1.0),
            "x0–5 y0: BF BF BF 3F 3F 3F",
        ),
        case(
            "A26",
            3,
            1,
            &[0xDF, 0x7F, 0x1F],
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (2.0, 1.0),
            "x0–1 y0: DF 1F",
        ),
        case(
            "A27",
            3,
            1,
            &[0xDF, 0x7F, 0x1F],
            G,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (4.0, 1.0),
            "x0–3 y0: DF 7F 7F 1F",
        ),
        case(
            "A28",
            3,
            1,
            &[0x20, 0x80, 0xE0],
            C,
            I,
            [4.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            (4.0, 1.0),
            "x0–3 y0: 20 80 80 E0",
        ),
        Case {
            ppi: 300.0,
            ..case(
                "A29",
                1,
                2,
                gray2,
                G,
                I,
                [1.0, 0.0, 0.0, 2.0, 0.0, 0.0],
                (1.0, 14.0),
                "x0–3 y50–57: BF BF BF BF / BF BF BF BF / BF BF BF BF / BF BF BF BF / 3F 3F 3F 3F / 3F 3F 3F 3F / 3F 3F 3F 3F / 3F 3F 3F 3F",
            )
        },
        case(
            "A30",
            1,
            1,
            &[0xFF],
            G,
            I,
            [1.4, 0.0, 0.0, 1.0, 0.3, 0.0],
            (3.0, 1.0),
            "x0–1 y0: FF FF",
        ),
        case(
            "A31",
            2,
            1,
            gray2,
            G,
            I,
            [2.0, 0.0, 0.0, 1.0, -0.5, 0.0],
            (2.0, 1.0),
            "x0 y0: 3F",
        ),
        case(
            "A32",
            2,
            1,
            gray2,
            G,
            I,
            [2.0078125, 0.0, 0.0, 1.0, 0.5, 0.0],
            (3.0, 1.0),
            "x0–2 y0: BF BF 3F",
        ),
        case(
            "B1",
            1,
            1,
            &[0xFF],
            G,
            I,
            [0.4, 0.0, 0.0, 0.4, 0.1, 0.1],
            (2.0, 2.0),
            "x0 y1: FF",
        ),
        case(
            "B2",
            2,
            1,
            &[0xFF, 0xFF],
            G,
            I,
            [0.4, 0.0, 0.0, 0.4, 0.1, 0.1],
            (2.0, 2.0),
            "пусто",
        ),
        case(
            "B3",
            1,
            1,
            &[0xFF],
            G,
            S,
            [0.3, 0.0, 0.0, 0.3, 0.6, 0.6],
            (2.0, 2.0),
            "x0 y1: FF",
        ),
        case(
            "B4",
            1,
            4,
            &[0xFF; 4],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "x1 y0–3: FF / FF / FF / FF",
        ),
        case(
            "B5",
            1,
            4,
            &[0xFF; 4],
            G,
            I,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "x1 y0–3: FF / FF / FF / FF",
        ),
        case(
            "B6",
            2,
            4,
            &[0xFF; 8],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.7, 0.0],
            (3.0, 4.0),
            "пусто",
        ),
        case(
            "B7",
            1,
            1,
            &[0xFF],
            G,
            S,
            [1.2, 0.0, 0.0, 1.2, 0.6, 0.6],
            (3.0, 3.0),
            "x0–1 y1–2: FF FF / FF FF",
        ),
        case(
            "B8",
            1,
            1,
            &[0xFF],
            G,
            I,
            [1.2, 0.0, 0.0, 1.2, 0.6, 0.6],
            (3.0, 3.0),
            "x1 y1: FF",
        ),
        case(
            "B9",
            4,
            1,
            &[0xFF; 4],
            G,
            S,
            [4.0, 0.0, 0.0, 0.1, 0.0, 1.45],
            (4.0, 3.0),
            "x0–3 y1: FF FF FF FF",
        ),
        case(
            "B10",
            4,
            1,
            &[0xFF; 4],
            G,
            I,
            [4.0, 0.0, 0.0, 0.1, 0.0, 1.45],
            (4.0, 3.0),
            "x0–3 y1: FF FF FF FF",
        ),
        case(
            "B11",
            3,
            3,
            &[0xFF; 9],
            G,
            S,
            [3.0, 0.0, 0.0, 3.0, -0.5, -0.5],
            (3.0, 3.0),
            "x0–1 y0–2: FF FF / FF FF / FF FF",
        ),
        case(
            "B12",
            1,
            1,
            &[0xFF],
            G,
            S,
            [0.0, 0.3, -0.3, 0.0, 1.9, 0.6],
            (3.0, 2.0),
            "x1 y1: FF",
        ),
        case(
            "B13",
            1,
            4,
            &[0xFF; 4],
            G,
            S,
            [0.2, 0.0, 0.0, 4.0, 1.85, 0.0],
            (4.0, 4.0),
            "x1–2 y0–3: FF FF / FF FF / FF FF / FF FF",
        ),
        Case {
            mask: Some(MaskOf {
                w: 1,
                h: 4,
                bits: "0000",
                inverted: false,
            }),
            ..case(
                "B14",
                1,
                4,
                &[0xFF; 4],
                G,
                I,
                [0.2, 0.0, 0.0, 4.0, 1.85, 0.0],
                (4.0, 4.0),
                "x1 y0–3: FF / FF / FF / FF",
            )
        },
        case(
            "R1",
            2,
            2,
            quad,
            G,
            I,
            [0.0, 2.0, -2.0, 0.0, 2.0, 0.0],
            (2.0, 2.0),
            "x0–1 y0–1: 9F 1F / DF 5F",
        ),
        case(
            "R2",
            2,
            2,
            quad,
            G,
            I,
            [-2.0, 0.0, 0.0, -2.0, 2.0, 2.0],
            (2.0, 2.0),
            "x0–1 y0–1: 1F 5F / 9F DF",
        ),
        case(
            "R3",
            2,
            2,
            quad,
            G,
            I,
            [0.0, -2.0, 2.0, 0.0, 0.0, 2.0],
            (2.0, 2.0),
            "x0–1 y0–1: 5F DF / 1F 9F",
        ),
        case(
            "R4",
            2,
            2,
            quad,
            G,
            I,
            rot(0.001, 2.0, 0.5, 0.5),
            (3.0, 3.0),
            "x0–1 y0–1: DF 9F / 5F 1F",
        ),
        case(
            "R5",
            2,
            2,
            quad,
            G,
            I,
            rot(1.0, 2.0, 0.5, 0.5),
            (3.0, 3.0),
            "x0–1 y0–1: DF 9F / 5F 1F",
        ),
        case(
            "R6",
            2,
            2,
            quad,
            G,
            I,
            rot(30.0, 2.0, 1.5, 0.2),
            (4.0, 4.0),
            "x1–2 y1–3: 9F .. / DF 1F / 5F ..",
        ),
        case(
            "R7",
            2,
            2,
            &[0x20, 0x60, 0xA0, 0xE0],
            C,
            I,
            rot(45.0, 2.0, 2.0, 0.0),
            (4.0, 3.0),
            "x1–2 y1–2: 20 E0 / A0 ..",
        ),
        case(
            "R8",
            2,
            2,
            quad,
            G,
            I,
            [2.0, 0.0, 1.0, 2.0, 0.0, 0.0],
            (3.0, 2.0),
            "x0–2 y0–1: .. DF 9F / 5F 1F ..",
        ),
        case(
            "R9",
            2,
            1,
            &[0x3F, 0xBF],
            F,
            I,
            [2.0, 0.0, 0.5, 1.0, 0.5, 0.0],
            (3.0, 1.0),
            "x1–2 y0: 3F BF",
        ),
        case(
            "R10",
            3,
            3,
            &[0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF, 0, 0xFF],
            G,
            S,
            rot(30.0, 3.0, 1.5, 0.0),
            (4.0, 4.0),
            "x0–3 y0–3: .. .. FF .. / FF .. .. .. / .. .. .. FF / .. FF .. ..",
        ),
        case(
            "R11",
            2,
            2,
            quad,
            G,
            I,
            rot(89.999, 2.0, 2.0, 0.0),
            (2.0, 2.0),
            "x0–1 y0–1: 9F 1F / DF 5F",
        ),
        case(
            "R12",
            2,
            2,
            quad,
            G,
            I,
            [0.0, 2.0, 2.0, 0.0, 0.0, 0.0],
            (2.0, 2.0),
            "x0–1 y0–1: 1F 9F / 5F DF",
        ),
    ];
    let k22 = &[0x40, 0x80, 0xC0, 0xFF];
    let m4 = [4.0, 0.0, 0.0, 4.0, 0.0, 0.0];
    let with_mask = |c: Case, w, h, bits, inverted| Case {
        mask: Some(MaskOf {
            w,
            h,
            bits,
            inverted,
        }),
        ..c
    };
    all.push(with_mask(
        case(
            "M8",
            2,
            2,
            k22,
            C,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: 40 .. .. 80 / .. 40 80 .. / C0 .. .. FF / .. C0 FF ..",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        false,
    ));
    all.push(with_mask(
        case(
            "M9",
            2,
            2,
            k22,
            C,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: .. 40 80 .. / 40 .. .. 80 / .. C0 FF .. / C0 .. .. FF",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        true,
    ));
    let m10: &'static [u8] = &[
        0xFF, 0xF5, 0xEB, 0xE1, 0xD7, 0xCD, 0xC3, 0xB9, 0xAF, 0xA5, 0x9B, 0x91, 0x87, 0x7D, 0x73,
        0x69,
    ];
    all.push(with_mask(
        case(
            "M10",
            4,
            4,
            m10,
            G,
            I,
            m4,
            (4.0, 4.0),
            "x0–3 y0–3: FF F5 .. .. / D7 CD .. .. / .. .. 9B 91 / .. .. 73 69",
        ),
        2,
        2,
        "01/10",
        false,
    ));
    all.push(with_mask(
        case(
            "M11",
            2,
            2,
            k22,
            C,
            I,
            [0.0, 4.0, -4.0, 0.0, 4.0, 0.0],
            (4.0, 4.0),
            "x0–3 y0–3: 80 .. FF .. / .. 80 .. FF / .. 40 .. C0 / 40 .. C0 ..",
        ),
        4,
        4,
        "0110/1001/0110/1001",
        false,
    ));
    all.push(with_mask(
        case("M12", 2, 1, k2, C, I, r2, (3.0, 1.0), "пусто"),
        4,
        1,
        "0110",
        false,
    ));
    // The float32 chain of the `/Mask` matrix (§5.2): gray 1×1 with a 7×1 mask '0101010' on [s 0 0
    // 2 e 0], s = k/512 pt — where the chain and the exact mask matrix put different samples on a
    // pixel. The expectation is a gs 10.08.0 measurement.
    //
    for (id, k, e, page, expect) in [
        ("F1", 339, 0.125, 2.0, "x0–1 y0–1: .. .. / .. .."),
        ("F2", 769, 0.0, 3.0, "x0–2 y0–1: FF FF .. / FF FF .."),
        ("F3", 899, 0.25, 4.0, "x0–3 y0–1: .. FF .. .. / .. FF .. .."),
        (
            "F4",
            1153,
            0.25,
            4.0,
            "x0–3 y0–1: FF .. FF .. / FF .. FF ..",
        ),
        (
            "F5",
            1357,
            0.125,
            4.0,
            "x0–3 y0–1: FF .. FF .. / FF .. FF ..",
        ),
        ("F6", 601, 0.0, 3.0, "x0–2 y0–1: FF .. .. / FF .. .."),
    ] {
        let cm = [f64::from(k) / 512.0, 0.0, 0.0, 2.0, e, 0.0];
        all.push(with_mask(
            case(id, 1, 1, &[0xFF], G, I, cm, (page, 2.0), expect),
            7,
            1,
            "0101010",
            false,
        ));
    }
    all
}

/// Cases that diverge from §9 under the rules `rules`.
fn failures(rules: &Rules) -> Vec<String> {
    let mut out = Vec::new();
    for c in cases() {
        let (width, height) = (pixels(c.page.0, c.ppi), pixels(c.page.1, c.ppi));
        if rendered(&c, rules) != expected(c.expect, width, height) {
            out.push(c.id.to_string());
        }
    }
    out
}

/// §9 A, B, R, M8–M12: pixels and samples — as in gs.
#[test]
fn section_9_geometry_cases_match_ghostscript() {
    let mut report = Vec::new();
    for c in cases() {
        let (width, height) = (pixels(c.page.0, c.ppi), pixels(c.page.1, c.ppi));
        let got = rendered(&c, &Rules::default());
        let want = expected(c.expect, width, height);
        if got != want {
            report.push(format!("{}: {:02X?} ≠ {:02X?}", c.id, got, want));
        }
    }
    assert!(report.is_empty(), "{}", report.join("\n"));
}

/// A2: a rule rollback fails at least one §9 case that catches it.
#[test]
fn geometry_rollbacks_fail_their_cases() {
    let off = |f: fn(&mut Rules)| {
        let mut rules = Rules::default();
        f(&mut rules);
        failures(&rules)
    };
    let branches = off(|r| r.branches = false);
    for id in ["A2", "A3", "A4", "A10", "A13", "A19", "A21", "A23", "M12"] {
        assert!(
            branches.contains(&id.to_string()),
            "branches: {id} ∉ {branches:?}"
        );
    }
    let shift = off(|r| r.shift = false);
    for id in ["B1", "B5"] {
        assert!(shift.contains(&id.to_string()), "shift: {id} ∉ {shift:?}");
    }
    // B3 and B4 do not catch the fitting: without it the shift to 1 sample puts the middle in the
    // same pixel.
    let fit = off(|r| r.grid_fit = false);
    for id in ["B7", "B13"] {
        assert!(fit.contains(&id.to_string()), "fitting: {id} ∉ {fit:?}");
    }
    // B14 does not catch the mask rollback: the image itself masks out one column too. The §5.2
    // rule ('the same thin strip paints 2 columns as ImageMask and 1 column as /Mask') is on the
    // strip mask B13 itself: with the rollback it masks out 2 columns.
    let columns = |rules: &Rules| {
        let p = Placement::new(
            &page_ctm([0.2, 0.0, 0.0, 4.0, 1.85, 0.0], 4.0, 72.0),
            1,
            4,
            Branch::Mono,
            Kind::Mask {
                width: 1,
                height: 4,
            },
            Context::Page,
            rules,
        );
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: 4,
            y1: 4,
        };
        let mut xs = Vec::new();
        p.row_spans(0, &page, u64::MAX, |_, x0, x1, _| xs.extend(x0..x1))
            .unwrap();
        xs
    };
    assert_eq!(columns(&Rules::default()), [1]);
    let fitted = Rules {
        mask_unfitted: false,
        ..Rules::default()
    };
    assert_eq!(columns(&fitted), [1, 2]);
    // The float32 chain of the `/Mask` matrix: the exact matrix puts a neighbouring sample on the
    // pixel.
    let exact = off(|r| r.mask_f32 = false);
    for id in ["F2", "F3", "F4", "F5", "F6"] {
        assert!(
            exact.contains(&id.to_string()),
            "/Mask chain: {id} ∉ {exact:?}"
        );
    }
    // The pose and the row DDA are not distinguished by the §9 cases (R4, R11 are gray: a slant has
    // the same rule [a, b)); two tests below catch them.
    assert!(off(|r| r.orientation_by_extents = false).is_empty());
    assert!(off(|r| r.row_dda = false).is_empty());
}

/// §2.3: the pose is by the rounded extents. CMYK 2×1 A2 with the axes tilted by 2⁻¹⁶ (the shift e
/// is corrected so that M.tx = 0.5 exactly and the sample boundary is again at the centre of
/// pixel 1) gives Ry = Cx = 0 — portrait — and the same pixels as A2 (gs measurement: x1–2, the
/// rule (a, b] of the CMYK branch). The rollback 'by the matrix' turns it into a slant with
/// [·, ·).
#[test]
fn tiny_skew_is_still_portrait() {
    let a2 = cases().into_iter().find(|c| c.id == "A2").unwrap();
    let t = 1.0 / 65536.0;
    let c = Case {
        cm: [2.0, t, -t, 1.0, 0.5 + t, 0.0],
        ..a2
    };
    let p = Placement::new(
        &page_ctm(c.cm, 1.0, 72.0),
        2,
        1,
        c.branch,
        c.kind,
        Context::Page,
        &Rules::default(),
    );
    assert_eq!(
        (p.orientation, p.origin.0, p.m[1] != 0.0),
        (Orientation::Portrait, 128, true)
    );
    let want = expected(c.expect, 3, 1);
    assert_eq!(rendered(&c, &Rules::default()), want);
    let by_matrix = Rules {
        orientation_by_extents: false,
        ..Rules::default()
    };
    assert_ne!(rendered(&c, &by_matrix), want);
}

/// §2.4, §2.6: the row DDA starts from the row start — the side a = P(i+1, j) − P(i, j) does not
/// depend on j, the side b = P(i, j+1) − P(i, j) — on i ('b is the same for all samples of the
/// row'). The rollback 'common rounding over i and j' breaks this.
#[test]
fn row_dda_restarts_each_row() {
    let check = |rules: &Rules| {
        let mut rng = Rng(0xDDA_1717);
        let mut broken = 0;
        for _ in 0..500 {
            let ctm = random_ctm(&mut rng, true);
            let (w, h) = (rng.range(2, 7) as u32, rng.range(2, 7) as u32);
            let p = Placement::new(&ctm, w, h, Branch::Mono, Kind::Image, Context::Page, rules);
            let side = |i: u32, j: u32, di: u32, dj: u32| {
                let (a, b) = (p.corner(i, j), p.corner(i + di, j + dj));
                (b.0 - a.0, b.1 - a.1)
            };
            let ok = (0..w).all(|i| (0..h).all(|j| side(i, j, 1, 0) == side(i, 0, 1, 0)))
                && (0..w).all(|i| (0..h).all(|j| side(i, j, 0, 1) == side(0, j, 0, 1)));
            broken += usize::from(!ok);
        }
        broken
    };
    assert_eq!(check(&Rules::default()), 0);
    let joint = Rules {
        row_dda: false,
        ..Rules::default()
    };
    assert!(check(&joint) > 0);
}

/// The row corners by increment (`row_corners`) = `corner` by division on all cells of 10⁶ random
/// placements — slant, rotations, reflections, degenerate matrices, the row DDA and the common
/// rounding.
#[test]
fn row_corners_equal_corner_on_every_cell() {
    let mut rng = Rng(0x5137_0010);
    let joint = Rules {
        row_dda: false,
        ..Rules::default()
    };
    let mut cells = 0usize;
    for case in 0..1_000_000 {
        let mut ctm = random_ctm(&mut rng, case % 3 != 0);
        if case % 17 == 0 {
            // degenerate: the columns are proportional or zero
            ctm[2] = ctm[0] * 0.5;
            ctm[3] = ctm[1] * 0.5;
        }
        let (w, h) = (rng.range(1, 5) as u32, rng.range(1, 5) as u32);
        let rules = if case % 2 == 0 {
            Rules::default()
        } else {
            joint
        };
        let p = Placement::new(&ctm, w, h, Branch::Mono, Kind::Image, Context::Page, &rules);
        for j in 0..=h {
            let mut row = p.row_corners(j);
            for i in 0..=w {
                assert_eq!(row.corner(), p.corner(i, j), "case {case}: ({i}, {j})");
                row.advance();
                cells += 1;
            }
        }
    }
    assert!(cells > 10_000_000);
}

/// ⌊(a + k·b)/c⌋ by increment = by division: signs, large a and b, c from 1.
#[test]
fn floor_steps_equal_floor_div() {
    use super::place::{FloorSteps, floor_div};
    let mut rng = Rng(0x5137_0011);
    for case in 0..100_000 {
        let scale = [1i64, 300, 1 << 20, 1 << 40][case % 4];
        let a = i128::from(rng.range(-scale, scale)) * i128::from(rng.range(1, 3));
        let b = i128::from(rng.range(-scale, scale));
        let c = i128::from(rng.range(1, [1i64, 7, 1000, 1 << 30][case % 4 / 2 + case % 2]));
        let mut steps = FloorSteps::new(a, b, c);
        for k in 0..20i128 {
            assert_eq!(steps.value(), floor_div(a + k * b, c), "{a} {b} {c} {k}");
            steps.advance();
        }
    }
}

// ---------------------------------------------------------------- §4.1–4.3

fn placement(cm: [f64; 6], w: u32, h: u32, page_h: f64) -> Placement {
    Placement::new(
        &page_ctm(cm, page_h, 72.0),
        w,
        h,
        Branch::Mono,
        Kind::Image,
        Context::Page,
        &Rules::default(),
    )
}

/// §4.2: the width from the extent (I10, I11), the left edge — by the centre rule; landscape (I12);
/// beyond the page edge the geometry is kept (I13).
#[test]
fn interpolation_rectangles() {
    let rect = |cm, w, h, page_h| placement(cm, w, h, page_h).interpolates(true).unwrap().rect;
    let r = |x0, y0, x1, y1| PixelRect { x0, y0, x1, y1 };
    // I3: 2 → 3; I10: with a shift of 0.6 — columns 1…3; I11: 0.3…1.7 — one column.
    assert_eq!(
        rect([3.0, 0.0, 0.0, 1.0, 0.0, 0.0], 2, 1, 1.0),
        r(0, 0, 3, 1)
    );
    assert_eq!(
        rect([3.0, 0.0, 0.0, 1.0, 0.6, 0.0], 2, 1, 1.0),
        r(1, 0, 4, 1)
    );
    assert_eq!(
        rect([1.4, 0.0, 0.0, 1.0, 0.3, 0.0], 2, 1, 1.0),
        r(0, 0, 1, 1)
    );
    // I1: 8×8 with a shift of 1.3; I12 — landscape [0 8 −8 0 9.3 1.3]; I13 — beyond the left edge.
    assert_eq!(
        rect([8.0, 0.0, 0.0, 8.0, 1.3, 1.3], 2, 2, 10.0),
        r(1, 1, 9, 9)
    );
    let i12 = placement([0.0, 8.0, -8.0, 0.0, 9.3, 1.3], 2, 2, 10.0);
    assert_eq!(i12.orientation, Orientation::Landscape);
    assert_eq!(i12.interpolates(true).unwrap().rect, r(1, 1, 9, 9));
    assert_eq!(
        rect([8.0, 0.0, 0.0, 8.0, -3.3, 1.3], 2, 2, 10.0),
        r(-3, 1, 5, 9)
    );
    // The rollback 'from the edges' (A2) catches I11.
    let edges = Rules {
        interp_by_extent: false,
        ..Rules::default()
    };
    let i11 = Placement::new(
        &page_ctm([1.4, 0.0, 0.0, 1.0, 0.3, 0.0], 1.0, 72.0),
        2,
        1,
        Branch::Mono,
        Kind::Image,
        Context::Page,
        &edges,
    );
    assert_eq!(i11.interpolation().unwrap().rect, r(0, 0, 2, 1));
}

/// §4.1: 1:1 on both axes (I2), 1×1 (I6), slant (I4) — without interpolation; 1:1 on one axis —
/// with it (I18); reduction — also (I9). The reduction flag at the boundary Wout = w.
#[test]
fn interpolation_switch_and_shrink_flag() {
    assert!(
        placement([2.0, 0.0, 0.0, 2.0, 0.0, 0.0], 2, 2, 2.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([3.0, 0.0, 0.0, 3.0, 0.0, 0.0], 1, 1, 3.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([4.0, 0.0, 1.0, 4.0, 0.0, 0.0], 2, 2, 4.0)
            .interpolates(true)
            .is_none()
    );
    assert!(
        placement([3.0, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
            .interpolates(false)
            .is_none()
    );
    let i18 = placement([3.0, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
        .interpolates(true)
        .unwrap();
    assert_eq!((i18.wout, i18.hout), (3, 2));
    assert!(!i18.shrinks(), "Wout = w — not a reduction");
    let i9 = placement([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], 4, 1, 1.0)
        .interpolates(true)
        .unwrap();
    assert_eq!((i9.wout, i9.hout), (2, 1));
    assert!(i9.shrinks());
    // 1/256 less than w: 3 samples over 2.998 pixels — Wout = 3, not yet a reduction; at 2.99 —
    // Wout = 3 by the rounding (|Rx| + 127) >> 8; at 2.5 — 2, a reduction.
    for (scale, wout, shrinks) in [(3.0 - 1.0 / 512.0, 3, false), (2.49, 2, true)] {
        let p = placement([scale, 0.0, 0.0, 2.0, 0.0, 0.0], 3, 1, 2.0)
            .interpolates(true)
            .unwrap();
        assert_eq!((p.wout, p.shrinks()), (wout, shrinks), "{scale}");
    }
    // Pattern: on reduction — interpolation even without /Interpolate (§2.7).
    let pattern = Placement::new(
        &page_ctm([2.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0, 72.0),
        4,
        1,
        Branch::Mono,
        Kind::Image,
        Context::Pattern,
        &Rules::default(),
    );
    assert!(pattern.interpolates(false).is_some());
}

/// §4.3: smoothing enlargement of a mask at s₁ or s₂ > 2 — the boundary 2 and 2 ± 10⁻⁵, one axis.
#[test]
fn mask_upscale_switch() {
    let ctm = |sx: f64, sy: f64| page_ctm([sx, 0.0, 0.0, sy, 0.0, 0.0], 100.0, 72.0);
    assert!(!mask_upscale_on(&ctm(4.0, 2.0), 2, 1), "s = 2 — no");
    assert!(
        mask_upscale_on(&ctm(4.0 + 2e-5, 2.0), 2, 1),
        "2 + 10⁻⁵ — yes"
    );
    assert!(!mask_upscale_on(&ctm(4.0 - 2e-5, 2.0), 2, 1));
    assert!(mask_upscale_on(&ctm(1.0, 8.0), 2, 2), "one axis is enough");
    // I7 (8 over 2 samples — s = 4) and I8 (3 over 2 — 1.5).
    assert!(mask_upscale_on(&ctm(8.0, 8.0), 2, 2));
    assert!(!mask_upscale_on(&ctm(3.0, 1.0), 2, 1));
    // Slant: the length of the vector, not a matrix element.
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let tilted = page_ctm([4.2 * cos, 4.2 * sin, -sin, cos, 0.0, 0.0], 100.0, 72.0);
    assert!(mask_upscale_on(&tilted, 2, 1));
}

// ---------------------------------------------------------------- §4.4

/// Items 3–4: the sum of the integer output weights is close to 4096·r; the weights are computed
/// over the window with edge repeat; a constant input gives a constant output on enlargement.
#[test]
fn taps_sum_and_edges() {
    let rules = FilterRules::default();
    for (n, m) in [
        (2u32, 16u32),
        (5, 8),
        (16, 3),
        (9, 3),
        (300, 7),
        (3, 200),
        (1, 9),
    ] {
        for r in [1.0, 255.0 / 32760.0, 32760.0 / 255.0] {
            let taps = Taps::new(Axis { n, m }, r, 0..m, &rules, u64::MAX).unwrap();
            for i in 0..m {
                let sum: i64 = taps.of(i).iter().map(|t| i64::from(t.1)).sum();
                let exact = 4096.0 * r;
                // Error carry: the remainder e after the window is in (−3/2, 1/2] (truncation
                // towards zero for negatives, item 4).
                assert!(
                    (sum as f64 - exact).abs() < 1.5,
                    "{n}→{m} r {r} i {i}: {sum} against {exact}"
                );
                assert!(taps.of(i).iter().all(|t| t.0 < n));
                assert!(taps.of(i).windows(2).all(|w| w[0].0 < w[1].0));
            }
        }
    }
    // I23: the x axis 16 bits — a sum of 33 or 32 at an exact 31.88.
    let taps = Taps::new(Axis { n: 2, m: 4 }, 255.0 / 32760.0, 0..4, &rules, u64::MAX).unwrap();
    let sums: Vec<i32> = (0..4)
        .map(|i| taps.of(i).iter().map(|t| t.1).sum())
        .collect();
    assert!(sums.iter().all(|s| *s == 32 || *s == 33), "{sums:?}");
}

/// An input row only by [`Filter::columns`] (`push_window`) gives the same output as the whole
/// row; the columns are inside the row.
#[test]
fn window_row_equals_whole_row() {
    let mut rng = Rng(0x1717_5555);
    for _ in 0..300 {
        let spec = FilterSpec {
            x: Axis {
                n: rng.range(1, 60) as u32,
                m: rng.range(1, 60) as u32,
            },
            y: Axis {
                n: rng.range(1, 6) as u32,
                m: rng.range(1, 12) as u32,
            },
            components: rng.range(1, 4) as usize,
            depth: if rng.next().is_multiple_of(2) {
                Depth::Byte
            } else {
                Depth::Frac
            },
            target: if rng.next().is_multiple_of(3) {
                Target::Mask
            } else {
                Target::Image
            },
            reverse_row: rng.next().is_multiple_of(2),
        };
        let comps = spec.components;
        let rows: Vec<Vec<u16>> = (0..spec.y.n)
            .map(|_| {
                (0..spec.x.n as usize * comps)
                    .map(|_| rng.range(0, 255) as u16)
                    .collect()
            })
            .collect();
        let c0 = rng.range(0, i64::from(spec.x.m) - 1) as u32;
        let c1 = rng.range(i64::from(c0) + 1, i64::from(spec.x.m)) as u32;
        let new = || {
            Filter::new(
                &spec,
                c0..c1,
                0..spec.y.m,
                &FilterRules::default(),
                &crate::Limits::default(),
            )
            .unwrap()
        };
        let (mut whole, mut window) = (new(), new());
        let columns = window.columns();
        assert!(columns.end <= spec.x.n, "{spec:?} {columns:?}");
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for (j, row) in rows.iter().enumerate() {
            whole
                .push(j as u32, row, |i, out| a.push((i, out.to_vec())))
                .unwrap();
            let part = &row[columns.start as usize * comps..columns.end as usize * comps];
            window
                .push_window(j as u32, columns.start, part, |i, out| {
                    b.push((i, out.to_vec()));
                    ControlFlow::Continue(())
                })
                .unwrap();
        }
        assert_eq!(a, b, "{spec:?} {c0}..{c1} {columns:?}");
    }
}

/// The output of the filter is the sums of samples by the weights of [`Taps`], written out by item
/// 5: Σ sample·weight along x, (Σ + 2048) >> 12 to a byte, the same down y, of a row in the stream
/// or turned, by all output columns or some, fed whole or by [`Filter::columns`].
#[test]
fn filter_rows_equal_the_weights() {
    let mut rng = Rng(0x0415_2026);
    for case in 0..340 {
        // 1 to 60 samples to 1 to 60 columns, then far reductions.
        let (n, m) = match case {
            0..300 => (rng.range(1, 60), rng.range(1, 60)),
            _ => (3000, rng.range(1, 5)),
        };
        let spec = FilterSpec {
            x: Axis {
                n: n as u32,
                m: m as u32,
            },
            y: Axis {
                n: rng.range(1, 5) as u32,
                m: rng.range(1, 8) as u32,
            },
            components: rng.range(1, 4) as usize,
            depth: match rng.range(0, 1) {
                0 => Depth::Byte,
                _ => Depth::Frac,
            },
            target: Target::Image,
            reverse_row: rng.range(0, 1) == 1,
        };
        let comps = spec.components;
        let (top, r) = match spec.depth {
            Depth::Byte => (255, 1.0),
            Depth::Frac => (32760, 255.0 / 32760.0),
        };
        let rows: Vec<Vec<u16>> = (0..spec.y.n)
            .map(|_| {
                (0..n as usize * comps)
                    .map(|_| rng.range(0, top) as u16)
                    .collect()
            })
            .collect();
        let c0 = rng.range(0, m - 1) as u32;
        let cols = c0..rng.range(i64::from(c0) + 1, m) as u32;
        let rules = FilterRules::default();
        let x = Taps::new(spec.x, r, cols.clone(), &rules, u64::MAX).unwrap();
        let up = f64::from(FRAC_ONE) / 255.0;
        let y = Taps::new(spec.y, up, 0..spec.y.m, &rules, u64::MAX).unwrap();
        // The byte of the row `j` of the stream after the pass along x.
        let byte = |j: u32, col: u32, comp: usize| {
            let sum: i64 = (x.of(col).iter())
                .map(|&(k, q)| {
                    let k = match spec.reverse_row {
                        true => spec.x.n - 1 - k,
                        false => k,
                    };
                    i64::from(rows[j as usize][k as usize * comps + comp]) * i64::from(q)
                })
                .sum();
            ((sum + 2048) >> 12).clamp(0, 255)
        };
        let want: Vec<Vec<u16>> = (0..spec.y.m)
            .map(|i| {
                (cols.clone())
                    .flat_map(|col| (0..comps).map(move |comp| (col, comp)))
                    .map(|(col, comp)| {
                        let sum: i64 = (y.of(i).iter())
                            .map(|&(j, q)| byte(j, col, comp) * i64::from(q))
                            .sum();
                        ((sum + 2048) >> 12).clamp(0, i64::from(FRAC_ONE)) as u16
                    })
                    .collect()
            })
            .collect();
        let limits = crate::Limits::default();
        for by_columns in [false, true] {
            let mut filter =
                Filter::new(&spec, cols.clone(), 0..spec.y.m, &rules, &limits).unwrap();
            let part = match by_columns {
                true => filter.columns(),
                false => 0..spec.x.n,
            };
            let mut got = Vec::new();
            for (j, row) in rows.iter().enumerate() {
                let row = &row[part.start as usize * comps..part.end as usize * comps];
                filter
                    .push_window(j as u32, part.start, row, |_, out| {
                        got.push(out.to_vec());
                        ControlFlow::Continue(())
                    })
                    .unwrap();
            }
            assert!(got == want, "{spec:?} {cols:?} by columns {by_columns}");
        }
    }
}

/// A break of `emit` ends the push at that output row, though the input row gives more, and the
/// work counted is that of the rows made.
#[test]
fn a_break_ends_the_push() {
    let axis = Axis { n: 1, m: 100 };
    let spec = FilterSpec {
        x: axis,
        y: axis,
        components: 1,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let given = |stop: u32| {
        let limits = crate::Limits::default();
        let mut filter =
            Filter::new(&spec, 0..100, 0..100, &FilterRules::default(), &limits).unwrap();
        let weights = filter.work();
        let mut given = 0;
        filter
            .push_window(0, 0, &[7], |i, _| {
                given += 1;
                match i == stop {
                    true => ControlFlow::Break(()),
                    false => ControlFlow::Continue(()),
                }
            })
            .unwrap();
        (given, filter.work() - weights)
    };
    let (whole, work) = given(100);
    let (cut, less) = given(2);
    assert_eq!((whole, cut), (100, 3));
    // One input row passes the axis x, 100 weights, and an output row takes 100.
    let work_of = |rows: u64| 100u64.div_ceil(128) + (rows * 100).div_ceil(8);
    assert_eq!((work, less), (work_of(100), work_of(3)));
}

/// The weights are work, a quarter for each, before they are made: with a unit less than that of
/// the 2²² of ten columns the filter is refused, and with no row pushed the work is theirs.
#[test]
fn weights_are_work() {
    let axis = |n: u32, m: u32| Axis { n, m };
    let spec = FilterSpec {
        x: axis(1 << 20, 10),
        y: axis(1, 1),
        components: 1,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let rules = FilterRules::default();
    let made = |work: u64| {
        let limits = crate::Limits {
            work,
            ..crate::Limits::default()
        };
        Filter::new(&spec, 0..10, 0..1, &rules, &limits)
    };
    // The windows of item 3 in whole numbers: centres N/D, half a window of n/m samples; that of the
    // other axis has the five samples of the Mitchell kernel.
    let (n, m) = (1i64 << 20, 10i64);
    let window = |i: i64| {
        let centre = 2 * i * n + n - m;
        (centre + 2 * n).div_euclid(2 * m) + (2 * n - centre).div_euclid(2 * m) + 1
    };
    let weights = 5 + (0..m).map(window).sum::<i64>() as u64;
    let work = made(u64::MAX).unwrap().work();
    assert_eq!(work, weights.div_ceil(4));
    assert_eq!(made(work).unwrap().work(), work);
    let crate::Error::Limit { what, need, limit } = made(work - 1).unwrap_err();
    assert_eq!((what, need, limit), ("work", work, work - 1));
}

/// The visible part: the output by the columns and rows of a subset equals the whole output (item
/// 9); rows outside the needed ones are skipped.
#[test]
fn visible_part_equals_whole() {
    let mut rng = Rng(0x1717_4444);
    for _ in 0..200 {
        let spec = FilterSpec {
            x: Axis {
                n: rng.range(1, 9) as u32,
                m: rng.range(1, 20) as u32,
            },
            y: Axis {
                n: rng.range(1, 9) as u32,
                m: rng.range(1, 20) as u32,
            },
            components: rng.range(1, 4) as usize,
            depth: if rng.next().is_multiple_of(2) {
                Depth::Byte
            } else {
                Depth::Frac
            },
            target: Target::Image,
            reverse_row: rng.next().is_multiple_of(2),
        };
        let top = if spec.depth == Depth::Byte {
            255
        } else {
            32760
        };
        let rows: Vec<Vec<u16>> = (0..spec.y.n)
            .map(|_| {
                (0..spec.x.n as usize * spec.components)
                    .map(|_| rng.range(0, top) as u16)
                    .collect()
            })
            .collect();
        let run = |cols: std::ops::Range<u32>, out_rows: std::ops::Range<u32>| {
            let mut f = Filter::new(
                &spec,
                cols,
                out_rows,
                &FilterRules::default(),
                &crate::Limits::default(),
            )
            .unwrap();
            let mut got = std::collections::BTreeMap::new();
            for (j, row) in rows.iter().enumerate() {
                f.push(j as u32, row, |i, out| {
                    got.insert(i, out.to_vec());
                })
                .unwrap();
            }
            assert!(f.done());
            got
        };
        let whole = run(0..spec.x.m, 0..spec.y.m);
        let (c0, c1) = (rng.range(0, i64::from(spec.x.m) - 1) as u32, spec.x.m);
        let (r0, r1) = (rng.range(0, i64::from(spec.y.m) - 1) as u32, spec.y.m);
        let part = run(c0..c1, r0..r1);
        for (i, row) in part {
            let full = &whole[&i];
            let comps = spec.components;
            assert_eq!(
                &row[..],
                &full[c0 as usize * comps..c1 as usize * comps],
                "{spec:?}"
            );
        }
    }
}

/// Limits: the weight and ring memory — before allocation, the work — in the count.
#[test]
fn filter_limits() {
    let spec = FilterSpec {
        x: Axis { n: 1 << 22, m: 1 },
        y: Axis { n: 1, m: 1 },
        components: 1,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let limits = crate::Limits {
        memory: 1 << 20,
        ..crate::Limits::default()
    };
    // The window of one output ≈ 2·2²² samples (64 MB of weights) — the memory limit before
    // allocation: for the axis weights and for the filter as a whole.
    let err = Taps::new(spec.x, 1.0, 0..1, &FilterRules::default(), 1 << 20).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    let err = Filter::new(&spec, 0..1, 0..1, &FilterRules::default(), &limits).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    // The row ring: 1,000 columns × a window of 2·10⁴ rows at reduction 10⁴ → 1.
    let spec = FilterSpec {
        x: Axis { n: 1000, m: 1000 },
        y: Axis { n: 10_000, m: 1 },
        ..spec
    };
    let err = Filter::new(&spec, 0..1000, 0..1, &FilterRules::default(), &limits).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "memory", .. }),
        "{err:?}"
    );
    // Work: an input row of 1,000 columns × a window ≥ 1 — over the limit 100.
    let spec = FilterSpec {
        x: Axis { n: 10, m: 1000 },
        y: Axis { n: 1, m: 1 },
        ..spec
    };
    // That of the weights comes first.
    let rules = FilterRules::default();
    let made = |limits: &crate::Limits| Filter::new(&spec, 0..1000, 0..1, &rules, limits).unwrap();
    let mut limits = crate::Limits::default();
    limits.work = made(&limits).work() + 100;
    let mut f = made(&limits);
    let err = f.push(0, &[0; 10], |_, _| {}).unwrap_err();
    assert!(
        matches!(err, crate::Error::Limit { what: "work", .. }),
        "{err:?}"
    );
}

/// Bomb A5: `ImageMask` 10⁸ × 1 at 30° in 1 pt. The slant walks over all samples of a row although
/// one pixel is painted: without a check before the walk a row took 8.7 s (release). The remaining
/// work is less than a sixteenth of `width` — `Limit work` before the walk.
///
#[test]
fn skew_row_work_is_checked_before_walk() {
    let width = 100_000_000u32;
    let (sin, cos) = 30f64.to_radians().sin_cos();
    let ctm = page_ctm([cos, sin, -sin, cos, 0.5, 0.5], 2.0, 72.0);
    let p = Placement::new(
        &ctm,
        width,
        1,
        Branch::Mono,
        Kind::Stencil,
        Context::Page,
        &Rules::default(),
    );
    assert_eq!(p.orientation, Orientation::Skew);
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: 2,
        y1: 2,
    };
    let need = u64::from(width).div_ceil(16);
    let left = need - 1;
    // The time is the least of `cpu_time::ROUNDS` thread-CPU samples: one wall-clock sample
    // also measures the load of the machine. The work runs on the calling thread.
    //
    let mut last = None;
    let [elapsed] = cpu_time::least(cpu_time::ROUNDS, |_| {
        let (spent, err) =
            cpu_time::spent(|| p.row_spans(0, &page, left, |_, _, _, _| {}).unwrap_err());
        last = Some(err);
        spent
    });
    let err = last.expect("cpu_time::least takes at least one sample");
    assert_eq!(
        err,
        crate::Error::Limit {
            what: "work",
            need,
            limit: left
        }
    );
    assert!(elapsed.as_secs_f64() < 0.1, "{elapsed:?}");
    // A small row under the same rule: the work of the walk, in the remainder.
    let small = Placement::new(
        &page_ctm([4.0 * cos, 4.0 * sin, -sin, cos, 0.5, 0.5], 4.0, 72.0),
        4,
        1,
        Branch::Mono,
        Kind::Stencil,
        Context::Page,
        &Rules::default(),
    );
    let all = PixelRect {
        x0: 0,
        y0: 0,
        x1: 8,
        y1: 8,
    };
    let work = small.row_spans(0, &all, u64::MAX, |_, _, _, _| {}).unwrap();
    assert!(work >= 1);
    assert!(small.row_spans(0, &all, work, |_, _, _, _| {}).is_ok());
    assert!(matches!(
        small.row_spans(0, &all, work - 1, |_, _, _, _| {}),
        Err(crate::Error::Limit { what: "work", .. })
    ));
}

/// R7, flags R9 and R10: fitting to the grid in place ([`Context::grid_fit`], §2.7 'Where else
/// there is fitting') on the thin strip B13 — 1 × 4 samples of 0.2 pixel width at x = 1.85: the
/// fitted one masks columns 1–2 (B13 — `ImageMask` on the page), without fitting — one. An image
/// in a pattern is fitted, an `ImageMask` in a pattern is not, a `/Mask` in a soft mask is.
///
#[test]
fn grid_fit_by_context() {
    let columns = |kind: Kind, context: Context, rules: &Rules| {
        let p = Placement::new(
            &page_ctm([0.2, 0.0, 0.0, 4.0, 1.85, 0.0], 4.0, 72.0),
            1,
            4,
            Branch::Mono,
            kind,
            context,
            rules,
        );
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: 4,
            y1: 4,
        };
        let mut xs = Vec::new();
        p.row_spans(0, &page, u64::MAX, |_, x0, x1, _| xs.extend(x0..x1))
            .unwrap();
        xs
    };
    let mask = Kind::Mask {
        width: 1,
        height: 4,
    };
    let gs = Rules::default();
    let fitted = columns(Kind::Stencil, Context::Page, &gs);
    assert_eq!(fitted, [1, 2], "B13");
    // Without fitting: an image on the page, an `ImageMask` in a glyph, a `/Mask` on the page.
    let image = columns(Kind::Image, Context::Page, &gs);
    assert_ne!(image, fitted);
    assert_ne!(columns(Kind::Stencil, Context::Glyph, &gs), fitted);
    assert_ne!(columns(mask, Context::Page, &gs), fitted);
    // Flags.
    assert_eq!(
        columns(Kind::Image, Context::Pattern, &gs),
        fitted,
        "image in a pattern"
    );
    assert_eq!(
        columns(Kind::Stencil, Context::Pattern, &gs),
        columns(Kind::Stencil, Context::Glyph, &gs),
        "ImageMask in a pattern"
    );
    assert_eq!(
        columns(mask, Context::SoftMask, &gs),
        fitted,
        "/Mask in a soft mask"
    );
    assert_eq!(columns(Kind::Image, Context::SoftMask, &gs), fitted);
}

/// An image in a pattern: an orthogonal image is fitted on all sides — the samples are the same as
/// for an image in a soft mask; an `ImageMask` in a pattern — as in a glyph. The basis of the
/// measurement: 72 ppi, a black 2 × 2 under `cm` [15 0 0 15 2.3 2.3] — in the cell columns 2–17
/// (edges 2.3…17.3, 'any part'), on the page 2–16 (the pixel centre).
///
#[test]
fn pattern_image_fits_all_sides() {
    let mut rng = Rng(0x5149_0003);
    let page = PixelRect {
        x0: -8,
        y0: -8,
        x1: 24,
        y1: 24,
    };
    let rules = Rules::default();
    for _ in 0..1500 {
        let ctm = random_ctm(&mut rng, false);
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let branch = BRANCHES[(rng.next() % 4) as usize];
        let at = |kind: Kind, context: Context| {
            spans_of(
                &Placement::new(&ctm, w, h, branch, kind, context, &rules),
                &page,
            )
        };
        assert_eq!(
            at(Kind::Image, Context::Pattern),
            at(Kind::Image, Context::SoftMask),
            "{ctm:?} {w}×{h}"
        );
        assert_eq!(
            at(Kind::Stencil, Context::Pattern),
            at(Kind::Stencil, Context::Glyph),
            "{ctm:?} {w}×{h}"
        );
    }
    let columns = |context: Context| {
        let p = Placement::new(
            &page_ctm([15.0, 0.0, 0.0, 15.0, 2.3, 2.3], 100.0, 72.0),
            2,
            2,
            Branch::Mono,
            Kind::Image,
            context,
            &rules,
        );
        let wide = PixelRect {
            x0: 0,
            y0: 0,
            x1: 100,
            y1: 100,
        };
        let xs: Vec<i32> = spans_of(&p, &wide).iter().map(|s| s.0).collect();
        (xs.iter().copied().min(), xs.iter().copied().max())
    };
    assert_eq!(columns(Context::Pattern), (Some(2), Some(17)), "cell");
    assert_eq!(columns(Context::Page), (Some(2), Some(16)), "page");
}

/// The filter work: of the multiplications of weights by samples, a 128th of those along the rows
/// and an eighth of those down the columns. They equal the count by the axis weights: each needed
/// input row — Σ over the visible columns of the number of x-axis weights × components (the x
/// pass), each output row — the number of y-axis weights × columns × components (the y pass). Rows
/// with no output add only the x pass.
#[test]
fn filter_work_counts_multiplications() {
    let rules = FilterRules::default();
    let spec = FilterSpec {
        x: Axis { n: 7, m: 19 },
        y: Axis { n: 9, m: 4 },
        components: 3,
        depth: Depth::Byte,
        target: Target::Image,
        reverse_row: false,
    };
    let (cols, rows) = (2..15, 1..4);
    let mut filter = Filter::new(
        &spec,
        cols.clone(),
        rows.clone(),
        &rules,
        &crate::Limits::default(),
    )
    .unwrap();
    let x = Taps::new(spec.x, 1.0, cols.clone(), &rules, u64::MAX).unwrap();
    let y = Taps::new(
        spec.y,
        f64::from(FRAC_ONE) / 255.0,
        rows.clone(),
        &rules,
        u64::MAX,
    )
    .unwrap();
    let comps = spec.components as u64;
    let x_pass: u64 = cols.clone().map(|c| x.of(c).len() as u64).sum::<u64>() * comps;
    let y_pass = |i: u32| y.of(i).len() as u64 * cols.len() as u64 * comps;
    assert!(
        x_pass > cols.len() as u64 * comps,
        "a column has more than one weight"
    );
    let row = vec![100u16; 7 * 3];
    // Beside them that of the weights (`weights_are_work`), which is there before a row.
    let weights = filter.work();
    let mut emitted = Vec::new();
    let (mut along, mut down) = (0u64, 0u64);
    for j in 0..spec.y.n {
        let mut now = Vec::new();
        filter.push(j, &row, |i, _| now.push(i)).unwrap();
        if filter.needs().contains(&j) {
            along += x_pass;
        }
        down += now.iter().map(|&i| y_pass(i)).sum::<u64>();
        let want = weights + along.div_ceil(128) + down.div_ceil(8);
        assert_eq!(filter.work(), want, "row {j}");
        emitted.extend(now);
    }
    assert!(filter.done());
    assert_eq!(emitted, rows.collect::<Vec<_>>());
}

/// §2.2 item 1: the linear part of the CTM equals ImageMatrix [w 0 0 −h 0 h] element by element —
/// 'sample = pixel', M = [1 0 0 1 tx (ty − h)] exactly. The general formula of item 2 gives (1/w)·w
/// in double, which is not 1 for some w — hence the case.
#[test]
fn sample_equals_pixel_matrix_is_exact() {
    let inexact: Vec<u32> = (1..=300u32)
        .filter(|&w| (1.0 / f64::from(w)) * f64::from(w) != 1.0)
        .collect();
    assert!(!inexact.is_empty());
    for w in 1..=300u32 {
        for h in [1u32, 3, 49, 98, 300] {
            let page = 400.0;
            let (e, f) = (0.375, 7.25);
            let ctm = page_ctm([f64::from(w), 0.0, 0.0, f64::from(h), e, f], page, 72.0);
            assert_eq!(ctm[..4], [w as f32, 0.0, 0.0, -(h as f32)]);
            let p = Placement::new(
                &ctm,
                w,
                h,
                Branch::Mono,
                Kind::Image,
                Context::Page,
                &Rules::default(),
            );
            let want = [
                1.0,
                0.0,
                0.0,
                1.0,
                f64::from(ctm[4]),
                f64::from(ctm[5]) - f64::from(h as f32),
            ];
            assert_eq!(p.m, want, "w {w}, h {h}");
        }
    }
}

/// Fitting on all sides in a soft mask: an N × 1 image under an `/SMask` of 255 in the compositor —
/// the gs `tiffsep` plate row (the sample number per pixel, `.` — empty). A 100 × 8 pt page, `cm`
/// [sx 0 0 4 tx 2]; `comps` 4 — CMYK (the Color branch), 1 — gray (Mono). The rows are those where
/// gs draws differently without the mask (23 of 30). On the page an image is not fitted on all
/// sides; an `ImageMask` in a soft mask — neither.
///
#[test]
fn soft_mask_fits_all_sides() {
    let rows: [(u8, u32, u32, f64, f64, &str); 23] = [
        (4, 72, 5, 13.0, 0.3, "00011122333444"),
        (4, 72, 7, 9.7, 2.6, "..00122344566"),
        (4, 72, 3, 20.0, 0.5, "000000011111112222222"),
        (4, 72, 6, 11.0, 1.25, ".001122334455"),
        (4, 150, 4, 8.0, 1.0, "..00001111122223333"),
        (4, 150, 5, 13.0, 0.3, "0000001111122222233333444444"),
        (4, 150, 6, 11.0, 1.25, "..000011112222333344445555"),
        (
            4,
            300,
            4,
            8.0,
            1.0,
            "....0000000001111111122222222233333333",
        ),
        (
            4,
            300,
            5,
            13.0,
            0.3,
            ".0000000000011111111111222222222223333333333344444444444",
        ),
        (
            4,
            300,
            7,
            9.7,
            2.6,
            "..........000000111111222222333333444444555555666666",
        ),
        (
            4,
            300,
            3,
            20.0,
            0.5,
            "..000000000000000000000000000011111111111111111111111111112222222222222222222222222222",
        ),
        (
            4,
            300,
            6,
            11.0,
            1.25,
            ".....00000000111111112222222233333334444444455555555",
        ),
        (1, 72, 5, 13.0, 0.3, "00011122333444"),
        (1, 72, 7, 9.7, 2.6, "..00122344566"),
        (1, 72, 3, 20.0, 0.5, "000000011111112222222"),
        (1, 72, 6, 11.0, 1.25, ".001122334455"),
        (1, 150, 5, 13.0, 0.3, "0000001111122222233333444444"),
        (1, 150, 6, 11.0, 1.25, "..000011112222333344445555"),
        (
            1,
            300,
            4,
            8.0,
            1.0,
            "....0000000011111111122222222333333333",
        ),
        (
            1,
            300,
            5,
            13.0,
            0.3,
            ".0000000000011111111111222222222223333333333344444444444",
        ),
        (
            1,
            300,
            7,
            9.7,
            2.6,
            "..........000000111111222222333333444444555555666666",
        ),
        (
            1,
            300,
            3,
            20.0,
            0.5,
            "..000000000000000000000000000011111111111111111111111111112222222222222222222222222222",
        ),
        (
            1,
            300,
            6,
            11.0,
            1.25,
            ".....00000000111111112222222333333334444444455555555",
        ),
    ];
    let row = |comps: u8, ppi: u32, n: u32, sx: f64, tx: f64, kind: Kind, context: Context| {
        let ctm = page_ctm([sx, 0.0, 0.0, 4.0, tx, 2.0], 8.0, f64::from(ppi));
        let branch = if comps == 4 {
            Branch::Color
        } else {
            Branch::Mono
        };
        let p = Placement::new(&ctm, n, 1, branch, kind, context, &Rules::default());
        let width = (100 * ppi).div_ceil(72) as i32;
        let height = (8.0 * f64::from(ppi) / 72.0 + 0.5).floor() as i32;
        let page = PixelRect {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
        };
        let middle = height / 2;
        let mut line = vec![b'.'; width as usize];
        p.row_spans(0, &page, u64::MAX, |y, x0, x1, i| {
            if y == middle {
                for x in x0..x1 {
                    line[x as usize] = b'0' + i as u8;
                }
            }
        })
        .unwrap();
        let text = String::from_utf8(line).unwrap();
        text.trim_end_matches('.').to_string()
    };
    for (comps, ppi, n, sx, tx, gs) in rows {
        let fitted = row(comps, ppi, n, sx, tx, Kind::Image, Context::SoftMask);
        assert_eq!(fitted, gs, "{comps} {ppi} {n} {sx} {tx}");
        let page = row(comps, ppi, n, sx, tx, Kind::Image, Context::Page);
        assert_ne!(page, gs, "on a page: {comps} {ppi} {n} {sx} {tx}");
    }
    // An `ImageMask` in a soft mask — as on the page.
    let (comps, ppi, n, sx, tx, _) = rows[0];
    assert_eq!(
        row(comps, ppi, n, sx, tx, Kind::Stencil, Context::SoftMask),
        row(comps, ppi, n, sx, tx, Kind::Stencil, Context::Page)
    );
}

/// `floor_div` and `ceil_div` (the 64-bit path within `i64`) equal the 128-bit division:
/// random operands of both signs at magnitudes up to 1, 2³⁰, 2⁶² and beyond `i64`, and the
/// edges of `i64` with ±1 and other divisors.
#[test]
fn fast_division_matches_i128() {
    fn floor_ref(a: i128, b: i128) -> i128 {
        let q = a / b;
        if (a % b != 0) && ((a < 0) != (b < 0)) {
            q - 1
        } else {
            q
        }
    }
    fn same(a: i128, b: i128, seed: u64) {
        assert_eq!(
            super::place::floor_div(a, b),
            floor_ref(a, b),
            "floor_div({a}, {b}), seed {seed:#x}"
        );
        assert_eq!(
            ceil_div(a, b),
            -floor_ref(-a, b),
            "ceil_div({a}, {b}), seed {seed:#x}"
        );
    }
    let seed = 0x5187_08C0;
    let mut rng = Rng(seed);
    // A magnitude below 2^bits (bits 1, 31, 63, 100), either sign.
    let value = |rng: &mut Rng| -> i128 {
        let bits = [1, 31, 63, 100][(rng.next() % 4) as usize];
        let raw = ((u128::from(rng.next()) << 64) | u128::from(rng.next())) >> (128 - bits);
        let v = raw as i128;
        if rng.next().is_multiple_of(2) { v } else { -v }
    };
    for _ in 0..50_000 {
        let (a, b) = (value(&mut rng), value(&mut rng));
        if b != 0 {
            same(a, b, seed);
        }
    }
    let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
    let edges = [min, min + 1, max, max + 1, -max - 2, -1, 0, 1, 255, -256];
    let divisors = [-1, 1, 2, -2, 256, -255, min, min + 1, max, max + 1];
    for a in edges {
        for b in divisors {
            same(a, b, seed);
        }
    }
}

/// The present Portrait loop of `Placement::row_spans`: spans computed on every device row,
/// each paint charged before it.
fn portrait_reference(
    p: &Placement,
    j: u32,
    visible: &PixelRect,
    left: u64,
    out: &mut Vec<(i32, i32, i32, u32)>,
) -> Result<u64, crate::Error> {
    if p.width == 0 || p.height == 0 || j >= p.height || visible.is_empty() {
        return Ok(0);
    }
    let clip = |(a, b): (i64, i64), lo: i32, hi: i32| (a.max(i64::from(lo)), b.min(i64::from(hi)));
    let (along, across) = p.axes();
    let mut work = 0u64;
    let (y0, y1) = clip(
        across.cells(i64::from(j), Edge::Low),
        visible.y0,
        visible.y1,
    );
    let (xa, xb) = clip(along.all(p.along), visible.x0, visible.x1);
    for y in y0..y1 {
        let mut x = xa;
        while x < xb {
            let Some(i) = along.step_at(x, p.along) else {
                break;
            };
            let end = along.cells(i, p.along).1.min(xb);
            if end <= x {
                break;
            }
            work = work.saturating_add(1);
            crate::limits::check("work", work, left)?;
            out.push((y as i32, x as i32, end as i32, i as u32));
            x = end;
        }
    }
    Ok(work)
}

/// Portrait rows repeat the spans of the first device row: over random Portrait placements
/// (scales above and below 1, either sign per axis, offsets), visible rectangles that cut the
/// edges and work limits that run out inside a row, the paint sequence, the work and the error
/// equal [`portrait_reference`].
#[test]
fn portrait_rows_repeat_first_row() {
    let seed = 0x5187_08D0;
    let mut rng = Rng(seed);
    let scale = |rng: &mut Rng| {
        let v = rng.range(2, 320) as f32 / 7.0;
        if rng.next().is_multiple_of(2) { v } else { -v }
    };
    let mut checked = 0;
    for case in 0..3000 {
        let ctm = [
            scale(&mut rng),
            0.0,
            0.0,
            scale(&mut rng),
            rng.range(-200, 300) as f32 / 9.0,
            rng.range(-200, 300) as f32 / 9.0,
        ];
        let (w, h) = (rng.range(1, 12) as u32, rng.range(1, 12) as u32);
        let branch = BRANCHES[(rng.next() % 4) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let p = Placement::new(&ctm, w, h, branch, kind, Context::Page, &Rules::default());
        if p.orientation != Orientation::Portrait {
            continue;
        }
        let (x0, y0) = (rng.range(-30, 40) as i32, rng.range(-30, 40) as i32);
        let visible = PixelRect {
            x0,
            y0,
            x1: x0 + rng.range(0, 50) as i32,
            y1: y0 + rng.range(0, 50) as i32,
        };
        for j in 0..=h {
            let mut want = Vec::new();
            let all = portrait_reference(&p, j, &visible, u64::MAX, &mut want);
            let full = *all.as_ref().expect("no limit");
            for left in [u64::MAX, full, rng.range(0, full as i64) as u64] {
                let mut want = Vec::new();
                let expect = portrait_reference(&p, j, &visible, left, &mut want);
                let mut got = Vec::new();
                let result =
                    p.row_spans(j, &visible, left, |y, x0, x1, i| got.push((y, x0, x1, i)));
                assert_eq!(
                    result, expect,
                    "case {case}, row {j}, left {left}, seed {seed:#x}"
                );
                assert_eq!(
                    got, want,
                    "case {case}, row {j}, left {left}, seed {seed:#x}"
                );
                checked += usize::from(!want.is_empty());
            }
        }
    }
    assert!(checked > 1000, "{checked}");
}

/// On every image row j of the `Portrait` placement `p`, the expansion of
/// [`Placement::portrait_plan`] (its spans on each device row of [`Placement::portrait_rows`]) is
/// the paints of [`Placement::row_spans`], and [`PortraitPlan::work`] its work.
fn plan_follows_row_spans(p: &Placement, visible: &PixelRect, label: &str) {
    let plan = p.portrait_plan(visible).expect(label);
    for j in 0..p.height {
        let mut want = Vec::new();
        let work = p
            .row_spans(j, visible, u64::MAX, |y, x0, x1, i| {
                want.push((y, x0, x1, i))
            })
            .expect(label);
        let rows = p.portrait_rows(j, visible);
        let mut got = Vec::new();
        for y in rows.map_or(0..0, |(y0, y1)| y0..y1) {
            got.extend(plan.spans.iter().map(|&(x0, x1, i)| (y, x0, x1, i)));
        }
        assert_eq!(got, want, "{label} row {j}: the plan's paints");
        assert_eq!(
            rows.map_or(0, |rows| plan.work(rows)),
            work,
            "{label} row {j}: work"
        );
    }
}

/// For Portrait and Landscape placements of either sign per axis, the edges of `Branch::Mono` and
/// `Branch::Frac` (Low, and High in Portrait for Frac), an upscale (3 samples over 20 pixels) and
/// a downscale (20 samples over 7 pixels), and visible rectangles inside the image, crossing each
/// of its edges by a fractional sample, holding less than half of its rows, or missing it: on
/// every image row, [`Placement::row_paints`] says whether [`Placement::row_spans`] paints, and
/// the distinct samples it paints, in the order of their first paint, are
/// [`Placement::row_samples`]; every row that paints is in [`Placement::rows_meeting`], which is
/// empty where the rectangle misses the image's rows. A skew placement has no sample list; its
/// range holds every row in its bounds and none in an empty rectangle. T-plan on each `Portrait`
/// case.
///
#[test]
fn row_samples_follow_row_spans() {
    let mut painted = 0;
    for (n, extent) in [(3u32, 20.0f32), (20, 7.0)] {
        for landscape in [false, true] {
            for (sa, sb) in [(1.0f32, 1.0f32), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
                for branch in [Branch::Mono, Branch::Frac] {
                    // The image lies over device pixels 10.3 to 10.3 + extent on each axis.
                    let (a, b) = (sa * extent, sb * extent);
                    let (e, f) = (
                        if a > 0.0 { 10.3 } else { 10.3 + extent },
                        if b > 0.0 { 10.3 } else { 10.3 + extent },
                    );
                    let ctm = if landscape {
                        [0.0, a, b, 0.0, f, e]
                    } else {
                        [a, 0.0, 0.0, b, e, f]
                    };
                    let p = Placement::new(
                        &ctm,
                        n,
                        n,
                        branch,
                        Kind::Image,
                        Context::Page,
                        &Rules::default(),
                    );
                    let want = if landscape {
                        Orientation::Landscape
                    } else {
                        Orientation::Portrait
                    };
                    assert_eq!(p.orientation, want, "{ctm:?}");
                    let bounds = p.bounds();
                    let rect = |x0: i32, y0: i32, x1: i32, y1: i32| PixelRect { x0, y0, x1, y1 };
                    let (lo, hi) = (bounds.x0.min(bounds.y0) - 9, bounds.x1.max(bounds.y1) + 9);
                    let visibles = [
                        rect(bounds.x0 + 3, bounds.y0 + 3, bounds.x1 - 3, bounds.y1 - 3),
                        rect(bounds.x0 + 3, lo, hi, hi),
                        rect(lo, bounds.y0 + 3, hi, hi),
                        rect(lo, lo, bounds.x1 - 3, hi),
                        rect(lo, lo, hi, bounds.y1 - 3),
                        rect(lo, lo, bounds.x0 + 3, hi),
                        rect(lo, lo, hi, bounds.y0 + 3),
                        rect(bounds.x1 + 2, lo, hi, hi),
                        rect(lo, bounds.y1 + 2, hi, hi),
                    ];
                    for visible in visibles {
                        let label = format!("{ctm:?} {branch:?} {visible:?}");
                        let samples = p.row_samples(&visible).expect(&label);
                        let (j0, j1) = p.rows_meeting(&visible);
                        let missed = match landscape {
                            true => visible.x0 >= bounds.x1,
                            false => visible.y0 >= bounds.y1,
                        };
                        assert_eq!(j0 == j1, missed, "{label}: rows {j0} to {j1}");
                        if !landscape {
                            plan_follows_row_spans(&p, &visible, &label);
                        }
                        for j in 0..p.height {
                            let mut order: Vec<u32> = Vec::new();
                            p.row_spans(j, &visible, u64::MAX, |_, _, _, i| {
                                if !order.contains(&i) {
                                    order.push(i);
                                }
                            })
                            .expect(&label);
                            assert_eq!(
                                p.row_paints(j, &visible),
                                !order.is_empty(),
                                "{label} row {j}"
                            );
                            if !order.is_empty() {
                                painted += 1;
                                assert!(j0 <= j && j < j1, "{label} row {j} of {j0} to {j1}");
                                assert_eq!(samples, order, "{label} row {j}");
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(painted > 200, "{painted}");
    let skew = Placement::new(
        &[20.0, 5.0, -4.0, 18.0, 10.3, 10.3],
        3,
        3,
        Branch::Mono,
        Kind::Image,
        Context::Page,
        &Rules::default(),
    );
    assert_eq!(skew.orientation, Orientation::Skew);
    assert_eq!(skew.row_samples(&skew.bounds()), None);
    assert_eq!(skew.rows_meeting(&skew.bounds()), (0, 3));
    let nothing = PixelRect {
        x1: skew.bounds().x0,
        ..skew.bounds()
    };
    assert_eq!(skew.rows_meeting(&nothing), (0, 0));
}

// --------------------------------------------------------------- the skew lattice walk

/// The paints and the result of one walk of a skew row.
type Walk = (Vec<(i32, i32, i32, u32)>, Result<u64, crate::Error>);

/// The paints of `run` and its result.
fn walk(run: impl FnOnce(&mut dyn FnMut(i32, i32, i32, u32)) -> Result<u64, crate::Error>) -> Walk {
    let mut paints = Vec::new();
    let result = run(&mut |y, x0, x1, i| paints.push((y, x0, x1, i)));
    (paints, result)
}

/// A skew placement of T1, built directly: every sample about `size` fixed units a side (below or
/// above a pixel), the row and column of any sign; `near` turns the column nearly parallel to the
/// row (the order check fails), `clamp` puts the origin at the edge of `i64`.
fn t1_placement(
    rng: &mut Rng,
    (w, h): (u32, u32),
    size: i64,
    near: bool,
    clamp: bool,
) -> Placement {
    let (wi, hi) = (i64::from(w), i64::from(h));
    let row = (
        rng.range(-wi * size, wi * size),
        rng.range(-wi * size, wi * size),
    );
    let column = if near {
        // R ≈ t·S per sample, plus a step of a unit or two: the cross products S × R of the
        // possible steps take both signs.
        let t = rng.range(1, 3) * if rng.next().is_multiple_of(2) { 1 } else { -1 };
        (
            row.0 * hi / wi * t + rng.range(-2 * hi, 2 * hi),
            row.1 * hi / wi * t + rng.range(-2 * hi, 2 * hi),
        )
    } else {
        (
            rng.range(-hi * size, hi * size),
            rng.range(-hi * size, hi * size),
        )
    };
    let mut origin = (rng.range(-4096, 4096), rng.range(-4096, 4096));
    if clamp {
        let edge = rng.range(0, 1 << 16);
        origin.0 = if rng.next().is_multiple_of(2) {
            i64::MAX - edge
        } else {
            i64::MIN + edge
        };
    }
    Placement {
        m: [0.0; 6],
        origin,
        row,
        column,
        orientation: Orientation::Skew,
        width: w,
        height: h,
        along: Edge::Low,
        over: (false, false),
        far: false,
        rules: Rules {
            row_dda: rng.next().is_multiple_of(2),
            ..Rules::default()
        },
        context: Context::Page,
    }
}

/// A visible rectangle around the placement's bounds that cuts each side at random (or none); for
/// an origin at the clamp, the rows of the bounds over the columns −64 to 64 (its own columns lie
/// past `i32`).
fn t1_visible(rng: &mut Rng, p: &Placement) -> PixelRect {
    let b = p.bounds();
    if p.origin.0.unsigned_abs() > 1 << 62 {
        return PixelRect {
            x0: -64,
            x1: 64,
            y0: b.y0.min(b.y1 - 1),
            y1: b.y1,
        };
    }
    let (bw, bh) = (
        i64::from(b.x1.saturating_sub(b.x0)).clamp(1, 1 << 20),
        i64::from(b.y1.saturating_sub(b.y0)).clamp(1, 1 << 20),
    );
    let cut = |rng: &mut Rng, side: i32, span: i64, sign: i64| {
        let by = if rng.next().is_multiple_of(3) {
            -1
        } else {
            rng.range(0, span / 2)
        };
        (i64::from(side) + sign * by).clamp(-(1 << 24), 1 << 24) as i32
    };
    PixelRect {
        x0: cut(rng, b.x0, bw, 1),
        y0: cut(rng, b.y0, bh, 1),
        x1: cut(rng, b.x1, bw, -1),
        y1: cut(rng, b.y1, bh, -1),
    }
}

/// The lattice walk called directly, `row_spans` and the sample walk give the same paints and
/// results on every row of random skew placements: `row_dda` on and off, every sign of the row and
/// the column, samples below and above a pixel, `visible` cutting each side or missing the band,
/// `left` below, at and above the work, near-parallel rows and columns, corners at the clamp. One
/// more placement, 64 × 2^19 without the row DDA and with its rows near the end of `i32`, takes the
/// floor sums' `i128` path (an `i64` overflow needs 256·w·h times a row past 2^63, out of reach of
/// the others); 32 of its rows are walked. Eight more, with the row DDA and a column whose y step
/// per row is a whole number of pixels (0, ±1 or 2), take the telescoped work where `visible` holds
/// a band's rows and the floor sums where it cuts them.
#[test]
fn skew_lattice_equals_sample_walk() {
    let mut rng = Rng(0x5126_6001);
    let mut seen = std::collections::BTreeMap::<&str, u32>::new();
    for case in 0..512 {
        let big = (500..503).contains(&case);
        let tall = case == 503;
        let whole = case >= 504;
        let (w, h) = if big {
            (rng.range(1900, 2000) as u32, rng.range(48, 64) as u32)
        } else if tall {
            (64, 1 << 19)
        } else {
            (rng.range(1, 64) as u32, rng.range(1, 64) as u32)
        };
        // the size of a sample: 1/20 pixel to 4 pixels
        let size = [rng.range(13, 255), rng.range(256, 1024)][case % 2];
        let near = !whole && case % 7 == 3;
        let clamp = !whole && case % 23 == 5;
        let mut p = t1_placement(&mut rng, (w, h), size, near, clamp);
        if whole {
            p.rules.row_dda = true;
            p.column.1 = 256 * [0, 1, -1, 2][case % 4] * i64::from(h);
        }
        let (visible, rows): (PixelRect, Vec<u32>) = if tall {
            p.rules.row_dda = false;
            p.origin.1 = 256 * ((1 << 31) - (1 << 22));
            let some = (0..16).map(|_| rng.range(0, i64::from(h)) as u32);
            (p.bounds(), (0..8).chain(h - 8..h).chain(some).collect())
        } else {
            (t1_visible(&mut rng, &p), (0..h).collect())
        };
        for j in rows {
            let oracle: Walk = walk(|f| p.skew_walk(j, &visible, u64::MAX, f));
            let all = *oracle.1.as_ref().expect("no work limit");
            // The work of the row's samples if none painted: the check before the walk.
            let width = u64::from(w).div_ceil(16);
            let lefts = [
                u64::MAX,
                [
                    all,
                    all.saturating_sub(1),
                    width - 1,
                    width + rng.next() % all.saturating_sub(width).max(1),
                ][rng.range(0, 3) as usize],
            ];
            for left in lefts {
                let old: Walk = if left == u64::MAX {
                    oracle.clone()
                } else {
                    walk(|f| p.skew_walk(j, &visible, left, f))
                };
                let mut trace = None;
                let new: Walk = walk(|f| {
                    let (result, t) = p.skew_lattice(j, &visible, left, f);
                    trace = Some(t);
                    result
                });
                // `row_spans`' skew branch, with its route.
                let mut spans = None;
                let via: Walk = walk(|f| {
                    let (result, route) = p.skew_row(j, &visible, left, f);
                    spans = Some(route);
                    result
                });
                match spans {
                    Some(SpanRoute::Missed) => *seen.entry("row_spans missed").or_default() += 1,
                    Some(SpanRoute::Cut) => *seen.entry("row_spans cut walk").or_default() += 1,
                    _ => {}
                }
                let label = format!("case {case} row {j} left {left}: {p:?} {visible:?}");
                assert_eq!(new, old, "lattice walk, {label}");
                assert_eq!(via, old, "row_spans, {label}");
                let Some(t) = trace else { continue };
                let route = match t.route {
                    SkewRoute::Columns => "Columns",
                    SkewRoute::Rows => "Rows",
                    SkewRoute::Outside => "Outside",
                    SkewRoute::Clamp => "Clamp",
                    SkewRoute::OverLeft if left >= width => "OverLeft",
                    SkewRoute::OverLeft => "OverLeft below the width",
                };
                *seen.entry(route).or_default() += 1;
                if matches!(t.route, SkewRoute::Columns | SkewRoute::Rows) {
                    *seen
                        .entry(if t.single { "single" } else { "multi" })
                        .or_default() += 1;
                }
                if t.wide {
                    *seen.entry("wide").or_default() += 1;
                }
                if let Some(inside) = t.telescope {
                    *seen
                        .entry(if inside {
                            "telescoped"
                        } else {
                            "whole step cut"
                        })
                        .or_default() += 1;
                }
            }
        }
    }
    let names = [
        "Columns",
        "Rows",
        "Outside",
        "Clamp",
        "OverLeft",
        "single",
        "multi",
        "wide",
        "telescoped",
        "whole step cut",
        "row_spans missed",
        "row_spans cut walk",
    ];
    for name in names {
        assert!(
            seen.get(name).is_some_and(|&n| n > 0),
            "route {name} never taken: {seen:?}"
        );
    }
}

/// The work of a skewed row is its paints and a sixteenth of what is examined and paints nothing,
/// both counted here pixel row by pixel row; of a row by [`Placement::met_row`], where all that is
/// looked at paints, a quarter of its samples and rows.
#[test]
fn skew_work_weighs_what_paints_nothing() {
    let turned = |(w, h): (u32, u32), size: f64| {
        let (sin, cos) = 27f64.to_radians().sin_cos();
        let (x, y) = (f64::from(w) * size, f64::from(h) * size);
        let ctm = page_ctm(
            [x * cos, x * sin, -y * sin, y * cos, 40.0, 10.0],
            100.0,
            72.0,
        );
        let (kind, context) = (Kind::Image, Context::Page);
        Placement::new(&ctm, w, h, Branch::Color, kind, context, &Rules::default())
    };
    let ways = [
        ("finer", (300, 6), 0.2),
        ("wider", (8, 3), 5.0),
        ("missed", (300, 6), 0.2),
    ];
    for (way, size, sample) in ways {
        let p = turned(size, sample);
        assert_eq!(p.orientation, Orientation::Skew);
        let mut visible = p.bounds();
        if way == "missed" {
            // The rows of the image, columns beside it.
            (visible.x0, visible.x1) = (visible.x1 + 10, visible.x1 + 20);
        }
        let (mut painted, mut examined) = (0u64, 0u64);
        for j in 0..p.height {
            let before = (painted, examined);
            for i in 0..p.width {
                let quad =
                    [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(i, j)| p.corner(i, j));
                let lo = quad.iter().map(|c| c.1).min().expect("four corners");
                let hi = quad.iter().map(|c| c.1).max().expect("four corners");
                examined += 1;
                for y in visible.y0..visible.y1 {
                    let centre = 256 * i64::from(y) + 128;
                    if lo > centre || centre >= hi {
                        continue;
                    }
                    let cells = quad_cells(&quad, i64::from(y)).is_some_and(|(a, b)| {
                        a.max(i128::from(visible.x0)) < b.min(i128::from(visible.x1))
                    });
                    match cells {
                        true => painted += 1,
                        false => examined += 1,
                    }
                }
            }
            let (of_row, looked) = (painted - before.0, examined - before.1);
            let mut calls = 0;
            let work = p
                .row_spans(j, &visible, u64::MAX, |_, _, _, _| calls += 1)
                .expect("no limit");
            assert_eq!(calls, of_row, "{way}, row {j}: the paints");
            assert_eq!(
                work,
                of_row + looked.div_ceil(16),
                "{way}, row {j}: the work"
            );
        }
        assert_eq!(painted == 0, way == "missed", "{way}: {painted} painted");
        assert!(examined > 0, "{way}");
    }
    // Every sample of `met_row` paints in each row it is looked at in.
    let p = turned((300, 6), 0.2);
    assert!(!p.skew_by_centres());
    for j in 0..p.height {
        let mut looked = 0u64;
        let mut last = None;
        let paint = |_, _, _, i| {
            looked += 1 + u64::from(last != Some(i));
            last = Some(i);
        };
        let work = p
            .met_row(j, &p.bounds(), u64::MAX, paint)
            .expect("no limit");
        assert_eq!(work, looked.div_ceil(4), "row {j}");
    }
}

/// On T1's placements and visible rectangles, every row outside [`Placement::rows_meeting`]
/// gives no paint by the sample walk, and the range is empty for an empty rectangle.
///
#[test]
fn skew_rows_meeting_hold_every_paint() {
    let mut rng = Rng(0x5127_6002);
    let (mut outside, mut cut) = (0u32, 0u32);
    for case in 0..512 {
        let (w, h) = (rng.range(1, 64) as u32, rng.range(1, 64) as u32);
        let size = [rng.range(13, 255), rng.range(256, 1024)][case % 2];
        let p = t1_placement(&mut rng, (w, h), size, case % 7 == 3, case % 23 == 5);
        let visible = t1_visible(&mut rng, &p);
        let (j0, j1) = p.rows_meeting(&visible);
        let label = format!("case {case}: {p:?} {visible:?} rows {j0} to {j1}");
        assert!(j0 <= j1 && j1 <= h, "{label}");
        if visible.is_empty() {
            assert_eq!(j0, j1, "{label}");
        }
        cut += u32::from(j0 > 0 || j1 < h);
        for j in (0..j0).chain(j1..h) {
            let mut painted = false;
            p.skew_walk(j, &visible, u64::MAX, |_, _, _, _| painted = true)
                .expect("no work limit");
            assert!(!painted, "{label}: row {j} paints");
            outside += 1;
        }
    }
    assert!(
        cut > 50 && outside > 500,
        "{cut} cut ranges, {outside} rows outside"
    );
}

/// `quad_holds` decides as `quad_cells` on every ordered quad of corners on the grid {0, 128,
/// 256, 384}² (degenerate ones included), at the pixels x, y in {0, 1}, whose centres 128 and 384
/// lie on the grid's lines: corners on centres and on cell edges, ties at the intersections.
///
#[test]
fn quad_holds_equals_quad_cells() {
    let grid = [0i64, 128, 256, 384];
    let points: Vec<(i64, i64)> = grid
        .iter()
        .flat_map(|&x| grid.iter().map(move |&y| (x, y)))
        .collect();
    let mut compared = 0u32;
    for &a in &points {
        for &b in &points {
            for &c in &points {
                for &d in &points {
                    let quad = [a, b, c, d];
                    for y in 0..2 {
                        let cells = quad_cells(&quad, y);
                        for x in 0..2 {
                            let want = cells
                                .is_some_and(|(x0, x1)| x0 <= i128::from(x) && i128::from(x) < x1);
                            assert_eq!(quad_holds(&quad, x, y), want, "{quad:?} at ({x}, {y})");
                            compared += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(compared, 1 << 18);
}

// ------------------------------------------------------------ the pixel centres

/// One axis of T1: the edges from `lo` to `hi` and the samples between them, in 1/256 px, half of
/// the edges on a pixel centre, some at one sample a pixel.
fn centres_axis(rng: &mut Rng) -> (i64, i64, u32) {
    let n = rng.range(1, 5);
    let centre = |rng: &mut Rng| 256 * rng.range(-3, 6) + 128;
    let side = rng.range(26, 1536);
    let (lo, hi) = match rng.range(0, 3) {
        0 => {
            let lo = rng.range(-768, 1536);
            (lo, lo + side)
        }
        1 => {
            let lo = centre(rng);
            (lo, lo + side)
        }
        2 => {
            let hi = centre(rng);
            (hi - side, hi)
        }
        _ => {
            let lo = centre(rng);
            let pixels = if rng.next().is_multiple_of(2) {
                n
            } else {
                rng.range(1, 6)
            };
            (lo, lo + 256 * pixels)
        }
    };
    (lo, hi, n as u32)
}

/// T1: an upright placement by [`Context::Centres`] paints the cells whose centres lie in [a, b)
/// of its outer edges (ISO 32000-2, 10.7.4), counted from the matrix, each once, with a sample
/// whose interval holds the centre: both poses, both signs, the three branches, an image and a
/// stencil mask. T2: an overhang adds exactly the next row or column with the end sample, and
/// every reader of the painted pixels agrees with [`Placement::row_spans`].
#[test]
fn centres_paint_the_half_open_region() {
    let seed = 0x5393_0001;
    let mut rng = Rng(seed);
    let page = PixelRect {
        x0: -12,
        y0: -12,
        x1: 16,
        y1: 16,
    };
    let (mut painted, mut nothing) = (0, 0);
    for case in 0..12_000 {
        let (along, across) = (centres_axis(&mut rng), centres_axis(&mut rng));
        let flip = |rng: &mut Rng, (lo, hi, _): (i64, i64, u32)| {
            let (from, side) = match rng.next().is_multiple_of(2) {
                true => (lo, hi - lo),
                false => (hi, lo - hi),
            };
            (from as f32 / 256.0, side as f32 / 256.0)
        };
        let ((e, a), (f, d)) = (flip(&mut rng, along), flip(&mut rng, across));
        let landscape = rng.next().is_multiple_of(2);
        let ctm = match landscape {
            true => [0.0, a, d, 0.0, f, e],
            false => [a, 0.0, 0.0, d, e, f],
        };
        let branch = BRANCHES[(rng.next() % 4) as usize];
        let kind = [Kind::Image, Kind::Stencil][(rng.next() % 2) as usize];
        let mut p = Placement::new(
            &ctm,
            along.2,
            across.2,
            branch,
            kind,
            Context::Centres,
            &Rules::default(),
        );
        let label = format!("case {case}, seed {seed:#x}: {ctm:?} {along:?} {across:?} {branch:?}");
        // By hand: the cells of an axis with the centre 256x + 128 in [lo, hi), and the next one.
        let cells = |(lo, hi, _): (i64, i64, u32)| -> Vec<i64> {
            (-12..16)
                .filter(|x| (lo..hi).contains(&(256 * x + 128)))
                .collect()
        };
        let next = |(_, hi, _): (i64, i64, u32)| (-12..16).find(|x| 256 * x + 128 >= hi).unwrap();
        let (columns, rows) = (cells(along), cells(across));
        let mut want = Vec::new();
        for &c in &columns {
            for &r in &rows {
                want.push(if landscape { (r, c) } else { (c, r) });
            }
        }
        want.sort_unstable();
        assert_eq!(p.along, along_by_table(&p, branch), "{label}: the rule");
        let own = spans_of(&p, &page);
        let got: Vec<(i64, i64)> = (own.iter())
            .map(|&(x, y, _, _)| (i64::from(x), i64::from(y)))
            .collect();
        assert_eq!(got, want, "{label}: the pixels");
        assert_eq!(own, brute_ortho(&p, &page), "{label}: the samples");
        painted += usize::from(!own.is_empty());
        nothing += usize::from(own.is_empty());

        // T2: the overhang, x and y of the device.
        p.over = (rng.next().is_multiple_of(2), rng.next().is_multiple_of(2));
        let (over_along, over_across) = match landscape {
            true => (p.over.1, p.over.0),
            false => p.over,
        };
        let (dda_along, dda_across) = p.axes();
        let steps = |dda: &Dda, edge: Edge, cells: &[i64], over: Option<i64>| {
            let mut out: Vec<(i32, u32)> = (cells.iter())
                .map(|&x| (x as i32, brute_step(dda, x, edge).unwrap() as u32))
                .collect();
            let end = if dda.d < 0 { 0 } else { dda.n - 1 };
            out.extend(over.map(|x| (x as i32, end as u32)));
            out
        };
        let columns = steps(
            &dda_along,
            p.along,
            &columns,
            over_along.then(|| next(along)),
        );
        let rows = steps(
            &dda_across,
            Edge::Low,
            &rows,
            over_across.then(|| next(across)),
        );
        let mut want = Vec::new();
        for &(c, i) in &columns {
            for &(r, j) in &rows {
                want.push(if landscape {
                    (r, c, i, j)
                } else {
                    (c, r, i, j)
                });
            }
        }
        want.sort_unstable();
        assert_eq!(spans_of(&p, &page), want, "{label} {:?}: overhang", p.over);
        let (x0, y0) = (rng.range(-6, 6) as i32, rng.range(-6, 6) as i32);
        let part = PixelRect {
            x0,
            y0,
            x1: x0 + rng.range(1, 9) as i32,
            y1: y0 + rng.range(1, 9) as i32,
        };
        for visible in [page, part] {
            readers_follow_row_spans(&p, &visible, &format!("{label} {:?} {visible:?}", p.over));
        }
    }
    assert!(painted > 5000 && nothing > 500, "{painted} {nothing}");
}

/// Every reader of an upright placement gives the paints of [`Placement::row_spans`] in `visible`.
fn readers_follow_row_spans(p: &Placement, visible: &PixelRect, label: &str) {
    let samples = p.row_samples(visible).expect(label);
    let (j0, j1) = p.rows_meeting(visible);
    let bounds = p.bounds();
    let plan = p.row_plan(visible);
    if p.orientation == Orientation::Portrait {
        plan_follows_row_spans(p, visible, label);
        assert_eq!(plan, None, "{label}");
    }
    let mut boxed: Option<(i32, i32, i32, i32)> = None;
    for j in 0..p.height {
        let mut spans = Vec::new();
        p.row_spans(j, visible, u64::MAX, |y, x0, x1, i| {
            spans.push((y, x0, x1, i))
        })
        .expect(label);
        let mut order: Vec<u32> = Vec::new();
        for &(y, x0, x1, i) in &spans {
            if order.last() != Some(&i) && !order.contains(&i) {
                order.push(i);
            }
            let (a, b, c, d) = boxed.unwrap_or((x0, y, x1, y + 1));
            boxed = Some((a.min(x0), b.min(y), c.max(x1), d.max(y + 1)));
        }
        assert_eq!(p.row_paints(j, visible), !spans.is_empty(), "{label} {j}");
        if !spans.is_empty() {
            assert!(j0 <= j && j < j1, "{label}: row {j} of {j0} to {j1}");
            assert_eq!(samples, order, "{label} row {j}");
        }
        if let Some(plan) = &plan {
            let mut want = Vec::new();
            if let Some((x0, x1)) = p.row_extent(j, visible) {
                for (y, i) in (plan.y0..).zip(&plan.samples) {
                    want.extend(i.map(|i| (y, x0, x1, i)));
                }
            }
            assert_eq!(spans, want, "{label} row {j}: the plan's paints");
        }
    }
    let cut = bounds.intersect(visible);
    assert_eq!(
        boxed,
        (!cut.is_empty()).then_some((cut.x0, cut.y0, cut.x1, cut.y1)),
        "{label}: the bounds"
    );
}

/// The corners of a placement saturate, by the centres at 2⁴⁰, at 45 degrees with every side and
/// the origin there, so nothing overflows in the parallelograms of a huge skew matrix (the test
/// runs with overflow checks).
#[test]
fn huge_skew_matrices_saturate() {
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: 100,
        y1: 100,
    };
    let bound = 1i64 << 40;
    for v in [1e16f32, 1e30, f32::MAX] {
        for (a, b, c, d) in [
            (v, v, -v, v),
            (v, -v, v, v),
            (-v, v / 2.0, v / 3.0, v),
            (v, 7.0, -9.0, -v),
        ] {
            for ((e, f), (w, h)) in [(0.0, 0.0), (v, -v), (-v, v), (-v, -v)]
                .into_iter()
                .flat_map(|at| [(3, 2), (1, 1), (2, 2)].map(|size| (at, size)))
            {
                let ctm = [a, b, c, d, e, f];
                let p = Placement::new(
                    &ctm,
                    w,
                    h,
                    Branch::Color,
                    Kind::Image,
                    Context::Centres,
                    &Rules::default(),
                );
                assert_eq!(p.orientation, Orientation::Skew, "{ctm:?}");
                for (x, y) in [p.origin, p.row, p.column] {
                    assert!(x.abs() <= bound && y.abs() <= bound, "{ctm:?}: {x} {y}");
                }
                for j in 0..p.height {
                    let mut inside = true;
                    p.row_spans(j, &page, u64::MAX, |y, x0, x1, _| {
                        inside &= (0..100).contains(&y) && 0 <= x0 && x0 < x1 && x1 <= 100;
                    })
                    .unwrap();
                    assert!(inside, "{ctm:?} row {j}");
                }
            }
        }
    }
}

/// The pixels in the middle of an image 20 million px wide, past the 8.4 million of `int32` in
/// `fixed`, take the samples of the exact map, upright and slanted. The middle lies at the corner
/// of four samples; no centre lies on an edge.
#[test]
fn an_image_past_int32_keeps_its_samples() {
    let page = PixelRect {
        x0: 0,
        y0: 0,
        x1: 64,
        y1: 64,
    };
    for (a, b, c, d) in [
        (20_000_000i64, 0i64, 0i64, -20_000_000i64),
        (0, 20_000_000, 20_000_000, 0),
        (20_000_000, 6_000_000, -6_000_000, 20_000_000),
    ] {
        let (e, f) = (32 - (a + c) / 2, 32 - (b + d) / 2);
        let ctm = [a, b, c, d, e, f].map(|v| v as f32);
        let p = Placement::new(
            &ctm,
            2,
            2,
            Branch::Color,
            Kind::Image,
            Context::Centres,
            &Rules::default(),
        );
        assert_eq!(p.interpolation(), None, "{ctm:?}: no size of the filter");
        let mut got = vec![None; 64 * 64];
        for j in 0..2 {
            p.row_spans(j, &page, u64::MAX, |y, x0, x1, i| {
                for x in x0..x1 {
                    got[(y * 64 + x) as usize] = Some((i, j));
                }
            })
            .unwrap();
        }
        for (at, got) in got.into_iter().enumerate() {
            // Twice the centre less the origin; (u, v) of the unit square over twice the
            // determinant, the rows from v = 1 down.
            let (x, y) = (2 * (at as i64 % 64 - e) + 1, 2 * (at as i64 / 64 - f) + 1);
            let det = i128::from(a * d - b * c);
            let u = i128::from(d) * i128::from(x) - i128::from(c) * i128::from(y);
            let v = i128::from(a) * i128::from(y) - i128::from(b) * i128::from(x);
            let sample = |n: i128| (n * det.signum() > det.abs()) as u32;
            let want = (sample(u), 1 - sample(v));
            assert_eq!(got, Some(want), "{ctm:?}: pixel {}, {}", at % 64, at / 64);
        }
    }
}

//

/// Whether [a, b), or the point a where it is empty, shares a point with the cell `x`.
fn shares(a: i64, b: i64, x: i64) -> bool {
    let (lo, hi) = (256 * x, 256 * x + 256);
    match a < b {
        true => a < hi && b > lo,
        false => (lo..hi).contains(&a),
    }
}

/// The least and the greatest x of `quad` in the closed strip between the lines `lo` and `hi`, as
/// fractions: the figure cut by one line, then by the other.
fn strip_of(quad: &[(i64, i64); 4], lo: i64, hi: i64) -> Option<((i128, i128), (i128, i128))> {
    // A point (x, y, d) is (x / d, y / d), d > 0.
    type P = (i128, i128, i128);
    let cut = |points: Vec<P>, line: i128, keep_over: bool| -> Vec<P> {
        let over = |p: &P| {
            let v = p.1 - line * p.2;
            if keep_over { v } else { -v }
        };
        let mut out = Vec::new();
        for (k, p) in points.iter().enumerate() {
            let q = &points[(k + 1) % points.len()];
            let (a, b) = (over(p), over(q));
            if a >= 0 {
                out.push(*p);
            }
            if a.signum() * b.signum() < 0 {
                // p + (q − p) · t, t = u / (u − v) for the distances u = a / p.2, v = b / q.2.
                let (u, v) = (a * q.2, b * p.2);
                let d = (u - v) * p.2 * q.2;
                let at = |p1: i128, q1: i128| p1 * q.2 * (u - v) + (q1 * p.2 - p1 * q.2) * u;
                let s = d.signum();
                out.push((s * at(p.0, q.0), s * at(p.1, q.1), s * d));
            }
        }
        out
    };
    let points = (quad.iter())
        .map(|p| (i128::from(p.0), i128::from(p.1), 1))
        .collect();
    let points = cut(points, i128::from(lo), true);
    let points = cut(points, i128::from(hi), false);
    let less = |a: &P, b: &P| (a.0 * b.2).cmp(&(b.0 * a.2));
    let (a, b) = (
        points.iter().min_by(|a, b| less(a, b))?,
        points.iter().max_by(|a, b| less(a, b))?,
    );
    Some(((a.0, a.2), (b.0, b.2)))
}

/// The cells of each sample of `p` by a direct count over the pixels of `box_`: (y, x, i, j).
fn met_by_hand(p: &Placement, box_: &PixelRect) -> Vec<(i32, i32, u32, u32)> {
    let mut out = Vec::new();
    let (along, across) = p.axes();
    let axis = |dda: &Dda, edge: Edge, k: u32, x: i32| {
        let (a, b) = (dda.at(i64::from(k)), dda.at(i64::from(k) + 1));
        let (a, b, x) = (a.min(b), a.max(b), i64::from(x));
        let centre = 256 * x + 128;
        match (dda.d.abs() >= 256 * dda.n, edge) {
            (false, _) => shares(a, b, x),
            (true, Edge::Low) => a <= centre && centre < b,
            (true, Edge::High) => a < centre && centre <= b,
        }
    };
    for (j, i) in (0..p.height).flat_map(|j| (0..p.width).map(move |i| (j, i))) {
        let quad = [
            p.corner(i, j),
            p.corner(i + 1, j),
            p.corner(i + 1, j + 1),
            p.corner(i, j + 1),
        ];
        let (ys, xs) = (quad.map(|p| p.1), quad.map(|p| p.0));
        let (ymin, ymax) = (*ys.iter().min().unwrap(), *ys.iter().max().unwrap());
        for (y, x) in (box_.y0..box_.y1).flat_map(|y| (box_.x0..box_.x1).map(move |x| (y, x))) {
            let met = match p.orientation {
                Orientation::Portrait => {
                    axis(&along, p.along, i, x) && axis(&across, Edge::Low, j, y)
                }
                Orientation::Landscape => {
                    axis(&along, p.along, i, y) && axis(&across, Edge::Low, j, x)
                }
                Orientation::Skew if p.skew_by_centres() => {
                    let mut inside = false;
                    parallelogram(
                        &quad,
                        &PixelRect {
                            x0: x,
                            y0: y,
                            x1: x + 1,
                            y1: y + 1,
                        },
                        |_, _, _| inside = true,
                    );
                    inside
                }
                Orientation::Skew => {
                    let near = |v: &[i64; 4], x: i32| {
                        let (a, b) = (*v.iter().min().unwrap(), *v.iter().max().unwrap());
                        shares(a, b, i64::from(x))
                    };
                    near(&xs, x) && shares(ymin, ymax, i64::from(y)) && {
                        let lo = 256 * i64::from(y);
                        let (a, b) = strip_of(&quad, lo, lo + 256).expect("the row has a part");
                        let (from, to) = (256 * i128::from(x), 256 * i128::from(x) + 256);
                        match a.0 * b.1 < b.0 * a.1 {
                            true => a.0 < to * a.1 && b.0 > from * b.1,
                            false => from * a.1 <= a.0 && a.0 < to * a.1,
                        }
                    }
                }
            };
            if met {
                out.push((y, x, i, j));
            }
        }
    }
    out.sort_unstable();
    out
}

/// The pixels of each sample, by the axes and by the rows of a skewed image, against a direct
/// count in integers: upright, turned and skewed, mirrored, steps under and over a pixel, edges
/// on the border of a pixel and empty intervals. No sample is without a pixel, no pixel of an
/// upright image without a sample; the rows, the bounds and the pixels covered whole are those
/// of the same count.
#[test]
fn samples_meet_their_pixels() {
    let mut rng = Rng(0x5404_0002);
    let (mut fine, mut coarse, mut skew_fine, mut skew_coarse, mut whole) = (0, 0, 0, 0, 0);
    for case in 0..700 {
        let (w, h) = (rng.range(1, 7) as u32, rng.range(1, 7) as u32);
        let skew = case % 7 >= 4;
        // The extent of an axis of n samples: whole pixels, hairs, or any number of units.
        let side = |rng: &mut Rng, n: u32| {
            let n = i64::from(n);
            let most = [3, 40, 256, 700][(rng.next() % 4) as usize];
            let d = match rng.next() % 3 {
                0 => 256 * rng.range(0, (n * most / 256).max(1)),
                1 => 128 * rng.range(1, (n * most / 128).max(1)),
                _ => rng.range(1, n * most),
            };
            if rng.next().is_multiple_of(2) { d } else { -d }
        };
        let origin = |rng: &mut Rng| match rng.next() % 3 {
            0 => 256 * rng.range(-3, 3),
            1 => 128 * rng.range(-6, 6),
            _ => rng.range(-800, 800),
        };
        let p = if skew {
            let size = [30, 200, 500, 1100][(rng.next() % 4) as usize];
            let mut p = t1_placement(&mut rng, (w, h), size, case % 5 == 0, false);
            p.origin = (origin(&mut rng), origin(&mut rng));
            p
        } else {
            let (e, f) = (origin(&mut rng), origin(&mut rng));
            let (a, d) = (side(&mut rng, w), side(&mut rng, h));
            let [a, d, e, f] = [a, d, e, f].map(|v| v as f32 / 256.0);
            let ctm = match rng.next().is_multiple_of(2) {
                true => [0.0, a, d, 0.0, e, f],
                false => [a, 0.0, 0.0, d, e, f],
            };
            let branch = BRANCHES[(rng.next() % 4) as usize];
            Placement::new(&ctm, w, h, branch, I, Context::Centres, &Rules::default())
        };
        let label = format!("case {case}: {p:?}");
        let b = p.met_bounds();
        let page = PixelRect {
            x0: b.x0 - 1,
            y0: b.y0 - 1,
            x1: b.x1 + 1,
            y1: b.y1 + 1,
        };
        let want = met_by_hand(&p, &page);
        for (j, i) in (0..h).flat_map(|j| (0..w).map(move |i| (j, i))) {
            assert!(
                want.iter().any(|&(_, _, a, b)| (a, b) == (i, j)),
                "{label}: sample {i}, {j} meets no pixel"
            );
        }
        // The bounds hold them all, each side touched but where the rule is the centre's.
        let sides = |of: fn(&(i32, i32, u32, u32)) -> i32| {
            let all = want.iter().map(of);
            (all.clone().min().unwrap(), all.max().unwrap() + 1)
        };
        let ((y0, y1), (x0, x1)) = (sides(|p| p.0), sides(|p| p.1));
        if p.orientation == Orientation::Skew && p.skew_by_centres() {
            assert!(
                b.x0 <= x0 && b.y0 <= y0 && b.x1 >= x1 && b.y1 >= y1,
                "{label}"
            );
        } else {
            assert_eq!((b.x0, b.y0, b.x1, b.y1), (x0, y0, x1, y1), "{label}");
        }
        let part = {
            let (x, y) = (
                rng.range(x0.into(), x1.into()),
                rng.range(y0.into(), y1.into()),
            );
            PixelRect {
                x0: x as i32,
                y0: y as i32,
                x1: x as i32 + rng.range(1, 4) as i32,
                y1: y as i32 + rng.range(1, 4) as i32,
            }
        };
        for visible in [page, part] {
            let want: Vec<_> = (want.iter().copied())
                .filter(|&(y, x, _, _)| {
                    (visible.x0..visible.x1).contains(&x) && (visible.y0..visible.y1).contains(&y)
                })
                .collect();
            let mut got = Vec::new();
            match p.met(&visible) {
                Some((along, across)) => {
                    let each = |met: &Met| -> Vec<(i32, u32)> {
                        (met.from..)
                            .zip(&met.steps)
                            .flat_map(|(x, &(a, b))| (a..b).map(move |k| (x, k)))
                            .collect()
                    };
                    for (y, j) in each(&across) {
                        let (a, b) = p.met_lines(j);
                        assert!((a..b).contains(&i64::from(y)), "{label}: the lines of {j}");
                        for (x, i) in each(&along) {
                            got.push(match p.orientation {
                                Orientation::Landscape => (x, y, i, j),
                                _ => (y, x, i, j),
                            });
                        }
                    }
                    assert!(
                        [&along, &across]
                            .iter()
                            .all(|m| m.steps.iter().all(|&(a, b)| a < b)),
                        "{label}: a pixel without a sample"
                    );
                }
                None => {
                    for j in 0..h {
                        let done = p.met_row(j, &visible, u64::MAX, |y, x0, x1, i| {
                            got.extend((x0..x1).map(|x| (y, x, i, j)));
                        });
                        assert!(done.is_ok(), "{label}");
                    }
                }
            }
            got.sort_unstable();
            assert_eq!(got, want, "{label} in {visible:?}");
            let (j0, j1) = p.met_rows(&visible);
            for &(_, _, _, j) in &want {
                assert!(
                    (j0..j1).contains(&j),
                    "{label} in {visible:?}: row {j} not asked"
                );
            }
            if p.orientation != Orientation::Skew && !want.is_empty() {
                let rows = (
                    want.iter().map(|p| p.3).min().unwrap(),
                    want.iter().map(|p| p.3).max().unwrap() + 1,
                );
                assert_eq!((j0, j1), rows, "{label} in {visible:?}");
            }
        }
        // Covered whole: along a fine axis the pixel lies between the ends of the image.
        let (along, across) = p.axes();
        let within = |dda: &Dda, edge: Edge, x: i32| {
            let (a, b) = (dda.at(0), dda.at(dda.n));
            let (lo, hi, x) = (a.min(b), a.max(b), 256 * i64::from(x));
            match (dda.d.abs() >= 256 * dda.n, edge) {
                (false, _) => lo <= x && x + 256 <= hi,
                (true, Edge::Low) => lo <= x + 128 && x + 128 < hi,
                (true, Edge::High) => lo < x + 128 && x + 128 <= hi,
            }
        };
        for (y, x) in (page.y0..page.y1).flat_map(|y| (page.x0..page.x1).map(move |x| (y, x))) {
            let covers = p.covers(x, y);
            match p.orientation {
                Orientation::Portrait => assert_eq!(
                    covers,
                    within(&along, p.along, x) && within(&across, Edge::Low, y),
                    "{label}: {x}, {y}"
                ),
                Orientation::Landscape => assert_eq!(
                    covers,
                    within(&along, p.along, y) && within(&across, Edge::Low, x),
                    "{label}: {x}, {y}"
                ),
                // Every point of a covered pixel lies in a sample.
                Orientation::Skew if !p.skew_by_centres() && covers => {
                    whole += 1;
                    for (u, v) in (0..=8).flat_map(|u| (0..=8).map(move |v| (32 * u, 32 * v))) {
                        let at = (256 * i128::from(x) + u, 256 * i128::from(y) + v);
                        let inside =
                            (0..h)
                                .flat_map(|j| (0..w).map(move |i| (i, j)))
                                .any(|(i, j)| {
                                    let quad = [
                                        p.corner(i, j),
                                        p.corner(i + 1, j),
                                        p.corner(i + 1, j + 1),
                                        p.corner(i, j + 1),
                                    ];
                                    let sides: Vec<i128> = (0..4)
                                        .map(|k| {
                                            let (a, b) = (quad[k], quad[(k + 1) % 4]);
                                            let d = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
                                            d.0 * (at.1 - i128::from(a.1))
                                                - d.1 * (at.0 - i128::from(a.0))
                                        })
                                        .collect();
                                    sides.iter().all(|&s| s >= 0) || sides.iter().all(|&s| s <= 0)
                                });
                        assert!(inside, "{label}: {x}, {y} at {u}, {v}");
                    }
                }
                Orientation::Skew => {}
            }
        }
        match (p.orientation, p.skew_by_centres()) {
            (Orientation::Skew, true) => skew_coarse += 1,
            (Orientation::Skew, false) => skew_fine += 1,
            _ => {
                for dda in [along, across] {
                    match dda.d.abs() >= 256 * dda.n {
                        true => coarse += 1,
                        false => fine += 1,
                    }
                }
            }
        }
    }
    assert!(fine > 300 && coarse > 100, "{fine} {coarse}");
    assert!(
        skew_fine > 100 && skew_coarse > 30,
        "{skew_fine} {skew_coarse}"
    );
    assert!(whole > 100, "{whole}");
}

/// The placement of finished rows gives each pixel its own sample, upright and turned.
#[test]
fn a_placement_of_pixels_is_one_to_one() {
    let rect = PixelRect {
        x0: -3,
        y0: 2,
        x1: 4,
        y1: 7,
    };
    for turned in [false, true] {
        let p = Placement::of_pixels(&rect, turned);
        assert_eq!(p.bounds(), rect, "{turned}");
        let want: Vec<_> = (rect.y0..rect.y1)
            .flat_map(|y| (rect.x0..rect.x1).map(move |x| (x, y)))
            .map(|(x, y)| ((x - rect.x0) as u32, (y - rect.y0) as u32, x, y))
            .map(|(a, b, x, y)| if turned { (x, y, b, a) } else { (x, y, a, b) })
            .collect();
        let mut got = spans_of(&p, &rect);
        got.sort_unstable_by_key(|&(x, y, _, _)| (y, x));
        assert_eq!(got, want, "{turned}");
    }
}
