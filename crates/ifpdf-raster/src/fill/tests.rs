//! Numbered cases are rows of the §9.3 table: the input, the raster and the result come from
//! there; here they check that the rules of §1–§4 in the code give the same result as in the
//! description. The rest are relations: two paths to one answer.
//!

use super::*;
use crate::guard::Frame;
use crate::outline::Method;
use crate::testing::{
    CIRCLE, Page, Summary, count_and_box, gs_rows, need_holds, page, parse, render, rows,
};

fn paint(page: &Page, content: &str, flatness: f64) -> Runs {
    let (path, rule) = parse(page, content);
    let clip = page.clip();
    let frame = page.frame();
    let limits = Limits::default();
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    fill(&path, &f).unwrap().0
}

fn triangles(n: usize) -> String {
    (0..n)
        .map(|i| format!("-50 {i} m -40 {i} l -40 {} l h ", i + 1))
        .collect()
}

/// §9.3 B, C, D: edges, points and spans at 72 ppi.
#[test]
fn edges_points_and_lines() {
    let p = page(72, 100.0);
    let cases: &[(&str, &str, Runs)] = &[
        (
            "B01",
            "5 5 m 10.001953125 5 l 10.001953125 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 10)])]),
        ),
        (
            "B02",
            "5 5 m 10.0009765625 5 l 10.0009765625 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 9)])]),
        ),
        (
            "B03",
            "5 5 m 10.00390625 5 l 10.00390625 6 l 5 6 l h f",
            rows(&[(94, 94, &[(5, 10)])]),
        ),
        (
            "B04",
            "9.998046875 5 m 15 5 l 15 6 l 9.998046875 6 l h f",
            rows(&[(94, 94, &[(10, 14)])]),
        ),
        (
            "B05",
            "9.994140625 5 m 15 5 l 15 6 l 9.994140625 6 l h f",
            rows(&[(94, 94, &[(9, 14)])]),
        ),
        (
            "B06",
            "5 89.998046875 m 6 89.998046875 l 6 95 l 5 95 l h f",
            rows(&[(5, 10, &[(5, 5)])]),
        ),
        (
            "B07",
            "5 90.001953125 m 6 90.001953125 l 6 95 l 5 95 l h f",
            rows(&[(5, 9, &[(5, 5)])]),
        ),
        (
            "B11",
            "10.5 10.5 20 20 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        (
            "B12",
            "10.25 10.25 20.5 20.5 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        ("B16", "10 10 0.01 20 re f", rows(&[(70, 89, &[(10, 10)])])),
        (
            "B17",
            "10.25 10.25 0.5 0.5 re f",
            rows(&[(89, 89, &[(10, 10)])]),
        ),
        ("B18", "9.9 9.9 0.2 0.2 re f", rows(&[(89, 90, &[(9, 10)])])),
        ("B19", "10 10 1 1 re f", rows(&[(89, 89, &[(10, 10)])])),
        ("B20", "10 10 20 20 re f", rows(&[(70, 89, &[(10, 29)])])),
        (
            "C01",
            "0 0 m 8388607 0 l 8388607 10 l 0 10 l h f",
            rows(&[(90, 99, &[(0, 99)])]),
        ),
        (
            "C05",
            "0 0 m -8388509 0 l -8388509 10 l 50 10 l 50 0 l h f",
            rows(&[(90, 99, &[(0, 49)])]),
        ),
        (
            "D01",
            "30.5 30.5 -20 -20 re f",
            rows(&[(69, 89, &[(10, 30)])]),
        ),
        ("D02", "10.5 50.5 m h f", rows(&[(49, 49, &[(10, 10)])])),
        ("D03", "10 50.5 m h f", Runs::default()),
        ("D04", "10.5 50 m h f", rows(&[(50, 50, &[(10, 10)])])),
        ("D05", "10 50 m 20 50 l f", rows(&[(50, 50, &[(10, 19)])])),
        (
            "D06",
            "10 50.5 m 20 50.5 l f",
            rows(&[(49, 49, &[(10, 19)])]),
        ),
        (
            "D07",
            "10 50 m 20 50 l 30 60 m 30 70 l 31 70 l f",
            rows(&[(30, 39, &[(30, 30)])]),
        ),
        (
            "D08",
            "10 50.5 m 20 50.5 l 30 60 m 30 70 l 31 70 l f",
            rows(&[(30, 39, &[(30, 30)]), (49, 49, &[(10, 19)])]),
        ),
        ("D09", "10 10 m 10 50 l f", Runs::default()),
        (
            "D10",
            "10.5 10 m 10.5 50 l f",
            rows(&[(50, 89, &[(10, 10)])]),
        ),
        ("D11", "10 10 20 0 re f", rows(&[(90, 90, &[(10, 29)])])),
        ("D12", "10 10 0 20 re f", Runs::default()),
        (
            "E15",
            "10 30 m 30 31.33203125 50 31.33203125 70 30 c h f",
            rows(&[(69, 69, &[(10, 69)])]),
        ),
        (
            "E16",
            "10 30 m 30 31.33593750 50 31.33593750 70 30 c h f",
            rows(&[(68, 68, &[(39, 40)]), (69, 69, &[(10, 69)])]),
        ),
        (
            "E17",
            "10 30 m 30 35.33203125 50 35.33203125 70 30 c h f",
            rows(&[
                (66, 66, &[(30, 49)]),
                (67, 67, &[(21, 58)]),
                (68, 68, &[(13, 66)]),
                (69, 69, &[(10, 69)]),
            ]),
        ),
        (
            "E21",
            "10 50 m 15.33203125 55 20.6640625 55 25.99609375 50 c h f",
            rows(&[
                (46, 46, &[(14, 21)]),
                (47, 47, &[(12, 23)]),
                (48, 48, &[(11, 24)]),
                (49, 49, &[(10, 25)]),
            ]),
        ),
        (
            "E22",
            "10 50 m 15.33333333 55 20.66666667 55 26 50 c h f",
            rows(&[
                (46, 46, &[(16, 19)]),
                (47, 47, &[(13, 22)]),
                (48, 48, &[(11, 24)]),
                (49, 49, &[(10, 25)]),
            ]),
        ),
        ("E23", "30 30 m 30 30 30 30 30 30 c h f", Runs::default()),
        (
            "F01",
            "10 10 50 50 re 40 40 50 50 re f",
            rows(&[
                (10, 39, &[(40, 89)]),
                (40, 59, &[(10, 89)]),
                (60, 89, &[(10, 59)]),
            ]),
        ),
        (
            "F02",
            "10 10 50 50 re 40 40 50 50 re f*",
            rows(&[
                (10, 39, &[(40, 89)]),
                (40, 59, &[(10, 39), (60, 89)]),
                (60, 89, &[(10, 59)]),
            ]),
        ),
        (
            "F03",
            "10 10 80 80 re 30 70 m 70 70 l 70 30 l 30 30 l h f",
            rows(&[
                (10, 29, &[(10, 89)]),
                (30, 69, &[(10, 29), (70, 89)]),
                (70, 89, &[(10, 89)]),
            ]),
        ),
        (
            "F09",
            "10 50 m 90 50.3 l 90 50.6 l h f",
            rows(&[(49, 49, &[(10, 89)])]),
        ),
        (
            "F10",
            "10 50 m 90 50.1 l 10 50.05 l h f",
            rows(&[(49, 49, &[(10, 89)])]),
        ),
        (
            "F15",
            "10 10 m 60 10 l 60 60 l 10 60 l h 10 10 m 60 10 l 60 60 l 10 60 l h f*",
            Runs::default(),
        ),
    ];
    for (name, content, expected) in cases {
        assert_eq!(&paint(&p, content, 1.0), expected, "{name}");
    }
}

/// `path` under a coverage and a variant.
fn covered(page: &Page, (path, rule): &(Path, Rule), how: (Coverage, crate::Variant)) -> Runs {
    let f = Fill {
        rule: *rule,
        coverage: how.0,
        variant: how.1,
        flatness: 1.0,
        clip: &page.clip(),
        frame: &page.frame(),
        limits: &Limits::default(),
    };
    fill(path, &f).unwrap().0
}

/// ISO 32000-2 10.7.4, NOTE 1: a part without an area on a whole coordinate paints the half-open
/// pixels that hold it, the same as one inside those pixels (D02, D06, D10), which gs paints;
/// [`Coverage::AnyPart`] leaves it out. Parts with an area paint what they did (F15).
#[test]
fn part_without_area_paints_the_pixels_that_hold_it() {
    let p = page(72, 100.0);
    let right = "10 10 10 20 re 20 10 m 20 30 l f";
    let twice = "10 10 m 60 10 l 60 60 l 10 60 l h 10 10 m 60 10 l 60 60 l 10 60 l h f*";
    let cases: [(&str, &str, Runs, Runs); 7] = [
        (
            "D03",
            "10 50.5 m h f",
            rows(&[(49, 49, &[(10, 10)])]),
            Runs::default(),
        ),
        (
            "D07",
            "10 50 m 20 50 l 30 60 m 30 70 l 31 70 l f",
            rows(&[(30, 39, &[(30, 30)]), (50, 50, &[(10, 19)])]),
            rows(&[(30, 39, &[(30, 30)])]),
        ),
        (
            "D09",
            "10 10 m 10 50 l f",
            rows(&[(50, 89, &[(10, 10)])]),
            Runs::default(),
        ),
        (
            "D12",
            "10 10 0 20 re f",
            rows(&[(70, 89, &[(10, 10)])]),
            Runs::default(),
        ),
        (
            "E23",
            "30 30 m 30 30 30 30 30 30 c h f",
            rows(&[(70, 70, &[(30, 30)])]),
            Runs::default(),
        ),
        (
            "beside a right side",
            right,
            rows(&[(70, 89, &[(10, 20)])]),
            rows(&[(70, 89, &[(10, 19)])]),
        ),
        ("F15", twice, Runs::default(), Runs::default()),
    ];
    for (name, content, touched, any_part) in cases {
        let path = parse(&p, content);
        for variant in [crate::Variant::Opaque, crate::Variant::Transparent] {
            let by = |coverage| covered(&p, &path, (coverage, variant));
            assert_eq!(by(Coverage::Touched), touched, "{name} {variant:?}");
            assert_eq!(by(Coverage::AnyPart), any_part, "{name} {variant:?}");
        }
    }
}

/// Random paths of one to four parts on half pixels, about one part in three without an area, in
/// any order: [`Coverage::Touched`] is [`Coverage::AnyPart`] of the path whose parts without an
/// area on a whole coordinate the test itself moves 1/256 px into their pixel.
#[test]
fn touched_is_any_part_of_moved_parts() {
    let p = page(72, 100.0);
    let mut rng = Lcg(459);
    let mut moved_paths = 0;
    for n in 0..2000 {
        let rule = [Rule::NonZero, Rule::EvenOdd][n % 2];
        let (mut path, mut by_hand) = (Path::new(p.matrix), Path::new(p.matrix));
        let mut any = false;
        for _ in 0..=rng.next() % 4 {
            let mut half = |span: u64| (rng.next() % (2 * span)) as f64 / 2.0;
            let (x, y) = (20.0 + half(20), 20.0 + half(20));
            let (a, b, c, d) = (half(12), half(12), half(12), half(12));
            // Points in pixels, y down.
            let (points, rect): (Vec<(f64, f64)>, bool) = match rng.next() % 12 {
                0 => (vec![(x, y)], false),
                1 => (vec![(x, y), (x, y + a), (x, y + b)], false),
                2 => (vec![(x, y), (x + a, y), (x - b, y)], false),
                3 => (vec![(x, y), (x, y + a)], true),
                4..=7 => (vec![(x, y), (x + a, y + b)], true),
                _ => (vec![(x, y), (x + a, y - b), (x - c, y + d)], false),
            };
            let on = |v: fn(&(f64, f64)) -> f64| {
                let first = v(&points[0]);
                first.fract() == 0.0 && points.iter().all(|q| v(q) == first)
            };
            let unit = |on: bool| if on { 1.0 / 256.0 } else { 0.0 };
            let (dx, dy) = (unit(on(|q| q.0)), unit(on(|q| q.1)));
            any |= dx + dy > 0.0;
            let open = rng.next().is_multiple_of(2) && points.len() > 1;
            for (to, dx, dy) in [(&mut path, 0.0, 0.0), (&mut by_hand, dx, dy)] {
                let at = |q: &(f64, f64)| (q.0 + dx, 100.0 - (q.1 + dy));
                let (x, y) = at(&points[0]);
                if rect {
                    let (x1, y1) = at(&points[1]);
                    to.rect(x, y, x1 - x, y1 - y);
                    continue;
                }
                to.move_to(x, y);
                for q in &points[1..] {
                    let (x, y) = at(q);
                    to.line_to(x, y);
                }
                if !open {
                    to.close();
                }
            }
        }
        moved_paths += usize::from(any);
        let (path, by_hand) = ((path, rule), (by_hand, rule));
        for variant in [crate::Variant::Opaque, crate::Variant::Transparent] {
            assert_eq!(
                covered(&p, &path, (Coverage::Touched, variant)),
                covered(&p, &by_hand, (Coverage::AnyPart, variant)),
                "path {n} {variant:?}: {:?}",
                path.0
            );
        }
    }
    assert!(moved_paths > 300, "{moved_paths} paths with a moved part");
}

/// §9.3: pixel count and bounding box — curves (§3), trapezoids (§4.6), polygons.
#[test]
fn counts_and_boxes() {
    let circle = |extra: &str| format!("{CIRCLE} {extra} f");
    let cases: Vec<(&str, u32, f64, String, Summary)> = vec![
        (
            "C03",
            72,
            1.0,
            "0 0 m 8000000 4000000 l 0 4000000 l h f".into(),
            (7550, (0, 99), (0, 99)),
        ),
        (
            "D14",
            72,
            1.0,
            "10 10 m 30 10 l 30 30 l h 10 30 l f".into(),
            (210, (70, 89), (10, 29)),
        ),
        (
            "D16",
            72,
            1.0,
            "10 10 m 50 10 l 30 40 l f".into(),
            (640, (60, 89), (10, 49)),
        ),
        (
            "D17",
            72,
            1.0,
            "50.3 20.7 m 60 20 80 30 v 80.2 40.1 70 70 y h f".into(),
            (777, (30, 79), (50, 80)),
        ),
        (
            "D18",
            72,
            1.0,
            "90 90 m 10 10 m 50 10 l 30 40 l h f".into(),
            (640, (60, 89), (10, 49)),
        ),
        ("E01", 72, 1.0, circle(""), (5140, (10, 89), (10, 89))),
        ("E02", 72, 0.5, circle(""), (5140, (10, 89), (10, 89))),
        ("E03", 72, 0.2, circle(""), (5165, (10, 89), (10, 89))),
        ("E06", 72, 5.0, circle(""), (5092, (10, 89), (10, 89))),
        ("E08", 150, 1.0, circle(""), (22053, (20, 187), (20, 187))),
        (
            "E09",
            150,
            1.0,
            circle(&triangles(50)),
            (22017, (20, 187), (20, 187)),
        ),
        (
            "E10",
            150,
            1.0,
            circle(&triangles(49)),
            (22053, (20, 187), (20, 187)),
        ),
        ("E11", 300, 1.0, circle(""), (87822, (42, 375), (41, 374))),
        (
            "E12",
            300,
            1.0,
            circle(&triangles(50)),
            (87812, (42, 375), (41, 374)),
        ),
        ("E13", 600, 1.0, circle(""), (349967, (83, 749), (83, 749))),
        (
            "E14",
            600,
            1.0,
            circle(&triangles(50)),
            (349932, (83, 749), (83, 749)),
        ),
        (
            "E18",
            72,
            1.0,
            "10 30 m 30 35.33593750 50 35.33593750 70 30 c h f".into(),
            (190, (65, 69), (10, 69)),
        ),
        (
            "E19",
            72,
            1.0,
            "10 30 m 30 51.33203125 50 51.33203125 70 30 c h f".into(),
            (660, (54, 69), (10, 69)),
        ),
        (
            "E20",
            72,
            1.0,
            "10 30 m 30 51.33593750 50 51.33593750 70 30 c h f".into(),
            (680, (53, 69), (10, 69)),
        ),
        (
            "E24",
            72,
            1.0,
            "10 10 m 30 30 50 50 70 70 c 70 10 l h f".into(),
            (1830, (30, 89), (10, 69)),
        ),
        (
            "E25",
            72,
            1.0,
            "20 20 m 120 80 -20 80 80 20 c h f".into(),
            (956, (35, 79), (20, 79)),
        ),
        (
            "E26",
            72,
            1.0,
            "20 20 m 120 80 -20 80 80 20 c h f*".into(),
            (956, (35, 79), (20, 79)),
        ),
        (
            "F04",
            72,
            1.0,
            "50 90 m 26.5 17.6 l 88 62.4 l 12 62.4 l 73.5 17.6 l h f".into(),
            (1984, (10, 82), (12, 87)),
        ),
        (
            "F05",
            72,
            1.0,
            "50 90 m 26.5 17.6 l 88 62.4 l 12 62.4 l 73.5 17.6 l h f*".into(),
            (1480, (10, 82), (12, 87)),
        ),
        (
            "F06",
            72,
            1.0,
            "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f".into(),
            (762, (21, 81), (30, 71)),
        ),
        (
            "F07",
            72,
            1.0,
            "13.50 34.75 m 56.75 80.25 l 99.25 70.50 l h f".into(),
            (1311, (19, 65), (13, 99)),
        ),
        (
            "F08",
            72,
            1.0,
            "6.25 29.75 m 85.75 64.00 l 98.50 48.50 l h f".into(),
            (963, (36, 70), (6, 98)),
        ),
        (
            "F11",
            72,
            1.0,
            "10 10 m 50 50 l 50 10 l h f".into(),
            (820, (50, 89), (10, 49)),
        ),
        (
            "F12",
            72,
            1.0,
            "50 10 m 90 50 l 50 90 l 10 50 l h f".into(),
            (3280, (10, 89), (10, 89)),
        ),
        (
            "F13",
            72,
            1.0,
            "50.5 10.5 m 90.5 50.5 l 50.5 90.5 l 10.5 50.5 l h f".into(),
            (3281, (9, 89), (10, 90)),
        ),
    ];
    for (name, ppi, flatness, content, expected) in &cases {
        let p = page(*ppi, 100.0);
        let runs = paint(&p, content, *flatness);
        assert_eq!(count_and_box(&runs), *expected, "{name}");
    }
}

/// F06–F08: the trapezoid of inner rows is not the same as the row spans; the pixels from the table
/// are (column, row).
#[test]
fn trapezoid_differs_from_rows() {
    let p = page(72, 100.0);
    let cases = [
        (
            "F06",
            "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f",
            (62, 25),
            false,
        ),
        (
            "F07",
            "13.50 34.75 m 56.75 80.25 l 99.25 70.50 l h f",
            (27, 49),
            false,
        ),
        (
            "F08",
            "6.25 29.75 m 85.75 64.00 l 98.50 48.50 l h f",
            (37, 64),
            true,
        ),
    ];
    for (name, content, (c, r), painted) in cases {
        let (path, rule) = parse(&p, content);
        let clip = p.clip();
        let frame = p.frame();
        let limits = Limits::default();
        let f = Fill {
            rule,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        let has = |runs: &Runs| runs.row(r).iter().any(|s| s[0] <= c && c < s[1]);
        let chains = pixels(&o, &f, Paint::Chains).unwrap().0;
        let rows = pixels(&o, &f, Paint::Rows).unwrap().0;
        assert_eq!(has(&chains), painted, "{name}: trapezoids");
        assert_eq!(has(&rows), !painted, "{name}: row by row");
    }
}

/// A case with a gs answer: the name, the page, the content, the pixel count and bounding box, a
/// pixel (row, column) and whether it is painted.
type Known<'a> = (&'a str, &'a Page, &'a str, Summary, (i32, i32), bool);

/// §4.3, clipping both ends by the range: the second edge — from the already clipped first. By the
/// earlier text each differs from gs at the named pixel (row, column).
///
///
///
#[test]
fn both_ends_cut_by_range() {
    let g = Page {
        matrix: [1.0 / 256.0, 0.0, 0.0, -1.0 / 256.0, 0.0, 60.0],
        width: 60,
        height: 60,
    };
    let (p72, p150) = (page(72, 60.0), page(150, 60.0));
    let cases: &[Known<'_>] = &[
        (
            "G19",
            &g,
            "2560 6144 8448 3328 re W n -1390 17241 m 6910 15357 l 4244 5439 l 6995 1155 l h f",
            (87, (23, 35), (10, 20)),
            (28, 12),
            true,
        ),
        (
            "G20",
            &g,
            "5888 6656 5376 4608 re W n 11239 3862 m 768 15750 l 9446 2738 l 9725 16489 l \
             17364 12347 l h f",
            (203, (16, 33), (23, 43)),
            (27, 29),
            false,
        ),
        (
            "G21",
            &g,
            "7424 1536 5120 11520 re W n 2515 16861 m 13760 -2557 l 5757 16393 l 12274 115 l \
             h f",
            (139, (11, 53), (29, 46)),
            (53, 47),
            false,
        ),
        (
            "G22",
            &g,
            "2816 2560 9728 6400 re W n 1499 16297 m 3720 15808 l 11548 -435 l 713 16225 l \
             4006 15126 l h f",
            (142, (25, 49), (21, 39)),
            (40, 30),
            true,
        ),
        (
            "ra1",
            &p72,
            "6.75 -30 m 17 64 l -13.12890625 8 l h f*",
            (646, (0, 59), (0, 16)),
            (51, 11),
            false,
        ),
        (
            "ra2",
            &p150,
            "63.6171875 -10 m 57.08 -20 l 21 16 l 16 90.66796875 l h f",
            (6057, (0, 124), (37, 122)),
            (38, 82),
            true,
        ),
        (
            "ra3",
            &p150,
            "57.1484375 80.9296875 m 77.3359375 94.709 l 50.89 -32.18 l h f",
            (1497, (0, 124), (109, 124)),
            (83, 111),
            true,
        ),
        (
            "ra4",
            &p72,
            "-35.36328125 43.04 m 59.0546875 -7.0390625 l 54.79 -38.35 l 47.52 75.1 l \
             -5.12109375 -27.61 l h f*",
            (1663, (0, 59), (0, 52)),
            (22, 27),
            false,
        ),
        (
            "ra5",
            &p72,
            "17.35 37.4140625 m 48.573 35.465 l 56.796875 -12.35 l 3.712 80.390625 l \
             -12.71875 90.982 l h f*",
            (788, (0, 59), (4, 54)),
            (43, 39),
            true,
        ),
        (
            "ra6",
            &p150,
            "24.85 22.753 34.18 -37.4 re W* n 60.65625 68.65 m 22.29 -28.37 l 89.654 0.34 l \
             87.42578125 82.62 l 76.02 53.151 l h f",
            (2130, (77, 124), (69, 122)),
            (121, 70),
            false,
        ),
    ];
    for (name, p, content, summary, (r, c), painted) in cases {
        let runs = render(p, content);
        assert_eq!(count_and_box(&runs), *summary, "{name}");
        let has = runs.row(*r).iter().any(|s| s[0] <= *c && *c < s[1]);
        assert_eq!(has, *painted, "{name}: pixel ({r}, {c})");
    }
}

/// §4.3, the new x at the range edge: t = trunc₀(((ex − sx)·d + trunc₀(h/2)) / h), not the nearest
/// to (ex − sx)·d/h. An edge across the clip edge (cut1) and across the top and bottom of the page
/// (cut2, cut3), 20 × 20 pt, 72 ppi; the gs answer — all pixels.
#[test]
fn range_cut_formula() {
    let p = page(72, 20.0);
    let cases = [
        (
            "cut1",
            "8.8984375 9.83203125 8.765625 4.83203125 re W n 16.98828125 0.6015625 m \
             6.796875 21.69140625 l 13.73828125 7.6328125 l h f*",
            "5:10-11;6:10-12;7:10-12;8:11-13;9:11-13;10:12-14",
        ),
        (
            "cut2",
            "12.9921875 7.8984375 m 7.046875 20.42578125 l 23.51171875 22.6875 l h f",
            "0:7-20;1:7-20;2:8-20;3:8-20;4:9-19;5:9-19;6:10-18;7:10-17;8:11-16;9:11-16;\
             10:11-15;11:12-14;12:12-14",
        ),
        (
            "cut3",
            "8.1953125 1.9296875 m 0.53515625 20.10546875 l 17.4375 -0.65234375 l h f",
            "0:0-2;1:0-3;2:1-4;3:1-4;4:2-5;5:2-6;6:3-7;7:3-8;8:3-8;9:4-9;10:4-10;11:5-11;\
             12:5-12;13:6-13;14:6-13;15:6-14;16:7-15;17:7-16;18:8-17;19:11-17",
        ),
    ];
    for (name, content, gs) in cases {
        assert_eq!(render(&p, content), gs_rows(gs), "{name}");
    }
}

/// §4.3, holding the first record: the first record of a subpath is deferred and at the end merges
/// with the last if that is in the same row and of the same direction. Subpaths inside the page
/// (hold1…hold3), across the clip edge (hold4) and the page edge (hold5), 20 × 20 pt, 72 ppi; the
/// gs answer — all pixels.
#[test]
fn first_record_held() {
    let p = page(72, 20.0);
    let cases = [
        (
            "hold1",
            "5.65234375 7.19140625 m 10.6171875 3.19140625 l 5.27734375 10.8828125 l h f*",
            "9:5-6;10:5-7;11:5-8;12:5-8;13:5-9;14:7-10;15:8-11;16:9-11",
        ),
        (
            "hold2",
            "7.6484375 9.18359375 m 15.10546875 8.5703125 l 4.06640625 12.4296875 l \
             6.8203125 14.21875 l h f*",
            "5:6-7;6:4-8;7:4-8;8:5-9;9:7-12;10:7-14;11:9-16",
        ),
        (
            "hold3",
            "7.25 8.5078125 m 8.98046875 16.53125 l 10.640625 4.7421875 l h f*",
            "3:8-10;4:8-10;5:8-10;6:8-10;7:8-10;8:7-10;9:7-10;10:7-11;11:7-11;12:7-11;\
             13:8-11;14:9-11;15:10-11",
        ),
        (
            "hold4",
            "5.96484375 4.43359375 7.18359375 4.29296875 re W n -3.171875 4.56640625 m \
             15.51953125 -5.203125 l 7.96484375 -1.95703125 l 13.109375 20.96484375 l h f*",
            "11:5-11;12:5-11;13:5-10;14:5-10;15:5-10",
        ),
        (
            "hold5",
            "2.75390625 15.55078125 m 21.35546875 -1.21484375 l 4.4296875 17.07421875 l h f*",
            "2:4-5;3:3-6;4:2-7;5:3-8;6:4-9;7:5-10;8:6-11;9:7-11;10:8-12;11:10-13;12:11-14;\
             13:12-15;14:13-16;15:14-17;16:15-18;17:16-19;18:17-20;19:18-20",
        ),
    ];
    for (name, content, gs) in cases {
        assert_eq!(render(&p, content), gs_rows(gs), "{name}");
    }
}

/// §4.2 item 2 before flattening: a curve below the page at flatness 0.2 is not flattened and
/// writes no points — zero work, no pixels. The same curve, recorded and flattened, is empty in
/// painting too; on the page it gives edges.
#[test]
fn invisible_path_is_not_flattened() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 0.2,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let curve = |y: f64| {
        let content = format!("10 {y} m 2000 {b} -2000 {b} 90 {y} c h f", b = y + 50.0);
        parse(&p, &content).0
    };
    let below = curve(-60.0);
    let (runs, work) = fill(&below, &f).unwrap();
    assert!(runs.is_empty());
    assert_eq!(work, Work::default());
    let o = outline(&below, Method::Exact, 0.2, &frame, &limits).unwrap();
    assert!(o.edges() > 200);
    assert!(pixels(&o, &f, Paint::Rows).unwrap().0.is_empty());
    let (runs, work) = fill(&curve(10.0), &f).unwrap();
    assert!(!runs.is_empty() && work.edges > 200);
}

/// The `edges` limit — after §4.2: a path over the limit below the page does not touch the clip
/// and gives no refusal; the same path on the page — `edges`. The box of the source path is still
/// counted beyond the limit: the last curve goes far beyond the guard box, and the path is
/// invisible all the same.
#[test]
fn invisible_path_over_edge_limit_is_empty() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits {
        edges: 100,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 0.2,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let curves = |y: f64| {
        let mut content = format!("10 {y} m ");
        for _ in 0..20 {
            content.push_str(&format!("2000 {b} -2000 {b} 90 {y} c ", b = y + 50.0));
        }
        content.push_str(&format!("9000000000 {y} -9000000000 {y} 90 {y} c h f"));
        parse(&p, &content).0
    };
    let (runs, work) = fill(&curves(-60.0), &f).unwrap();
    assert!(runs.is_empty());
    assert_eq!(work, Work::default());
    let Err(Error::Limit { what, .. }) = fill(&curves(10.0), &f) else {
        panic!("on a page — the limit")
    };
    assert_eq!(what, "edges");
}

/// The `work` limit (edges plus records) — before building: one less than the fill work — the
/// refusal `work`, exactly the work — the same result as without the limit.
#[test]
fn work_limit_before_building() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let (path, _) = parse(&p, CIRCLE);
    let run = |work: u64| {
        let limits = Limits {
            work,
            ..Limits::default()
        };
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f)
    };
    let (runs, work) = run(u64::MAX).unwrap();
    let total = work.total();
    assert_eq!(total, work.edges as u64 + work.records);
    assert_eq!(run(total).unwrap(), (runs, work));
    let Err(Error::Limit { what, need, limit }) = run(total - 1) else {
        panic!("work limit")
    };
    assert_eq!((what, need, limit), ("work", total, total - 1));
    // The memory limit of the working structures — also before allocation; the estimate does not
    // exceed it.
    let limits = Limits {
        memory: 1000,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let Err(Error::Limit { what, .. }) = fill(&path, &f) else {
        panic!("memory limit")
    };
    assert_eq!(what, "memory");
}

/// A deterministic generator for the relations.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// A number in [0, span) with step 1/256.
    fn coord(&mut self, span: u64) -> f64 {
        (self.next() % (span * 256)) as f64 / 256.0
    }
}

/// Relation: `re` filled by §4 — the same pixel rectangle as the 'any part' rule of §5.2 by its
/// vertices in `fixed`.
#[test]
fn rect_fill_equals_any_part_rect() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let mut rng = Lcg(14);
    for _ in 0..400 {
        let (x, y) = (rng.coord(90), rng.coord(90));
        let (w, h) = (rng.coord(10) + 1.0 / 256.0, rng.coord(10) + 1.0 / 256.0);
        let mut path = Path::new(p.matrix);
        path.rect(x, y, w, h);
        for rule in [Rule::NonZero, Rule::EvenOdd] {
            let f = Fill {
                rule,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            let (runs, _) = fill(&path, &f).unwrap();
            let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
            let b = o.bounds().unwrap();
            let rect = PixelRect {
                x0: b.x0.div_euclid(256) as i32,
                y0: b.y0.div_euclid(256) as i32,
                x1: ceil256(b.x1) as i32,
                y1: ceil256(b.y1) as i32,
            };
            assert_eq!(runs, Runs::from_rect(&rect), "{x} {y} {w} {h}");
        }
    }
}

/// Relation: for a path of segments the row-by-row variant and the chains with trapezoids agree on
/// rectangles (a trapezoid with vertical sides — the same columns, §4.6).
#[test]
fn rows_and_chains_agree_on_rects() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let mut rng = Lcg(7);
    for _ in 0..200 {
        let mut path = Path::new(p.matrix);
        for _ in 0..3 {
            path.rect(rng.coord(60), rng.coord(60), rng.coord(30), rng.coord(30));
        }
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        for rule in [Rule::NonZero, Rule::EvenOdd] {
            let f = Fill {
                rule,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            assert_eq!(
                pixels(&o, &f, Paint::Rows).unwrap().0,
                pixels(&o, &f, Paint::Chains).unwrap().0
            );
        }
    }
}

/// Relation (guard box): a path of segments with points beyond ±2²³ — the same pixels as the same
/// path clipped beforehand inside the range. The numbers are chosen so that the intersection points
/// with the box and with the clipping rectangle are exact binary fractions.
#[test]
fn far_points_equal_clipped_path() {
    let page = Page {
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        width: 100,
        height: 100,
    };
    let frame = page.frame();
    let clip = page.clip();
    let limits = Limits::default();
    let run = |points: &[(f64, f64)]| {
        let mut path = Path::new(page.matrix);
        let (first, rest) = points.split_first().unwrap();
        path.move_to(first.0, first.1);
        for q in rest {
            path.line_to(q.0, q.1);
        }
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    // Slopes 1/1024 and −1/512: the edges cross x = −2¹⁶ and x = 2¹⁶ + 100 of the box and x = ±2²⁰
    // of the clip at points with binary fractions — without rounding.
    let far = [
        (-33_554_432.0, -32_704.0),
        (60.0, 64.058_593_75),
        (60.0, 20.25),
        (16_777_216.0, -32_747.632_812_5),
    ];
    let runs = run(&far);
    assert!(!runs.is_empty());
    // The same path, clipped by the test at x = ±2²⁰ (its own clip, not the box): the closing of
    // the far ends lies below the page.
    let clipped = [
        (-1_048_576.0, -960.0),
        far[1],
        far[2],
        (1_048_576.0, -2_027.632_812_5),
    ];
    let reference = run(&clipped);
    assert_eq!(runs, reference);
}

/// Relation (guard box, A2) for very distant points: an edge to a point 10³⁰ or 10³⁶ pixels away
/// runs along the same line as the edge to its image at 2²⁰ — the intersection with the box is
/// computed from the near end, the end coordinates are not clamped. Slopes −1 and ½ give exact
/// intersection points on both paths.
#[test]
fn huge_points_keep_the_line() {
    let page = Page {
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        width: 100,
        height: 100,
    };
    let frame = page.frame();
    let clip = page.clip();
    let limits = Limits::default();
    let run = |points: &[(f64, f64)]| {
        let mut path = Path::new(page.matrix);
        let (first, rest) = points.split_first().unwrap();
        path.move_to(first.0, first.1);
        for q in rest {
            path.line_to(q.0, q.1);
        }
        let f = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let near = 1_048_576.0;
    for far in [1e30, 1e36] {
        // Slope −1: in f64 the sixty in 60 − 10³⁰ is lost, the edge is exactly the diagonal.
        let diagonal = run(&[(0.0, 60.0), (far, 60.0), (far, -far)]);
        let reference = run(&[(0.0, 60.0), (near, 60.0), (near, 60.0 - near)]);
        assert!(!reference.is_empty());
        assert_eq!(diagonal, reference, "{far}: slope −1");
        // Slope ½ at a point farther than 2¹⁰⁰ on both axes.
        let half = run(&[(0.0, 10.0), (far, 10.0 + far / 2.0), (0.0, 90.0)]);
        let reference = run(&[(0.0, 10.0), (near, 10.0 + near / 2.0), (0.0, 90.0)]);
        assert_eq!(half, reference, "{far}: slope ½");
    }
}

/// Both ends of an edge far away and on different sides of the box: a 60 pt page at 72 ppi, CTM —
/// C×4 and C×5, C = `1000000000 0 0 1000000000 0 0 cm` ([10³⁶ 0 0 −10³⁶ 0 60] in `f32` and [+∞ 0 0
/// −∞ 0 60]). gs 10.08.0: `-1 -1 m 1 1 l 1 -1 l h f` — the whole page, `-1 -1 m 1 1 l -1 1 l h f`
/// — empty. The diagonal passes through the page corner: its intersection point with the box,
/// computed as a fraction from the end, strayed from the line by hundreds of pixels or more, and
/// the fill turned inside out.
///
#[test]
fn far_ends_on_both_sides_keep_the_line() {
    let full = Runs::from_rect(&PixelRect {
        x0: 0,
        y0: 0,
        x1: 60,
        y1: 60,
    });
    for scale in [1e36f32, f32::INFINITY] {
        let p = Page {
            matrix: [scale, 0.0, 0.0, -scale, 0.0, 60.0],
            width: 60,
            height: 60,
        };
        let below = paint(&p, "-1 -1 m 1 1 l 1 -1 l h f", 1.0);
        let above = paint(&p, "-1 -1 m 1 1 l -1 1 l h f", 1.0);
        assert_eq!(below, full, "{scale}: the whole page");
        assert!(above.is_empty(), "{scale}: empty");
    }
}

/// Relation: a path inside the range is not touched by the box — the outline points are the same
/// for any box, including the curve control points between the box and 2²³.
#[test]
fn frame_leaves_in_range_paths() {
    let small = Frame::new(100, 100).unwrap();
    let large = Frame::new(MAX_SIDE_TEST, MAX_SIDE_TEST).unwrap();
    let mut path = Path::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    path.move_to(10.0, 10.0);
    path.curve_to(8_000_000.0, 10.0, -8_000_000.0, 90.0, 90.0, 90.0);
    path.line_to(-7_000_000.0, 50.0);
    path.close();
    let limits = Limits::default();
    let a = outline(&path, Method::Exact, 1.0, &small, &limits).unwrap();
    let b = outline(&path, Method::Exact, 1.0, &large, &limits).unwrap();
    assert_eq!(a.points, b.points);
}

const MAX_SIDE_TEST: u32 = crate::guard::MAX_SIDE;

/// Relations of the rules: the same outline twice by even-odd — empty (F15); a walk in the reverse
/// direction cuts a hole by non-zero (F03), in the same direction — it does not (G05).
#[test]
fn rule_relations() {
    let p = page(72, 100.0);
    let square = paint(&p, "10 10 80 80 re f", 1.0);
    let same_way = paint(&p, "10 10 80 80 re 30 30 40 40 re f", 1.0);
    assert_eq!(square, same_way);
    let even_odd = paint(&p, "10 10 80 80 re 30 30 40 40 re f*", 1.0);
    let hole = paint(&p, "30 30 40 40 re f", 1.0);
    assert_eq!(even_odd.count() + hole.count(), square.count());
    assert!(even_odd.intersect(&hole).is_empty());
}

/// The record count before building is not less than the built count; the `records` limit — before
/// allocation.
#[test]
fn records_counted_before_building() {
    let p = page(150, 100.0);
    let frame = p.frame();
    let limits = Limits::default();
    let (path, _) = parse(&p, &format!("{CIRCLE} {} f", triangles(50)));
    let o = outline(&path, Method::Bisect, 1.0, &frame, &limits).unwrap();
    let range = Range { b: 0, end: 209 };
    let need = count_records(&o, &range, (range.b, range.end));
    let mut out = Vec::new();
    walk(&o, &range, (range.b, range.end), &mut out);
    assert!(out.len() as u64 <= need);
    let clip = p.clip();
    let tight = Limits {
        records: need - 1,
        ..Limits::default()
    };
    let f = Fill {
        rule: Rule::NonZero,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &tight,
    };
    assert!(matches!(
        fill(&path, &f),
        Err(Error::Limit {
            what: "records",
            ..
        })
    ));
}

/// 'Centre': an edge exactly at the column centre. Trapezoids (a path without curves) paint at X_L
/// ≤ x_c < X_R, the row-by-row variant (a path with a degenerate curve, flatness 0.5) — at L < x_c
/// ≤ R: the same edges, the columns shifted by one.
#[test]
fn center_boundary_by_variant() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let run = |content: &str, flatness: f64| {
        let (path, rule) = parse(&p, content);
        let f = Fill {
            rule,
            coverage: Coverage::Center,
            variant: crate::Variant::Opaque,
            flatness,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let lines = "10.5 10 m 20.5 10 l 20.5 20 l 10.5 20 l h f";
    let curve = "10.5 10 m 20.5 10 l 20.5 20 l 10.5 20 10.5 20 10.5 20 c h f";
    let columns = |runs: &Runs| {
        let (_, spans) = runs.rows().nth(5).unwrap();
        spans.to_vec()
    };
    assert_eq!(columns(&run(lines, 1.0)), vec![[10, 20]]);
    assert_eq!(columns(&run(curve, 0.5)), vec![[11, 21]]);
}

/// 'Centre': for a rectangle with integer edges — the same as 'any part'; for a convex figure — a
/// subset of 'any part'.
#[test]
fn center_coverage_relations() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let clip = p.clip();
    let limits = Limits::default();
    let run = |content: &str, coverage| {
        let (path, rule) = parse(&p, content);
        let f = Fill {
            rule,
            coverage,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f).unwrap().0
    };
    let rect = "10 10 20 20 re f";
    assert_eq!(run(rect, Coverage::Center), run(rect, Coverage::AnyPart));
    for content in [
        CIRCLE,
        "37.25 60.75 m 71.25 78.25 l 30.25 18.50 l h f",
        "10.5 10.5 20 20 re f",
    ] {
        let center = run(content, Coverage::Center);
        let any = run(content, Coverage::AnyPart);
        assert!(center.count() < any.count());
        assert_eq!(center.intersect(&any), center);
    }
}

/// A rectangle under transparency builds rows only inside the clip box: `re` 10⁹ × 10⁹ pt — the
/// same set as the page rectangle, and the work memory — by the page, not by the path; the memory
/// limit — before allocation.
#[test]
fn transparent_rect_is_built_inside_clip() {
    let p = page(72, 100.0);
    let clip = p.clip();
    let frame = p.frame();
    let run = |content: &str, memory: u64| {
        let (path, rule) = parse(&p, content);
        let limits = Limits {
            memory,
            ..Limits::default()
        };
        let f = Fill {
            rule,
            coverage: Coverage::AnyPart,
            variant: crate::Variant::Transparent,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        fill(&path, &f)
    };
    let (huge, work) = run(
        "-1000000000 -1000000000 2000000000 2000000000 re f",
        u64::MAX,
    )
    .unwrap();
    let (page_rect, _) = run("0 0 100 100 re f", u64::MAX).unwrap();
    assert_eq!(huge, page_rect);
    assert!(work.memory < 1 << 16, "memory {}", work.memory);
    let Err(Error::Limit { what, .. }) =
        run("-1000000000 -1000000000 2000000000 2000000000 re f", 100)
    else {
        panic!("memory limit")
    };
    assert_eq!(what, "memory");
}

/// Fill `content` under transparency (row by row) at 72 ppi on a 100 pt page with the clip `clip`:
/// [`fill_twice`] and [`fill`] on one input.
fn twice_and_fill(content: &str, clip: Option<PixelRect>) -> ((Runs, Work, Twice), (Runs, Work)) {
    let p = page(72, 100.0);
    let clip = clip.map_or_else(|| p.clip(), Area::Rect);
    let frame = p.frame();
    let limits = Limits::default();
    let (path, rule) = parse(&p, content);
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Transparent,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    (fill_twice(&path, &f).unwrap(), fill(&path, &f).unwrap())
}

/// Two parts with a gap 75.3…75.6 inside column 75, at y 20…40.
const TWO_PARTS: &str =
    "70 20 m 75.3 20 l 75.3 40 l 70 40 l h 75.6 20 m 80 20 l 80 40 l 75.6 40 l h f";
/// Three parts, gaps 75.2…75.4 and 75.6…75.8 inside column 75.
const THREE_PARTS: &str = "70 20 m 75.2 20 l 75.2 40 l 70 40 l h 75.4 20 m 75.6 20 l 75.6 40 l \
     75.4 40 l h 75.8 20 m 80 20 l 80 40 l 75.8 40 l h f";

/// Pixels of the double painting: for two parts with a gap narrower than a pixel — one record per
/// row (the gap column), for three — two records of the same pixel; pixels and work — as for
/// [`fill`]; the number of distinct pixels of the list — [`Work::double`].
#[test]
fn twice_lists_extra_row_hits() {
    for (content, per_row) in [(TWO_PARTS, 1), (THREE_PARTS, 2)] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, None);
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        // y 20…40 pt — device rows 60…80 (a 100 pt page, y axis down).
        let want: Vec<(i32, i32)> = (60..80)
            .flat_map(|r| std::iter::repeat_n((r, 75), per_row))
            .collect();
        assert_eq!(twice, want, "{content}");
        let mut distinct = twice.clone();
        distinct.dedup();
        assert_eq!(work.double, distinct.len() as u64);
    }
}

/// Touching and overlapping row spans — merged before painting (§4.5): no records; outside the
/// row-by-row variant (opaque, straight lines) — likewise.
#[test]
fn twice_empty_without_split_pixel() {
    for content in [
        "70 20 m 75.3 20 l 75.3 40 l 70 40 l h 75.3 20 m 80 20 l 80 40 l 75.3 40 l h f",
        "70 20 m 75.4 20 l 75.4 40 l 70 40 l h 75.2 20 m 80 20 l 80 40 l 75.2 40 l h f",
    ] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, None);
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        assert!(twice.is_empty(), "{content}: {twice:?}");
        assert_eq!(work.double, 0);
    }
    let p = page(72, 100.0);
    let (clip, frame, limits) = (p.clip(), p.frame(), Limits::default());
    let (path, rule) = parse(&p, TWO_PARTS);
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &frame,
        limits: &limits,
    };
    let (runs, work, twice) = fill_twice(&path, &f).unwrap();
    assert_eq!((runs, work), fill(&path, &f).unwrap());
    assert!(twice.is_empty());
}

/// A clip cuts the records: only the rows inside it remain — the same as in the list without a clip
/// in those rows.
#[test]
fn twice_cut_by_clip() {
    let clip = PixelRect {
        x0: 0,
        y0: 65,
        x1: 100,
        y1: 72,
    };
    for content in [TWO_PARTS, THREE_PARTS] {
        let ((runs, work, twice), (plain_runs, plain_work)) = twice_and_fill(content, Some(clip));
        assert_eq!((&runs, work), (&plain_runs, plain_work));
        let ((_, _, all), _) = twice_and_fill(content, None);
        let inside: Vec<(i32, i32)> = all
            .into_iter()
            .filter(|&(r, _)| (65..72).contains(&r))
            .collect();
        assert!(!inside.is_empty());
        assert_eq!(twice, inside, "{content}");
    }
}

/// The rows [a, z) of `runs`, every column.
fn rows_of(runs: &Runs, (a, z): (i32, i32)) -> Runs {
    runs.clip_rect(&PixelRect {
        x0: i32::MIN,
        y0: a,
        x1: i32::MAX,
        y1: z,
    })
}

/// The windows of T-cut over the uncut range [b, end) with the step `step`: prefixes, suffixes,
/// one- and two-row windows.
fn windows((b, end): (i32, i32), step: usize) -> Vec<(i32, i32)> {
    let (lo, hi) = (b - 2, end + 2);
    let mut all = Vec::new();
    for v in (lo..=hi).step_by(step) {
        all.extend([(lo, v), (v, hi), (v, v + 1), (v, v + 2)]);
    }
    all
}

/// The nonemptiness of a cut call: from its runs `got` and facts `cut`, by the search over the
/// outline `o` where they do not tell.
fn nonempty(o: &Outline, f: &Fill<'_>, paint: Paint, got: &Runs, cut: RowCut, w: Rows) -> bool {
    cut.nonempty(got).unwrap_or_else(|| {
        let seen = &mut |runs: &Runs| runs.is_empty().then_some(0);
        search_outline(o, None, f, paint, (w, None), seen)
            .unwrap()
            .0
    })
}

/// A rectangle inside the box of `all` that holds none of its pixels: a corner of the box, a
/// quarter of its sides or less.
fn missing(all: &Runs) -> Area {
    let b = all.bounds().unwrap();
    for d in [4, 8, 16, 32] {
        let (w, h) = (((b.x1 - b.x0) / d).max(1), ((b.y1 - b.y0) / d).max(1));
        for (x0, y0) in [
            (b.x0, b.y0),
            (b.x1 - w, b.y0),
            (b.x0, b.y1 - h),
            (b.x1 - w, b.y1 - h),
        ] {
            let r = PixelRect {
                x0,
                y0,
                x1: x0 + w,
                y1: y0 + h,
            };
            if all.clip_rect(&r).is_empty() {
                return Area::Rect(r);
            }
        }
    }
    panic!("no corner of {b:?} misses the path");
}

/// A rectangle of one column over every row of the range [b, end) of `all`: the column whose
/// pixels start latest, past the first two search rounds (64 and 128 rows), so only a late round
/// finds them. The quadrilateral's latest column starts 15 rows before its end.
fn late(all: &Runs, (b, end): (i32, i32)) -> Area {
    let x = all.bounds().unwrap();
    let (c, y0) = (x.x0..x.x1)
        .filter_map(|c| {
            let col = all.clip_rect(&PixelRect {
                x0: c,
                y0: i32::MIN,
                x1: c + 1,
                y1: i32::MAX,
            });
            col.bounds().map(|r| (c, r.y0))
        })
        .max_by_key(|&(_, y0)| y0)
        .unwrap();
    assert!(y0 >= b + 64 + 128, "{y0} in [{b}, {end})");
    Area::Rect(PixelRect {
        x0: c,
        y0: b - 2,
        x1: c + 1,
        y1: end + 2,
    })
}

/// The tall part of T-cut: a chain of 980 rows whose first and last rows carry its slanted sides,
/// walked past a window in rounds of 64, 128, 256 and 256 rows (a cap of 16 KiB in place of
/// [`BLOCK_BYTES`]): the window's rows equal the uncut fill's. The same for windows that follow one
/// another with one [`Closing`], as a search's rounds do. The second path runs off the page at both
/// ends and has a hole of 30 rows far past the first rounds: the chain above it and the one below
/// have the same sides. Returns the number of calls.
///
fn a_tall_chain_in_work_blocks() -> usize {
    let p = page(72, 1000.0);
    let (frame, limits, clip) = (p.frame(), Limits::default(), p.clip());
    let mut calls = 0;
    let paths = [
        "100 10 m 171 990 l 330 985 l 290 14 l h f",
        "100 -10 m 171 1050 l 330 1040 l 290 -20 l h 200 520 m 210 550 l 220 520 l h f*",
    ];
    for (text, coverage) in paths
        .into_iter()
        .flat_map(|text| [(text, Coverage::AnyPart), (text, Coverage::Center)])
    {
        let (path, rule) = parse(&p, text);
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        let f = Fill {
            rule,
            coverage,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &clip,
            frame: &frame,
            limits: &limits,
        };
        let capped = || Closing {
            block: 16 << 10,
            ..Closing::default()
        };
        let mut built = |rows: Rows, closing: &mut Closing| {
            calls += 1;
            pixels_keep(&o, &f, Paint::Chains, None, (rows, closing), true).unwrap()
        };
        let (all, _, cut) = built(None, &mut capped());
        let (b, end) = cut.rows.unwrap();
        for w in windows((b, end), 61) {
            let (got, ..) = built(Some(w), &mut capped());
            assert_eq!(got, rows_of(&all, w), "{coverage:?} {w:?}");
        }
        // By one row: the first row of a chain is met with the ends of the chain above it at hand.
        for step in [61, 1] {
            let mut closing = capped();
            for lo in (b..end).step_by(step) {
                let w = (lo, lo + step as i32);
                let (got, ..) = built(Some(w), &mut closing);
                assert_eq!(got, rows_of(&all, w), "{coverage:?} {w:?}, one closing");
            }
        }
    }
    calls
}

/// T-cut: a fill built for a row window W = [a, z) equals the uncut fill's rows inside W, every
/// column, and its cut fact is 'the range holds a row outside W'. P4 (A): its nonemptiness, from
/// its runs or by the search, equals the uncut runs'; the clips gain a rectangle inside the path's
/// box that misses it (empty uncut runs) and, on the 300-row path, one column crossing it only near
/// its end (a late round). Paths: a slanted quadrilateral of 300 rows (one long chain whose
/// trapezoid rows differ from its row spans), one of 980 rows walked in work blocks, a
/// self-crossing star, two subpaths whose spans merge, a subpath whose first edge is horizontal
/// inside the range, a curve at flatness 0.5; each by both rules, both coverages, both paints,
/// under the page clip, a rectangle cutting the path and a set of runs; the rectangle and the
/// zero-height path under transparency.
#[test]
fn a_row_window_builds_the_uncut_rows() {
    let p = page(72, 400.0);
    let frame = p.frame();
    let limits = Limits::default();
    let paths: [(&str, f64, usize); 5] = [
        ("50 50 m 300 60 l 320 350 l 80 340 l h f", 1.0, 3),
        (
            "100 393 m 89.42 360.44 l 117.12 380.56 l 82.88 380.56 l 110.58 360.44 l h f",
            1.0,
            1,
        ),
        (
            "150 395 m 140 360 l 160 360 l h 175 395 m 155 360 l 195 360 l h f",
            1.0,
            1,
        ),
        (
            "250 380.5 m 270 380.5 l 280 395 l 290 362 l 245 362 l h f",
            1.0,
            1,
        ),
        (
            "330 395 m 370 395 370 360 330 360 c 290 360 290 395 330 395 c h f",
            0.5,
            1,
        ),
    ];
    let mut calls = 0usize;
    for (content, flatness, step) in paths {
        let (path, _) = parse(&p, content);
        let o = outline(&path, Method::Exact, flatness, &frame, &limits).unwrap();
        let page_clip = p.clip();
        let whole = |clip: &Area| {
            let f = Fill {
                rule: Rule::NonZero,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness,
                clip,
                frame: &frame,
                limits: &limits,
            };
            pixels_keep(
                &o,
                &f,
                Paint::Rows,
                None,
                (None, &mut Closing::default()),
                true,
            )
            .unwrap()
            .2
            .rows
            .unwrap()
        };
        let (b, end) = whole(&page_clip);
        let h = end - b;
        let cutting = Area::Rect(PixelRect {
            x0: 0,
            y0: b + h / 3,
            x1: 400,
            y1: end - h / 4,
        });
        let mut set = Builder::new(b + 1);
        for r in b + 1..end - 2 {
            set.row(r, &mut vec![(0, 100 + i64::from(r % 7) * 20), (150, 400)]);
        }
        let set = Area::Runs(set.finish());
        let all_page = {
            let f = Fill {
                rule: Rule::NonZero,
                coverage: Coverage::AnyPart,
                variant: crate::Variant::Opaque,
                flatness,
                clip: &page_clip,
                frame: &frame,
                limits: &limits,
            };
            pixels_keep(
                &o,
                &f,
                Paint::Rows,
                None,
                (None, &mut Closing::default()),
                true,
            )
            .unwrap()
            .0
        };
        let miss = missing(&all_page);
        let late = content
            .starts_with("50 50 m")
            .then(|| late(&all_page, (b, end)));
        let mut clips = vec![&page_clip, &cutting, &set, &miss];
        clips.extend(late.as_ref());
        for clip in clips {
            for rule in [Rule::NonZero, Rule::EvenOdd] {
                for coverage in [Coverage::AnyPart, Coverage::Center] {
                    for paint in [Paint::Rows, Paint::Chains] {
                        let f = Fill {
                            rule,
                            coverage,
                            variant: crate::Variant::Opaque,
                            flatness,
                            clip,
                            frame: &frame,
                            limits: &limits,
                        };
                        let (all, _, whole_cut) =
                            pixels_keep(&o, &f, paint, None, (None, &mut Closing::default()), true)
                                .unwrap();
                        let Some((b, end)) = whole_cut.rows else {
                            continue;
                        };
                        assert!(!whole_cut.cut);
                        for w in windows((b, end), step) {
                            let (got, _, cut) = pixels_keep(
                                &o,
                                &f,
                                paint,
                                None,
                                (Some(w), &mut Closing::default()),
                                true,
                            )
                            .unwrap();
                            calls += 1;
                            let what = (content, clip, rule, coverage, paint, w);
                            assert_eq!(got, rows_of(&all, w), "{what:?}");
                            assert_eq!(cut.cut, b < w.0 || end > w.1, "{what:?}");
                            assert_eq!(cut.rows, Some((b, end)), "{what:?}");
                            assert_eq!(
                                nonempty(&o, &f, paint, &got, cut, Some(w)),
                                !all.is_empty(),
                                "{what:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    calls += a_tall_chain_in_work_blocks();
    // The rectangle and the zero-height path under transparency (`rect_pixels`, `zero_height`).
    for content in [
        "60 60 m 300 60 l 300 360 l 60 360 l h f",
        "60 200.5 m 300 200.5 l 150 200.5 l f",
    ] {
        let (path, rule) = parse(&p, content);
        let clip = p.clip();
        for coverage in [Coverage::AnyPart, Coverage::Center] {
            let f = Fill {
                rule,
                coverage,
                variant: crate::Variant::Transparent,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            let (all, _, whole_cut) = fill_rows(&path, &f, None).unwrap();
            // A zero-height path has no row centre to paint.
            if all.is_empty() && coverage == Coverage::Center {
                continue;
            }
            let (b, end) = whole_cut.rows.unwrap();
            assert!(!all.is_empty(), "{content} {coverage:?}");
            for w in windows((b, end), 3) {
                let (got, _, cut) = fill_rows(&path, &f, Some(w)).unwrap();
                calls += 1;
                assert_eq!(got, rows_of(&all, w), "{content} {coverage:?} {w:?}");
                assert_eq!(cut.cut, b < w.0 || end > w.1, "{content} {w:?}");
                let any = cut
                    .nonempty(&got)
                    .unwrap_or_else(|| fill_search(&path, &f, Some(w), None).unwrap().0);
                assert!(any, "{content} {coverage:?} {w:?}");
            }
        }
    }
    assert!(calls > 20_000, "{calls}");
}

/// T-need-raster, a fill: its need passes at itself and refuses one less in each kind; the plan's
/// points and the walk's records both compare with the work limit. The transparent rectangle
/// paints without a work comparison (`rect_pixels`), so its work need is the plan's points alone.
///
#[test]
fn fill_need_is_the_least_room() {
    let page = page(72, 100.0);
    let content: String = (0..12)
        .map(|i| {
            let y = 5 + 7 * i;
            format!("5 {y} m 95 {} l 50 {} l h ", y + 3, y + 6)
        })
        .collect();
    let (comb, _) = parse(&page, &(content + "f"));
    let (rect, _) = parse(&page, "10 10 m 90 10 l 90 90 l 10 90 l h f");
    let frame = Frame::new(page.width, page.height).unwrap();
    let clip = page.clip();
    // The centre rule's checks are a walk of their own (a glyph's outline).
    for (path, variant, coverage) in [
        (&comb, Variant::Opaque, Coverage::AnyPart),
        (&rect, Variant::Transparent, Coverage::AnyPart),
        (&comb, Variant::Opaque, Coverage::Center),
    ] {
        for rows in [None, Some((20, 60))] {
            need_holds(|work, memory| {
                let limits = Limits {
                    work,
                    memory,
                    ..Limits::default()
                };
                let fill = Fill {
                    rule: Rule::NonZero,
                    coverage,
                    variant,
                    flatness: 1.0,
                    clip: &clip,
                    frame: &frame,
                    limits: &limits,
                };
                fill_rows(path, &fill, rows)
                    .map(|(runs, work, cut)| ((format!("{runs:?}"), work, cut), work.need))
            });
        }
    }
}

/// The outlines: a curve, few rows with many records, many rows with few, all records in one
/// row, few records at the two ends of 2000 rows.
///
///
///
#[test]
fn the_order_of_records_is_not_charged() {
    let teeth = |n: usize, y0: f64, y1: f64| -> String {
        let edges = (0..n).map(|i| format!("{} {y0} l {} {y1} l ", 2 * i + 5, 2 * i + 6));
        format!("5 {y1} m {}h ", edges.collect::<String>())
    };
    let small = |y: usize| -> String {
        (0..12)
            .map(|i| {
                let x = 9 * i;
                format!("{x} {y} m {} {y} l {x} {} l h ", x + 8, y + 3)
            })
            .collect()
    };
    // The content, the page side; edges, records, memory, the least work and memory.
    let outlines = [
        (format!("{CIRCLE} f"), 100.0, [41, 203, 13_480, 244, 14_464]),
        (
            teeth(300, 100.2, 107.9) + "f",
            700.0,
            [602, 4804, 293_164, 5406, 331_528],
        ),
        (
            teeth(3, 20.0, 1900.5) + "f*",
            2000.0,
            [8, 11_296, 700_372, 11_304, 775_728],
        ),
        (
            teeth(200, 50.2, 50.8) + "f*",
            500.0,
            [402, 404, 27_480, 806, 30_700],
        ),
        (
            small(4) + &small(1990) + "f",
            2000.0,
            [96, 288, 26_776, 384, 28_504],
        ),
    ];
    for (content, side, [edges, records, memory, least_work, least_memory]) in outlines {
        let page = page(72, side);
        let (path, rule) = parse(&page, &content);
        let (frame, clip) = (page.frame(), page.clip());
        let go = |work: u64, memory: u64| {
            let limits = Limits {
                work,
                memory,
                ..Limits::default()
            };
            let f = Fill {
                rule,
                coverage: Coverage::AnyPart,
                variant: Variant::Opaque,
                flatness: 1.0,
                clip: &clip,
                frame: &frame,
                limits: &limits,
            };
            fill(&path, &f)
        };
        let need = need_holds(|work, memory| go(work, memory).map(|(_, w)| (w, w.need)));
        let expect = Work {
            edges,
            records: records as u64,
            memory: memory as u64,
            double: 0,
            touched: 0,
            need: Need {
                work: least_work as u64,
                memory: least_memory as u64,
            },
        };
        assert_eq!(go(u64::MAX, u64::MAX).unwrap().1, expect);
        assert_eq!(need, expect.need);
    }
}

//
//
fn whole_sort(records: &[Rec]) -> Vec<Rec> {
    let mut sorted = records.to_vec();
    sorted.sort_unstable_by_key(|r| {
        (
            r.row,
            r.l,
            r.r,
            2 * u64::from(r.nl) + u64::from(r.dir < 0),
            r.nr,
        )
    });
    sorted
}

/// [`order`] of `records` in the rows [lo, hi) gives the sequence of [`whole_sort`] and leaves the
/// room of the spans empty and as large. Returns whether [`by_rows`] takes the list: then it gives
/// the same sequence, else it leaves the list as it was.
fn ordered(name: &str, records: &[Rec], rows: (i64, i64)) -> bool {
    let expect = whole_sort(records);
    let run = |go: &dyn Fn(&mut [Rec], &mut Vec<Span>) -> bool| {
        let (mut got, mut spans) = (records.to_vec(), Vec::new());
        reserve(&mut spans, records.len()).unwrap();
        let room = spans.capacity();
        let took = go(&mut got, &mut spans);
        assert!(spans.is_empty() && spans.capacity() == room, "{name}");
        (got, took)
    };
    let (got, _) = run(&|r, s| order(r, s, rows).is_ok());
    assert!(got == expect, "{name}: the order");
    let (got, took) = run(&|r, s| by_rows(r, s, rows).unwrap());
    let same = if took { &expect[..] } else { records };
    assert!(got == same, "{name}: by rows, {took}");
    took
}

/// A list for [`order`]: the name, the number of records, the rows [lo, hi), the row of a record by
/// its index and a random number, whether [`by_rows`] takes the list.
type List = (&'static str, usize, (i64, i64), fn(u64, u64) -> i64, bool);

/// Relation: the distribution by row and the comparison sort of the whole list give one sequence,
/// over lists whose L, R and edge numbers repeat; each threshold of [`by_rows`] holds at itself
/// and not one past it.
#[test]
fn the_order_by_rows_is_the_whole_sort() {
    const N: usize = BY_ROWS_RECORDS;
    const WIDE: i64 = (4 * N * BY_ROWS_SPARSE) as i64;
    const HALF: u64 = 1000 / BY_ROWS_SHARE as u64;
    const LEAST: i64 = (N * BY_ROWS_SPARSE) as i64;
    const FEW: i64 = BY_ROWS_ROWS as i64;
    let lists: [List; 19] = [
        ("many rows", 4000, (0, 1500), |_, g| (g % 1500) as i64, true),
        ("few rows", 4000, (0, 9), |_, g| (g % 9) as i64, true),
        ("one row", 1000, (7, 8), |_, _| 7, false),
        (
            "nearly one row",
            1000,
            (0, 100),
            |i, g| if i % 100 == 0 { (g % 100) as i64 } else { 50 },
            false,
        ),
        (
            "gaps",
            900,
            (0, 1800),
            |_, g| (g % 300) as i64 * 6 + 5,
            true,
        ),
        (
            "lo",
            700,
            (12_345, 12_645),
            |_, g| 12_345 + (g % 300) as i64,
            true,
        ),
        (
            "negative",
            700,
            (-260, 40),
            |_, g| (g % 300) as i64 - 260,
            true,
        ),
        (
            "the first rows of fixed",
            700,
            (-(1 << 23), 300 - (1 << 23)),
            |_, g| (g % 300) as i64 - (1 << 23),
            true,
        ),
        (
            "the last rows of fixed",
            700,
            ((1 << 23) - 300, 1 << 23),
            |_, g| (1 << 23) - 1 - (g % 300) as i64,
            true,
        ),
        ("records - 1", N - 1, (0, 20), |i, _| (i % 20) as i64, false),
        ("records", N, (0, 20), |i, _| (i % 20) as i64, true),
        ("records + 1", N + 1, (0, 20), |i, _| (i % 20) as i64, true),
        (
            "rows",
            4 * N,
            (0, WIDE),
            |i, g| {
                if i == 0 {
                    WIDE - 1
                } else {
                    (g % 1000) as i64 % WIDE
                }
            },
            true,
        ),
        (
            "rows + 1",
            4 * N,
            (0, WIDE + 1),
            |i, g| {
                if i == 0 {
                    WIDE
                } else {
                    (g % 1000) as i64 % WIDE
                }
            },
            false,
        ),
        (
            "share",
            1000,
            (0, 60),
            |i, _| {
                if i < HALF { 9 } else { 10 + (i % 50) as i64 }
            },
            true,
        ),
        (
            "share + 1",
            1000,
            (0, 60),
            |i, _| {
                if i <= HALF { 9 } else { 10 + (i % 50) as i64 }
            },
            false,
        ),
        (
            "least rows - 1",
            1000,
            (3, 2 + FEW),
            |i, _| 3 + i as i64 % (FEW - 1),
            false,
        ),
        (
            "least rows",
            1000,
            (3, 3 + FEW),
            |i, _| 3 + i as i64 % FEW,
            true,
        ),
        (
            "least records, most rows",
            N,
            (0, LEAST),
            |_, g| g as i64 % LEAST,
            true,
        ),
    ];
    let mut g = Lcg(237);
    for (name, n, rows, row, took) in lists {
        let records: Vec<Rec> = (0..n as u64)
            .map(|i| {
                let l = (g.next() % 12) as i32 * 100 - 600;
                Rec {
                    row: row(i, g.next()) as i32,
                    l,
                    r: l + (g.next() % 3) as i32 * 90,
                    nl: (g.next() % 5) as u32,
                    nr: (g.next() % 5) as u32,
                    dir: if g.next().is_multiple_of(2) { 1 } else { -1 },
                }
            })
            .collect();
        assert_eq!(ordered(name, &records, rows), took, "{name}");
    }
}

/// Relation over the records the walk writes: generated outlines on a coarse grid, so that records
/// meet, in the whole range and in windows of it. The order is the whole sort's; no record is
/// without a direction, so records equal in the key are equal; no more records than counted, so
/// they fit into the room reserved for the spans.
#[test]
fn the_order_of_walked_outlines_is_the_whole_sort() {
    let mut g = Lcg(1237);
    let mut took = [0usize; 2];
    for i in 0..100 {
        // Rows up to 1, 4, 30 and 900, around 0; a step of a quarter pixel.
        let tall = [2, 16, 120, 3600][i % 4];
        let mut o = Outline::default();
        for _ in 0..1 + g.next() % 12 {
            for _ in 0..1 + g.next() % 14 {
                let x = (g.next() % 400) as i32 - 200;
                let y = (g.next() % tall) as i32 - tall as i32 / 3;
                o.points.push((x * 64, y * 64 + 32));
            }
            o.ends.push(o.points.len());
        }
        let box_ = o.bounds().unwrap();
        let (b, end) = (box_.y0.div_euclid(256), box_.y1.div_euclid(256) + 1);
        let h = end - b;
        let cut = (b + h / 5, end - h / 4);
        for (range, (lo, hi)) in [
            ((b, end), (b, end)),
            ((b, end), cut),
            (cut, cut),
            ((b - 1, end + 1), (b + h / 2, b + h / 2 + 1)),
        ] {
            if lo >= hi {
                continue;
            }
            let range = Range {
                b: range.0,
                end: range.1,
            };
            let mut records = Vec::new();
            walk(&o, &range, (lo, hi), &mut records);
            assert!(records.iter().all(|r| r.dir != 0), "{i}");
            assert!(
                records.len() as u64 <= count_records(&o, &range, (lo, hi)),
                "{i}"
            );
            took[usize::from(ordered("an outline", &records, (lo, hi)))] += 1;
        }
    }
    assert!(took[0] > 25 && took[1] > 25, "{took:?}");
}

/// A fill cut by a complex clip pays an eighth of a record for each segment it writes, by its
/// outline and as the rectangle under transparency, which pays for its rows too, also where it
/// writes none.
#[test]
fn a_fill_cut_by_a_complex_clip_is_paid() {
    let p = page(72, 2000.0);
    let (frame, limits) = (p.frame(), Limits::default());
    let bars = |spans: Vec<[i32; 2]>| Area::Runs(Runs::from_bands(&mut [((0, 100), &spans)]));
    let all = bars((0..1000).map(|k| [2 * k, 2 * k + 1]).collect());
    let gap = bars(
        (0..1000)
            .filter(|k| !(100..900).contains(k))
            .map(|k| [2 * k, 2 * k + 1])
            .collect(),
    );
    let filled = |clip: &Area, content: &str, variant| {
        let (path, rule) = parse(&p, content);
        let f = Fill {
            rule,
            coverage: Coverage::AnyPart,
            variant,
            flatness: 1.0,
            clip,
            frame: &frame,
            limits: &limits,
        };
        let (runs, work) = fill(&path, &f).unwrap();
        (runs.spans(), work.records)
    };
    let page = "-10 -10 2100 2100 re f";
    let outer = Area::Rect(all.outer());
    for (variant, rows) in [(Variant::Opaque, 0), (Variant::Transparent, 100)] {
        let (_, plain) = filled(&outer, page, variant);
        assert_eq!(
            filled(&all, page, variant),
            (100_000, plain + rows + 12_500),
            "{variant:?}"
        );
    }
    assert_eq!(filled(&outer, page, Variant::Transparent).1, 0);
    let hidden = filled(&gap, "1000 -10 1 2100 re f", Variant::Transparent);
    assert_eq!(hidden, (0, 100));
}

/// Each round of a search reads the edges again and pays for them, and
/// [`Work::edges`] stays the edges of the outline.
#[test]
fn each_round_of_a_walk_pays_its_edges() {
    let p = page(72, 2000.0);
    let side = |x: i32, k: i32| format!("{} {} l ", x + k % 2 * 5, 4 * k);
    let down: String = (1..500).map(|k| side(10, k)).collect();
    let up: String = (1..500).rev().map(|k| side(100, k)).collect();
    let (path, rule) = parse(&p, &format!("10 0 m {down}{up}h f"));
    let clip = p.clip();
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: Variant::Opaque,
        flatness: 1.0,
        clip: &clip,
        frame: &p.frame(),
        limits: &Limits::default(),
    };
    // The records of each round, by a fill of its rows alone.
    let (mut rounds, mut own) = (0, 0);
    let work = fill_walk(&path, &f, None, &mut |runs| {
        rounds += 1;
        let rows = runs.bounds().map(|b| (b.y0, b.y1));
        own += fill_rows(&path, &f, rows).unwrap().1.records;
        0
    })
    .unwrap();
    assert!(rounds > 1);
    assert_eq!(work.edges, 1000);
    // A chain that two rounds cut is walked to its end once: a few records fewer than `own`.
    assert!(
        work.records > own + (rounds - 2) * 1000,
        "{rounds} rounds: {work:?}, {own}"
    );
}
