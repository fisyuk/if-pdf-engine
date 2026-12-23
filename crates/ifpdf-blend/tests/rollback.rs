//! Rollbacks: the rule switched off — at least one case without gs breaks. Expectations — the
//! §15 cases (`scenes.tsv`) and `sweeps.tsv`; gs is not run.

use ifpdf_blend::Rules;
use ifpdf_blend::scene::{model, parse};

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

/// §15 cases with an expectation: (id, scene, expectation).
fn scenes() -> Vec<(String, String, Vec<u8>)> {
    rows(include_str!("scenes.tsv"))
        .into_iter()
        .filter(|r| r[2] != "-" && !r[1].contains("SoftLight"))
        .map(|r| (r[0].to_string(), r[1].to_string(), values(r[2])))
        .collect()
}

/// How many of the cases with the given ids break under rules `rules`.
fn broken(rules: Rules, ids: &[&str]) -> Vec<String> {
    let all = scenes();
    let mut out = Vec::new();
    for id in ids {
        let (_, scene, exp) = all
            .iter()
            .find(|(i, _, _)| i == id)
            .unwrap_or_else(|| panic!("no case {id}"));
        let got = model(&parse(scene).expect("scene"), &rules).ok();
        if got.as_deref() != Some(exp.as_slice()) {
            out.push(id.to_string());
        }
    }
    out
}

fn range(prefix: &str, a: u32, b: u32) -> Vec<String> {
    (a..=b).map(|i| format!("{prefix}{i}")).collect()
}

fn check(name: &str, rules: Rules, ids: &[String]) {
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    assert!(
        broken(Rules::GS, &ids).is_empty(),
        "{name}: breaks with the gs rules"
    );
    let b = broken(rules, &ids);
    assert!(
        !b.is_empty(),
        "{name}: the rollback is not caught on {ids:?}"
    );
    println!("{name}: caught by {}", b.join(", "));
}

fn off(f: impl FnOnce(&mut Rules)) -> Rules {
    let mut r = Rules::GS;
    f(&mut r);
    r
}

#[test]
fn group_alpha() {
    check(
        "group alpha",
        off(|r| r.group_alpha = false),
        &["S8".into(), "S10".into(), "S12".into()],
    );
}

#[test]
fn complement() {
    check(
        "blending in the complement",
        off(|r| r.complement = false),
        &["S27".into(), "S31".into()],
    );
}

#[test]
fn luminosity_int() {
    check(
        "luminosity 77/151/28",
        off(|r| r.luminosity_int = false),
        &range("S", 71, 86),
    );
}

#[test]
fn k_rule() {
    check(
        "K from the source or the backdrop",
        off(|r| r.k_rule = false),
        &["S74".into(), "S86".into()],
    );
}

#[test]
fn spot_normal() {
    check(
        "spot colourant is Normal with six modes",
        off(|r| r.spot_normal = false),
        &range("S", 107, 118),
    );
}

#[test]
fn knockout_spots() {
    check(
        "knockout: spot colourants with all modes",
        off(|r| r.knockout_spots = false),
        &["KS".into()],
    );
}

#[test]
fn knockout_normal() {
    let mut ids = range("S", 135, 150);
    ids.push("S155".into());
    ids.extend(range("KN", 1, 6));
    check(
        "own Normal formula in knockout",
        off(|r| r.knockout_normal = false),
        &ids,
    );
}

#[test]
fn decompose() {
    check(
        "decomposition of a non-isolated group",
        off(|r| r.decompose = false),
        &range("S", 119, 124),
    );
}

#[test]
fn bc_quant() {
    check(
        "/BC внутри ⌊⌋, вне — округление",
        off(|r| r.bc_quant = false),
        &["MK3b".into(), "MK9".into()],
    );
}

#[test]
fn luminosity_over_black() {
    check(
        "Luminosity: grey on black",
        off(|r| r.luminosity_over_black = false),
        &["MK14".into()],
    );
}

#[test]
fn overprint_group() {
    check(
        "overprint with a mode: the backdrop twice",
        off(|r| r.overprint_group = false),
        &["O6".into()],
    );
}

#[test]
fn overprint_scale() {
    check(
        "CompatibleOverprint, step 4",
        off(|r| r.overprint_scale = false),
        &["O15".into()],
    );
}

#[test]
fn fast_path() {
    check(
        "fast path in a colourant",
        off(|r| r.fast_path = false),
        &["F1a".into()],
    );
}

/// `D`, `M`, `U` with +128 and `L` in 16.16 — caught by `sweeps.tsv`.
#[test]
fn rounding() {
    let rules = off(|r| r.rounding = false);
    let mut bad = 0;
    let mut n = 0;
    for r in rows(include_str!("sweeps.tsv")) {
        n += 1;
        let got = model(&parse(r[2]).expect("scene"), &rules).ok();
        if got.as_deref() != Some(values(r[3]).as_slice()) {
            bad += 1;
        }
    }
    assert!(bad > 0, "the rounding rollback is not caught");
    println!("rounding: {bad} of {n} scenes of sweeps.tsv catch it");
}

/// Lazy backdrop: the same plates as for a full copy, while the touched area, memory and work are
/// smaller (a 200 × 200 page, groups over the whole page, one row is drawn).
#[test]
fn lazy() {
    use ifpdf_blend::{Ink, Layout, Mode, Params, Rect, Source, Stack, Work};
    let run = |rules: Rules| {
        let mut work = Work::new(u64::MAX, u64::MAX);
        let page = Rect::new(0, 0, 200, 200);
        let mut st = Stack::with_rules(
            page,
            Layout {
                process: 4,
                spots: 1,
            },
            None,
            rules,
            &mut work,
        )
        .expect("stack");
        let bg = [40u8, 80, 120, 10, 200];
        let fg = [200u8, 10, 0, 90, 30];
        let src = |ink: &'static [u8], alpha, mode| Source {
            ink: Ink::Const(ink),
            alpha,
            shape: 255,
            mode,
            overprint: None,
        };
        for y in 0..200 {
            st.mark(
                y,
                0,
                200,
                &src(Box::leak(Box::new(bg)), 255, Mode::Normal),
                &mut work,
            )
            .expect("backdrop");
        }
        let g = |isolated, knockout| Params {
            isolated,
            knockout,
            alpha: 128,
            mode: Mode::Multiply,
        };
        st.push_group(page, g(false, false), None, &mut work)
            .expect("group");
        st.push_group(page, g(false, true), None, &mut work)
            .expect("knockout");
        st.mark(
            50,
            10,
            60,
            &src(Box::leak(Box::new(fg)), 100, Mode::Screen),
            &mut work,
        )
        .expect("object");
        st.pop_group(None, None, &mut work).expect("close");
        st.pop_group(None, None, &mut work).expect("close");
        let planes = st.finish(None, &mut work).expect("output");
        (planes, work)
    };
    let (a, wa) = run(Rules::GS);
    let (b, wb) = run(off(|r| r.lazy = false));
    assert_eq!(a, b, "plates");
    assert!(
        wa.peak < wb.peak && wa.pixels < wb.pixels,
        "lazy {wa:?}, full {wb:?}"
    );
    println!(
        "lazy backdrop: peak {} against {}, work {} against {}",
        wa.peak, wb.peak, wa.pixels, wb.pixels
    );
}
