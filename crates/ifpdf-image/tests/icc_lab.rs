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
/// the header (the Lab range, each charged `P`), the rest find the counter short of `P`: the
/// pairs are [0 1] and wait for the colour conversion's answer; the 64 together charge no more than the counter.
#[test]
fn shared_profile_header_is_charged_to_the_page() {
    const P: usize = 256 << 10;
    const DOS: usize = 64;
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
            assert!(!opened.asks_numbers(), "open {i}");
            assert_eq!(before - work.left(), P, "open {i}: the header read charged");
        } else {
            assert_eq!(pairs, [(0.0, 1.0); 3], "open {i}");
            assert!(opened.asks_numbers(), "open {i}");
        }
    }
    assert!(
        work.left() < P,
        "the counter is spent below one profile: {}",
        work.left()
    );
}

/// The default `/Decode` of an ICCBased image with a `/Range` other than [0 1] per component
/// (ISO 32000-2 8.6.5.5, Table 65): [0 1], waiting for the answer of the colour conversion,
/// which alone knows whether the numbers are the profile's or those of the `/Alternate`; the Lab
/// range where the header names Lab data; a `/Range` of too few numbers is none. The two ways to
/// the pairs, of the space and of the opened image, agree.
#[test]
fn icc_range_waits_for_the_colour_conversion() {
    let header = |space: &[u8; 4]| {
        let mut profile = lab_profile(132);
        profile[16..20].copy_from_slice(space);
        profile
    };
    let wide = "/Range [0 255 0 255 0 255]";
    let unit = [(0.0f32, 1.0f32); 3];
    let own = [(0.0f32, 255.0f32); 3];
    let lab = ifpdf_content::LAB_RANGE;
    use ifpdf_content::IccNumbers::{Lab, Range, Unit};
    for (n, data, range, answer, asks, want) in [
        (3, b"RGB ", wide, Unit, true, &unit[..]),
        (3, b"RGB ", wide, Range, true, &own),
        (3, b"RGB ", wide, Lab, true, &lab),
        (1, b"GRAY", "/Range [0 0.5]", Unit, true, &unit[..1]),
        (3, b"Lab ", wide, Range, false, &lab),
        (3, b"RGB ", "/Range [0 1 0 1 0 1]", Range, false, &unit),
        (3, b"RGB ", "/Range [0 255]", Range, false, &unit),
    ] {
        let what = format!("{} {range} {answer:?}", String::from_utf8_lossy(data));
        let bytes = pdf(
            b"/Im Do",
            b"<</XObject <</Im 6 0 R>>>>",
            &[
                (
                    5,
                    stream(format!("/N {n} {range}").as_bytes(), &header(data)),
                ),
                (
                    6,
                    stream(
                        b"/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                          /ColorSpace [/ICCBased 5 0 R] /BitsPerComponent 8",
                        &[255; 3][..n],
                    ),
                ),
            ],
        );
        let doc = open(&bytes);
        let images = images(&doc);
        let mut work = Work::new(1 << 20);
        let space = images[0].space.as_deref().expect("a space");
        let mut default = ifpdf_image::default_decode(&doc, space, &mut work).expect("pairs");
        assert_eq!(default.asks(), asks, "{what}");
        if asks {
            assert_eq!(default.pairs(), &unit[..n], "{what}: before the answer");
        }
        default.answer(answer);
        assert_eq!(default.pairs(), want, "{what}");
        let mut opened =
            ifpdf_image::open(&doc, &images[0], None, &Limits::default(), &mut work).expect("open");
        assert_eq!(opened.asks_numbers(), asks, "{what}");
        opened.answer_numbers(answer);
        let pairs: Vec<(f32, f32)> = (0..n).filter_map(|c| opened.decode().pair(c)).collect();
        assert_eq!(pairs, want, "{what}: the opened image");
    }
}
