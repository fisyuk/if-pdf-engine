//! 16-bit model against gs (A3 of brief S1-30): the sets of step 0 — the answer of gs 10.08.0
//! (`psdcmyk16`, recipe `gsref`, `docs/tasks/S1-30/method/s130_sets.py`) — the expectation.
//!
//! - With [`Rules::GS`] (all gs rules and errors) — byte for byte on all rows.
//! - With [`Rules::GS`] the error count is zeros (the error branches are on, nothing to count).
//! - With [`Rules::ENGINE`] (without errors O1–O11, per the standard) differences only where the
//!   error count > 0, and each goes away if the errors of the kinds whose count > 0 are switched
//!   on.
//!
//! The eighth set — the probes of step 3 (`probes16.tsv`, `docs/tasks/S1-30/method/s130_probe.py`):
//! scenes of the analysis of divergences, the gs answer by the same recipe.

use ifpdf_blend::scene::{model_depth, parse};
use ifpdf_blend::{D16, GS_ERRORS, Rules};

const SETS: [(&str, &str, usize); 8] = [
    ("pairs16", include_str!("pairs16.tsv"), 6480),
    ("random16", include_str!("random16.tsv"), 12000),
    ("fast16", include_str!("fast16.tsv"), 1200),
    ("overprint16", include_str!("overprint16.tsv"), 1800),
    ("masks16", include_str!("masks16.tsv"), 408),
    ("ais16", include_str!("ais16.tsv"), 300),
    ("fine16", include_str!("fine16.tsv"), 2000),
    ("probes16", include_str!("probes16.tsv"), 1699),
];

/// Rows of a set: (variant, scene, expectation).
fn rows(text: &str) -> Vec<(&str, &str, Vec<u16>)> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let exp = f[4]
                .split_whitespace()
                .map(|v| v.parse().expect("number"))
                .collect();
            (f[2], f[3], exp)
        })
        .collect()
}

fn model(scene: &str, rules: &Rules) -> Result<(Vec<u16>, [u64; GS_ERRORS]), String> {
    let sc = parse(scene).map_err(|e| e.to_string())?;
    let (v, work) = model_depth::<D16>(&sc, rules).map_err(|e| e.to_string())?;
    Ok((v, work.gs_differs))
}

fn check(name: &str, text: &str, count: usize) {
    let mut bad = Vec::new();
    let all = rows(text);
    assert_eq!(all.len(), count, "{name}: rows");
    for (variant, scene, exp) in &all {
        match model(scene, &Rules::GS) {
            Ok((got, counts)) if &got == exp && counts == [0; GS_ERRORS] => {}
            Ok((got, counts)) if &got == exp => bad.push(format!(
                "{variant} {scene}: in the gs mode the count is {counts:?}"
            )),
            Ok((got, _)) => bad.push(format!("{variant} {scene}: модель {got:?}, gs {exp:?}")),
            Err(e) => bad.push(format!("{variant} {scene}: {e}")),
        }
    }
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(
        bad.is_empty(),
        "{name}: {} of {count} did not agree:\n{}",
        bad.len(),
        shown.join("\n")
    );
}

#[test]
fn pairs16() {
    let (n, t, c) = SETS[0];
    check(n, t, c);
}

#[test]
fn random16() {
    let (n, t, c) = SETS[1];
    check(n, t, c);
}

#[test]
fn fast16() {
    let (n, t, c) = SETS[2];
    check(n, t, c);
}

#[test]
fn overprint16() {
    let (n, t, c) = SETS[3];
    check(n, t, c);
}

#[test]
fn masks16() {
    let (n, t, c) = SETS[4];
    check(n, t, c);
}

#[test]
fn ais16() {
    let (n, t, c) = SETS[5];
    check(n, t, c);
}

#[test]
fn fine16() {
    let (n, t, c) = SETS[6];
    check(n, t, c);
}

#[test]
fn probes16() {
    let (n, t, c) = SETS[7];
    check(n, t, c);
}

/// Turns on the gs errors of kinds `kinds` (index i is O(i+1)) over [`Rules::ENGINE`]; index
/// [`GS_ERRORS`] — the gs rule of C8 (`luminosity_int`, S1-50 C8b).
fn with_errors(kinds: &[usize]) -> Rules {
    let mut r = Rules::ENGINE;
    for &k in kinds {
        match k {
            0 => r.gs_gray_buffer = true,
            1 => r.gs_mask_outside = true,
            2 => r.gs_matte = true,
            3 => r.gs_overprint_last = true,
            4 => r.gs_parent_shape = true,
            5 => r.gs_after_mask_ko = true,
            6 => r.gs_mask_skip = true,
            7 => r.gs_text_co = true,
            8 => r.gs_glyph_group = true,
            9 => r.gs_text_stroke_op = true,
            10 => r.gs_stroke_ca = true,
            11 => r.gs_image_co = true,
            12 => r.gs_softlight16 = true,
            k if k == GS_ERRORS + 1 => r.gs_ko_iso_zero = true,
            _ => r.luminosity_int = true,
        }
    }
    r
}

/// Work (`Rules::ENGINE`): a difference from gs only at a count of O1–O11 > 0; errors of the kinds
/// with a non-zero count, switched back on (and kinds whose count appeared after them), return the
/// gs answer. A 'kind — scenes' table.
#[test]
fn engine_differs_only_by_counted_errors() {
    let mut per_kind = [0usize; GS_ERRORS];
    let mut c8_scenes = 0;
    let mut differ = 0;
    let mut bad = Vec::new();
    let mut total = 0;
    for (name, text, _) in SETS {
        for (variant, scene, exp) in rows(text) {
            total += 1;
            let (got, counts, c8, ko_zero) = model_c8(scene, &Rules::ENGINE).expect("model");
            if got == exp {
                continue;
            }
            differ += 1;
            // S1-50 C8b: a C8 count > 0 also allows a difference; the gs rule of C8 goes back
            // on with the counted errors (index `GS_ERRORS` of `with_errors`), and
            // `ko_iso_zero > 0` turns `gs_ko_iso_zero` back on (index `GS_ERRORS + 1`).
            let mut kinds: Vec<usize> = (0..GS_ERRORS).filter(|&k| counts[k] > 0).collect();
            for &k in &kinds {
                per_kind[k] += 1;
            }
            if c8 > 0 {
                c8_scenes += 1;
                kinds.push(GS_ERRORS);
            }
            if ko_zero > 0 {
                kinds.push(GS_ERRORS + 1);
            }
            if kinds.is_empty() {
                bad.push(format!(
                    "{name} {variant} {scene}: a difference without a count"
                ));
                continue;
            }
            // One error can open another (cascade: O5 changes the shape, and a skip becomes
            // 'outside shape' — O7, `research/27` §21.4): we switch on the kinds whose count > 0
            // with those already on, up to a fixed point.
            let back = loop {
                let (back, more) = model(scene, &with_errors(&kinds)).expect("model");
                let fresh: Vec<usize> = (0..GS_ERRORS)
                    .filter(|&k| more[k] > 0 && !kinds.contains(&k))
                    .collect();
                if fresh.is_empty() {
                    break back;
                }
                kinds.extend(fresh);
            };
            if back != exp {
                bad.push(format!(
                    "{name} {variant} {scene}: with errors {kinds:?} {back:?}, gs {exp:?}"
                ));
            }
        }
    }
    println!(
        "ENGINE ≠ gs: {differ} of {total}; by kinds O1–O11 (scenes): {per_kind:?}; C8 count > 0: \
         {c8_scenes}"
    );
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(bad.is_empty(), "{}:\n{}", bad.len(), shown.join("\n"));
}

/// SoftLight scenes (brief S1-49, landing 1): §15 (`scenes.tsv`) and new ones — a spot colourant,
/// isolated and knockout group, `ca 0.5`. The same records are drawn by A3 (`ifpdf-render`,
/// `transparency.rs`, family 'SL').
pub const SOFTLIGHT_NEW: [&str; 6] = [
    "f(X); g[f(Z); I SoftLight]",
    "f(X); g[f(K½); f(Z, SoftLight); I]",
    "f(X); g[f(Z, ca 0.6); f(M, SoftLight); ¬I K]",
    "f(X); g[f(Z, ca 0.6); f(M, ca 0.5, SoftLight); I K]",
    "f(n[51 102 153 25 128 0]); f(n[230 60 90 30 204 0], SoftLight)",
    "f(X); g[f(Z); I ca 0.5 SoftLight]",
];

/// 16-bit SoftLight (brief S1-49, landing 1): normal operation differs from gs mode only at an O13
/// count > 0, and the gs rule O13 switched on over normal operation returns the gs-mode output; the
/// SoftLight scenes give no other kinds of errors.
#[test]
fn softlight16_differs_only_by_o13() {
    let scenes: Vec<&str> = include_str!("scenes.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains("SoftLight"))
        .filter_map(|l| l.split('\t').nth(1))
        .chain(SOFTLIGHT_NEW)
        .collect();
    assert_eq!(scenes.len(), 12);
    let mut differ = 0;
    for scene in scenes {
        let (gs, gs_counts) = model(scene, &Rules::GS).expect("model");
        let (own, counts) = model(scene, &Rules::ENGINE).expect("model");
        assert_eq!(gs_counts, [0; GS_ERRORS], "{scene}");
        let others: u64 = counts.iter().take(12).sum();
        assert_eq!(others, 0, "{scene}: {counts:?}");
        if own != gs {
            differ += 1;
            assert!(counts[12] > 0, "{scene}: a difference without an O13 count");
            let (back, _) = model(scene, &with_errors(&[12])).expect("model");
            assert_eq!(back, gs, "{scene}");
        }
        println!("{scene}: O13 {}, own {own:?}, gs {gs:?}", counts[12]);
    }
    assert!(
        differ > 0,
        "no SoftLight scene distinguishes the engine's work from gs"
    );
}

/// 16-bit model: the output, the gs error count and the Ts8 count (`Work::luminosity_differs`).
fn model_c8(scene: &str, rules: &Rules) -> Result<(Vec<u16>, [u64; GS_ERRORS], u64, u64), String> {
    let sc = parse(scene).map_err(|e| e.to_string())?;
    let (v, work) = model_depth::<D16>(&sc, rules).map_err(|e| e.to_string())?;
    Ok((
        v,
        work.gs_differs,
        work.luminosity_differs,
        work.ko_iso_zero,
    ))
}

/// T5 (b) Ts8a of brief S1-50-C8: operation with non-separable modes per ISO 32000-2 §11.3.5.3
/// (`luminosity_int` switched off) differs from the gs answer only at a count of O1–O13 > 0 or a
/// Ts8 count > 0. A 'set — scenes with a difference, with the Ts8 count' table.
#[test]
fn iso_differs_only_by_counted() {
    let iso = Rules {
        luminosity_int: false,
        ..Rules::ENGINE
    };
    let mut bad = Vec::new();
    let mut counted_all = 0;
    for (name, text, _) in SETS {
        let (mut differ, mut counted, mut n) = (0, 0, 0);
        for (variant, scene, exp) in rows(text) {
            n += 1;
            let (got, counts, c8, ko_zero) = model_c8(scene, &iso).expect("model");
            if c8 > 0 {
                counted += 1;
            }
            if got == exp {
                continue;
            }
            differ += 1;
            if counts == [0; GS_ERRORS] && c8 == 0 && ko_zero == 0 {
                bad.push(format!(
                    "{name} {variant} {scene}: a difference without a count"
                ));
            }
        }
        println!("{name}: scenes {n}, ISO ≠ gs {differ}, Ts8 count > 0 {counted}");
        counted_all += counted;
    }
    assert!(counted_all > 0, "no scene with a Ts8 count");
    let shown: Vec<_> = bad.iter().take(12).cloned().collect();
    assert!(bad.is_empty(), "{}:\n{}", bad.len(), shown.join("\n"));
}
