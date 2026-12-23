//! Samples against Homebrew libopenjp2 arm64 (`jp2h.tsv`): on arm64 Z1, on the other CI targets Z2
//! (the FMA flags of `build.rs`).

use super::boxes::reference;
use super::{decode_fixture, describe, fixture_files};

#[test]
fn planes_match_homebrew_arm64() {
    let files = fixture_files();
    let mut mismatched = Vec::new();
    for (raw, name, expected) in reference() {
        let data = &files.iter().find(|(n, _)| *n == name).unwrap().1;
        let decoded = decode_fixture(data, raw).unwrap();
        // The colour fields are compared by boxes.rs; here only the components and samples.
        let ours: Vec<String> = describe(&name, &decoded, 0, &[])
            .split('\t')
            .skip(4)
            .map(str::to_string)
            .collect();
        let want: Vec<String> = expected.split('\t').skip(4).map(str::to_string).collect();
        if ours != want {
            mismatched.push(format!("{name} raw {raw}: {ours:?} ≠ {want:?}"));
        }
    }
    assert!(
        mismatched.is_empty(),
        "FMA flags {:?}:\n{}",
        crate::fma_flags(),
        mismatched.join("\n")
    );
}
