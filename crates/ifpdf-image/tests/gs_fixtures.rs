//! Comparison with the gs 10.08.0 output: the sizes and samples of the downsampling against the
//! fixtures `tests/fixtures/downsample/` (always); the fixtures against a live gs, if `gsref`
//! found a reference build (otherwise a skip with a message). The inputs and the format are in
//! `examples/gs_fixtures.rs` (the `synth` module).

#[allow(dead_code)]
#[path = "../examples/gs_fixtures.rs"]
mod example;

use example::synth::{self, Fixture};
use ifpdf_image::Limits;
use ifpdf_image::resample::{Kind, Resampler, plan, ppi};

fn fixtures() -> Vec<(String, Fixture)> {
    let mut out: Vec<(String, Fixture)> = std::fs::read_dir(synth::folder())
        .expect("fixture folder")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".fix") && !name.starts_with("dct_"))
        .map(|name| {
            let bytes = std::fs::read(synth::folder().join(&name)).expect("fixture");
            (name, Fixture::parse(&bytes).expect("fixture header"))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn kind(name: &str) -> Kind {
    match name {
        "Subsample" => Kind::Subsample,
        "Average" => Kind::Average,
        _ => Kind::Bicubic,
    }
}

/// Our result for a fixture case: size and samples.
fn ours(fixture: &Fixture) -> (u32, u32, Vec<u8>) {
    let case: Vec<&str> = fixture.field("случай").expect("case").split(' ').collect();
    let input = synth::input(case[0]).expect("input");
    assert_eq!(
        Some(input.sha256().as_str()),
        fixture.field("вход sha256"),
        "input {} is not the fixture's one",
        case[0]
    );
    let side: f64 = case[1].parse().expect("side");
    let threshold: f64 = case[3].parse().expect("threshold");
    let (w, h) = (input.width, input.height);
    let size = plan(
        w,
        h,
        ppi(synth::matrix(side), w, h),
        72.0,
        threshold,
        kind(case[2]),
    )
    .expect("is downsampled");
    let n = input.space.components();
    let mut resampler =
        Resampler::new(w, h, n, 8, &size, None, &Limits::default()).expect("filter");
    let mut out = Vec::new();
    for row in input.pixels.chunks(w as usize * usize::from(n)) {
        resampler
            .push(row, &mut |_, r| out.extend_from_slice(r))
            .expect("row");
    }
    resampler.finish().expect("all rows");
    let (ow, oh, _) = resampler.output();
    (ow, oh, out)
}

/// The sizes are as in gs on all cases; the samples: Subsample, Average and Bicubic byte for
/// byte.
#[test]
fn downsample_matches_gs() {
    let all = fixtures();
    assert!(all.len() >= 60, "fixtures {}", all.len());
    let mut worst = 0u8;
    for (name, fixture) in &all {
        let out: Vec<u32> = fixture
            .field("выход")
            .expect("output")
            .split(' ')
            .take(4)
            .map(|v| v.parse().expect("number"))
            .collect();
        let (w, h, samples) = ours(fixture);
        assert_eq!((w, h), (out[0], out[1]), "{name}: size");
        assert_eq!(samples.len(), fixture.data.len(), "{name}: length");
        let delta = samples
            .iter()
            .zip(&fixture.data)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        worst = worst.max(delta);
        assert_eq!(delta, 0, "{name}: largest |Δ| {delta}");
    }
    println!("fixtures {}, largest |Δ| {worst}", all.len());
}

/// The fixtures are the same output as the live gs 10.08.0 gives now (if gs is found): the
/// downsampling sampling, all DCT and the filter choice (`auto.txt`, `auto_low.txt`).
#[test]
fn fixtures_match_live_gs() {
    let gs = match synth::reference_gs() {
        Ok(gs) => gs,
        Err(error) => {
            println!(
                "live comparison skipped: the reference gs was not found or is the wrong one: {error}"
            );
            return;
        }
    };
    let dir = std::env::temp_dir().join(format!("s156-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    // Sampling: one case per type and per non-integer f, a check that the fixtures are not stale.
    for case in synth::cases().iter().step_by(7) {
        let fresh = synth::downsample(&gs, &dir, case).expect("gs");
        let stored = std::fs::read(synth::folder().join(case.file())).expect("fixture");
        assert_eq!(
            Fixture::parse(&stored).as_ref(),
            Some(&fresh),
            "{}",
            case.file()
        );
    }
    for name in synth::DCT {
        let fresh = synth::dct(&gs, &dir, name).expect("gs");
        let stored =
            std::fs::read(synth::folder().join(format!("dct_{name}.fix"))).expect("fixture");
        assert_eq!(Fixture::parse(&stored).as_ref(), Some(&fresh), "dct_{name}");
    }
    let auto = std::fs::read_to_string(synth::folder().join("auto.txt")).expect("auto.txt");
    for name in synth::AUTO {
        let fresh = synth::auto(&gs, &dir, name).expect("gs");
        assert!(auto.lines().any(|l| l == fresh), "auto.txt: {fresh}");
    }
    let low = std::fs::read_to_string(synth::folder().join("auto_low.txt")).expect("auto_low.txt");
    for name in synth::AUTO_LOW {
        let fresh = synth::auto_low(&gs, &dir, name).expect("gs");
        assert!(low.lines().any(|l| l == fresh), "auto_low.txt: {fresh}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
