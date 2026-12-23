//! A4 and A6 in one test: the facade output for each A4 case is checked against Homebrew LittleCMS
//! (macOS) and the reference hash of `tests/golden.txt` (all OSes). The hashes are the output of
//! the reference library: the file is written only from a run with a check against Homebrew,
//! `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-icc golden`.

use std::fs;
use std::path::Path;

use super::{FLAG_SETS, INTENTS, PAIRS, input, options, run};
use crate::vendor_check::{homebrew_ready, sha256_hex};
use crate::{Limits, Precalc};

fn golden_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden.txt")
}

fn le_bytes(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[cfg(target_os = "macos")]
mod reference {
    use super::super::{Pair, Prof, fixture};
    use crate::ffi::homebrew::{self, Lcms};
    use crate::{Model, Options, Precalc};

    pub(super) struct Reference {
        lcms: Lcms,
    }

    fn format(model: Model) -> u32 {
        match model {
            Model::Gray => homebrew::TYPE_GRAY_16,
            Model::Rgb => homebrew::TYPE_RGB_16,
            Model::Cmyk => homebrew::TYPE_CMYK_16,
            Model::Lab => homebrew::TYPE_LAB_16,
        }
    }

    impl Reference {
        pub(super) fn open() -> Self {
            Reference { lcms: Lcms::open() }
        }

        pub(super) fn run(&self, pair: &Pair, options: &Options, input: &[u16]) -> Vec<u16> {
            let src_bytes;
            let dst_bytes;
            let src = match pair.src {
                Prof::File(name) => {
                    src_bytes = fixture(name);
                    homebrew::Profile::Bytes(&src_bytes)
                }
                Prof::Lab => homebrew::Profile::LabD50,
            };
            let dst = match pair.dst {
                Prof::File(name) => {
                    dst_bytes = fixture(name);
                    homebrew::Profile::Bytes(&dst_bytes)
                }
                Prof::Lab => homebrew::Profile::LabD50,
            };
            let mut flags = 0;
            if options.precalc == Precalc::High {
                flags |= homebrew::FLAGS_HIGHRESPRECALC;
            }
            if options.black_point_compensation {
                flags |= homebrew::FLAGS_BLACKPOINTCOMPENSATION;
            }
            let intent = match options.intent {
                crate::Intent::Perceptual => 0,
                crate::Intent::RelativeColorimetric => 1,
                crate::Intent::Saturation => 2,
                crate::Intent::AbsoluteColorimetric => 3,
            };
            self.lcms.transform(
                src,
                format(pair.src_model),
                dst,
                format(pair.dst_model),
                intent,
                flags,
                input,
                pair.src_model.channels(),
                pair.dst_model.channels(),
            )
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod reference {
    use super::super::Pair;
    use crate::Options;

    pub(super) struct Reference;

    impl Reference {
        pub(super) fn open() -> Self {
            unreachable!("the Homebrew reference — macOS only")
        }

        pub(super) fn run(&self, _: &Pair, _: &Options, _: &[u16]) -> Vec<u16> {
            unreachable!("the Homebrew reference — macOS only")
        }
    }
}

fn flags_name((precalc, bpc): (Precalc, bool)) -> String {
    let base = match precalc {
        Precalc::High => "high",
        Precalc::Default => "default",
        Precalc::Off => "off",
    };
    if bpc {
        format!("{base}-bpc")
    } else {
        base.to_string()
    }
}

#[test]
fn golden() {
    let write = std::env::var_os("PDFE_GOLDEN_WRITE").is_some_and(|v| v == "1");
    let homebrew = homebrew_ready("golden");
    assert!(
        !write || homebrew,
        "PDFE_GOLDEN_WRITE=1 — only from a run with a check against Homebrew on macOS"
    );
    let reference = homebrew.then(reference::Reference::open);
    let expected: Vec<(String, String)> = if write {
        Vec::new()
    } else {
        let text = fs::read_to_string(golden_path()).unwrap();
        text.lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (case, sum) = l.split_once(' ').unwrap();
                (case.to_string(), sum.to_string())
            })
            .collect()
    };

    let mut lines = Vec::new();
    let mut differences = Vec::new();
    let mut checked = 0usize;
    for pair in &PAIRS {
        let data = input(pair.src_model);
        for (i, intent) in INTENTS.iter().enumerate() {
            for flags in FLAG_SETS {
                let case = format!("{}-i{i}-{}", pair.name, flags_name(flags));
                let opts = options(*intent, flags);
                let ours = run(pair, &opts, &Limits::default(), &data);
                if let Some(reference) = &reference {
                    let theirs = reference.run(pair, &opts, &data);
                    checked += 1;
                    if ours != theirs {
                        let diff = ours.iter().zip(&theirs).filter(|(a, b)| a != b).count();
                        let max = ours
                            .iter()
                            .zip(&theirs)
                            .map(|(a, b)| a.abs_diff(*b))
                            .max()
                            .unwrap_or(0);
                        differences.push(format!(
                            "{case}: {diff} values of {} differ from Homebrew, the largest deviation {max}",
                            ours.len()
                        ));
                    }
                }
                lines.push((case, sha256_hex(&le_bytes(&ours))));
            }
        }
    }
    if reference.is_some() {
        eprintln!("golden: checked against LittleCMS Homebrew — {checked} cases");
    }
    assert!(
        differences.is_empty(),
        "the facade and Homebrew diverge:\n{}",
        differences.join("\n")
    );

    if write {
        let mut text = String::from(
            "# Эталонные хеши: SHA-256 выхода (u16, little-endian) по случаям A4.\n\
             # Пишет только `PDFE_GOLDEN_WRITE=1 cargo test -p ifpdf-icc golden` на macOS после\n\
             # сверки с LittleCMS Homebrew; ручная правка запрещена.\n",
        );
        for (case, sum) in &lines {
            text.push_str(&format!("{case} {sum}\n"));
        }
        fs::write(golden_path(), text).unwrap();
        eprintln!(
            "golden: written {} cases to {}",
            lines.len(),
            golden_path().display()
        );
        return;
    }
    let mismatched: Vec<String> = lines
        .iter()
        .zip(&expected)
        .filter(|(a, b)| a != b)
        .map(|((case, sum), (exp_case, exp_sum))| {
            format!("{case} {sum} — in golden.txt {exp_case} {exp_sum}")
        })
        .collect();
    assert_eq!(
        lines.len(),
        expected.len(),
        "the number of cases against golden.txt"
    );
    assert!(
        mismatched.is_empty(),
        "the hashes are not equal to the reference ones:\n{}",
        mismatched.join("\n")
    );
}
