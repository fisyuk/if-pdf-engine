//
//

use ifpdf_blend::scene::{model, model_work, parse};
use ifpdf_blend::{GS_ERRORS, Rules};

/// TSV rows without comments: fields separated by a tab.
fn rows(text: &str) -> Vec<Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('\t').collect())
        .collect()
}

fn values(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|v| v.parse().expect("number"))
        .collect()
}

/// The §15 cases (S1–S155 except O, MK, F1, Q, knockout scenes with a spot colourant): model = the
/// §15 expectation. Rows with '-' — without an expectation (grey outside the mask, profile).
///
#[test]
fn scenes_15() {
    let text = include_str!("scenes.tsv");
    let mut bad = Vec::new();
    let mut n = 0;
    for r in rows(text) {
        let (id, scene, exp) = (r[0], r[1], r[2]);
        if exp == "-" {
            continue;
        }
        n += 1;
        let sc = parse(scene).unwrap_or_else(|e| panic!("{id}: {e}"));
        match model(&sc, &Rules::GS) {
            Ok(got) if got == values(exp) => {}
            Ok(got) => bad.push(format!("{id} {scene}: model {got:?}, expected {exp}")),
            Err(e) => bad.push(format!("{id} {scene}: {e}")),
        }
    }
    assert!(n >= 200, "cases {n}");
    assert!(
        bad.is_empty(),
        "{} of {n} did not agree:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// `sweeps.tsv` (R15): model = gs on all scenes.
#[test]
fn sweeps() {
    let text = include_str!("sweeps.tsv");
    let mut bad = Vec::new();
    let mut n = 0;
    for r in rows(text) {
        let (fam, scene, exp) = (r[0], r[2], r[3]);
        n += 1;
        let sc = parse(scene).unwrap_or_else(|e| panic!("{scene}: {e}"));
        match model(&sc, &Rules::GS) {
            Ok(got) if got == values(exp) => {}
            Ok(got) => bad.push(format!("{fam} {scene}: model {got:?}, gs {exp}")),
            Err(e) => bad.push(format!("{fam} {scene}: {e}")),
        }
    }
    assert_eq!(n, 19456);
    let shown: Vec<_> = bad.iter().take(30).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} of {n} did not agree:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

/// 8 bits: gs errors O1–O7 are 16-bit only, and O8–O11 (text, Type 3 glyphs, stroke) do not
/// occur in the model scenes, so `Rules::ENGINE` = `Rules::GS` — on all scenes of `scenes.tsv`
/// and `sweeps.tsv` and on the scenes of the eight 16-bit sets (they hold the conditions O1–O7:
/// overprint over a semi-transparent backdrop, masks, `/Matte`, knockout) one output and an
/// error count of 0.
///
/// The engine takes the non-separable modes by ISO 32000-2 §11.3.5.3; a scene with a C8 count of 0
/// still gives the gs output, a scene with a C8 count > 0 gives it with the gs rule
/// `luminosity_int` switched back on.
#[test]
fn d8_engine_is_gs() {
    let mut n = 0;
    let mut counted = 0;
    let mut bad = Vec::new();
    let sets16 = [
        include_str!("pairs16.tsv"),
        include_str!("random16.tsv"),
        include_str!("fast16.tsv"),
        include_str!("overprint16.tsv"),
        include_str!("masks16.tsv"),
        include_str!("ais16.tsv"),
        include_str!("fine16.tsv"),
        include_str!("probes16.tsv"),
    ];
    let scenes = rows(include_str!("scenes.tsv"))
        .into_iter()
        .map(|r| r[1])
        .chain(rows(include_str!("sweeps.tsv")).into_iter().map(|r| r[2]))
        .chain(sets16.into_iter().flat_map(rows).map(|r| r[3]));
    for scene in scenes {
        let Ok(sc) = parse(scene) else {
            continue;
        };
        n += 1;
        let rules = if let Ok((_, w)) = model_work(&sc, &Rules::ENGINE)
            && (w.luminosity_differs > 0 || w.ko_iso_zero > 0)
        {
            if w.luminosity_differs > 0 {
                counted += 1;
            }
            Rules {
                luminosity_int: w.luminosity_differs > 0,
                gs_ko_iso_zero: w.ko_iso_zero > 0,
                ..Rules::ENGINE
            }
        } else {
            Rules::ENGINE
        };
        let gs = model_work(&sc, &Rules::GS).map(|(v, w)| (v, w.gs_differs));
        let engine = model_work(&sc, &rules).map(|(v, w)| (v, w.gs_differs));
        match (gs, engine) {
            (Ok(a), Ok(b)) if a == b && b.1 == [0; GS_ERRORS] => {}
            (Err(_), Err(_)) => {}
            (a, b) => bad.push(format!("{scene}: GS {a:?}, ENGINE {b:?}")),
        }
    }
    assert!(n > 19_456 + 25_000, "scenes {n}");
    assert!(counted > 0, "no scene with a C8 count");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} of {n}:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

fn m(text: &str) -> Vec<u8> {
    model(&parse(text).expect("scene"), &Rules::GS).expect("model")
}

/// A2 relations: an isolated group of one opaque Normal object = the object; a group with `ca 0` =
/// nothing; a white mask at `ca` 1 = no mask.
#[test]
fn relations() {
    for bg in ["X", "C", "cmyk[10 200 30 0]", "W"] {
        for obj in ["Z", "M", "K½", "cmyk[0 0 0 0]"] {
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); I]")),
                m(&format!("f({bg}); f({obj})")),
                "{bg} {obj}"
            );
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); I ca 0]")),
                m(&format!("f({bg})")),
                "{bg} {obj}"
            );
            assert_eq!(
                m(&format!("f({bg}); g[f({obj}); ¬I ca 0]")),
                m(&format!("f({bg})")),
                "{bg} {obj}"
            );
            for ca in ["1", "0.5", "0.3"] {
                assert_eq!(
                    m(&format!("f({bg}); s[f(G[255])]; g[f({obj}, ca {ca}); I]")),
                    m(&format!("f({bg}); g[f({obj}, ca {ca}); I]")),
                    "{bg} {obj} {ca}"
                );
            }
            assert_eq!(
                m(&format!("f({bg}); s[f(G[255])]; f({obj})")),
                m(&format!("f({bg}); f({obj})")),
                "{bg} {obj}"
            );
        }
    }
}

/// Limits — before allocation and before work (R12): memory does not grow, error `Limit`.
#[test]
fn limits_before_allocation() {
    use ifpdf_blend::{Error, Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let mut w = Work::new(1_000_000, u64::MAX);
    let r = Stack::new(Rect::new(0, 0, 1000, 1000), layout, None, &mut w);
    assert!(matches!(
        r,
        Err(Error::Limit {
            what: "memory",
            need: 5_000_000,
            ..
        })
    ));
    assert_eq!(w.memory, 0);
    let mut w = Work::new(u64::MAX, 10_000);
    let r = Stack::new(Rect::new(0, 0, 100, 100), layout, None, &mut w);
    assert!(matches!(r, Err(Error::Limit { what: "pixels", .. })));
    // A group over the whole page costs only row pointers until it is touched.
    let mut w = Work::new(u64::MAX, u64::MAX);
    let page = Rect::new(0, 0, 1000, 1000);
    let mut st = Stack::new(page, layout, None, &mut w).expect("stack");
    let base = w.memory;
    let p = Params {
        isolated: false,
        knockout: true,
        alpha: 255,
        mode: Mode::Normal,
    };
    st.push_group(page, p, None, &mut w).expect("group");
    assert!(w.memory - base < 100_000, "{}", w.memory - base);
    let ink = [255u8, 0, 0, 0];
    let src = Source {
        ink: Ink::Const(&ink),
        alpha: 128,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    w.memory_limit = w.memory + 1000;
    let r = st.mark(5, 0, 1000, &src, &mut w);
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{r:?}"
    );
}

/// The finished mask is built next to the build buffer (R12: frame area × 2 at build): the memory
/// of each row — before allocation, the peak holds both buffers. Without a limit the peak grows by
/// the memory of the finished mask on top of the build buffer; a limit one byte below this peak —
/// `Limit` `memory`, and memory does not go beyond the limit.
#[test]
fn mask_build_counts_both_buffers() {
    use ifpdf_blend::{Error, Ink, Layout, Mode, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let page = Rect::new(0, 0, 100, 100);
    let gray = [200u8];
    let src = Source {
        ink: Ink::Const(&gray),
        alpha: 255,
        shape: 255,
        mode: Mode::Normal,
        overprint: None,
    };
    let table: [u8; 256] = core::array::from_fn(|i| i as u8);
    let build = |limit: Option<u64>| {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let mut st = Stack::new(page, layout, None, &mut w).expect("stack");
        st.push_mask(page, None, &mut w).expect("mask");
        for y in 0..100 {
            st.mark(y, 0, 100, &src, &mut w).expect("row");
        }
        let before = w.memory;
        if let Some(limit) = limit {
            w.memory_limit = limit;
        }
        let r = st.pop_mask(false, &table, &mut w);
        (r.map(|_| ()), w, before)
    };
    let (r, w, before) = build(None);
    assert!(r.is_ok(), "{:?}", r.err());
    // The finished mask is at least a byte per frame sample.
    assert!(w.peak >= before + 100 * 100, "peak {} at {before}", w.peak);
    let (r, w, _) = build(Some(w.peak - 1));
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{:?}",
        r.err()
    );
    assert!(
        w.memory <= w.memory_limit,
        "{} > {}",
        w.memory,
        w.memory_limit
    );
}

/// OS refusal of memory — `Limit` `memory`, not a process abort (R12): a page buffer larger than
/// the addressable one with unrestricted `Work` limits.
#[test]
fn os_refusal_is_memory_limit() {
    use ifpdf_blend::{Error, Layout, Rect, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let mut w = Work::new(u64::MAX, u64::MAX);
    let r = Stack::new(Rect::new(0, 0, u32::MAX, u32::MAX), layout, None, &mut w);
    assert!(
        matches!(r, Err(Error::Limit { what: "memory", .. })),
        "{:?}",
        r.err()
    );
}

/// Nesting of a scene record: at the limit — parse and model, deeper (20,000 `g[`) — `SceneError`,
/// not a stack overflow.
#[test]
fn scene_nesting_is_limited() {
    use ifpdf_blend::scene::MAX_NESTING;
    let nested = |depth: usize| format!("{}f(K½){}", "g[".repeat(depth), "]".repeat(depth));
    assert_eq!(m(&nested(MAX_NESTING)), m("f(K½)"));
    for depth in [MAX_NESTING + 1, 20_000] {
        assert!(parse(&nested(depth)).is_err(), "{depth}");
    }
}

/// `/Matte` (§8.6, describer's measurement): K 128 in an isolated group with mask μ and `/Matte [0
/// 0 0 0]` — μ 64 → K 64, 128 → 128, 200 → 128 (premultiplication on white removed); K 255 with
/// `/Matte [0 0 0 1]` (m₈ 255) — as without `/Matte` for any μ.
#[test]
fn matte_unpremultiplies_by_mask() {
    use ifpdf_blend::{Ink, Layout, Mask, Mode, Params, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    let page = Rect::new(0, 0, 1, 1);
    let table: [u8; 256] = core::array::from_fn(|i| i as u8);
    // Mask μ from grey g (Luminosity, black backdrop) and K of the group → K of the page.
    let render = |g: u8, k: u8, matte: Option<&[u8]>| -> (u8, u8) {
        let mut w = Work::new(u64::MAX, u64::MAX);
        let mut st = Stack::new(page, layout, None, &mut w).expect("stack");
        st.push_mask(page, None, &mut w).expect("mask");
        let gray = [g];
        let src = Source {
            ink: Ink::Const(&gray),
            alpha: 255,
            shape: 255,
            mode: Mode::Normal,
            overprint: None,
        };
        st.mark(0, 0, 1, &src, &mut w).expect("mask");
        let mask: Mask = st.pop_mask(false, &table, &mut w).expect("mask");
        let mu = mask.value(0, 0);
        let params = Params {
            isolated: true,
            knockout: false,
            alpha: 255,
            mode: Mode::Normal,
        };
        st.push_group(page, params, None, &mut w).expect("group");
        let ink = [0, 0, 0, k];
        let src = Source {
            ink: Ink::Const(&ink),
            ..src
        };
        st.mark(0, 0, 1, &src, &mut w).expect("image");
        st.pop_group_matte(Some(&mask), matte, None, &mut w)
            .expect("composing");
        let planes = st.finish(None, &mut w).expect("output");
        (mu, planes[3][0])
    };
    let mut seen = Vec::new();
    for g in 0..=255u8 {
        let (mu, k) = render(g, 128, Some(&[0, 0, 0, 0]));
        if [64, 128, 200].contains(&mu) && !seen.contains(&mu) {
            seen.push(mu);
            let want = match mu {
                64 => 64,
                _ => 128,
            };
            assert_eq!(k, want, "μ {mu}");
        }
        assert_eq!(
            render(g, 255, Some(&[0, 0, 0, 255])),
            render(g, 255, None),
            "g {g}"
        );
    }
    assert_eq!(seen.len(), 3, "μ 64, 128, 200 not built: {seen:?}");
}

/// Sets of scenes [`d8_engine_is_gs`]: name and scenes.
fn scene_sets() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut sets = vec![
        (
            "scenes",
            rows(include_str!("scenes.tsv"))
                .into_iter()
                .map(|r| r[1])
                .collect(),
        ),
        (
            "sweeps",
            rows(include_str!("sweeps.tsv"))
                .into_iter()
                .map(|r| r[2])
                .collect(),
        ),
    ];
    for (name, text) in [
        ("pairs16", include_str!("pairs16.tsv")),
        ("random16", include_str!("random16.tsv")),
        ("fast16", include_str!("fast16.tsv")),
        ("overprint16", include_str!("overprint16.tsv")),
        ("masks16", include_str!("masks16.tsv")),
        ("ais16", include_str!("ais16.tsv")),
        ("fine16", include_str!("fine16.tsv")),
        ("probes16", include_str!("probes16.tsv")),
    ] {
        sets.push((name, rows(text).into_iter().map(|r| r[3]).collect()));
    }
    sets
}

/// 8 bits, non-separable modes per ISO 32000-2 §11.3.5.3 (`luminosity_int` switched off) on the
/// scenes of [`d8_engine_is_gs`]. An output different from [`Rules::GS`] — only at a Ts8 count >
/// 0; at count 0 the output and `gs_differs` — as for `GS`. Scenes with a different output exist
/// (otherwise the test would pass empty).
#[test]
fn d8_iso_differs_only_by_c8() {
    let iso = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };
    let mut bad = Vec::new();
    let (mut total, mut differ_all) = (0, 0);
    for (name, scenes) in scene_sets() {
        let (mut n, mut differ, mut counted) = (0, 0, 0);
        for scene in scenes {
            let Ok(sc) = parse(scene) else {
                continue;
            };
            n += 1;
            let gs = model_work(&sc, &Rules::GS);
            let own = model_work(&sc, &iso);
            match (gs, own) {
                (Ok((gv, gw)), Ok((v, w))) => {
                    if w.luminosity_differs > 0 {
                        counted += 1;
                    }
                    if v != gv {
                        differ += 1;
                        if w.luminosity_differs == 0 && w.ko_iso_zero == 0 {
                            bad.push(format!(
                                "{scene}: a difference without a Ts8/ko count: GS {gv:?}, ISO {v:?}"
                            ));
                        }
                    } else if w.luminosity_differs == 0
                        && w.ko_iso_zero == 0
                        && w.gs_differs != gw.gs_differs
                    {
                        bad.push(format!(
                            "{scene}: gs_differs {:?} против {:?}",
                            w.gs_differs, gw.gs_differs
                        ));
                    }
                    if gw.luminosity_differs != 0 {
                        bad.push(format!(
                            "{scene}: Ts8 count in the gs mode {}",
                            gw.luminosity_differs
                        ));
                    }
                }
                (Err(_), Err(_)) => {}
                (a, b) => bad.push(format!("{scene}: GS {a:?}, ISO {b:?}")),
            }
        }
        println!("{name}: scenes {n}, output ≠ GS {differ}, Ts8 count > 0 {counted}");
        total += n;
        differ_all += differ;
    }
    assert!(total > 19_456 + 25_000, "scenes {total}");
    assert!(differ_all > 0, "no scene distinguishes ISO from GS");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{} of {total}:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

/// A row that is made, a row of a group that is closed, a row of a mask and the free part of a row
/// cost 64 beside their samples, a mark none. The fixed part is what a frame twice as wide does not
/// change: `2 × narrow − wide`. 16 bits: the free part is composed there alone.
#[test]
fn a_row_has_a_price_and_a_mark_none() {
    use ifpdf_blend::{D16, Depth, Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    let layout = Layout {
        process: 4,
        spots: 0,
    };
    const ROWS: u32 = 10;
    fn source(ink: &[u16]) -> Source<'_, D16> {
        Source {
            ink: Ink::Const(ink),
            alpha: 32_768,
            shape: u16::MAX,
            mode: Mode::Normal,
            overprint: None,
        }
    }
    let table = D16::identity();
    // The pixels spent on: the marks of the page, whose rows are there from the start; the marks in a
    // group, which make its rows; the same again; its close; the marks in a mask; its end; the close
    // of a group marked on its left half, its first row whole, under the mask in a knockout group,
    // which makes that group's rows and goes over the right half of the others, the free part.
    let spent = |width: u32| -> Vec<u64> {
        let page = Rect::new(0, 0, width, ROWS);
        let mut w = Work::new(u64::MAX, u64::MAX);
        let mut st =
            Stack::<D16>::with_depth(page, layout, None, Rules::ENGINE, &mut w).expect("stack");
        let (gray, ink) = ([51_400u16], [0u16, 0, 0, 51_400]);
        let mut at = w.pixels;
        let mut out = Vec::new();
        let mut note = |w: &Work| {
            out.push(w.pixels - at);
            at = w.pixels;
        };
        let mark = |st: &mut Stack<D16>, ink: &[u16], width: u32, w: &mut Work| {
            for y in 0..ROWS {
                st.mark(y, 0, width, &source(ink), w).expect("mark");
            }
        };
        let group = |knockout| Params {
            isolated: true,
            knockout,
            alpha: u16::MAX,
            mode: Mode::Normal,
        };
        mark(&mut st, &ink, width, &mut w);
        note(&w);
        st.push_group(page, group(false), None, &mut w)
            .expect("group");
        for _ in 0..2 {
            mark(&mut st, &ink, width, &mut w);
            note(&w);
        }
        st.pop_group(None, None, &mut w).expect("close");
        note(&w);
        st.push_mask(page, None, &mut w).expect("mask");
        mark(&mut st, &gray, width, &mut w);
        note(&w);
        let mask = st.pop_mask(false, &table, &mut w).expect("mask");
        note(&w);
        st.push_group(page, group(true), None, &mut w)
            .expect("group");
        st.push_group(page, group(false), None, &mut w)
            .expect("group");
        mark(&mut st, &ink, width / 2, &mut w);
        st.mark(0, 0, width, &source(&ink), &mut w).expect("mark");
        note(&w);
        st.pop_group(Some(&mask), None, &mut w).expect("close");
        note(&w);
        out
    };
    let (narrow, wide) = (spent(8), spent(16));
    let fixed: Vec<u64> = narrow.iter().zip(&wide).map(|(n, w)| 2 * n - w).collect();
    let row = 64 * u64::from(ROWS);
    assert_eq!(
        fixed,
        [0, row, 0, row, row, row, row, 3 * row - 64],
        "{narrow:?}, {wide:?}"
    );
}
