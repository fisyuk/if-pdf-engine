//! The default `/Decode` of an ICCBased Lab image: the header read of its profile is charged
//! to the page's decompression counter, so many images sharing one profile decode no more of
//! it in total than the counter holds.
mod common;

use common::*;
use ifpdf_image::Limits;
use ifpdf_model::filter::Work;

/// A profile of `size` bytes whose header names the `Lab ` data colour space (ICC.1:2022 §7.2:
/// the size at bytes 0–3, the data colour space at 16–19, `acsp` at 36–39), zeros past it.
fn lab_profile(size: usize) -> Vec<u8> {
    let mut profile = vec![0u8; size];
    profile[..4].copy_from_slice(&(size as u32).to_be_bytes());
    profile[16..20].copy_from_slice(b"Lab ");
    profile[36..40].copy_from_slice(b"acsp");
    profile
}

/// 64 `Do` of one 1 × 1 ICCBased `/N 3` image without `/Decode`, its Flate profile of `P` bytes
/// with a `/Range` narrower than Lab, opened with one counter of 10.5 `P`: the first 10 opens read
/// the header (the Lab range, each charged `P`), the rest find the counter short of `P` and read
/// the `/Range` as written; the 64 together charge no more than the counter.
#[test]
fn shared_profile_header_is_charged_to_the_page() {
    const P: usize = 256 << 10;
    const DOS: usize = 64;
    let narrow = [(0.0f32, 50.0f32), (-20.0, 20.0), (-20.0, 20.0)];
    let content = "/Im Do ".repeat(DOS);
    let bytes = pdf(
        content.as_bytes(),
        b"<</XObject <</Im 6 0 R>>>>",
        &[
            (
                5,
                stream(
                    b"/N 3 /Range [0 50 -20 20 -20 20] /Filter /FlateDecode",
                    &zlib(&lab_profile(P)),
                ),
            ),
            (
                6,
                stream(
                    b"/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                      /ColorSpace [/ICCBased 5 0 R] /BitsPerComponent 8",
                    &[255, 0, 255],
                ),
            ),
        ],
    );
    let doc = open(&bytes);
    let images = images(&doc);
    assert_eq!(images.len(), DOS);
    let whole = 10 * P + P / 2;
    let mut work = Work::new(whole);
    for (i, image) in images.iter().enumerate() {
        let before = work.left();
        let opened = ifpdf_image::open(&doc, image, None, &Limits::default(), &mut work)
            .unwrap_or_else(|e| panic!("open {i}: {e:?}"));
        let pairs: Vec<(f32, f32)> = (0..3).filter_map(|c| opened.decode().pair(c)).collect();
        if i < whole / P {
            assert_eq!(pairs, ifpdf_content::LAB_RANGE.to_vec(), "open {i}");
            assert_eq!(before - work.left(), P, "open {i}: the header read charged");
        } else {
            assert_eq!(pairs, narrow.to_vec(), "open {i}");
        }
    }
    assert!(
        work.left() < P,
        "the counter is spent below one profile: {}",
        work.left()
    );
}
