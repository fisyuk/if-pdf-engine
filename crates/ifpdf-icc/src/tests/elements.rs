//! The price of a tag of processing elements (ICC.1:2022, 10.16), asked at the opening.

use super::{fixture, options};
use crate::{ErrorKind, Intent, Limits, Model, Precalc, Profile, Transform};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// An element: signature, reserved, channels in and out, then `rest`.
fn element(kind: &[u8; 4], (inputs, outputs): (u16, u16), rest: &[u8]) -> Vec<u8> {
    let mut out = [&kind[..], &[0; 4]].concat();
    out.extend(inputs.to_be_bytes());
    out.extend(outputs.to_be_bytes());
    out.extend_from_slice(rest);
    out
}

/// The head of a segmented curve of `segments` segments, all the price reads of it.
fn curve(segments: u16) -> Vec<u8> {
    let mut out = b"curf\0\0\0\0".to_vec();
    out.extend(segments.to_be_bytes());
    out.extend([0, 0]);
    out
}

/// A curve set of three curves at one place, `curve` from the start of the element.
fn curves(curve: u32) -> Vec<u8> {
    element(b"cvst", (3, 3), &words(&[curve, 12].repeat(3)))
}

/// The tag `mpet`, 3 channels in and out: `count` elements at one place, `element` from its start.
fn tag(count: u32, element: u32) -> Vec<u8> {
    let table = words(&[element, 12].repeat(count as usize));
    let mut out = b"mpet\0\0\0\0\0\x03\0\x03".to_vec();
    out.extend(words(&[count]));
    out.extend(table);
    out
}

/// sRGB.icc as version 4.3 with `data` behind it, and in place of its first tag a `DToB0` of `size`
/// bytes at `start` in `data`.
fn profile(data: &[u8], start: usize, size: usize) -> Vec<u8> {
    let mut out = fixture("sRGB.icc");
    let at = (out.len() + start) as u32;
    out[8..12].copy_from_slice(&[4, 0x30, 0, 0]);
    out[132..136].copy_from_slice(b"D2B0");
    out[136..144].copy_from_slice(&words(&[at, size as u32]));
    out.extend_from_slice(data);
    let whole = out.len() as u32;
    out[..4].copy_from_slice(&whole.to_be_bytes());
    out
}

/// A profile whose tag holds `count` elements at one place, `element` right behind the table.
fn repeated(count: u32, element: &[u8]) -> Vec<u8> {
    let data = [tag(count, 16 + 8 * count), element.to_vec()].concat();
    profile(&data, 0, data.len())
}

/// Each branch of the price, and each place lcms2 reads an element from: before the tag, by offsets
/// that wrap in 32 bits, and behind the size the tag table gives.
#[test]
fn elements_over_the_limit_are_not_supported() {
    let long = [curves(12 + 24), curve(5000)].concat();
    let mut rows = vec![
        ("elements", repeated(257, &element(b"bACS", (3, 3), &[]))),
        ("clut", repeated(1, &element(b"clut", (15, 3), &[2; 20]))),
        ("matf", repeated(5, &element(b"matf", (15, 15), &[0; 960]))),
        ("cvst", repeated(1, &long)),
    ];
    let head = curve(5000);
    let set = curves(0u32.wrapping_sub(head.len() as u32));
    let start = head.len() + set.len();
    let before = tag(1, 0u32.wrapping_sub(set.len() as u32));
    let size = before.len();
    rows.push((
        "before the tag",
        profile(&[head, set, before].concat(), start, size),
    ));
    let data = [tag(1, 24), long].concat();
    rows.push(("behind the size", profile(&data, 0, 24)));
    for (name, bytes) in rows {
        let error = Profile::from_bytes(&bytes, &Limits::default()).expect_err(name);
        assert_eq!(error.kind, ErrorKind::Unsupported, "{name}: {error}");
        assert_eq!(
            error.message,
            "the multi-process elements of a tag take more than 1024 steps for a colour",
            "{name}"
        );
    }
}

/// Guard: three elements at one place open, and lcms2 reads the tag so built: a transform builds.
#[test]
fn a_few_elements_open() {
    let mut numbers = Vec::new();
    for at in 0..12 {
        let one: f32 = if at < 9 && at % 4 == 0 { 1.0 } else { 0.0 };
        numbers.extend(one.to_be_bytes());
    }
    let bytes = repeated(3, &element(b"matf", (3, 3), &numbers));
    let limits = Limits::default();
    let source = Profile::from_bytes(&bytes, &limits).unwrap();
    let set = options(Intent::Perceptual, (Precalc::Default, false));
    let lab = Profile::lab_d50();
    Transform::new(&source, Model::Rgb, &lab, Model::Lab, &set, &limits).unwrap();
}
