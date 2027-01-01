//! Numbered cases are rows of the §9.3 table (gs 10.08.0 measurements): the clip is set by a path
//! before `W n`, then `0 0 100 100 re f` inside it. The rest are relations.
//!

use super::*;
use crate::fill::fill;
use crate::outline::outline;
use crate::testing::{CIRCLE, Page, Summary, count_and_box, need_holds, page, parse, rows};

/// Clip by a chain of paths, then a fill of the whole page.
fn clipped(p: &Page, clips: &[&str]) -> Runs {
    let frame = p.frame();
    let limits = Limits::default();
    let mut area = p.clip();
    for content in clips {
        let (path, rule) = parse(p, content);
        if let Some((next, _)) = clip(&area, &path, rule, 1.0, &frame, &limits).unwrap() {
            area = next;
        }
    }
    held(p, &area)
}

/// The pixels of a clip: a fill of the whole page inside it.
fn held(p: &Page, area: &Area) -> Runs {
    let (frame, limits) = (p.frame(), Limits::default());
    let (path, rule) = parse(p, "0 0 100 100 re f");
    let f = Fill {
        rule,
        coverage: Coverage::AnyPart,
        variant: crate::Variant::Opaque,
        flatness: 1.0,
        clip: area,
        frame: &frame,
        limits: &limits,
    };
    fill(&path, &f).unwrap().0
}

/// §9.3 G: clips with an exact result.
#[test]
fn exact_cases() {
    let p = page(72, 100.0);
    let cases: &[(&str, &[&str], Runs)] = &[
        (
            "G01",
            &["20.3 20.6 40 40 re W n"],
            rows(&[(39, 79, &[(20, 60)])]),
        ),
        (
            "G04",
            &["10 10 80 80 re 30 30 40 40 re W* n"],
            rows(&[
                (10, 29, &[(10, 89)]),
                (30, 69, &[(10, 29), (70, 89)]),
                (70, 89, &[(10, 89)]),
            ]),
        ),
        (
            "G05",
            &["10 10 80 80 re 30 30 40 40 re W n"],
            rows(&[(10, 89, &[(10, 89)])]),
        ),
        (
            "G08",
            &["10 50 20 0 re W n"],
            rows(&[(50, 50, &[(10, 29)])]),
        ),
        ("G09", &["10 50 m W n"], Runs::default()),
        ("G10", &["W n"], rows(&[(0, 99, &[(0, 99)])])),
        ("G11", &["10 10 m 10 60 l W n"], Runs::default()),
        (
            "G12",
            &["10.5 10 m 10.5 60 l W n"],
            rows(&[(40, 89, &[(10, 10)])]),
        ),
        (
            "G14",
            &["10 10 20 20 re W 50 50 10 10 re n"],
            rows(&[(40, 49, &[(50, 59)]), (70, 89, &[(10, 29)])]),
        ),
        (
            "G15",
            &["20 20 40 40 re W n"],
            rows(&[(40, 79, &[(20, 59)])]),
        ),
        (
            "G16",
            &["20.00390625 20.00390625 39.9921875 39.9921875 re W n"],
            rows(&[(40, 79, &[(20, 59)])]),
        ),
        (
            "G17",
            &["19.99609375 19.99609375 40.0078125 40.0078125 re W n"],
            rows(&[(39, 80, &[(19, 60)])]),
        ),
    ];
    for (name, clips, expected) in cases {
        assert_eq!(&clipped(&p, clips), expected, "{name}");
    }
}

/// ISO 32000-2 10.7.4: a clip without a width on a whole coordinate holds the pixels that hold
/// it (G12 is the same clip inside them), also where the edge of an older clip runs through its
/// column; `m` alone is no path (G09).
#[test]
fn clip_without_width_holds_its_pixels() {
    let p = page(72, 100.0);
    let (frame, limits) = (p.frame(), Limits::default());
    let column = rows(&[(40, 89, &[(10, 10)])]);
    let cases: [(&str, &str, &str, &Runs); 3] = [
        ("G11", "0 0 100 100 re W n", "10 10 m 10 60 l W n", &column),
        (
            "under a clip through the column",
            "10.5 0 50 100 re W n",
            "10 10 m 10 60 l W n",
            &column,
        ),
        ("G09", "0 0 100 100 re W n", "10 50 m W n", &Runs::default()),
    ];
    for (name, outer, content, touched) in cases {
        let (path, rule) = parse(&p, outer);
        let (outer, _) = (clip(&p.clip(), &path, rule, 1.0, &frame, &limits).unwrap()).unwrap();
        let (path, rule) = parse(&p, content);
        for (coverage, want) in [
            (Coverage::Touched, touched),
            (Coverage::AnyPart, &Runs::default()),
        ] {
            let area = clip_with(&outer, &path, rule, coverage, 1.0, &frame, &limits)
                .unwrap()
                .map_or(outer.clone(), |(area, _)| area);
            assert_eq!(&held(&p, &area), want, "{name} {coverage:?}");
        }
    }
}

/// §9.3 G: pixel count and bounding box.
#[test]
fn counted_cases() {
    let p = page(72, 100.0);
    let circle = format!("{CIRCLE} W n");
    let cases: Vec<(&str, Vec<&str>, Summary)> = vec![
        (
            "G02",
            vec!["20 20 m 80 30 l 50 80 l h W n"],
            (1745, (20, 79), (20, 79)),
        ),
        (
            "G03",
            vec![
                "20 20 m 80 30 l 50 80 l h W n",
                "30 10 m 90 60 l 10 70 l h W n",
            ],
            (1321, (34, 78), (24, 71)),
        ),
        ("G13", vec![circle.as_str()], (5140, (10, 89), (10, 89))),
    ];
    for (name, clips, expected) in &cases {
        assert_eq!(count_and_box(&clipped(&p, clips)), *expected, "{name}");
    }
}

/// Relation: a rectangle by §5.2 and by §5.3 is one set (§5.3, last row), except degenerate ones; a
/// rectangle clip is stored as a rectangle.
#[test]
fn rect_rule_equals_general() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let limits = Limits::default();
    let old = p.clip();
    let mut state = 3u64;
    let mut coord = |span: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) % (span * 256)) as f64 / 256.0
    };
    for _ in 0..300 {
        let mut path = Path::new(p.matrix);
        let (x, y) = (coord(80), coord(80));
        path.rect(x, y, coord(30) + 0.01, coord(30) + 0.01);
        let (by_rect, _) = clip(&old, &path, Rule::NonZero, 1.0, &frame, &limits)
            .unwrap()
            .unwrap();
        let o = outline(&path, Method::Exact, 1.0, &frame, &limits).unwrap();
        let general = Fill {
            rule: Rule::NonZero,
            coverage: Coverage::AnyPart,
            variant: Variant::Opaque,
            flatness: 1.0,
            clip: &old,
            frame: &frame,
            limits: &limits,
        };
        let (runs, _) = crate::fill::pixels(&o, &general, Paint::Chains).unwrap();
        let Area::Rect(rect) = by_rect else {
            panic!("rectangle by §5.2");
        };
        assert_eq!(Runs::from_rect(&rect), runs);
        assert_eq!(normalize(runs), Area::Rect(rect));
    }
}

/// Relation: a clip with 'centre' coverage is the fill set of the same path with 'centre' coverage
/// inside the old clip; the §5.2 rectangle does not touch it — for a rectangle with fractional
/// edges 'centre' is already 'any part'.
#[test]
fn center_clip_is_center_fill() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let limits = Limits::default();
    let old = Area::Rect(PixelRect {
        x0: 5,
        y0: 5,
        x1: 95,
        y1: 95,
    });
    for content in [
        "20.3 20.6 40 40 re W n",
        "10 10 m 90 15 l 50 90 l h 30 30 m 30 60 l 60 30 l h W n",
        CIRCLE,
    ] {
        let (path, rule) = parse(&p, content);
        let (center, _) = clip_with(&old, &path, rule, Coverage::Center, 1.0, &frame, &limits)
            .unwrap()
            .unwrap();
        let f = Fill {
            rule,
            coverage: Coverage::Center,
            variant: crate::Variant::Opaque,
            flatness: 1.0,
            clip: &old,
            frame: &frame,
            limits: &limits,
        };
        let (want, _) = fill(&path, &f).unwrap();
        assert_eq!(
            center.cut(&Runs::from_rect(&old.outer())),
            want,
            "{content}"
        );
        let (any, _) = clip(&old, &path, rule, 1.0, &frame, &limits)
            .unwrap()
            .unwrap();
        assert_ne!(any, center, "{content}");
    }
}

/// §4.2 item 2 before flattening: a clip of a curve below the page is an empty set with no point
/// recording and no work but the steps of its plan; the same curve on the page is flattened.
#[test]
fn invisible_clip_is_not_flattened() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let limits = Limits::default();
    let old = p.clip();
    let run = |y: f64| {
        let content = format!("10 {y} m 2000 {b} -2000 {b} 90 {y} c h W n", b = y + 50.0);
        let (path, rule) = parse(&p, &content);
        clip(&old, &path, rule, 0.2, &frame, &limits)
            .unwrap()
            .unwrap()
    };
    let (area, work) = run(-60.0);
    assert!(area.is_empty());
    let steps = Work {
        records: 2,
        ..Work::default()
    };
    assert_eq!(work, steps);
    let (area, work) = run(10.0);
    assert!(!area.is_empty() && work.edges > 200);
}

/// T-need-raster, a clip: the need of a clip build passes at itself with the same area and work,
/// and refuses one less in each kind: a comb over a rectangle and over a set of runs, the two ways
/// through [`clip_with`]. A comb just above the page reaches the old area only by the half-pixel
/// margin: its walk ends before it compares anything, so its need is the plan's alone.
#[test]
fn clip_need_is_the_least_room() {
    let p = page(72, 100.0);
    let frame = p.frame();
    let free = Limits::default();
    let content: String = (0..12)
        .map(|i| {
            let y = 5 + 7 * i;
            format!("5 {y} m 95 {} l 50 {} l h ", y + 3, y + 6)
        })
        .collect();
    let (comb, rule) = parse(&p, &(content + "W n"));
    let above: String = (0..12)
        .map(|i| {
            let x = 5 + 7 * i;
            format!("{x} 100.2 m {} 100.4 l {} 100.2 l h ", x + 3, x + 6)
        })
        .collect();
    let (above, _) = parse(&p, &(above + "W n"));
    let (circle, _) = parse(&p, &format!("{CIRCLE} W n"));
    let (runs, _) = clip(&p.clip(), &circle, rule, 1.0, &frame, &free)
        .unwrap()
        .unwrap();
    assert!(matches!(runs, Area::Runs(_)));
    for (path, old) in [(&comb, p.clip()), (&comb, runs), (&above, p.clip())] {
        need_holds(|work, memory| {
            let limits = Limits {
                work,
                memory,
                ..free
            };
            clip(&old, path, rule, 1.0, &frame, &limits).map(|built| {
                let (area, work) = built.unwrap();
                let need = work.need;
                ((area, work), need)
            })
        });
    }
}

/// Relation: `W n` with a rectangle larger than the page is the same as no clip (A2).
#[test]
fn page_sized_clip_changes_nothing() {
    let p = page(72, 100.0);
    assert_eq!(clipped(&p, &["-10 -10 300 300 re W n"]), clipped(&p, &[]));
}

/// Cache: an entry lives while someone besides the cache holds the node; over capacity the
/// long-unused one is evicted.
#[test]
fn cache_drops_unowned_and_old() {
    let area = |w: i32| {
        Arc::new(Area::Rect(PixelRect {
            x0: 0,
            y0: 0,
            x1: w,
            y1: 1,
        }))
    };
    let mut cache: ClipCache<u32> = ClipCache::new(2, u64::MAX);
    let (a, b, c) = (Arc::new(1), Arc::new(2), Arc::new(3));
    cache.insert(Arc::clone(&a), area(1));
    cache.insert(Arc::clone(&b), area(2));
    assert_eq!(cache.get(&a).as_deref(), Some(&*area(1)));
    // b is long unused: it goes out when the third is inserted.
    cache.insert(Arc::clone(&c), area(3));
    assert_eq!(cache.len(), 2);
    assert!(cache.get(&b).is_none());
    assert!(cache.get(&a).is_some() && cache.get(&c).is_some());
    // Nobody holds node a any more — the entry is removed.
    drop(a);
    cache.sweep();
    assert_eq!(cache.len(), 1);
    assert!(cache.get(&c).is_some());
    // Byte limit: one last entry remains.
    let mut small: ClipCache<u32> = ClipCache::new(8, 1);
    small.insert(Arc::clone(&b), area(1));
    small.insert(Arc::clone(&c), area(2));
    assert_eq!(small.len(), 1);
    assert!(small.get(&c).is_some());
}

/// A path that [`Shape::covers`] the box of an old clip leaves the clip as it is; one with a side
/// less than a pixel outside, or that is no rectangle, is not taken for such a path. So under both
/// coverages of a path, and a rectangle over a rectangular clip gives one.
#[test]
fn covering_rectangle_changes_nothing() {
    let p = page(72, 100.0);
    let (frame, limits) = (p.frame(), Limits::default());
    let (circle, rule) = parse(&p, "20 50 m 50 85 l 80 50 l 50 15 l h W n");
    let (old, _) = (clip(&p.clip(), &circle, rule, 1.0, &frame, &limits).unwrap()).unwrap();
    let outer = old.outer();
    assert!(matches!(old, Area::Runs(_)));
    for (content, covers) in [
        ("10 10 80 80 re W n", true),
        ("10 10 80 80 re W* n", true),
        ("90 90 -80 -80 re W n", true),
        ("20 10 70 80 re W n", false),
        ("10 10 70 80 re W n", false),
        ("10 15 80 80 re W n", false),
        ("10 10 80 75 re W n", false),
        ("30 10 60 80 re W n", false),
        ("10 10 80 80 re 40 40 5 5 re W* n", false),
        ("10 10 m 90 10 l 90 90 l 11 90 l h W n", false),
    ] {
        let (path, rule) = parse(&p, content);
        let started =
            |old: &Area, coverage| start(old, &path, rule, coverage, 1.0, &frame, &limits).unwrap();
        for coverage in [Coverage::AnyPart, Coverage::Touched] {
            let Start::Shape(shape) = started(&old, coverage) else {
                panic!("{content}: no shape");
            };
            let covered = shape.covers(&outer).is_some();
            assert_eq!(covered, covers, "{content} {coverage:?}");
            let over_page = started(&p.clip(), coverage);
            let rect = matches!(over_page, Start::Area(Area::Rect(_), _));
            assert_eq!(
                rect,
                content.matches("re").count() == 1,
                "{content} {coverage:?}"
            );
        }
        let Start::Shape(shape) = started(&old, Coverage::Touched) else {
            panic!("{content}: no shape");
        };
        if covers {
            assert_eq!(
                shape.whole(&old, &frame, &limits).unwrap().0,
                old,
                "{content}"
            );
        }
    }
}

/// 1,000 bars a pixel wide over 100 rows, and the page of 2,000 pixels they stand on.
fn bars() -> (Page, Area) {
    let spans: Vec<[i32; 2]> = (0..1000).map(|k| [2 * k, 2 * k + 1]).collect();
    let bars = Runs::from_bands(&mut [((0, 100), &spans)]);
    (page(72, 2000.0), Area::Runs(bars))
}

/// A clip cut by a complex one pays for the segments it writes, an eighth of a record each.
///
#[test]
fn a_cut_by_a_complex_clip_is_paid() {
    let (p, old) = bars();
    let (path, rule) = parse(&p, "-10 -10 2100 2100 re f");
    let (frame, limits) = (p.frame(), Limits::default());
    let cut = |old: &Area| {
        let made = clip_with(old, &path, rule, Coverage::Center, 1.0, &frame, &limits);
        made.unwrap().unwrap()
    };
    let (area, work) = cut(&old);
    assert_eq!(area, old);
    let (_, plain) = cut(&Area::Rect(old.outer()));
    assert_eq!(work.records, plain.records + 100_000 / 8);
}

/// A path that does not reach the old clip pays the steps of its plan, one for each item and
/// subpath, and no edge.
#[test]
fn a_path_beside_the_clip_pays_its_steps() {
    let (p, old) = bars();
    for (name, item) in [
        ("lines", "-500 1990 l "),
        ("curves", "-500 1990 -510 1980 -500 1970 c "),
    ] {
        let (path, rule) = parse(&p, &format!("-500 1900 m {} f", item.repeat(1000)));
        let (area, work) = clip(&old, &path, rule, 1.0, &p.frame(), &Limits::default())
            .unwrap()
            .unwrap();
        assert!(area.is_empty(), "{name}");
        assert_eq!((work.records, work.edges), (1001, 0), "{name}");
    }
}
