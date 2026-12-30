//! A7 `ifpdf-icc`: robustness and budgets. No panic and no process crash; the result — `Ok` or
//! `Err`. The test with an RSS peak is `#[ignore]`: it is run one at a time on the `--release`
//! binary under `/usr/bin/time -l`.
//!
//! Catches: a panic, a process crash or a wrong error kind on hostile profiles, inputs and memory
//! budgets; axes: the budget (1…64 KiB) — the shim reserve and the refusal path of profile
//! reading and transform creation; profile bytes (prefixes, replacements) — the reader; buffer
//! lengths — the usage checks of `apply`.

use super::made::Inks;
use super::{FLAG_SETS, FOGRA39, PAIRS, SRGB, XorShift, fixture, input, profile, run};
use crate::{ErrorKind, Intent, Limits, Model, Options, Precalc, Profile, Transform};

const DEFAULT_NO_BPC: Options = Options {
    intent: Intent::RelativeColorimetric,
    black_point_compensation: false,
    precalc: Precalc::Default,
};

/// A profile (if it opened) → a transform → `apply` on a small input.
fn exercise(bytes: &[u8], model: Model, dst: &Profile, dst_model: Model) -> bool {
    let limits = Limits::default();
    let Ok(p) = Profile::from_bytes(bytes, &limits) else {
        return false;
    };
    let Ok(t) = Transform::new(&p, model, dst, dst_model, &DEFAULT_NO_BPC, &limits) else {
        return false;
    };
    let data: Vec<u16> = (0..256 * model.channels())
        .map(|i| (i * 257 % 65536) as u16)
        .collect();
    let mut out = vec![0u16; 256 * dst_model.channels()];
    t.apply(&data, &mut out).unwrap();
    true
}

/// The options of the direct link of `ifpdf-preview`: only compensation reads B2A0.
const DIRECT: Options = Options {
    intent: Intent::RelativeColorimetric,
    black_point_compensation: true,
    precalc: Precalc::Off,
};

/// [`exercise`] of a profile of inks, by [`Transform::from_inks`].
fn exercise_inks(bytes: &[u8], dst: &Profile) -> bool {
    let limits = Limits::default();
    let Ok(p) = Profile::from_bytes(bytes, &limits) else {
        return false;
    };
    let Ok(t) = Transform::from_inks(&p, dst, Model::Rgb, &DIRECT, &limits) else {
        return false;
    };
    let channels = p.channels().map_or(0, usize::from);
    let data: Vec<u16> = (0..256 * channels)
        .map(|i| (i * 257 % 65536) as u16)
        .collect();
    let mut out = vec![0u16; 256 * 3];
    t.apply(&data, &mut out).unwrap();
    true
}

#[test]
fn every_prefix_is_ok_or_err() {
    let lab = Profile::lab_d50();
    for (name, model) in [("sGrey-v4.icc", Model::Gray), ("sRGB.icc", Model::Rgb)] {
        let bytes = fixture(name);
        let mut built = 0;
        for len in 0..bytes.len() {
            built += usize::from(exercise(&bytes[..len], model, &lab, Model::Lab));
        }
        eprintln!(
            "every_prefix_is_ok_or_err: {name} — {built} of {} prefixes gave a transform",
            bytes.len()
        );
    }
}

#[test]
fn byte_replacements_do_not_crash() {
    let files = [
        (fixture("sGrey-v4.icc"), Model::Gray),
        (fixture("sRGB.icc"), Model::Rgb),
    ];
    let inks = Inks::new(7).bytes();
    let (fogra, srgb) = (profile(FOGRA39), profile(SRGB));
    let built = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for worker in 0..8u64 {
            let (files, inks, built) = (&files, &inks, &built);
            let (fogra, srgb) = (&fogra, &srgb);
            s.spawn(move || {
                let mut rng = XorShift(0x1CC0_BADD_A7A0_0000 + worker);
                for i in 0..375 {
                    let file = files.get(i % 3);
                    let mut bytes = file.map_or(inks, |(bytes, _)| bytes).clone();
                    let at = (rng.next() % bytes.len() as u64) as usize;
                    bytes[at] = (rng.next() >> 56) as u8;
                    if match file {
                        Some((_, model)) => exercise(&bytes, *model, fogra, Model::Cmyk),
                        None => exercise_inks(&bytes, srgb),
                    } {
                        built.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            });
        }
    });
    eprintln!(
        "byte_replacements_do_not_crash: 3000 replacements, transforms {}",
        built.into_inner()
    );
}

/// The profiles are dropped right after `Transform::new`, before `apply` and `drop`: the outputs
/// equal the outputs with live profiles (R1; the rollback — the old scheme).
#[test]
fn profiles_dropped_after_new() {
    for pair in &PAIRS {
        let data = input(pair.src_model);
        for flags in FLAG_SETS {
            let options = Options {
                intent: Intent::RelativeColorimetric,
                black_point_compensation: flags.1,
                precalc: flags.0,
            };
            let limits = Limits::default();
            let t = {
                let src = profile(pair.src);
                let dst = profile(pair.dst);
                Transform::new(
                    &src,
                    pair.src_model,
                    &dst,
                    pair.dst_model,
                    &options,
                    &limits,
                )
                .unwrap()
            };
            let mut out =
                vec![0u16; data.len() / pair.src_model.channels() * pair.dst_model.channels()];
            t.apply(&data, &mut out).unwrap();
            drop(t);
            assert_eq!(
                out,
                run(pair, &options, &limits, &data),
                "{} {flags:?}",
                pair.name
            );
        }
    }
}

/// FOGRA39→Lab D50 at 1 MiB: the profile copy (1,052,608 bytes) lies in the transform context —
/// `Limit`.
#[test]
fn profile_copy_counts_in_transform_budget() {
    let limits = Limits {
        max_memory: 1 << 20,
        ..Limits::default()
    };
    let fogra = Profile::from_bytes(&fixture("ISOcoated_v2_bas.ICC"), &Limits::default()).unwrap();
    let options = Options {
        precalc: Precalc::Default,
        black_point_compensation: false,
        ..Options::default()
    };
    let err = Transform::new(
        &fogra,
        Model::Cmyk,
        &Profile::lab_d50(),
        Model::Lab,
        &options,
        &limits,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
}

/// An ICC v2 profile `prtr` CMYK→Lab with one tag A2B0 of type `mft2` (lut16): 4 inputs, 3 outputs,
/// the grid `grid`; the input tables (2 values each) are present, the CLUT and the output tables
/// are not (Z6).
fn empty_lut16_profile(grid: u8) -> Vec<u8> {
    let mut tag = Vec::new();
    tag.extend_from_slice(b"mft2");
    tag.extend_from_slice(&[0; 4]);
    tag.extend_from_slice(&[4, 3, grid, 0]);
    for i in 0..9 {
        let v: u32 = if i % 4 == 0 { 0x0001_0000 } else { 0 };
        tag.extend_from_slice(&v.to_be_bytes());
    }
    tag.extend_from_slice(&2u16.to_be_bytes());
    tag.extend_from_slice(&2u16.to_be_bytes());
    for _ in 0..4 {
        tag.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
    }
    let offset = 128 + 4 + 12;
    let size = offset + tag.len();
    let mut p = vec![0u8; 128];
    p[0..4].copy_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
    p[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes());
    p[12..16].copy_from_slice(b"prtr");
    p[16..20].copy_from_slice(b"CMYK");
    p[20..24].copy_from_slice(b"Lab ");
    p[36..40].copy_from_slice(b"acsp");
    // The D50 illuminant in s15Fixed16: 0.9642; 1.0; 0.8249.
    p[68..72].copy_from_slice(&0x0000_F6D6u32.to_be_bytes());
    p[72..76].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    p[76..80].copy_from_slice(&0x0000_D32Du32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(b"A2B0");
    p.extend_from_slice(&u32::try_from(offset).unwrap().to_be_bytes());
    p.extend_from_slice(&u32::try_from(tag.len()).unwrap().to_be_bytes());
    p.extend_from_slice(&tag);
    p
}

/// `lut16` with grid 85 without data (the CLUT is declared as 313 MB): `Err`, the RSS peak < 64 MB.
#[test]
#[ignore = "RSS peak: the --release binary under /usr/bin/time -l"]
fn bomb_lut16_without_data_is_err() {
    let bytes = empty_lut16_profile(85);
    let lab = Profile::lab_d50();
    let result = Profile::from_bytes(&bytes, &Limits::default()).and_then(|p| {
        Transform::new(
            &p,
            Model::Cmyk,
            &lab,
            Model::Lab,
            &DEFAULT_NO_BPC,
            &Limits::default(),
        )
    });
    let err = result.unwrap_err();
    eprintln!("bomb_lut16_without_data_is_err: {err}");
}

/// FOGRA39→FOGRA39 `High`: at 1 MiB — `Limit`, at the default budget — `Ok`.
#[test]
fn transform_budget_limits_creation() {
    let fogra = profile(FOGRA39);
    let options = Options {
        black_point_compensation: false,
        ..Options::default()
    };
    let small = Limits {
        max_memory: 1 << 20,
        ..Limits::default()
    };
    let err =
        Transform::new(&fogra, Model::Cmyk, &fogra, Model::Cmyk, &options, &small).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    Transform::new(
        &fogra,
        Model::Cmyk,
        &fogra,
        Model::Cmyk,
        &options,
        &Limits::default(),
    )
    .unwrap();
}

/// FOGRA39→FOGRA39 `High`+BPC at 4 MiB: the plugin refused, while lcms2 built a transform with
/// another output (Z9) — the facade answers `Limit`.
#[test]
fn refused_allocation_is_limit_even_if_built() {
    let fogra = profile(FOGRA39);
    let options = Options::default();
    let limits = Limits {
        max_memory: 4 << 20,
        ..Limits::default()
    };
    match Transform::new(&fogra, Model::Cmyk, &fogra, Model::Cmyk, &options, &limits) {
        Err(e) => assert_eq!(e.kind, ErrorKind::Limit, "{e}"),
        Ok(t) => {
            let pair = &PAIRS[2];
            let data = input(Model::Cmyk);
            let mut out = vec![0u16; data.len()];
            t.apply(&data, &mut out).unwrap();
            let full = run(pair, &options, &Limits::default(), &data);
            panic!(
                "Ok instead of Limit; the output {} the output at the default budget",
                if out == full {
                    "equals"
                } else {
                    "does not equal"
                }
            );
        }
    }
}

/// `Transform::memory()` = m: m ≤ the budget; for FOGRA39→FOGRA39 `High` m is no less than the CLUT
/// 23⁴·4·2 = 2,238,728 bytes (Z9); with the budget m − 1 — `Limit`.
#[test]
fn transform_memory_is_live_pool() {
    let limits = Limits::default();
    let options = Options::default();
    for pair in &PAIRS {
        let src = profile(pair.src);
        let dst = profile(pair.dst);
        let t = Transform::new(
            &src,
            pair.src_model,
            &dst,
            pair.dst_model,
            &options,
            &limits,
        )
        .unwrap();
        let m = t.memory();
        assert!(m > 0 && m <= limits.max_memory, "{}: {m}", pair.name);
        if pair.name == "fogra39-fogra39" {
            assert!(m >= 23usize.pow(4) * 4 * 2, "{}: {m}", pair.name);
        }
        let tight = Limits {
            max_memory: m - 1,
            ..limits
        };
        let err = Transform::new(&src, pair.src_model, &dst, pair.dst_model, &options, &tight)
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit, "{}: {err}", pair.name);
        eprintln!("transform_memory_is_live_pool: {} — {m} bytes", pair.name);
    }
}

#[test]
fn long_profile_is_limit_before_lcms() {
    let limits = Limits {
        max_profile_bytes: 1000,
        ..Limits::default()
    };
    let err = Profile::from_bytes(&fixture("sRGB.icc"), &limits).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Limit, "{err}");
    assert!(err.message.contains("exceeds the limit"), "{err}");
}

#[test]
fn bad_calls_are_usage() {
    let zero = Limits {
        max_memory: 0,
        ..Limits::default()
    };
    let srgb = fixture("sRGB.icc");
    assert_eq!(
        Profile::from_bytes(&srgb, &zero).unwrap_err().kind,
        ErrorKind::Usage
    );
    let p = profile(SRGB);
    let lab = Profile::lab_d50();
    let options = Options::default();
    let err = Transform::new(&p, Model::Rgb, &lab, Model::Lab, &options, &zero).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Usage);
    // The model disagrees with the profile: cmsERROR_COLORSPACE_CHECK.
    let err = Transform::new(
        &p,
        Model::Cmyk,
        &lab,
        Model::Lab,
        &options,
        &Limits::default(),
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Usage, "{err}");
    // The buffer lengths.
    let t = Transform::new(
        &p,
        Model::Rgb,
        &lab,
        Model::Lab,
        &options,
        &Limits::default(),
    )
    .unwrap();
    let mut out = vec![0u16; 6];
    assert_eq!(
        t.apply(&[0; 5], &mut out).unwrap_err().kind,
        ErrorKind::Usage
    );
    assert_eq!(
        t.apply(&[0; 9], &mut out).unwrap_err().kind,
        ErrorKind::Usage
    );
    t.apply(&[0; 6], &mut out).unwrap();
}

/// Five to seven inks alone, and whole pixels of them.
#[test]
fn bad_calls_of_inks_are_usage() {
    let limits = Limits::default();
    let srgb = profile(SRGB);
    let link = |p: &Profile| Transform::from_inks(p, &srgb, Model::Rgb, &DIRECT, &limits);
    let mut eight = Inks::new(7);
    eight.space = *b"8CLR";
    let eight = Profile::from_bytes(&eight.bytes(), &limits).unwrap();
    for p in [&profile(FOGRA39), &eight] {
        assert_eq!(link(p).unwrap_err().kind, ErrorKind::Usage, "{p:?}");
    }
    let seven = Profile::from_bytes(&Inks::new(7).bytes(), &limits).unwrap();
    let t = link(&seven).unwrap();
    let mut out = [0; 6];
    for wrong in [13, 15, 21] {
        let err = t.apply(&vec![0; wrong], &mut out).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Usage, "{wrong} words");
    }
    t.apply(&[0; 14], &mut out).unwrap();
}

/// At a small budget lcms2 2.19.1 gets `NULL` in allocations without a check (`cmserr.c:592`,
/// `cmslut.c:352`) and crashed (SIGSEGV at 3,979 and 38,362 bytes). The plugin reserve for small
/// requests closes these places: at each budget of the set the result is `Ok` or `Limit`.
///
///
/// The set. The shim serves a request up to 4 KiB from a 1 MiB reserve after the budget is spent
/// (`csrc/shim.c`), so only a large request or one past the reserve can come back `NULL`. In a
/// debug build — the count of every test run (`full.sh` and CI test in debug): every 8th budget
/// of 1…64 KiB (a refusal whose budget interval is at least 8 wide is met; a wrong error kind on
/// a wide window), the two crash budgets ±1 (the reserve) and 500 budgets from a fixed seed. In
/// release — every budget, run only by hand: `cargo test --release -p ifpdf-icc --lib -- --exact
/// tests::robust::small_budgets_are_ok_or_limit`.
///
///
fn small_budgets() -> Vec<usize> {
    const TOP: usize = 64 << 10;
    if !cfg!(debug_assertions) {
        return (1..=TOP).collect();
    }
    let mut set: std::collections::BTreeSet<usize> = (1..=TOP).step_by(8).collect();
    set.extend((3_978..=3_980).chain(38_361..=38_363));
    let mut rng = XorShift(0x5181_0b60);
    for _ in 0..500 {
        set.insert(1 + (rng.next() % TOP as u64) as usize);
    }
    set.into_iter().collect()
}

#[test]
fn small_budgets_are_ok_or_limit() {
    const WORKERS: usize = 8;
    let budgets = small_budgets();
    let srgb = fixture("sRGB.icc");
    let src = profile(SRGB);
    let lab = Profile::lab_d50();
    let option_sets = [Options::default(), DEFAULT_NO_BPC];
    let counts = std::sync::Mutex::new([0usize; 3]);
    std::thread::scope(|s| {
        for worker in 0..WORKERS {
            let (srgb, src, lab, option_sets, counts, budgets) =
                (&srgb, &src, &lab, &option_sets, &counts, &budgets);
            s.spawn(move || {
                let mut local = [0usize; 3];
                for &budget in budgets.iter().skip(worker).step_by(WORKERS) {
                    let limits = Limits {
                        max_memory: budget,
                        ..Limits::default()
                    };
                    match Profile::from_bytes(srgb, &limits) {
                        Ok(_) => local[0] += 1,
                        Err(e) => assert_eq!(e.kind, ErrorKind::Limit, "from_bytes, {budget}: {e}"),
                    }
                    for options in option_sets {
                        match Transform::new(src, Model::Rgb, lab, Model::Lab, options, &limits) {
                            Ok(_) => local[1] += 1,
                            Err(e) => {
                                assert_eq!(
                                    e.kind,
                                    ErrorKind::Limit,
                                    "sRGB → Lab D50, {budget}: {e}"
                                );
                                local[2] += 1;
                            }
                        }
                    }
                }
                let mut all = counts.lock().unwrap();
                for (a, l) in all.iter_mut().zip(local) {
                    *a += l;
                }
            });
        }
    });
    let [profiles, built, refused] = *counts.lock().unwrap();
    eprintln!(
        "small_budgets_are_ok_or_limit: the profile opened at {profiles} budgets of {}; transforms {built}, Limit refusals {refused}",
        budgets.len()
    );
}
