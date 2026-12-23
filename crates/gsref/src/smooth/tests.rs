//! The class 'smooth colour' without gs. The rasters are built in the test. 'Without a mask — as
//! `compare`' is checked on the earlier test rasters by the tests of `classes`: `compare` goes
//! through the same path as `compare_smooth(.., None, ..)`.
use super::*;
use crate::classes::{Verdict, compare};
use crate::{Plane, Samples};

fn plate(bits: Bits, w: u32, h: u32, ink: impl Fn(u32, u32) -> u32) -> Rendered {
    let values = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    let ink = match bits {
        Bits::Eight => Samples::U8(values.map(|(x, y)| ink(x, y) as u8).collect()),
        Bits::Sixteen => Samples::U16(values.map(|(x, y)| ink(x, y) as u16).collect()),
    };
    Rendered {
        width: w,
        height: h,
        bits,
        plates: vec![Plane {
            name: b"Black".to_vec(),
            ink,
        }],
        rgb: None,
        composite: None,
    }
}

fn mask(w: u32, h: u32, inside: impl Fn(u32, u32) -> bool) -> Smooth {
    let mut m = Smooth::new(w, h);
    for y in 0..h {
        for x in 0..w {
            if inside(x, y) {
                m.set(x, y, Some(Source::Shade));
            }
        }
    }
    m
}

fn full(w: u32, h: u32) -> Smooth {
    mask(w, h, |_, _| true)
}

fn only(results: &UnitResults) -> &crate::UnitResult {
    assert_eq!(results.units.len(), 1);
    &results.units[0]
}

/// Threshold and threshold + 1 inside M: 'smooth colour' and 'real'; at 8 and 16 bits — each with
/// its own number of the pair (the pair here is deliberately not (T, 257·T), so that the numbers do
/// not coincide by chance).
#[test]
fn threshold_and_one_more_eight_and_sixteen() {
    let t = Thresholds {
        smooth_shade: Levels {
            eight: 7,
            sixteen: 1000,
        },
        ..Thresholds::default()
    };
    for (bits, limit) in [(Bits::Eight, 7), (Bits::Sixteen, 1000)] {
        for (delta, smooth, verdict) in [
            (limit, 1, Verdict::Tolerance),
            (limit + 1, 0, Verdict::Divergence),
        ] {
            let base = 20;
            let side = plate(bits, 5, 5, |x, y| {
                base + if (x, y) == (2, 2) { delta } else { 0 }
            });
            let reference = plate(bits, 5, 5, |_, _| base);
            let results = compare_smooth(&side, &reference, Some(&full(5, 5)), &t);
            let unit = only(&results);
            let stats = &unit.smooth[0];
            assert_eq!(stats.threshold, limit, "{bits:?}");
            assert_eq!(stats.smooth, smooth, "{bits:?} {delta}");
            assert_eq!(unit.real, 1 - smooth, "{bits:?} {delta}");
            assert_eq!((unit.rounding, unit.shift, unit.diff), (0, 0, 1));
            assert_eq!(results.verdict(), verdict, "{bits:?} {delta}");
        }
    }
}

/// The default pair is (T, 257·T) with T of step 0: at 16 bits the same boundary as at 8 bits.
#[test]
fn default_pair_is_t_and_257_t() {
    let t = Thresholds::default();
    assert_eq!(t.smooth(Source::Shade), t.smooth_shade);
    assert_eq!(t.smooth_shade, Levels::of_eight(SMOOTH_SHADE));
    assert_eq!(t.smooth_shade.sixteen, 257 * t.smooth_shade.eight);
    // A step of 8 bits in 16 bits is 257: T levels of 8 bits = 257·T levels of 16 bits.
    for (bits, step) in [(Bits::Eight, 1), (Bits::Sixteen, 257)] {
        let limit = t.smooth_shade.at(bits);
        for (levels, smooth) in [(SMOOTH_SHADE, 1), (SMOOTH_SHADE + 1, 0)] {
            let delta = levels * step;
            let side = plate(bits, 3, 3, |x, y| if (x, y) == (1, 1) { delta } else { 0 });
            let reference = plate(bits, 3, 3, |_, _| 0);
            let results = compare_smooth(&side, &reference, Some(&full(3, 3)), &t);
            assert_eq!(only(&results).smooth[0].smooth, smooth, "{bits:?} {levels}");
            assert_eq!(delta <= limit, smooth == 1);
        }
    }
}

/// Pair (0, 0): any |Δ| ≥ 1 inside M is 'real'.
#[test]
fn zero_pair_makes_any_difference_real() {
    let t = Thresholds {
        smooth_shade: Levels::of_eight(0),
        ..Thresholds::default()
    };
    for bits in [Bits::Eight, Bits::Sixteen] {
        let side = plate(bits, 4, 4, |x, _| 10 + u32::from(x == 1));
        let reference = plate(bits, 4, 4, |_, _| 10);
        let results = compare_smooth(&side, &reference, Some(&full(4, 4)), &t);
        let unit = only(&results);
        assert_eq!((unit.real, unit.rounding, unit.smooth[0].smooth), (4, 0, 0));
        assert_eq!(results.verdict(), Verdict::Divergence);
        // The same difference without a mask is rounding.
        assert_eq!(only(&compare(&side, &reference, &t)).rounding, 4);
    }
}

/// A rectangle with a shift of 1 pixel and a stripe of +1 are outside M; M is where the rasters are
/// equal. The classes outside M are the same as those of `compare` without a mask.
#[test]
fn outside_mask_keeps_old_classes() {
    let reference = plate(Bits::Eight, 30, 20, |x, y| {
        if (5..15).contains(&x) && (5..15).contains(&y) {
            200
        } else if y == 18 {
            40
        } else {
            0
        }
    });
    let side = plate(Bits::Eight, 30, 20, |x, y| {
        if (6..16).contains(&x) && (5..15).contains(&y) {
            200
        } else if y == 18 {
            41
        } else {
            0
        }
    });
    let t = Thresholds::default();
    let plain = compare(&side, &reference, &t);
    let m = mask(30, 20, |x, y| x >= 20 && y < 17);
    let masked = compare_smooth(&side, &reference, Some(&m), &t);
    let (a, b) = (only(&plain), only(&masked));
    assert!(a.shift > 0 && a.rounding > 0);
    assert_eq!(
        (
            a.diff,
            a.rounding,
            a.shift,
            a.shift_plus,
            a.shift_minus,
            a.real
        ),
        (
            b.diff,
            b.rounding,
            b.shift,
            b.shift_plus,
            b.shift_minus,
            b.real
        )
    );
    assert_eq!(
        (&a.biased_groups, a.page_bias, &a.marks, &a.regions),
        (&b.biased_groups, b.page_bias, &b.marks, &b.regions)
    );
    assert_eq!(masked.verdict(), plain.verdict());
    // The mask only counts M: there is no difference in it.
    let stats = &b.smooth[0];
    assert_eq!(
        (stats.mask, stats.smooth, stats.max_delta, stats.at_max),
        (170, 0, 0, 170)
    );
}

/// Systematic +1 inside M: 'smooth colour', without the mark 'systematic rounding'; an edge shift
/// inside M (|Δ| not more than the threshold) — without a skew of the groups. Without a mask — both
/// are present.
#[test]
fn systematic_difference_inside_mask() {
    let t = Thresholds::default();
    let reference = plate(Bits::Eight, 20, 20, |_, _| 100);
    let side = plate(Bits::Eight, 20, 20, |_, _| 101);
    let plain = compare(&side, &reference, &t);
    assert!(only(&plain).marks.systematic_rounding > 0);
    let masked = compare_smooth(&side, &reference, Some(&full(20, 20)), &t);
    let unit = only(&masked);
    assert_eq!(unit.marks.systematic_rounding, 0);
    assert_eq!((unit.rounding, unit.smooth[0].smooth), (0, 400));
    assert_eq!(masked.verdict(), Verdict::Tolerance);

    // An edge with a step of 10 (not more than T = 13) is shifted by 1 pixel to the right over the
    // whole height: a group of one sign.
    let edge = |shift: u32| move |x: u32, _: u32| if x >= 10 + shift { 10 } else { 0 };
    let reference = plate(Bits::Eight, 20, 20, edge(0));
    let side = plate(Bits::Eight, 20, 20, edge(1));
    let plain = compare(&side, &reference, &t);
    assert!(!only(&plain).biased_groups.is_empty());
    let masked = compare_smooth(&side, &reference, Some(&full(20, 20)), &t);
    let unit = only(&masked);
    assert!(unit.biased_groups.is_empty() && !unit.page_bias);
    assert_eq!((unit.shift, unit.smooth[0].smooth), (0, 20));
    assert_eq!(masked.verdict(), Verdict::Tolerance);
}

/// A mask of a size other than the raster of the side — `side.format`; the mask is in the
/// coordinates of the side.
#[test]
fn mask_size_and_coordinates() {
    let t = Thresholds::default();
    let reference = plate(Bits::Eight, 5, 5, |_, _| 0);
    let side = plate(
        Bits::Eight,
        6,
        5,
        |x, y| if (x, y) == (4, 2) { 10 } else { 0 },
    );
    for bad in [full(5, 5), full(6, 4)] {
        let results = compare_smooth(&side, &reference, Some(&bad), &t);
        assert_eq!(results.refusal, Some("side.format"));
        assert_eq!(results.verdict(), Verdict::SideRefusal);
    }
    let mut short = full(6, 5);
    short.sources.pop();
    assert_eq!(
        compare_smooth(&side, &reference, Some(&short), &t).refusal,
        Some("side.format")
    );
    // The side is wider than the reference: pixel (4, 2) in M of the side — 'smooth colour'; M only
    // in column 5 (outside the common part) — as without a mask.
    let at = mask(6, 5, |x, y| (x, y) == (4, 2));
    let unit = only(&compare_smooth(&side, &reference, Some(&at), &t)).clone();
    assert_eq!((unit.smooth[0].smooth, unit.real), (1, 0));
    let beyond = mask(6, 5, |x, _| x == 5);
    assert_eq!(
        compare_smooth(&side, &reference, Some(&beyond), &t),
        compare(&side, &reference, &t)
    );
}

/// An empty mask (not a single M pixel) — the result is as without a mask: 8 and 16 bits, RGB,
/// different sizes and sets of plates.
#[test]
fn empty_mask_equals_no_mask() {
    let t = Thresholds::default();
    let mut cases = Vec::new();
    for bits in [Bits::Eight, Bits::Sixteen] {
        let a = plate(bits, 9, 7, |x, y| (x * 37 + y * 11) % 200);
        let b = plate(bits, 9, 7, |x, y| (x * 37 + y * 13) % 200);
        cases.push((a.clone(), b.clone()));
        let mut wider = plate(bits, 10, 7, |x, y| (x * 7 + y) % 90);
        let die = Plane {
            name: b"Die".to_vec(),
            ink: wider.plates[0].ink.clone(),
        };
        wider.plates.push(die);
        cases.push((wider, b));
    }
    let rgb = |shift: u8| Rendered {
        width: 4,
        height: 3,
        bits: Bits::Eight,
        plates: Vec::new(),
        rgb: Some(
            [b"R", b"G", b"B"]
                .iter()
                .map(|name| Plane {
                    name: name.to_vec(),
                    ink: Samples::U8((0..12u8).map(|v| v.wrapping_mul(19) ^ shift).collect()),
                })
                .collect(),
        ),
        composite: None,
    };
    cases.push((rgb(0), rgb(3)));
    for (side, reference) in &cases {
        let empty = Smooth::new(side.width, side.height);
        let plain = compare(side, reference, &t);
        assert_eq!(compare_smooth(side, reference, None, &t), plain);
        assert_eq!(compare_smooth(side, reference, Some(&empty), &t), plain);
        assert!(plain.units.iter().all(|u| u.smooth.is_empty()));
    }
}

/// Report fields: M pixels, 'smooth colour', the largest |Δ| in M with the 'real' ones and the
/// number of pixels at it, histogram from 1 to the threshold; for RGB |Δ| is the largest over
/// channels.
#[test]
fn stats_fields() {
    let t = Thresholds {
        smooth_shade: Levels::of_eight(5),
        ..Thresholds::default()
    };
    let deltas = [0, 1, 1, 2, 5, 9, 9, 0];
    let reference = plate(Bits::Eight, 8, 1, |_, _| 50);
    let side = plate(Bits::Eight, 8, 1, |x, _| 50 + deltas[x as usize]);
    let results = compare_smooth(&side, &reference, Some(&mask(8, 1, |x, _| x < 7)), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(stats.source, Source::Shade);
    assert_eq!((stats.threshold, stats.mask, stats.smooth), (5, 7, 4));
    assert_eq!((stats.max_delta, stats.at_max), (9, 2));
    // Above the threshold 2 of 7 M pixels — over the tolerance: both are 'real'.
    assert_eq!((stats.above, stats.over, stats.edge_shift), (2, true, 0));
    assert_eq!(
        stats
            .histogram
            .iter()
            .map(|(d, n)| (*d, *n))
            .collect::<Vec<_>>(),
        [(1, 2), (2, 1), (5, 1)]
    );
    assert_eq!(
        (unit.diff, unit.real, unit.real_maxd, unit.real_comps),
        (6, 2, 9, 1)
    );

    let rgb = |values: [u8; 3]| Rendered {
        width: 1,
        height: 1,
        bits: Bits::Eight,
        plates: Vec::new(),
        rgb: Some(
            values
                .iter()
                .zip([b"R", b"G", b"B"])
                .map(|(&v, name)| Plane {
                    name: name.to_vec(),
                    ink: Samples::U8(vec![v]),
                })
                .collect(),
        ),
        composite: None,
    };
    let results = compare_smooth(
        &rgb([10, 14, 12]),
        &rgb([10, 10, 10]),
        Some(&full(1, 1)),
        &t,
    );
    let stats = &only(&results).smooth[0];
    assert_eq!((stats.max_delta, stats.smooth), (4, 1));
    assert_eq!(stats.histogram.get(&4), Some(&1));
}

/// For a side without its own mask `render_smooth` = `render` without a mask.
#[test]
fn side_without_mask_by_default() {
    use crate::side::{Refusal, Side};
    use crate::{Device, Input, Recipe};
    struct Fixed(Rendered);
    impl Side for Fixed {
        fn name(&self) -> String {
            "fixed".into()
        }
        fn render(&self, _: &Input, _: u32, _: &Recipe) -> Result<Rendered, Refusal> {
            Ok(self.0.clone())
        }
    }
    let raster = plate(Bits::Eight, 2, 2, |x, _| x);
    let side = Fixed(raster.clone());
    let input = Input {
        path: "in.pdf".into(),
        label: None,
        sha256: [0; 32],
        tags: Vec::new(),
    };
    let recipe = Recipe::new(Device::Tiffsep, 72);
    assert_eq!(side.render_smooth(&input, 1, &recipe), Ok((raster, None)));
}

/// A 100 × 100 square in M (10 000 pixels), background 100; `hits` single pixels — +`delta` (every
/// other pixel along the row and along the column: no neighbour candidates, decision (A)).
fn scattered(hits: u32, delta: u32) -> (Rendered, Rendered) {
    let reference = plate(Bits::Eight, 100, 100, |_, _| 100);
    let side = plate(Bits::Eight, 100, 100, move |x, y| {
        let hit = x % 2 == 0 && y % 2 == 0 && (y / 2) * 50 + x / 2 < hits;
        100 + if hit { delta } else { 0 }
    });
    (side, reference)
}

/// Tolerance (B): single pixels above the threshold, not more than 1 pixel per 10 000 pixels of M —
/// 'smooth colour'; more (`count · 10 000 > N_M`) — all such pixels are 'real'.
#[test]
fn tolerance_one_per_ten_thousand() {
    let t = Thresholds::default();
    assert_eq!(t.smooth_per(Source::Shade), SMOOTH_SHADE_PER);
    let delta = SMOOTH_SHADE + 7;
    for (hits, verdict) in [(1, Verdict::Tolerance), (2, Verdict::Divergence)] {
        let (side, reference) = scattered(hits, delta);
        let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.above, stats.spots),
            (10_000, u64::from(hits), 0)
        );
        assert_eq!(stats.over, hits == 2);
        assert_eq!(unit.real, if hits == 2 { 2 } else { 0 });
        assert_eq!(results.verdict(), verdict, "{hits}");
    }
    // M one pixel less than 10 000: one pixel above the threshold is already over the tolerance.
    let (side, reference) = scattered(1, delta);
    let m = mask(100, 100, |x, y| (x, y) != (99, 99));
    let results = compare_smooth(&side, &reference, Some(&m), &t);
    assert_eq!(
        (only(&results).smooth[0].mask, only(&results).real),
        (9_999, 1)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    // Without a tolerance (0) any pixel above the threshold is 'real'.
    let strict = Thresholds {
        smooth_shade_per: 0,
        ..Thresholds::default()
    };
    let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &strict);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// The threshold and the tolerance are the maintainer's decision 2026-11-28, variant (B):
/// 'threshold 13 … and tolerance: not more than 1 pixel above the threshold per 10 000 shading
/// pixels, otherwise an error'.
#[test]
fn decision_b_numbers() {
    let t = Thresholds::default();
    assert_eq!((SMOOTH_SHADE, SMOOTH_SHADE_PER), (13, 10_000));
    assert_eq!(t.smooth(Source::Patch), t.smooth(Source::Shade));
    assert_eq!(t.smooth_per(Source::Patch), t.smooth_per(Source::Shade));
}

/// A colour error of 20 levels on 1 % of the M pixels — 'divergence'; with the earlier threshold
/// 188 without a tolerance it would not have been caught.
#[test]
fn color_error_on_one_percent_is_caught() {
    let (side, reference) = scattered(100, 20);
    let results = compare_smooth(
        &side,
        &reference,
        Some(&full(100, 100)),
        &Thresholds::default(),
    );
    assert_eq!(only(&results).smooth[0].above, 100);
    assert_eq!(results.verdict(), Verdict::Divergence);
    let old = Thresholds {
        smooth_shade: Levels::of_eight(188),
        ..Thresholds::default()
    };
    let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &old);
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// A 20 × 20 square of the colourant `ink(x, y)` in a 40 × 40 raster from the left edge `x0`, from
/// the top `y = 10`.
fn square(x0: u32, ink: impl Fn(u32, u32) -> u32) -> Rendered {
    plate(Bits::Eight, 40, 40, move |x, y| {
        if (x0..x0 + 20).contains(&x) && (10..30).contains(&y) {
            ink(x - x0, y - 10)
        } else {
            0
        }
    })
}

fn square_mask(x0: u32, source: Source) -> Smooth {
    let mut m = Smooth::new(40, 40);
    for y in 10..30 {
        for x in x0..x0 + 20 {
            m.set(x, y, Some(source));
        }
    }
    m
}

/// The edge of M of patches (decision 2026-11-28, (1)): the coverage is shifted by 1 pixel — 'edge
/// shift', without a sign test; for a shading without an edge (types 1, 4, 5) — the earlier check.
#[test]
fn patch_edge_is_shift_without_sign_test() {
    let t = Thresholds::default();
    let (side, reference) = (square(10, |_, _| 200), square(11, |_, _| 200));
    let patch = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
    let unit = only(&patch);
    // Column x = 10 is only at the side (in M), x = 30 is only at the reference (next to M).
    assert_eq!(unit.smooth[0].edge_shift, 40);
    assert_eq!((unit.shift, unit.real, unit.smooth[0].above), (0, 0, 0));
    assert!(unit.biased_groups.is_empty() && !unit.page_bias);
    assert_eq!(patch.verdict(), Verdict::Tolerance);
    let shade = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Shade)), &t);
    let unit = only(&shade);
    assert_eq!(unit.smooth[0].edge_shift, 0);
    assert!(unit.real > 0 && !unit.biased_groups.is_empty());
    assert_eq!(shade.verdict(), Verdict::Divergence);
}

/// A shift of the whole grid by 1 pixel inside M of patches — 'divergence': the edge of M is a
/// 'shift', and the patch boundaries deep in M are above the threshold, over the tolerance.
#[test]
fn deep_shift_inside_patch_mask_is_error() {
    let t = Thresholds::default();
    // Four patches of solid colour 10 × 10.
    let mesh = |x: u32, y: u32| [[40, 120], [200, 80]][(y / 10) as usize][(x / 10) as usize];
    let (side, reference) = (square(10, mesh), square(11, mesh));
    let results = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert!(stats.edge_shift > 0);
    assert!(stats.over && stats.above > 0, "{stats:?}");
    assert_eq!(unit.real, stats.above);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// 'Smooth shift' on the edge of M of patches: the side painted an extra column with a colour that
/// differs from the neighbour of the reference by 10 (not more than T = 13) — explained, 'match
/// within tolerance'; by 40 (more than T, no close neighbour) — 'divergence'.
#[test]
fn patch_edge_smooth_shift_needs_close_neighbour() {
    let t = Thresholds::default();
    // The reference is a square from x = 11 to 29: the side (from x = 10) has an extra column on
    // the left.
    let reference = plate(Bits::Eight, 40, 40, |x, y| {
        if (11..30).contains(&x) && (10..30).contains(&y) {
            200
        } else {
            0
        }
    });
    for (edge, verdict) in [(210, Verdict::Tolerance), (240, Verdict::Divergence)] {
        let side = square(10, move |x, _| if x == 0 { edge } else { 200 });
        let results = compare_smooth(&side, &reference, Some(&square_mask(10, Source::Patch)), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        if verdict == Verdict::Tolerance {
            assert_eq!((stats.edge_smooth, stats.above, unit.real), (20, 0, 0));
        } else {
            assert_eq!(stats.edge_smooth, 0);
            assert!(stats.over && stats.above == 20, "{stats:?}");
        }
        assert_eq!(results.verdict(), verdict, "{edge}");
    }
}

/// An `n × n` raster, a square with an inset of 2: pixels with `Some(colourant)` are painted and
/// belong to M of the source `source`, the others are 0 and outside M.
fn drawn(n: u32, source: Source, ink: impl Fn(u32, u32) -> Option<u32>) -> (Rendered, Smooth) {
    let inside = |x: u32, y: u32| (2..n - 2).contains(&x) && (2..n - 2).contains(&y);
    let value = |x: u32, y: u32| if inside(x, y) { ink(x, y) } else { None };
    let raster = plate(Bits::Eight, n, n, |x, y| value(x, y).unwrap_or(0));
    let mut m = Smooth::new(n, n);
    for y in 0..n {
        for x in 0..n {
            if value(x, y).is_some() {
                m.set(x, y, Some(source));
            }
        }
    }
    (raster, m)
}

/// A whole square of colour 200.
fn full_square(n: u32) -> Rendered {
    drawn(n, Source::Patch, |_, _| Some(200)).0
}

/// 'Crack' of the side: one crack of 1 pixel per M of 10 000 pixels — 'match within tolerance'
/// with a count; two single cracks per M of 10 199 — over the share, 'divergence'; `Shade` has no
/// cracks — 'divergence'; a gap of 2 pixels — 'divergence'.
#[test]
fn crack_one_pixel_only() {
    let t = Thresholds::default();
    let whole = full_square(105);
    let hole = |x: u32, y: u32| (x, y) == (50, 50);
    let (side, m) = drawn(105, Source::Patch, |x, y| (!hole(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (stats.mask, stats.edge_crack, stats.over, unit.real),
        (10_200, 1, false, 0)
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
    // The second crack is 2 pixels from the first: not neighbours, but the cracks are within the
    // share.
    let holes = |x: u32, y: u32| (x, y) == (50, 50) || (x, y) == (52, 50);
    let (two, m2) = drawn(105, Source::Patch, |x, y| (!holes(x, y)).then_some(200));
    let results = compare_smooth(&two, &whole, Some(&m2), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (
            stats.mask,
            stats.edge_crack,
            stats.spots,
            stats.over,
            unit.real
        ),
        (10_199, 2, 0, true, 2)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    let (side, m) = drawn(105, Source::Shade, |x, y| (!hole(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    assert_eq!(
        (only(&results).smooth[0].edge_crack, only(&results).real),
        (0, 1)
    );
    assert_eq!(results.verdict(), Verdict::Divergence);
    // A gap of 2 pixels (columns 50 and 51, rows 40…59).
    let gap = |x: u32, y: u32| (50..52).contains(&x) && (40..60).contains(&y);
    let (side, m) = drawn(105, Source::Patch, |x, y| (!gap(x, y)).then_some(200));
    let results = compare_smooth(&side, &whole, Some(&m), &t);
    assert!(only(&results).real > 0);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// A checkerboard at the side: every other pixel is not painted — by appearance 'cracks', but there
/// are more of them than the tolerance: 'divergence'.
#[test]
fn checkerboard_on_side_is_error() {
    let (side, m) = drawn(44, Source::Patch, |x, y| ((x + y) % 2 == 0).then_some(200));
    let results = compare_smooth(&side, &full_square(44), Some(&m), &Thresholds::default());
    let unit = only(&results);
    assert!(unit.smooth[0].over && unit.real > 0, "{:?}", unit.smooth[0]);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// A hairline of the reference of 1 pixel across a patch, which the side did not draw, is 'above
/// the threshold', not a 'crack': 'divergence'.
#[test]
fn reference_hairline_missed_by_side_is_error() {
    let (side, m) = drawn(44, Source::Patch, |_, _| Some(200));
    let (reference, _) = drawn(44, Source::Patch, |x, _| {
        Some(if x == 22 { 0 } else { 200 })
    });
    let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(stats.edge_crack, 0);
    assert!(stats.above > 0 && stats.over, "{stats:?}");
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// A narrow patch of 1 pixel width skipped by the side (the reference has a column of colour 205
/// across the whole square): 'cracks' over the tolerance — 'divergence'.
#[test]
fn missed_narrow_patch_is_error() {
    let (side, m) = drawn(44, Source::Patch, |x, _| (x != 22).then_some(200));
    let (reference, _) = drawn(44, Source::Patch, |x, _| {
        Some(if x == 22 { 205 } else { 200 })
    });
    let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
    let unit = only(&results);
    assert!(unit.smooth[0].edge_crack > 0 && unit.smooth[0].over);
    assert!(unit.real > 0);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

// ---------- blobs: up to 2 pixels in the tolerance ----------
//

/// The side of the raster [`speckled`].
const SPECKLED: u32 = 204;

/// The side and M for the blob rule: a 204 × 204 raster, M of the source `source` is a 200 × 200
/// square (40 000 pixels: up to 4 candidates are within the share), colour 100; pixels `hit` are
/// 160 (above the threshold), pixels `hole` are not painted and are outside M.
fn speckled(
    source: Source,
    hit: impl Fn(u32, u32) -> bool,
    hole: impl Fn(u32, u32) -> bool,
) -> (Rendered, Smooth) {
    drawn(SPECKLED, source, |x, y| {
        (!hole(x, y)).then_some(if hit(x, y) { 160 } else { 100 })
    })
}

/// The reference for [`speckled`]: a whole square of colour 100.
fn plain_square() -> Rendered {
    drawn(SPECKLED, Source::Shade, |_, _| Some(100)).0
}

/// A shading with pixels above the threshold in `points` against [`plain_square`].
fn hits(points: &[(u32, u32)]) -> UnitResults {
    let points = points.to_vec();
    let (side, m) = speckled(
        Source::Shade,
        move |x, y| points.contains(&(x, y)),
        |_, _| false,
    );
    compare_smooth(&side, &plain_square(), Some(&m), &Thresholds::default())
}

/// The blob bound is the maintainer's decision 2026-11-29, variant (1): up to 2 pixels in the tolerance.
#[test]
fn decision_spot_numbers() {
    let t = Thresholds::default();
    assert_eq!(SMOOTH_SHADE_SPOT, 2);
    assert_eq!(t.smooth_spot(Source::Shade), SMOOTH_SHADE_SPOT);
    assert_eq!(t.smooth_spot(Source::Patch), SMOOTH_SHADE_SPOT);
}

/// Single pixels above the threshold within the share — 'match within tolerance': three candidates
/// one pixel apart (Chebyshev distance 2) are not neighbours, there are no blobs (the largest
/// connected set is 1 pixel).
#[test]
fn single_pixels_within_share_are_tolerance() {
    for points in [
        [(50, 50), (52, 50), (54, 50)],
        [(50, 50), (52, 52), (54, 54)],
        [(50, 50), (50, 52), (52, 52)],
    ] {
        let results = hits(&points);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (
                stats.mask,
                stats.above,
                stats.spots,
                stats.spot_max,
                stats.over
            ),
            (40_000, 3, 0, 1, false),
            "{points:?}"
        );
        assert_eq!(unit.real, 0);
        assert_eq!(results.verdict(), Verdict::Tolerance, "{points:?}");
    }
}

/// A blob of 2 pixels above the threshold — by side and by diagonal — is in the tolerance: 'match
/// within tolerance' (decision (1)).
#[test]
fn spot_of_two_is_tolerance() {
    for other in [(51, 50), (50, 51), (51, 51), (49, 51)] {
        let results = hits(&[(50, 50), other]);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.spots, stats.spot_max, stats.over),
            (2, 1, 2, false),
            "{other:?}"
        );
        assert_eq!(unit.real, 0);
        assert_eq!(results.verdict(), Verdict::Tolerance, "{other:?}");
    }
}

/// A blob of 3 pixels above the threshold — a line, an L-shaped corner, a diagonal — 'divergence',
/// although by the share three pixels per 40 000 would have passed.
#[test]
fn spot_of_three_is_error() {
    for points in [
        [(50, 50), (51, 50), (52, 50)],
        [(50, 50), (51, 50), (50, 51)],
        [(50, 50), (51, 51), (52, 52)],
    ] {
        let results = hits(&points);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.spots, stats.spot_max, stats.over),
            (3, 1, 3, true),
            "{points:?}"
        );
        assert_eq!(unit.real, 3);
        assert_eq!(results.verdict(), Verdict::Divergence, "{points:?}");
    }
}

/// The share is over all candidates in the tolerance, single ones and pairs: two pairs per 40 000
/// (4 pixels) — 'match within tolerance', two pairs and a single one (5 pixels) — 'divergence'.
#[test]
fn pairs_count_in_share() {
    let pairs = [(50, 50), (51, 50), (60, 60), (60, 61)];
    let results = hits(&pairs);
    let stats = &only(&results).smooth[0];
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (4, 2, 2, false)
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
    let mut more = pairs.to_vec();
    more.push((70, 70));
    let results = hits(&more);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    // The share is exceeded before the blob search: the result is decided, blobs were not searched
    // (0).
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (5, 0, 0, true)
    );
    assert_eq!(unit.real, 5);
    assert_eq!(results.verdict(), Verdict::Divergence);
}

/// A crack (a gap of 1 pixel) of length 1 and 2 pixels — 'match within tolerance'; of length 3 — a
/// blob larger than the bound: 'divergence'.
#[test]
fn crack_two_pixels_long_is_tolerance() {
    let reference = plain_square();
    let t = Thresholds::default();
    for long in 1..=3u32 {
        let hole = move |x: u32, y: u32| x == 50 && (50..50 + long).contains(&y);
        let (side, m) = speckled(Source::Patch, |_, _| false, hole);
        let results = compare_smooth(&side, &reference, Some(&m), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        let (spots, spot_max) = if long >= 2 { (1, long) } else { (0, 1) };
        assert_eq!(
            (stats.edge_crack, stats.above, stats.spots, stats.spot_max),
            (u64::from(long), 0, spots, u64::from(spot_max)),
            "{long}"
        );
        let error = long == 3;
        assert_eq!(
            (stats.over, unit.real),
            (error, if error { 3 } else { 0 }),
            "{long}"
        );
        let verdict = if error {
            Verdict::Divergence
        } else {
            Verdict::Tolerance
        };
        assert_eq!(results.verdict(), verdict, "{long}");
    }
}

/// A 'crack' and a pixel above the threshold touching it are one blob: of 2 pixels — 'match within
/// tolerance', with one more pixel above the threshold next to it (3) — 'divergence'.
#[test]
fn above_touching_crack_is_one_spot() {
    let hole = |x, y| (x, y) == (50, 50);
    for (hit, size) in [(51, 2), (52, 3)] {
        let (side, m) = speckled(
            Source::Patch,
            move |x, y| y == 50 && (51..=hit).contains(&x),
            hole,
        );
        let results = compare_smooth(&side, &plain_square(), Some(&m), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.above, stats.edge_crack, stats.spots, stats.spot_max),
            (size - 1, 1, 1, size),
            "{size}"
        );
        let error = size == 3;
        assert_eq!(
            (stats.over, unit.real),
            (error, if error { size } else { 0 }),
            "{size}"
        );
        let verdict = if error {
            Verdict::Divergence
        } else {
            Verdict::Tolerance
        };
        assert_eq!(results.verdict(), verdict, "{size}");
    }
}

/// A candidate at the edge of M with neighbours outside M is single: neighbours outside the mask
/// ('real' by their own class) and a neighbour candidate of another source do not turn the
/// candidate into a blob larger than the bound.
#[test]
fn candidate_at_mask_edge_with_outside_neighbour_is_single() {
    let t = Thresholds::default();
    // Candidate (2, 50) on the left edge of M; to the left of it (1, 50) and (1, 51) are outside M:
    // the reference has 90 there, the side 0 — 'real' outside M.
    let (side, m) = speckled(Source::Shade, |x, y| (x, y) == (2, 50), |_, _| false);
    let mut reference = plain_square();
    if let Samples::U8(v) = &mut reference.plates[0].ink {
        for y in [50, 51] {
            v[(y * SPECKLED + 1) as usize] = 90;
        }
    }
    let results = compare_smooth(&side, &reference, Some(&m), &t);
    let unit = only(&results);
    let stats = &unit.smooth[0];
    assert_eq!(
        (stats.above, stats.spots, stats.spot_max, stats.over),
        (1, 0, 1, false)
    );
    assert_eq!(unit.real, 2, "the real ones are only the pixels outside M");

    // The left half of M is a shading, the right half is patches (20 000 pixels each); the shading
    // pair (100, 50), (101, 50) and the patch candidate (102, 50) are neighbours, but of different
    // sources: the pair is in the tolerance, the patch candidate is single, 'match within
    // tolerance'.
    let (side, _) = speckled(
        Source::Shade,
        |x, y| y == 50 && (100..103).contains(&x),
        |_, _| false,
    );
    let mut m = Smooth::new(SPECKLED, SPECKLED);
    for y in 2..SPECKLED - 2 {
        for x in 2..SPECKLED - 2 {
            m.set(
                x,
                y,
                Some(if x < 102 {
                    Source::Shade
                } else {
                    Source::Patch
                }),
            );
        }
    }
    let results = compare_smooth(&side, &plain_square(), Some(&m), &t);
    let unit = only(&results);
    let got: Vec<_> = unit
        .smooth
        .iter()
        .map(|s| (s.source, s.mask, s.above, s.spot_max, s.over))
        .collect();
    assert_eq!(
        got,
        [
            (Source::Shade, 20_000, 2, 2, false),
            (Source::Patch, 20_000, 1, 1, false)
        ]
    );
    assert_eq!(results.verdict(), Verdict::Tolerance);
}

/// Blob bound 0 — no candidates: a single pixel above the threshold within the share —
/// 'divergence'; at bound 1 — 'match within tolerance'.
#[test]
fn spot_limit_zero_rejects_any_candidate() {
    let (side, m) = speckled(Source::Shade, |x, y| (x, y) == (50, 50), |_, _| false);
    for (spot, verdict) in [(0, Verdict::Divergence), (1, Verdict::Tolerance)] {
        let t = Thresholds {
            smooth_shade_spot: spot,
            ..Thresholds::default()
        };
        let results = compare_smooth(&side, &plain_square(), Some(&m), &t);
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!((stats.above, stats.spot_max), (1, 1), "{spot}");
        assert_eq!(stats.over, verdict == Verdict::Divergence, "{spot}");
        assert_eq!(unit.real, u64::from(stats.over), "{spot}");
        assert_eq!(results.verdict(), verdict, "{spot}");
    }
}

/// Blobs at 16 bits — the same rule: a diagonal pair — 'match within tolerance', a diagonal triple
/// — 'divergence'.
#[test]
fn diagonal_spots_sixteen_bits() {
    let n = SPECKLED;
    let reference = plate(Bits::Sixteen, n, n, |_, _| 100 * 257);
    let m = mask(n, n, |x, y| {
        (2..n - 2).contains(&x) && (2..n - 2).contains(&y)
    });
    for (size, verdict) in [(2, Verdict::Tolerance), (3, Verdict::Divergence)] {
        let side = plate(Bits::Sixteen, n, n, |x, y| {
            let hit = x == y && (50..50 + size).contains(&x);
            if hit { 160 * 257 } else { 100 * 257 }
        });
        let results = compare_smooth(&side, &reference, Some(&m), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.above, stats.spots, stats.spot_max),
            (40_000, u64::from(size), 1, u64::from(size)),
            "{size}"
        );
        assert_eq!(results.verdict(), verdict, "{size}");
    }
}

/// Pixels at the end of a row (x = W − 1) and at the start of the next one (x = 0) are not
/// neighbours: a pair across the row wrap is not a blob; with a neighbour on the left of the first
/// one — a pair and a single one, 'match within tolerance'.
#[test]
fn pair_across_row_wrap_is_not_a_spot() {
    // M of 30 000 pixels: up to 3 candidates are within the share.
    let (w, h) = (300, 100);
    let reference = plate(Bits::Eight, w, h, |_, _| 100);
    for (points, spot_max) in [
        (vec![(299, 10), (0, 11)], 1),
        (vec![(298, 10), (299, 10), (0, 11)], 2),
    ] {
        let side = plate(Bits::Eight, w, h, |x, y| {
            if points.contains(&(x, y)) { 160 } else { 100 }
        });
        let results = compare_smooth(&side, &reference, Some(&full(w, h)), &Thresholds::default());
        let unit = only(&results);
        let stats = &unit.smooth[0];
        assert_eq!(
            (stats.mask, stats.spots, stats.spot_max, stats.over),
            (30_000, u64::from(spot_max == 2), spot_max, false),
            "{points:?}"
        );
        assert_eq!(results.verdict(), Verdict::Tolerance, "{points:?}");
    }
}

/// Source 'interpolation': its own pair threshold [`INTERPOLATE`] — 0 at 8 bits, 2 at 16 bits; |Δ| =
/// T is 'smooth colour', T + 1 is 'real'; there is no tolerance: one pixel above the threshold per
/// 10 000 pixels of M is already 'real'. The threshold of shadings does not change.
///
#[test]
fn interpolate_threshold_without_tolerance() {
    let t = Thresholds::default();
    assert_eq!(t.smooth(Source::Interpolate), INTERPOLATE);
    assert_eq!(t.smooth(Source::Shade), Levels::of_eight(SMOOTH_SHADE));
    assert_eq!(t.smooth_per(Source::Interpolate), 0);
    assert_eq!(
        (Source::Interpolate.code(), Source::Interpolate.russian()),
        ("interpolate", "интерполяция")
    );
    assert!(!Source::Interpolate.edge());
    let interpolated = |w: u32, h: u32| {
        let mut m = Smooth::new(w, h);
        for y in 0..h {
            for x in 0..w {
                m.set(x, y, Some(Source::Interpolate));
            }
        }
        m
    };
    for (bits, limit) in [(Bits::Eight, 0), (Bits::Sixteen, 2)] {
        for (delta, real) in [(limit, 0), (limit + 1, 1)] {
            if delta == 0 {
                continue;
            }
            let side = plate(bits, 5, 5, |x, y| {
                20 + if (x, y) == (2, 2) { delta } else { 0 }
            });
            let reference = plate(bits, 5, 5, |_, _| 20);
            let results = compare_smooth(&side, &reference, Some(&interpolated(5, 5)), &t);
            let unit = only(&results);
            assert_eq!(unit.smooth[0].source, Source::Interpolate);
            assert_eq!(unit.smooth[0].threshold, limit, "{bits:?}");
            assert_eq!(
                (unit.smooth[0].smooth, unit.real),
                (1 - real, real),
                "{bits:?}"
            );
        }
        // No tolerance: 1 pixel above the threshold per 10 000 pixels of M is 'real'.
        let side = plate(bits, 100, 100, |x, y| {
            20 + if (x, y) == (50, 50) { limit + 1 } else { 0 }
        });
        let reference = plate(bits, 100, 100, |_, _| 20);
        let results = compare_smooth(&side, &reference, Some(&interpolated(100, 100)), &t);
        assert_eq!(only(&results).real, 1, "{bits:?}");
        assert_eq!(results.verdict(), Verdict::Divergence);
        // For a shading the same pixel (above its threshold) is in the tolerance (B).
        let side = plate(bits, 100, 100, |x, y| {
            20 + if (x, y) == (50, 50) {
                t.smooth_shade.at(bits) + 1
            } else {
                0
            }
        });
        let results = compare_smooth(&side, &reference, Some(&full(100, 100)), &t);
        assert_eq!(only(&results).real, 0, "{bits:?}");
    }
}

/// The composite gets the same mask as the plates: a difference of T inside M for the
/// composite is 'smooth colour', outside M it is 'real'.
#[test]
fn composite_uses_side_mask() {
    let (w, h) = (8u32, 4u32);
    let with_composite = |base: u8| {
        let mut r = plate(Bits::Eight, w, h, |_, _| 100);
        r.composite = Some(crate::Composite {
            width: w,
            height: h,
            cmyk: (0..w * h).flat_map(|_| [base, 0, 0, 0]).collect(),
            colors: Vec::new(),
        });
        r
    };
    let side = with_composite(110);
    let reference = with_composite(100);
    let t = Thresholds::default();
    let unit = |m: &Smooth| {
        let results = compare_smooth(&side, &reference, Some(m), &t);
        results
            .units
            .into_iter()
            .find(|u| u.name == b"CMYK")
            .expect("the composite unit")
    };
    let inside = unit(&full(w, h));
    assert_eq!(inside.real, 0, "{inside:?}");
    let outside = unit(&mask(w, h, |_, _| false));
    assert!(outside.real > 0, "{outside:?}");
}
