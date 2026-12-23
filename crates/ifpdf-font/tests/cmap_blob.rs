//! The blob of predefined CMaps of `ifpdf-content`: file sums, size threshold, licence. Here, not
//! in `ifpdf-content`: this crate already has SHA-256 (`sha2`), while `ifpdf-content` has no new
//! dependencies.
use ifpdf_content::cmap::{blob, compressed, index};
use sha2::{Digest, Sha256};

/// The R11 threshold: 694 571 × 1.1 (release 20171205).
const LIMIT: usize = 764_028;

#[test]
fn files_match_index() {
    let blob = blob().unwrap();
    let mut end = 0;
    let mut count = 0;
    for (name, at, len, sum) in index() {
        assert_eq!(at, end, "{name}: files in a row");
        let digest = Sha256::digest(&blob[at..at + len]);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, sum, "{name}");
        end = at + len;
        count += 1;
    }
    assert_eq!((count, end, blob.len()), (141, 5_958_510, 5_958_510));
}

#[test]
fn size_and_license() {
    assert!(compressed().len() <= LIMIT, "{}", compressed().len());
    let license = include_str!("../../ifpdf-content/cmaps/LICENSE.txt");
    assert!(license.contains("Redistributions in binary form must reproduce"));
    let upstream = include_str!("../../ifpdf-content/cmaps/UPSTREAM");
    assert!(upstream.contains("727f4119d16016d34dca031cb9bff81c98396ea7"));
    assert!(upstream.contains("8a0b5309f9291005184475f59ef9f3c287f3ba78fa2da34b392b7aa74f7f92a8"));
    // The Adobe copyright — in the header of every blob file (the release's LICENSE.txt does not
    // hold it).
    let blob = blob().unwrap();
    for (name, at, len, _) in index() {
        let head = &blob[at..at + len.min(2048)];
        assert!(
            head.windows(9).any(|w| w == b"Copyright"),
            "{name}: no copyright line"
        );
    }
}
