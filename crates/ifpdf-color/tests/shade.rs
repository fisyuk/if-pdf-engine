//! The monotonicity of a function on a segment — by function types; relations, not numbers from
//! output.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::cells::SRGB;
use common::{calc, file, open, parse, sampled, stream};
use ifpdf_color::function::Quirks;
use ifpdf_color::{
    Converter, Intent, Linearity, Options, Reading, intent_of, planes, planes_status,
};
use ifpdf_content::{ColorSpace, Flow, Interpreter, Paint, Sink};

/// The cost of a call beside what the function computes: that of an empty program.
fn call() -> u64 {
    parse(calc("{ }", "0 1"), Reading::Gs).unwrap().cost()
}

/// The cost of one node of a table with samples of `bits` bits.
fn node(bits: u8) -> u64 {
    let table = parse(sampled(&[2], bits, &[0; 2], 1, ""), Reading::Gs).unwrap();
    (table.cost() - call()) / 2
}

fn t3() -> Vec<u8> {
    b"<</FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] /Functions [\
      <</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1>> \
      <</FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1>>]>>"
        .to_vec()
}

/// Type 2 — always monotonic; type 4 — always non-monotonic (bits 0, 3, …).
#[test]
fn exponential_and_calculator() {
    let f = parse(
        b"<</FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 2>>".to_vec(),
        Reading::Gs,
    )
    .unwrap();
    assert_eq!(f.monotonic(&[0.0], &[1.0]), Ok(0));
    let f = parse(calc("{ dup mul }", "0 1"), Reading::Gs).unwrap();
    assert_eq!(f.monotonic(&[0.2], &[0.3]), Ok(1));
}

/// A degenerate segment (`a = b`, §6.8; §21.12 item 5): type 4 is non-monotonic on it, as on any
/// segment; the other types are monotonic, including where on a non-degenerate segment the answer
/// is 'non-monotonic' or 'unknown' (a stitching boundary, a sampled kink, a 'lattice' with two
/// inputs).
#[test]
fn degenerate_segment() {
    let ps = parse(calc("{ dup mul }", "0 1"), Reading::Gs).unwrap();
    assert_eq!(ps.monotonic(&[0.4], &[0.4]), ps.monotonic(&[0.2], &[0.3]));
    assert_eq!(ps.monotonic(&[0.4], &[0.4]), Ok(1));
    let t3 = parse(t3(), Reading::Gs).unwrap();
    assert_eq!(t3.monotonic(&[0.25], &[0.75]), Ok(1));
    assert_eq!(t3.monotonic(&[0.5], &[0.5]), Ok(0));
    let peak = parse(sampled(&[5], 8, &[0, 255, 0, 255, 0], 1, ""), Reading::Gs).unwrap();
    assert_eq!(peak.monotonic(&[0.0], &[0.5]), Ok(1));
    assert_eq!(peak.monotonic(&[0.25], &[0.25]), Ok(0));
    // Two inputs `Order 1` — §22.1 items 2–6: for a 2 × 2 saddle each guide is monotonic —
    // monotonic; a pit along x is non-monotonic.
    //
    let saddle = parse(sampled(&[2, 2], 8, &[0, 255, 255, 0], 1, ""), Reading::Gs).unwrap();
    assert_eq!(saddle.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(0));
    let two = parse(
        sampled(&[3, 2], 8, &[255, 0, 255, 255, 0, 255], 1, ""),
        Reading::Gs,
    )
    .unwrap();
    assert_eq!(two.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(1));
    assert_eq!(two.monotonic(&[0.5, 0.5], &[0.5, 0.5]), Ok(0));
}

/// Stitching: a subfunction boundary inside the segment — a kink; a segment on one side — by the
/// subfunction; a boundary at the end of the segment — not inside.
#[test]
fn stitching_boundary_is_a_kink() {
    let f = parse(t3(), Reading::Gs).unwrap();
    assert_eq!(f.monotonic(&[0.25], &[0.75]), Ok(1));
    assert_eq!(f.monotonic(&[0.0], &[0.5]), Ok(0));
    assert_eq!(f.monotonic(&[0.5], &[1.0]), Ok(0));
    assert_eq!(f.monotonic(&[0.6], &[0.9]), Ok(0));
    assert_eq!(f.monotonic(&[0.4], &[0.4]), Ok(0));
}

/// Sampled, one input, `Order 1`: by the samples of the whole cells inside the segment; a 'lattice'
/// (`Order 3`) — by cells (`lattice_by_cells`).
#[test]
fn sampled_by_samples() {
    // Samples 0, 255, 0, 255, 0: a peak at node 1.
    let f = parse(sampled(&[5], 8, &[0, 255, 0, 255, 0], 1, ""), Reading::Gs).unwrap();
    // Nodes 0…1 (input 0…0.25) — one cell: monotonic.
    assert_eq!(f.monotonic(&[0.0], &[0.25]), Ok(0));
    // Nodes 0…2 — a rise and a fall.
    assert_eq!(f.monotonic(&[0.0], &[0.5]), Ok(1));
    let g = parse(sampled(&[5], 8, &[0, 10, 20, 30, 40], 1, ""), Reading::Gs).unwrap();
    assert_eq!(g.monotonic(&[0.0], &[1.0]), Ok(0));
    assert!(!g.lattice());
    let h = parse(
        sampled(&[5], 8, &[0, 10, 20, 30, 40], 1, "/Order 3"),
        Reading::Gs,
    )
    .unwrap();
    assert!(h.lattice());
    assert_eq!(h.monotonic(&[0.0], &[1.0]), Ok(0));
    // Outside `Domain` — a clamp, as in `eval`: the segment 2…3 — the point 1.
    assert_eq!(f.monotonic(&[2.0], &[3.0]), Ok(0));
    assert_eq!(f.monotonic(&[-1.0], &[3.0]), Ok(1));
}

/// Sampled, one input: the kinks at parsing and the binary search give the same answer as a walk
/// over the node samples i0…i1 for each output — on all segments between nodes of random samples
/// with repeats.
#[test]
fn sampled_turns_match_scan() {
    let mut state = 0x5119_0001u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u32
    };
    for round in 0..20 {
        let n = 3 + (next() % 40) as usize;
        let outputs = 1 + (round % 3);
        let spread = 2 + next() % 4;
        let samples: Vec<u32> = (0..n * outputs).map(|_| next() % spread).collect();
        let f = parse(sampled(&[n as u32], 8, &samples, outputs, ""), Reading::Gs).unwrap();
        let at = |k: usize| k as f32 / (n - 1) as f32;
        for i0 in 0..n {
            for i1 in i0..n {
                let both = (0..outputs).any(|j| {
                    let values: Vec<u32> = (i0..=i1).map(|k| samples[k * outputs + j]).collect();
                    let up = values.windows(2).any(|w| w[1] > w[0]);
                    let down = values.windows(2).any(|w| w[1] < w[0]);
                    up && down
                });
                assert_eq!(
                    f.monotonic(&[at(i0)], &[at(i1)]),
                    Ok(u32::from(both)),
                    "samples {samples:?}, outputs {outputs}, nodes {i0}…{i1}"
                );
                assert_eq!(f.monotonic(&[at(i1)], &[at(i0)]), Ok(u32::from(both)));
            }
        }
    }
}

/// A 'lattice' with one input (§21.7 item 3): the cells touched by the segment narrow to their
/// part; the answer — by the order of the cell's Bézier poles.
///
#[test]
fn lattice_by_cells() {
    let order3 = |samples: &[u32]| {
        let size = [samples.len() as u32];
        parse(sampled(&size, 8, samples, 1, "/Order 3"), Reading::Gs).unwrap()
    };
    // A peak at node 1: as with `Order 1` — cell 0 rises, cell 1 falls.
    let peak = order3(&[0, 255, 0, 255, 0]);
    assert_eq!(peak.monotonic(&[0.0], &[0.25]), Ok(0));
    assert_eq!(peak.monotonic(&[0.0], &[0.5]), Ok(1));
    // A plateau 255, 255 between zeros: with `Order 1` the middle cell is constant, with `Order 3`
    // the cubic over it bulges (poles 255, 297.5, 297.5, 255) — unknown; the first half of the cell
    // (the narrowing) rises.
    let plateau = [0, 255, 255, 0];
    let linear = parse(sampled(&[4], 8, &plateau, 1, ""), Reading::Gs).unwrap();
    let cubic = order3(&plateau);
    let (a, b) = (1.0 / 3.0, 2.0 / 3.0);
    assert_eq!(linear.monotonic(&[a], &[b]), Ok(0));
    assert_eq!(cubic.monotonic(&[a], &[b]), Ok(1));
    assert_eq!(cubic.monotonic(&[a], &[0.5]), Ok(0));
    assert_eq!(cubic.monotonic(&[0.5], &[b]), Ok(0));
    assert_eq!(cubic.monotonic(&[0.4], &[0.6]), Ok(1));
}

/// A 'lattice' `Order 1` with 9 outputs: by cells on the segments between nodes — the same answer
/// as a walk over the samples (for a straight cell the order of the poles is the sign of the step).
#[test]
fn lattice_order1_matches_scan() {
    let mut state = 0x5119_0021u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as u32
    };
    let outputs = 9;
    for _ in 0..10 {
        let n = 3 + (next() % 12) as usize;
        let samples: Vec<u32> = (0..n * outputs).map(|_| next() % 3).collect();
        let f = parse(sampled(&[n as u32], 8, &samples, outputs, ""), Reading::Gs).unwrap();
        assert!(f.lattice());
        let at = |k: usize| k as f32 / (n - 1) as f32;
        for i0 in 0..n {
            for i1 in i0..n {
                let both = (0..outputs).any(|j| {
                    let values: Vec<u32> = (i0..=i1).map(|k| samples[k * outputs + j]).collect();
                    let up = values.windows(2).any(|w| w[1] > w[0]);
                    let down = values.windows(2).any(|w| w[1] < w[0]);
                    up && down
                });
                assert_eq!(
                    f.monotonic(&[at(i0)], &[at(i1)]),
                    Ok(u32::from(both)),
                    "samples {samples:?}, nodes {i0}…{i1}"
                );
            }
        }
    }
}

/// A markup larger than the limit remainder — 'unknown': a 'saw' with a kink at each node; `used` —
/// the bytes of its markup with an unlimited remainder. With a remainder of `used` the markup is
/// built and the remainder is 0; with `used − 1` — 'unknown', the remainder is not touched, and
/// stays so for this function.
#[test]
fn marks_over_budget_unknown() {
    let n = 4096u32;
    let samples: Vec<u32> = (0..n).map(|k| if k % 2 == 0 { 0 } else { 255 }).collect();
    let bytes = sampled(&[n], 8, &samples, 1, "");
    let fresh = || parse(bytes.clone(), Reading::Gs).unwrap();
    let cell = 1.0 / (n - 1) as f32;
    let mut budget = usize::MAX;
    assert_eq!(
        fresh().monotonic_within(&[0.0], &[cell], &mut budget),
        Ok(0)
    );
    let used = usize::MAX - budget;
    assert!(used >= 8 * (n as usize - 2), "markup {used} bytes");
    let mut budget = used;
    let fits = fresh();
    assert_eq!(fits.monotonic_within(&[0.0], &[cell], &mut budget), Ok(0));
    assert_eq!(budget, 0);
    // The markup already exists — the remainder is no longer spent.
    assert_eq!(
        fits.monotonic_within(&[0.0], &[2.0 * cell], &mut budget),
        Ok(1)
    );
    let mut budget = used - 1;
    let over = fresh();
    assert_eq!(over.monotonic_within(&[0.0], &[cell], &mut budget), Ok(1));
    assert_eq!(budget, used - 1);
    let mut budget = usize::MAX;
    assert_eq!(over.monotonic_within(&[0.0], &[cell], &mut budget), Ok(1));
    assert_eq!(budget, usize::MAX);
}

/// The markup limit shared per page: in a conversion with `cache` for one and a half markups of
/// the 'saw' the first function answers by the samples, the second, the same — 'unknown' (no
/// remainder), a fresh conversion — by the samples again; the conversion memory (`Spent::memory`)
/// grows by the markup.
#[test]
fn page_marks_budget_shared() {
    let n = 4096u32;
    let samples: Vec<u32> = (0..n).map(|k| if k % 2 == 0 { 0 } else { 255 }).collect();
    let bytes = sampled(&[n], 8, &samples, 1, "");
    let fresh = || parse(bytes.clone(), Reading::Gs).unwrap();
    let cell = 1.0 / (n - 1) as f32;
    let mut budget = usize::MAX;
    fresh()
        .monotonic_within(&[0.0], &[cell], &mut budget)
        .unwrap();
    let used = usize::MAX - budget;
    let doc = open(file(b"0 g 0 0 1 1 re f", "<<>>", &BTreeMap::new()));
    let mut options = Options::default();
    options.limits.cache = used + used / 2;
    let planes = planes(&ifpdf_content::Inks::default(), &options.limits).expect("plates");
    let mut converter = Converter::new(&doc, &planes, &options).expect("conversion");
    let before = converter.spent().memory;
    assert_eq!(converter.monotonic(&fresh(), &[0.0], &[cell]), Ok(0));
    assert_eq!(converter.spent().memory, before + used as u64);
    assert_eq!(converter.monotonic(&fresh(), &[0.0], &[cell]), Ok(1));
    let mut again = Converter::new(&doc, &planes, &options).expect("conversion");
    assert_eq!(again.monotonic(&fresh(), &[0.0], &[cell]), Ok(0));
}

/// `/Order 3` with `/Size` less than 4 does not apply (ISO 32000-1 §7.10.2): the values are bit for
/// bit those of the function with `/Order 1`, and it is not a 'lattice'; the oddity `ORDER3_SMALL`
/// (gs computes a cubic) — where the cubic would differ from the straight line (`/Size [3]`), not
/// at `/Size [2]`. At `/Size [4]` the cubic applies.
#[test]
fn order3_small_size_is_linear() {
    let nodes = [0u32, 200, 30, 120];
    let pair = |size: usize| {
        let samples = &nodes[..size];
        let size = [size as u32];
        (
            parse(sampled(&size, 8, samples, 1, "/Order 3"), Reading::Gs).unwrap(),
            parse(sampled(&size, 8, samples, 1, ""), Reading::Gs).unwrap(),
        )
    };
    let value = |f: &ifpdf_color::function::Function, x: f32| {
        let mut out = [0f32];
        f.eval(&[x], &mut out, Reading::Gs).unwrap();
        out[0].to_bits()
    };
    for (size, quirk) in [(2, false), (3, true)] {
        let (cubic, linear) = pair(size);
        assert_eq!(
            cubic.quirks().contains(Quirks::ORDER3_SMALL),
            quirk,
            "Size {size}"
        );
        assert!(!cubic.lattice(), "Size {size}");
        for k in 0..=200 {
            let x = k as f32 / 200.0;
            assert_eq!(value(&cubic, x), value(&linear, x), "Size {size}, x = {x}");
        }
    }
    let (cubic, linear) = pair(4);
    assert!(cubic.lattice() && !cubic.quirks().contains(Quirks::ORDER3_SMALL));
    assert!((1..200).any(|k| {
        let x = k as f32 / 200.0;
        value(&cubic, x) != value(&linear, x)
    }));
}

/// `/Order 3` with `/Size` less than 4 for part of the inputs: the standard is read two ways — as
/// gs, a cubic over all inputs (`pdf.gs_reading`). A function `/Size [3 4]`, constant in the first
/// input, coincides with the cubic of `/Size [4]` in the second input and differs from its twin
/// with `/Order 1`; `/Size [3 3]` (less than 4 at both) — by the standard, bit for bit as `/Order
/// 1`.
#[test]
fn order3_mixed_size_is_cubic() {
    let nodes = [0u32, 200, 30, 120];
    let grid = |rows: usize| -> Vec<u32> { (0..rows).flat_map(|i1| [nodes[i1]; 3]).collect() };
    let two = |rows: u32, extra: &str| {
        parse(
            sampled(&[3, rows], 8, &grid(rows as usize), 1, extra),
            Reading::Gs,
        )
        .unwrap()
    };
    let one = parse(sampled(&[4], 8, &nodes, 1, "/Order 3"), Reading::Gs).unwrap();
    let value = |f: &ifpdf_color::function::Function, x: &[f32]| {
        let mut out = [0f32];
        f.eval(x, &mut out, Reading::Gs).unwrap();
        out[0]
    };
    let (mixed, mixed_linear) = (two(4, "/Order 3"), two(4, ""));
    assert!(mixed.quirks().contains(Quirks::ORDER3_MIXED));
    assert!(!mixed.quirks().contains(Quirks::ORDER3_SMALL));
    let mut differs = false;
    for k in 0..=40 {
        for j in 0..=4 {
            let x = [j as f32 / 4.0, k as f32 / 40.0];
            let v = value(&mixed, &x);
            assert!((v - value(&one, &x[1..])).abs() < 1e-5, "x = {x:?}");
            differs |= (v - value(&mixed_linear, &x)).abs() > 1e-3;
        }
    }
    assert!(differs);
    let (small, small_linear) = (two(3, "/Order 3"), two(3, ""));
    assert!(small.quirks().contains(Quirks::ORDER3_SMALL));
    assert!(!small.quirks().contains(Quirks::ORDER3_MIXED));
    for k in 0..=40 {
        for j in 0..=4 {
            let x = [j as f32 / 4.0, k as f32 / 40.0];
            assert_eq!(
                value(&small, &x).to_bits(),
                value(&small_linear, &x).to_bits(),
                "x = {x:?}"
            );
        }
    }
}

/// `Order 3`: `Decode` and the clamp into `Range` — after the interpolation over the raw
/// samples. With `Decode [0 2]` and `Range [0 1]` the function is the same curve, doubled and
/// clamped; with `Decode` before the interpolation the sample 170 would clamp to 1 earlier.
///
#[test]
fn order3_decode_after_interpolation() {
    let samples = [0, 85, 170, 255];
    let one = parse(sampled(&[4], 8, &samples, 1, "/Order 3"), Reading::Gs).unwrap();
    let two = parse(
        sampled(&[4], 8, &samples, 1, "/Order 3 /Decode [0 2]"),
        Reading::Gs,
    )
    .unwrap();
    for k in 1..20 {
        let x = k as f32 / 20.0;
        let (mut a, mut b) = ([0f32], [0f32]);
        one.eval(&[x], &mut a, Reading::Gs).unwrap();
        two.eval(&[x], &mut b, Reading::Gs).unwrap();
        let want = (2.0 * f64::from(a[0])).min(1.0);
        assert!(
            (f64::from(b[0]) - want).abs() < 1e-6,
            "x = {x}: {} against {want}",
            b[0]
        );
    }
}

/// Two inputs `Order 1`, `Size [3 2]`, both rows of nodes — a hump 0, 1, 0 or a pit 1, 0, 1; the
/// work of the query (R7) — rows × cells × guides × the nodes in `cost` (4 cell nodes × outputs
/// × the price of a node, [`f1_work_counts_reads`]).
///
#[test]
fn f1_rows_guides_early_exit() {
    let two = |rows: [u32; 3], extra: &str| {
        let samples = [rows, rows].concat();
        parse(sampled(&[3, 2], 8, &samples, 1, extra), Reading::Gs).unwrap()
    };
    let hump = two([0, 255, 0], "");
    // A diagonal: in cell x 0 both guides rise — an early exit, the hump is not seen; in y it is
    // constant.
    assert_eq!(hump.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(0));
    // In x: 1 row × 2 cells × 2 guides; in y: 2 × 1 × 2.
    assert_eq!(
        hump.monotonic_work(&[0.0, 0.0], &[1.0, 1.0]),
        8 * (hump.cost() - call())
    );
    // y = 0.5: a zero length at a non-integer w — one guide (node y 0), no early exit: rises, then
    // falls.
    assert_eq!(hump.monotonic(&[0.0, 0.5], &[1.0, 0.5]), Ok(1));
    assert_eq!(
        hump.monotonic_work(&[0.0, 0.5], &[1.0, 0.5]),
        2 * (hump.cost() - call())
    );
    // y = 0: a zero length at a node — no rows, monotonic.
    assert_eq!(hump.monotonic(&[0.0, 0.0], &[1.0, 0.0]), Ok(0));
    assert_eq!(hump.monotonic_work(&[0.0, 0.0], &[1.0, 0.0]), 0);
    // A pit: for 'falls' there is no early exit — non-monotonic in x.
    let pit = two([255, 0, 255], "");
    assert_eq!(pit.monotonic(&[0.0, 0.0], &[1.0, 1.0]), Ok(1));
    // The tolerance 10⁻¹³ of the cell code: the node difference 5·10⁻¹⁴ — constant.
    let tiny = two([0, 255, 0], "/Decode [0 0.00000000000005]");
    assert_eq!(tiny.monotonic(&[0.0, 0.5], &[1.0, 0.5]), Ok(0));
}

/// The work of the F1 monotonicity query — rows × cells × guides × outputs × 4 cell nodes × the
/// price of a node, which grows with the reads of a sample by the same rule as in the `cost` of
/// the evaluation (per byte at a width that is a multiple of 8, otherwise per bit): 1 at 8 bits,
/// 12 at 12, 4 at 32. Per row, cell and guide — exactly the `cost` of one evaluation without its
/// call (the same 4 nodes for each output), at any width.
///
#[test]
fn f1_work_counts_reads() {
    // `Size [5 4]`, 2 outputs; rows × cells × guides by windows: the whole domain (x — 4 cells, y —
    // 3); x 0.1…0.7 and y 0.2…0.9 (w 0.4…2.8 and 0.6…2.7 — 3 cells each); y = 0.5 (w 1.5: a zero
    // length at a non-integer — one row and one guide, y is not queried).
    let windows: [([f32; 2], [f32; 2], u64); 3] = [
        ([0.0, 0.0], [1.0, 1.0], 3 * 4 * 2 + 4 * 3 * 2),
        ([0.1, 0.2], [0.7, 0.9], 3 * 3 * 2 + 3 * 3 * 2),
        ([0.0, 0.5], [1.0, 0.5], 4),
    ];
    for (bits, reads) in [(8u8, 1u64), (12, 12), (32, 4)] {
        let values = 1u64 << bits;
        let samples: Vec<u32> = (0..40u64)
            .map(|k| (k * 2_654_435_761 % values) as u32)
            .collect();
        let f = parse(sampled(&[5, 4], bits, &samples, 2, ""), Reading::Gs).unwrap();
        for (a, b, cells) in windows {
            let work = f.monotonic_work(&a, &b);
            let price = node(8) - 1 + reads;
            assert_eq!(work, cells * 2 * 4 * price, "{bits} bit, {a:?} → {b:?}");
            assert_eq!(
                work,
                cells * (f.cost() - call()),
                "{bits} bit, {a:?} → {b:?}"
            );
        }
    }
}

/// The oddities of the first evaluation of the function at the point 0.5 (from parsing — in
/// `quirks`).
fn eval_quirks(function: &ifpdf_color::function::Function) -> Quirks {
    let mut out = vec![0f32; function.outputs()];
    let input = vec![0.5f32; function.inputs()];
    function.quirks() | function.eval(&input, &mut out, Reading::Gs).unwrap()
}

/// The oddity `ORDER3_DECODE` — only when the cubic function has a node whose value after `Decode`
/// is outside `Range` (by the samples, like `ORDER3_SMALL`). The check — at evaluation: parsing
/// does not set it.
#[test]
fn order3_decode_quirk_by_nodes() {
    let quirk = |samples: &[u32], extra: &str| {
        let f = parse(
            sampled(&[samples.len() as u32], 8, samples, 1, extra),
            Reading::Gs,
        )
        .unwrap();
        assert!(!f.quirks().contains(Quirks::ORDER3_DECODE), "{extra}");
        eval_quirks(&f).contains(Quirks::ORDER3_DECODE)
    };
    let bump = [0, 128, 255, 128, 0];
    // Os-r1: nodes −0.5 and 1.5 beyond [0, 1].
    assert!(quirk(&bump, "/Order 3 /Decode [-0.5 1.5]"));
    // `Decode` inside `Range` and its reverse — the nodes inside.
    assert!(!quirk(&bump, "/Order 3 /Decode [0.1 0.9]"));
    assert!(!quirk(&bump, "/Order 3 /Decode [1 0]"));
    // `Decode` wider, but all nodes inside: 64 → 0.0020, 191 → 0.9980.
    assert!(!quirk(&[64, 100, 150, 191], "/Order 3 /Decode [-0.5 1.5]"));
    // `Order 1` and a cubic with `Size` < 4 (linear, `ORDER3_SMALL`) are not cubic.
    assert!(!quirk(&bump, "/Decode [-0.5 1.5]"));
    assert!(!quirk(&[0, 255, 0], "/Order 3 /Decode [-0.5 1.5]"));
}

/// The walk over the samples of the `ORDER3_DECODE` check — at the first evaluation, its work — in
/// `cost` before it (the caller subtracts `cost` from the remainder of `function_ops` before the
/// evaluation): the sample reads at the outputs where `Decode` is wider than `Range`. After the
/// check `cost` is the old one; without such an output there is no check. For a stitching function
/// — the work of all subfunctions, the check — of all at once.
#[test]
fn order3_decode_scan_in_cost() {
    // `Size [5 4]`, 3 outputs, one (the second) has `Decode` wider than `Range`.
    let samples: Vec<u32> = (0..60).map(|k| (k * 37 % 256) as u32).collect();
    let body = |decode: &str, bits: u8| {
        let samples: Vec<u32> = samples.iter().map(|&s| s >> (8 - bits)).collect();
        sampled(
            &[5, 4],
            bits,
            &samples,
            3,
            &format!("/Order 3 /Decode [{decode}]"),
        )
    };
    let wide = "0 1 -0.5 1.5 0 1";
    for bits in [8u8, 4] {
        let f = parse(body(wide, bits), Reading::Gs).unwrap();
        let before = f.cost();
        eval_quirks(&f);
        let after = f.cost();
        assert_eq!(before - after, 5 * 4 * node(bits), "{bits} bit");
        let plain = parse(body("0 1 0 1 0 1", bits), Reading::Gs).unwrap();
        assert_eq!(plain.cost(), after, "{bits} bit");
        eval_quirks(&plain);
        assert_eq!(plain.cost(), after, "{bits} bit");
    }
    // Stitching of two sampled and a type 2: before the evaluation — the work of both checks.
    let mut objects = BTreeMap::new();
    objects.insert(
        10,
        b"<< /FunctionType 3 /Domain [0 1] /Functions [11 0 R 12 0 R << /FunctionType 2 \
          /Domain [0 1] /C0 [0 0 0] /C1 [1 1 1] /N 1 >>] /Bounds [0.3 0.6] \
          /Encode [0 1 0 1 0 1] >>"
            .to_vec(),
    );
    // Type 3 subfunctions — with one input: `Size [20]`, the same 60 samples.
    let one = || sampled(&[20], 8, &samples, 3, &format!("/Order 3 /Decode [{wide}]"));
    objects.insert(11, one());
    objects.insert(12, one());
    let doc = open(file(b"", "<<>>", &objects));
    let f = common::parse_in(&doc, &ifpdf_color::Limits::default(), Reading::Gs)
        .unwrap()
        .unwrap();
    let before = f.cost();
    assert!(eval_quirks(&f).contains(Quirks::ORDER3_DECODE));
    // The samples of two subfunctions and 3 steps of the `/Functions` walk.
    assert_eq!(before - f.cost(), 2 * 20 * node(8) + 3);
}

/// A stitching function of depth 30, at each level `/Functions [F F]` with one and the same
/// subfunction (one object): the work of the node check — the samples of the sampled function once
/// and 2 walk steps per level (without accounting for the shared nodes it would be 2³⁰ times);
/// `cost` and the evaluation — without a walk over paths.
#[test]
fn order3_decode_scan_shared_dag() {
    let samples: Vec<u32> = (0..60).map(|k| (k * 37 % 256) as u32).collect();
    let mut objects = BTreeMap::new();
    for level in 0..30u32 {
        let child = 11 + level;
        objects.insert(
            10 + level,
            format!(
                "<< /FunctionType 3 /Domain [0 1] /Functions [{child} 0 R {child} 0 R] \
                 /Bounds [0.5] /Encode [0 1 0 1] >>"
            )
            .into_bytes(),
        );
    }
    objects.insert(
        40,
        sampled(&[20], 8, &samples, 3, "/Order 3 /Decode [0 1 -0.5 1.5 0 1]"),
    );
    let doc = open(file(b"", "<<>>", &objects));
    let f = common::parse_in(&doc, &ifpdf_color::Limits::default(), Reading::Gs)
        .unwrap()
        .unwrap();
    let before = f.cost();
    assert!(eval_quirks(&f).contains(Quirks::ORDER3_DECODE));
    assert_eq!(before - f.cost(), 20 * node(8) + 2 * 30);
}

/// `Order 3` with a narrow `Range` and a wider `Decode` — by ISO 32000-1 §7.10.2 the value of the
/// interpolation over the samples after `Decode` is clamped into `Range` only at the end: the
/// same function with `Range [0 1]` (its `Decode` = `Range`), clamped to [0.2, 0.8], bit for bit.
///
#[test]
fn order3_narrow_range_clips_result() {
    let samples = [0u8, 255, 255, 0, 64];
    let body = |range: &str| {
        common::stream(
            &format!(
                "/FunctionType 0 /Domain [0 1] /Range [{range}] /Decode [0 1] /Size [5] \
                 /BitsPerSample 8 /Order 3"
            ),
            &samples,
        )
    };
    let narrow = parse(body("0.2 0.8"), Reading::Gs).unwrap();
    let wide = parse(body("0 1"), Reading::Gs).unwrap();
    assert!(eval_quirks(&narrow).contains(Quirks::ORDER3_DECODE));
    assert!(!eval_quirks(&wide).contains(Quirks::ORDER3_DECODE));
    let (lo, hi) = (0.2f32, 0.8f32);
    let mut inside = 0;
    for k in 0..=200 {
        let x = k as f32 / 200.0;
        let (mut a, mut b) = ([0f32], [0f32]);
        narrow.eval(&[x], &mut a, Reading::Gs).unwrap();
        wide.eval(&[x], &mut b, Reading::Gs).unwrap();
        assert_eq!(a[0].to_bits(), b[0].clamp(lo, hi).to_bits(), "x = {x}");
        if b[0] > lo && b[0] < hi {
            inside += 1;
        }
    }
    // The curve passes through [0.2, 0.8], not only along the edges.
    assert!(inside > 20, "inside {inside}");
}

/// The fill space of the first painting and its intent.
struct First(Option<(Arc<ColorSpace>, Intent)>);

impl Sink for First {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
    fn paint(&mut self, paint: &Paint<'_>) -> Flow {
        if self.0.is_none() {
            self.0 = Some((
                Arc::clone(&paint.state.fill.space),
                intent_of(&paint.state.intent),
            ));
        }
        Flow::Continue
    }
}

/// The §6.9 checks on the space `space` (the resource `/CS0`, objects from 10): the kind of
/// linearity and the answers on segments and triangles (`colors`, tolerance 0.02, 8 bit).
fn linearity(
    space: &str,
    objects: BTreeMap<u32, Vec<u8>>,
    checks: &[&[&[f32]]],
) -> (Linearity, Vec<bool>) {
    let bytes = file(
        b"/CS0 cs 0 0 1 1 re f",
        &format!("<</ColorSpace <</CS0 {space}>>>>"),
        &objects,
    );
    let doc = open(bytes);
    let interpreter = Interpreter::new(&doc, ifpdf_content::Options::default())
        .expect("interpreter")
        .value;
    let page = doc.page(1).expect("page 1").expect("page");
    let inks = interpreter.inks(&page).expect("colourants");
    let options = Options::default();
    // `/No` — a means of the alternate path: the colourant is not on the device.
    let planes = planes_status(&inks.inks, &options.limits, &[b"No".to_vec()]).expect("plates");
    let mut first = First(None);
    interpreter.run(&page, &mut first).expect("run");
    let (space, intent) = first.0.expect("painting");
    let mut converter = Converter::new(&doc, &planes, &options).expect("conversion");
    converter.register(&space, intent).expect("registration");
    let mut shade = converter.shade_space(&space).expect("shading space");
    let answers = checks
        .iter()
        .map(|colors| {
            converter
                .shade_linear(&mut shade, &space, colors, 0.02, intent, 255.0)
                .expect("check")
        })
        .collect();
    (shade.linearity(), answers)
}

/// Separation with a DeviceCMYK alternate and a type 2 function with exponent `n`; the colourant
/// `/No` — in `unavailable` ([`linearity`]), via the alternate.
fn separation(n: &str) -> String {
    format!(
        "[/Separation /No /DeviceCMYK <</FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] \
         /C1 [1 0.5 0 0] /N {n}>>]"
    )
}

/// §6.9: the device colourants directly — 'linear always'.
#[test]
fn device_cmyk_is_always_linear() {
    let (kind, answers) = linearity(
        "/DeviceCMYK",
        BTreeMap::new(),
        &[&[&[0.0, 0.0, 0.0, 0.0], &[1.0, 0.0, 0.0, 0.0]]],
    );
    assert_eq!(kind, Linearity::Always);
    assert_eq!(answers, [true]);
}

/// §6.9: Separation via the alternate — at the plate levels: a linear function — a segment and a
/// triangle are linear, a quadratic one — not; a short segment of a quadratic is linear.
#[test]
fn separation_alternate_by_levels() {
    let checks: &[&[&[f32]]] = &[
        &[&[0.0], &[1.0]],
        &[&[0.0], &[1.0], &[0.5]],
        &[&[0.5], &[0.51]],
    ];
    let (kind, linear) = linearity(&separation("1"), BTreeMap::new(), checks);
    assert_eq!(kind, Linearity::Alternate);
    assert_eq!(linear, [true, true, true]);
    let (kind, square) = linearity(&separation("2"), BTreeMap::new(), checks);
    assert_eq!(kind, Linearity::Alternate);
    assert_eq!(square, [false, false, true]);
}

/// §6.9: ICCBased with `Range` in [0, 1] — via the same link in 16 bit: sRGB → CMYK is non-linear
/// on the whole segment, linear on a segment of one thousandth; a triangle — like a segment.
#[test]
fn icc_based_by_link() {
    let mut objects = BTreeMap::new();
    objects.insert(10, stream("/N 3", SRGB));
    let (kind, answers) = linearity(
        "[/ICCBased 10 0 R]",
        objects,
        &[
            &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]],
            &[&[0.5, 0.5, 0.5], &[0.501, 0.5, 0.5]],
            &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0], &[0.0, 1.0, 0.0]],
        ],
    );
    assert_eq!(kind, Linearity::Icc);
    assert_eq!(answers, [false, true, false]);
}

/// §22.2 item 2: Lab and ICCBased with `Range` outside [0, 1] are checked via the link, like ICC
/// (was 'undetermined', the R11 (a) branch); for ICCBased with `Range` wider than [0, 1] at values
/// inside [0, 1] the answers are the same as for the same profile without `Range`.
#[test]
fn lab_and_wide_range_icc_by_link() {
    let (lab, _) = linearity(
        "[/Lab <</WhitePoint [0.9505 1 1.089]>>]",
        BTreeMap::new(),
        &[],
    );
    assert_eq!(lab, Linearity::Icc);
    let answers = |dict: &str| {
        let mut objects = BTreeMap::new();
        objects.insert(10, stream(dict, SRGB));
        linearity(
            "[/ICCBased 10 0 R]",
            objects,
            &[
                &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0]],
                &[&[0.5, 0.5, 0.5], &[0.501, 0.5, 0.5]],
                &[&[1.0, 0.0, 0.0], &[0.0, 0.0, 1.0], &[0.0, 1.0, 0.0]],
            ],
        )
    };
    let (wide, wide_answers) = answers("/N 3 /Range [0 2 0 1 0 1]");
    assert_eq!(wide, Linearity::Icc);
    assert_eq!(wide_answers, answers("/N 3").1);
}
