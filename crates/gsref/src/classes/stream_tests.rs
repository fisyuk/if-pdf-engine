//! The stream against the whole path on pages made in the test.
use super::*;
use crate::classes::{compare, compare_masked};
use crate::smooth::Smooth;
use crate::{Composite, Plane};

/// xorshift64*: a seeded sequence for random pages.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    pub(crate) fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }

    pub(crate) fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// A random page pair: side, reference, mask of the side, thresholds.
pub(crate) struct Case {
    pub(crate) side: Rendered,
    pub(crate) reference: Rendered,
    pub(crate) smooth: Option<Smooth>,
    pub(crate) t: Thresholds,
}

type Rect = (i64, i64, i64, i64, i64);

fn rects(rng: &mut Rng, w: i64, h: i64, count: u64, max: i64) -> Vec<Rect> {
    (0..count)
        .map(|_| {
            let (x0, y0) = (rng.range(-2, w), rng.range(-2, h));
            let (rw, rh) = (rng.range(1, w.max(2)), rng.range(1, h.max(2)));
            (x0, y0, x0 + rw, y0 + rh, rng.range(0, max))
        })
        .collect()
}

fn paint(rects: &[Rect], back: i64, x: i64, y: i64, dx: i64, dy: i64) -> i64 {
    rects
        .iter()
        .enumerate()
        .rev()
        .find(|(k, (x0, y0, x1, y1, _))| {
            let (sx, sy) = if *k == 0 { (dx, dy) } else { (0, 0) };
            (x0 + sx..x1 + sx).contains(&x) && (y0 + sy..y1 + sy).contains(&y)
        })
        .map_or(back, |(_, r)| r.4)
}

fn samples(bits: Bits, values: Vec<i64>) -> Samples {
    match bits {
        Bits::Eight => Samples::U8(values.into_iter().map(|v| v.clamp(0, 255) as u8).collect()),
        Bits::Sixteen => Samples::U16(
            values
                .into_iter()
                .map(|v| v.clamp(0, 65535) as u16)
                .collect(),
        ),
    }
}

/// One plane of each side: rectangles, the first moved by (dx, dy) on the side, noise ±1,
/// spots and changes inside the mask.
#[allow(clippy::too_many_arguments)]
fn plane_pair(
    rng: &mut Rng,
    bits: Bits,
    (sw, sh): (i64, i64),
    (rw, rh): (i64, i64),
    smooth: Option<&Smooth>,
) -> (Vec<i64>, Vec<i64>) {
    let scale = if bits == Bits::Sixteen { 257 } else { 1 };
    let max = 255 * scale;
    let back = rng.range(0, 255) * scale;
    let count = rng.range(1, 3) as u64;
    let list: Vec<Rect> = rects(rng, rw.max(sw), rh.max(sh), count, 255)
        .into_iter()
        .map(|(a, b, c, d, v)| (a, b, c, d, v * scale))
        .collect();
    let (dx, dy) = (rng.range(-1, 1), rng.range(-1, 1));
    let noise = rng.below(30);
    let spots = rng.below(6);
    let reference: Vec<i64> = (0..rh)
        .flat_map(|y| (0..rw).map(move |x| (x, y)))
        .map(|(x, y)| paint(&list, back, x, y, 0, 0))
        .collect();
    let mut side: Vec<i64> = (0..sh)
        .flat_map(|y| (0..sw).map(move |x| (x, y)))
        .map(|(x, y)| paint(&list, back, x, y, dx, dy))
        .collect();
    for (i, v) in side.iter_mut().enumerate() {
        let (x, y) = (i as i64 % sw, i as i64 / sw);
        if rng.below(100) < noise {
            *v += rng.range(-1, 1);
        }
        if rng.below(100) < spots {
            *v += rng.range(2, 90) * scale * if rng.chance(50) { 1 } else { -1 };
        }
        if smooth.is_some_and(|m| m.get(x as u32, y as u32).is_some()) && rng.chance(40) {
            *v += rng.range(-20, 20) * scale;
        }
        *v = (*v).clamp(0, max);
    }
    (side, reference)
}

/// A mask of the side: rectangles of each source, patches with 1 px gaps.
fn mask(rng: &mut Rng, w: u32, h: u32) -> Smooth {
    let mut m = Smooth::new(w, h);
    let sources = [Source::Shade, Source::Patch, Source::Interpolate];
    for _ in 0..rng.range(1, 3) {
        let source = sources[rng.below(3) as usize];
        let (x0, y0) = (
            rng.below(u64::from(w)) as u32,
            rng.below(u64::from(h)) as u32,
        );
        let (x1, y1) = (
            (x0 + 1 + rng.below(u64::from(w)) as u32).min(w),
            (y0 + 1 + rng.below(u64::from(h)) as u32).min(h),
        );
        // Patches: a 1 px gap every few columns or rows (cracks).
        let (gap_x, gap_y) = (rng.range(2, 6) as u32, rng.range(2, 6) as u32);
        let gaps = source == Source::Patch && rng.chance(70);
        for y in y0..y1 {
            for x in x0..x1 {
                let gap = gaps && ((x - x0) % gap_x == gap_x - 1 || (y - y0) % gap_y == gap_y - 1);
                if !gap {
                    m.set(x, y, Some(source));
                }
            }
        }
    }
    m
}

fn composite(w: u32, h: u32, values: &[Vec<i64>; 4]) -> Composite {
    let mut cmyk = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..(w * h) as usize {
        for plane in values {
            cmyk.push(plane.get(i).copied().unwrap_or(0).clamp(0, 255) as u8);
        }
    }
    Composite {
        width: w,
        height: h,
        cmyk,
        colors: Vec::new(),
    }
}

pub(crate) fn random_case(seed: u64) -> Case {
    let mut rng = Rng::new(seed);
    let bits = if rng.chance(50) {
        Bits::Eight
    } else {
        Bits::Sixteen
    };
    let one = |rng: &mut Rng, max: i64| if rng.chance(10) { 1 } else { rng.range(1, max) };
    let (rw, rh) = (one(&mut rng, 90), one(&mut rng, 70));
    let (sw, sh) = if rng.chance(50) {
        (rw, rh)
    } else {
        (
            (rw + rng.range(-2, 2)).max(1),
            (rh + rng.range(-2, 2)).max(1),
        )
    };
    let smooth = rng.chance(45).then(|| mask(&mut rng, sw as u32, sh as u32));
    let names = [&b"Cyan"[..], b"Magenta", b"Yellow", b"Black", b"Spot", b""];
    let count = rng.range(1, 3) as usize;
    let mut side_plates = Vec::new();
    let mut ref_plates = Vec::new();
    let repeat = rng.chance(15);
    for k in 0..count {
        let name = if repeat {
            names[5].to_vec()
        } else {
            names[(k + rng.below(2) as usize) % 5].to_vec()
        };
        let (side, reference) = plane_pair(&mut rng, bits, (sw, sh), (rw, rh), smooth.as_ref());
        if !(k == count - 1 && rng.chance(10)) {
            side_plates.push(Plane {
                name: name.clone(),
                ink: samples(bits, side),
            });
        }
        if !(k == 0 && rng.chance(10)) {
            ref_plates.push(Plane {
                name,
                ink: samples(bits, reference),
            });
        }
    }
    let both = rng.chance(35);
    let (side_c, ref_c) = if both || rng.chance(10) {
        let pairs: Vec<(Vec<i64>, Vec<i64>)> = (0..4)
            .map(|_| plane_pair(&mut rng, Bits::Eight, (sw, sh), (rw, rh), smooth.as_ref()))
            .collect();
        let side: [Vec<i64>; 4] = std::array::from_fn(|c| pairs[c].0.clone());
        let reference: [Vec<i64>; 4] = std::array::from_fn(|c| pairs[c].1.clone());
        let only = rng.chance(50);
        (
            (both || only).then(|| composite(sw as u32, sh as u32, &side)),
            (both || !only).then(|| composite(rw as u32, rh as u32, &reference)),
        )
    } else {
        (None, None)
    };
    let t = Thresholds {
        shift_radius: [0, 1, 2][rng.below(3) as usize],
        scatter_radius: [2, 3][rng.below(2) as usize],
        smooth_shade_per: [crate::smooth::SMOOTH_SHADE_PER, 5, 40][rng.below(3) as usize],
        sign_group: [13, 3][rng.below(2) as usize],
        rounding_region: [64, 4][rng.below(2) as usize],
        ..Thresholds::default()
    };
    let page = |w: i64, h: i64, plates, composite| Rendered {
        width: w as u32,
        height: h as u32,
        bits,
        plates,
        rgb: None,
        composite,
    };
    Case {
        side: page(sw, sh, side_plates, side_c),
        reference: page(rw, rh, ref_plates, ref_c),
        smooth,
        t,
    }
}

/// Band sequences of C2: 1, 2, 7, 64 and a seeded random one.
pub(crate) fn band_kinds(seed: u64) -> Vec<Box<dyn FnMut() -> u32>> {
    let mut rng = Rng::new(seed ^ 0xBA5E);
    vec![
        Box::new(|| 1),
        Box::new(|| 2),
        Box::new(|| 7),
        Box::new(|| 64),
        Box::new(move || rng.range(1, 20) as u32),
    ]
}

/// The spool folder of a test: `<temp>/gsref-<pid>-<test>` (parallel tests do not share it).
pub(crate) fn spool_dir(test: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("gsref-{}-{test}", std::process::id()))
}

pub(crate) fn options(t: &Thresholds, band: u32, test: &str) -> Options {
    Options {
        thresholds: t.clone(),
        band,
        spool_dir: spool_dir(test),
        spool_max: 1 << 30,
    }
}

/// Files left in a spool folder.
pub(crate) fn left(test: &str) -> usize {
    std::fs::read_dir(spool_dir(test)).map_or(0, |d| d.count())
}

/// Removes the spool folder of `test` at its end; the folder must be empty (absent if the
/// test never spooled).
pub(crate) fn remove_spool(test: &str) {
    let dir = spool_dir(test);
    match std::fs::remove_dir(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{}: {e}", dir.display()),
        _ => {}
    }
}

#[test]
fn c2_random_pages() {
    let mut checked = 0;
    let mut seen = Seen::default();
    for seed in 0..320u64 {
        let case = random_case(seed);
        let whole = compare_masked(&case.side, &case.reference, case.smooth.as_ref(), &case.t);
        seen.note(&whole);
        for (kind, mut bands) in band_kinds(seed).into_iter().enumerate() {
            let band = [1, 3, 64][(seed as usize + kind) % 3];
            let streamed = stream_rendered(
                &case.side,
                &case.reference,
                case.smooth.as_ref(),
                options(&case.t, band, "c2"),
                &mut bands,
            )
            .unwrap_or_else(|e| panic!("seed {seed}, bands {kind}: {e}"));
            assert_eq!(streamed.results, whole, "seed {seed}, bands {kind}");
            assert_eq!(
                streamed.windows,
                crate::report::windows(&case.side, &case.reference, &whole),
                "seed {seed}, bands {kind}"
            );
            assert_eq!(left("c2"), 0);
            checked += 1;
        }
    }
    assert_eq!(checked, 320 * 5);
    seen.check();
    remove_spool("c2");
}

/// Kinds the random pages reach: the check is void without them.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    shift: u32,
    biased: u32,
    scattered: u32,
    systematic: u32,
    real: u32,
    regions: u32,
    above: u32,
    crack: u32,
    over: u32,
    open_spots: u32,
    composite: u32,
    missing: u32,
    one_wide: u32,
    sixteen: u32,
}

impl Seen {
    pub(crate) fn note(&mut self, r: &UnitResults) {
        self.missing += u32::from(!r.plates_equal);
        self.one_wide += u32::from(r.width == 1 || r.height == 1);
        for u in &r.units {
            self.shift += u32::from(u.shift > 0);
            self.biased += u32::from(!u.biased_groups.is_empty());
            self.scattered += u32::from(u.marks.scattered_bias > 0);
            self.systematic += u32::from(u.marks.systematic_rounding > 0);
            self.real += u32::from(u.real > 0);
            self.regions += u32::from(u.regions.len() > 1);
            self.composite += u32::from(u.name == COMPOSITE);
            self.sixteen += u32::from(u.marks.wide16.is_some());
            for s in &u.smooth {
                self.above += u32::from(s.above > 0);
                self.crack += u32::from(s.edge_crack > 0);
                self.over += u32::from(s.over);
                self.open_spots += u32::from(s.spots > 0 && !s.over);
            }
        }
    }

    pub(crate) fn check(&self) {
        let all = [
            self.shift,
            self.biased,
            self.scattered,
            self.systematic,
            self.real,
            self.regions,
            self.above,
            self.crack,
            self.over,
            self.open_spots,
            self.composite,
            self.missing,
            self.one_wide,
            self.sixteen,
        ];
        assert!(all.iter().all(|&n| n > 0), "{self:?}");
        eprintln!("gsref stream C2 kinds: {self:?}");
    }
}

/// Name, side and reference hashes of a unit.
type Hashes = (Vec<u8>, Vec<[u8; 32]>, Vec<[u8; 32]>);

#[test]
fn c5_hashes_with_other_sizes_and_a_missing_plate() {
    let plane = |name: &str, w: u32, h: u32, k: u32| Plane {
        name: name.as_bytes().to_vec(),
        ink: Samples::U8((0..w * h).map(|i| ((i * 7 + k) % 251) as u8).collect()),
    };
    let page = |w: u32, h: u32, names: &[&str]| Rendered {
        width: w,
        height: h,
        bits: Bits::Eight,
        plates: names
            .iter()
            .enumerate()
            .map(|(k, n)| plane(n, w, h, k as u32))
            .collect(),
        rgb: None,
        composite: Some(composite(
            w,
            h,
            &std::array::from_fn(|c| {
                (0..i64::from(w * h))
                    .map(|i| (i * 3 + c as i64) % 256)
                    .collect()
            }),
        )),
    };
    let t = Thresholds::default();
    for (side, reference) in [
        (
            page(30, 20, &["Cyan", "Black"]),
            page(25, 12, &["Cyan", "Black"]),
        ),
        (
            page(25, 12, &["Cyan", "Black"]),
            page(30, 20, &["Cyan", "Black"]),
        ),
        (page(30, 12, &["Cyan"]), page(25, 20, &["Cyan", "Black"])),
        (page(25, 20, &["Cyan", "Black"]), page(30, 12, &["Black"])),
    ] {
        let whole = compare_masked(&side, &reference, None, &t);
        for band in [1, 5, 64] {
            let streamed = stream_rendered(
                &side,
                &reference,
                None,
                options(&t, band, "c5"),
                &mut || band,
            )
            .expect("stream");
            let hashes = |r: &UnitResults| -> Vec<Hashes> {
                r.units
                    .iter()
                    .map(|u| (u.name.clone(), u.hash_side.clone(), u.hash_ref.clone()))
                    .collect()
            };
            assert_eq!(hashes(&streamed.results), hashes(&whole));
            assert!(
                whole
                    .units
                    .iter()
                    .all(|u| !u.hash_side.is_empty() || !u.hash_ref.is_empty())
            );
        }
    }
    remove_spool("c5");
}

/// A one-plate 8-bit page from `ink(x, y)`.
pub(crate) fn page8(w: u32, h: u32, ink: impl Fn(u32, u32) -> u8) -> Rendered {
    let mut values = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            values.push(ink(x, y));
        }
    }
    Rendered {
        width: w,
        height: h,
        bits: Bits::Eight,
        plates: vec![Plane {
            name: b"Cyan".to_vec(),
            ink: Samples::U8(values),
        }],
        rgb: None,
        composite: None,
    }
}

/// C3: page with each kind across rows: a real region, a shift group, scatter at distance
/// 2, a candidate spot (Shade), cracks and an edge of M (Patch).
fn seams_page() -> (Rendered, Rendered, Smooth) {
    let (w, h) = (60, 24);
    let shade = |x: u32, y: u32| (12..19).contains(&x) && (3..11).contains(&y);
    let patch = |x: u32, y: u32| (23..29).contains(&x) && (3..13).contains(&y) && y != 7;
    let reference = |x: u32, y: u32| -> u8 {
        let column = (8..11).contains(&x) && (2..22).contains(&y);
        let scatter = (40..43).contains(&x) && ((2..10).contains(&y) || (11..19).contains(&y));
        if column || scatter {
            200
        } else if (22..28).contains(&x) && (3..13).contains(&y) {
            100
        } else if shade(x, y) {
            60
        } else {
            10
        }
    };
    let side = |x: u32, y: u32| -> u8 {
        if (1..4).contains(&x) && (3..7).contains(&y) {
            110
        } else if x == 8 && (2..22).contains(&y) || x == 40 && reference(x, y) == 200 {
            10
        } else if patch(x, y) {
            100
        } else if (22..29).contains(&x) && (3..13).contains(&y) {
            10
        } else if x == 14 && (6..8).contains(&y) {
            110
        } else if shade(x, y) && (x + y).is_multiple_of(3) {
            65
        } else {
            reference(x, y)
        }
    };
    let mut m = Smooth::new(w, h);
    for y in 0..h {
        for x in 0..w {
            if shade(x, y) {
                m.set(x, y, Some(Source::Shade));
            } else if patch(x, y) {
                m.set(x, y, Some(Source::Patch));
            }
        }
    }
    (page8(w, h, side), page8(w, h, reference), m)
}

#[test]
fn c3_seams() {
    let (side, reference, m) = seams_page();
    let mut kinds = (0, 0, 0, 0, 0, 0);
    for r in [0, 1, 2] {
        let t = Thresholds {
            shift_radius: r,
            smooth_shade_per: 5,
            ..Thresholds::default()
        };
        let whole = compare_masked(&side, &reference, Some(&m), &t);
        let unit = &whole.units[0];
        let shade = unit.smooth.iter().find(|s| s.source == Source::Shade);
        let patch = unit.smooth.iter().find(|s| s.source == Source::Patch);
        kinds.0 += u32::from(unit.regions.iter().any(|g| g.bbox[1] < g.bbox[3]));
        kinds.1 += u32::from(!unit.biased_groups.is_empty());
        kinds.2 += u32::from(unit.marks.scattered_bias > unit.biased_groups.len());
        kinds.3 += u32::from(shade.is_some_and(|s| s.spots > 0));
        kinds.4 += u32::from(patch.is_some_and(|s| s.edge_crack > 0));
        kinds.5 += u32::from(patch.is_some_and(|s| s.edge_shift > 0));
        for (bands, refs) in [(1, 1), (2, 2), (1, 2), (2, 1)] {
            let streamed = stream_rendered(
                &side,
                &reference,
                Some(&m),
                options(&t, refs, "c3"),
                &mut || bands,
            )
            .expect("stream");
            assert_eq!(streamed.results, whole, "r {r}, bands {bands}, refs {refs}");
        }
    }
    assert!(
        kinds.0 > 0 && kinds.1 > 0 && kinds.2 > 0 && kinds.3 > 0 && kinds.4 > 0 && kinds.5 > 0,
        "{kinds:?}"
    );
    assert_eq!(left("c3"), 0);
    remove_spool("c3");
}

#[test]
fn c4_order_by_first_pixel() {
    let (w, h) = (60, 24);
    let reference = |x: u32, y: u32| -> u8 {
        if (40..43).contains(&x) && y < 20 || (15..34).contains(&x) && y >= 12 {
            200
        } else {
            10
        }
    };
    // Region A starts first and closes last, B starts later and closes first; group G1
    // (column 40) and G2 (row 12) the same way.
    let side = |x: u32, y: u32| -> u8 {
        if x == 5 && y < 6 || (8..14).contains(&x) && y == 2 {
            120
        } else if x == 40 && y < 20 || (15..34).contains(&x) && y == 12 {
            10
        } else {
            reference(x, y)
        }
    };
    let (side, reference) = (page8(w, h, side), page8(w, h, reference));
    let t = Thresholds::default();
    let whole = compare(&side, &reference, &t);
    let unit = &whole.units[0];
    let boxes: Vec<[u32; 4]> = unit.regions.iter().map(|r| r.bbox).collect();
    assert_eq!(boxes, [[5, 0, 5, 5], [8, 2, 13, 2]]);
    let sizes: Vec<usize> = unit.biased_groups.iter().map(|g| g.size).collect();
    assert_eq!(sizes, [20, 19]);
    for bands in [1, 2, 7, 64] {
        let streamed =
            stream_rendered(&side, &reference, None, options(&t, 3, "c4"), &mut || bands)
                .expect("stream");
        assert_eq!(streamed.results, whole, "bands {bands}");
    }
    assert_eq!(left("c4"), 0);
    remove_spool("c4");
}

/// Head of a whole side.
fn head_of(side: &Rendered, mask: bool) -> Head {
    Head {
        width: side.width,
        height: side.height,
        bits: side.bits,
        names: side.plates.iter().map(|p| p.name.clone()).collect(),
        composite: side.composite.is_some(),
        mask,
    }
}

/// Rows `y..y + n` of every plate of `side`.
fn plate_rows(side: &Rendered, y: u32, n: u32) -> Vec<Samples> {
    side.plates
        .iter()
        .map(|p| {
            let mut rows = Samples::blank(side.bits, 0);
            copy_rows(
                &p.ink,
                side.width as usize,
                y as usize,
                n as usize,
                &mut rows,
            );
            rows
        })
        .collect()
}

/// A reference source that fails from row `from`.
struct Failing<'a>(RenderedRows<'a>, u32);

impl RowSource for Failing<'_> {
    fn width(&self) -> u32 {
        self.0.width()
    }

    fn height(&self) -> u32 {
        self.0.height()
    }

    fn bits(&self) -> Bits {
        self.0.bits()
    }

    fn names(&self) -> Vec<Vec<u8>> {
        self.0.names()
    }

    fn has_composite(&self) -> bool {
        self.0.has_composite()
    }

    fn read(&mut self, y: u32, n: u32, band: &mut Band) -> Result<(), ReadError> {
        if y + n > self.1 {
            return Err(unreadable("test: broken strip"));
        }
        self.0.read(y, n, band)
    }
}

#[test]
fn c6_errors_without_panic() {
    let test = "c6";
    let reference = page8(256, 256, |x, y| ((x * 3 + y) % 200) as u8);
    // ±1 on every pixel: every pixel goes to the spool.
    let side = page8(256, 256, |x, y| ((x * 3 + y) % 200) as u8 + 1);
    let t = Thresholds::default();
    let rows = |y: u32, n: u32| plate_rows(&side, y, n);
    let new =
        |opts: Options| Comparator::new(head_of(&side, false), RenderedRows(&reference), opts);
    let push = |c: &mut Comparator<RenderedRows<'_>>, y: u32, n: u32| {
        let plates = rows(y, n);
        c.push(
            y,
            &Rows {
                rows: n,
                plates: &plates,
                composite: None,
                mask: None,
            },
        )
    };
    let order =
        |e: Result<(), StreamError>| assert!(matches!(e, Err(StreamError::Order(_))), "{e:?}");
    // Out of order, a repeat, a gap, an extra row, no rows.
    let mut c = new(options(&t, 8, test));
    order(push(&mut c, 5, 2));
    let mut c = new(options(&t, 8, test));
    push(&mut c, 0, 2).expect("first rows");
    order(push(&mut c, 0, 2));
    order(push(&mut c, 3, 2));
    order(push(&mut c, 2, 255));
    order(c.push(
        2,
        &Rows {
            rows: 0,
            plates: &[],
            composite: None,
            mask: None,
        },
    ));
    drop(c);
    assert_eq!(left(test), 0);
    // An early finish.
    let mut c = new(options(&t, 8, test));
    push(&mut c, 0, 100).expect("rows");
    assert!(matches!(c.finish(), Err(StreamError::Order(_))));
    assert_eq!(left(test), 0);
    // A wrong row length and a wrong mask length: `side.format`.
    let mut c = new(options(&t, 8, test));
    let short = vec![Samples::U8(vec![0; 255])];
    let rows1 = Rows {
        rows: 1,
        plates: &short,
        composite: None,
        mask: None,
    };
    c.push(0, &rows1).expect("refusal, not an error");
    assert_eq!(c.refusal(), Some("side.format"));
    let mut c = Comparator::new(
        head_of(&side, true),
        RenderedRows(&reference),
        options(&t, 8, test),
    );
    let plates = rows(0, 1);
    let mask = vec![None; 10];
    c.push(
        0,
        &Rows {
            rows: 1,
            plates: &plates,
            composite: None,
            mask: Some(&mask),
        },
    )
    .expect("refusal, not an error");
    assert_eq!(c.refusal(), Some("side.format"));
    let mut wide = head_of(&side, false);
    wide.bits = Bits::Sixteen;
    let c = Comparator::new(wide, RenderedRows(&reference), options(&t, 8, test));
    assert_eq!(c.refusal(), Some("side.bits"));
    // `ReadError` of the reference.
    let mut c = Comparator::new(
        head_of(&side, false),
        Failing(RenderedRows(&reference), 100),
        options(&t, 8, test),
    );
    let plates = rows(0, 256);
    let e = c.push(
        0,
        &Rows {
            rows: 256,
            plates: &plates,
            composite: None,
            mask: None,
        },
    );
    assert!(matches!(e, Err(StreamError::Read(_))), "{e:?}");
    drop(c);
    assert_eq!(left(test), 0);
    // A spool folder that cannot be created: its parent is a regular file.
    let blocker = spool_dir("c6-file");
    std::fs::write(&blocker, b"not a folder").expect("blocker");
    let mut opts = options(&t, 8, test);
    opts.spool_dir = blocker.join("spool");
    let mut c = new(opts);
    assert!(matches!(push(&mut c, 0, 4), Err(StreamError::Spool(_))));
    drop(c);
    std::fs::remove_file(&blocker).expect("remove blocker");
    // The spool limit.
    let mut opts = options(&t, 8, test);
    opts.spool_max = 1000;
    let mut c = new(opts);
    assert_eq!(push(&mut c, 0, 256), Err(StreamError::SpoolLimit(1000)));
    drop(c);
    assert_eq!(left(test), 0);
    // A broken spool: cut to nothing before phase 2.
    let mut c = new(options(&t, 8, test));
    push(&mut c, 0, 256).expect("rows");
    let files: Vec<_> = std::fs::read_dir(spool_dir(test))
        .expect("spool folder")
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(files.len(), 1);
    for file in &files {
        std::fs::OpenOptions::new()
            .write(true)
            .open(file)
            .and_then(|f| f.set_len(0))
            .expect("cut spool");
    }
    assert!(matches!(c.finish(), Err(StreamError::Spool(_))));
    assert_eq!(left(test), 0);
    remove_spool(test);
}

/// C7: rows `0..h` of a page with a small real region every 4 rows and a pair of single
/// shift pixels every 4 rows, as side and reference.
fn memory_pages(h: u32) -> (Rendered, Rendered) {
    let w = 64;
    let x0 = |y: u32| (y / 2 * 7) % 50;
    let reference = move |x: u32, y: u32| -> u8 {
        if y % 4 == 2 && (x0(y)..x0(y) + 4).contains(&x) {
            200
        } else {
            10
        }
    };
    let side = move |x: u32, y: u32| -> u8 {
        match y % 4 {
            0 if (x0(y)..x0(y) + 2).contains(&x) => 120,
            2 if (x0(y) + 1..x0(y) + 5).contains(&x) => 200,
            2 => 10,
            _ => reference(x, y),
        }
    };
    (page8(w, h, side), page8(w, h, reference))
}

#[test]
fn c7_memory_does_not_grow_with_height() {
    let t = Thresholds::default();
    let mut peaks = Vec::new();
    for h in [20_000, 200_000] {
        let (side, reference) = memory_pages(h);
        let opts = options(&t, 64, "c7");
        let bound = Comparator::new(
            head_of(&side, false),
            RenderedRows(&reference),
            opts.clone(),
        )
        .bound();
        let streamed = stream_rendered(&side, &reference, None, opts, &mut || 64).expect("stream");
        let unit = &streamed.results.units[0];
        assert_eq!(unit.real_comps, u64::from(h / 4));
        assert_eq!(unit.shift, u64::from(h / 2));
        assert!(unit.biased_groups.is_empty());
        assert!(
            streamed.peak_held <= bound,
            "{} > {bound}",
            streamed.peak_held
        );
        peaks.push(streamed.peak_held);
        assert_eq!(left("c7"), 0);
    }
    let (small, big) = (peaks[0] as f64, peaks[1] as f64);
    assert!((big - small).abs() <= 0.1 * small.max(big), "{peaks:?}");
    eprintln!("gsref stream C7 peak held_bytes: {peaks:?}");
    remove_spool("c7");
}
