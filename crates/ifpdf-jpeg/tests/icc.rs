//! The ICC profile by APP2 markers: the chunks assemble into the source profile, without APP2
//! markers the file equals the former one, the streaming encoder gives the same bytes.
//!

use ifpdf_jpeg::{
    EncodeOptions, Encoder, ErrorKind, ICC_CHUNK, ICC_CHUNKS_MAX, Image, Pixels, encode,
    encode_with_icc, icc_markers_size,
};

/// A CMYK image `w × h` with a gradient.
fn cmyk(w: u32, h: u32) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect()
}

/// The markers before SOS: (code, marker data without the length, the offset of the marker start).
fn markers(jpeg: &[u8]) -> Vec<(u8, Vec<u8>, usize)> {
    assert_eq!(&jpeg[..2], [0xFF, 0xD8]);
    let mut at = 2;
    let mut out = Vec::new();
    loop {
        assert_eq!(jpeg[at], 0xFF);
        let code = jpeg[at + 1];
        let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        out.push((code, jpeg[at + 4..at + 2 + len].to_vec(), at));
        if code == 0xDA {
            return out;
        }
        at += 2 + len;
    }
}

/// The profile from `ICC_PROFILE` APP2 chunks: numbers 1…n in order, the chunk count n in each.
fn reassemble(jpeg: &[u8]) -> Vec<u8> {
    let chunks: Vec<Vec<u8>> = markers(jpeg)
        .into_iter()
        .filter(|(code, data, _)| *code == 0xE2 && data.starts_with(b"ICC_PROFILE\0"))
        .map(|(_, data, _)| data)
        .collect();
    let n = chunks.len();
    let mut profile = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        assert_eq!(usize::from(chunk[12]), i + 1, "chunk number");
        assert_eq!(usize::from(chunk[13]), n, "chunk count");
        profile.extend_from_slice(&chunk[14..]);
    }
    profile
}

/// A file without `ICC_PROFILE` APP2 markers.
fn strip_icc(jpeg: &[u8]) -> Vec<u8> {
    let list = markers(jpeg);
    let mut out = jpeg[..2].to_vec();
    for (i, (code, data, at)) in list.iter().enumerate() {
        let end = list.get(i + 1).map_or(jpeg.len(), |next| next.2);
        if *code == 0xE2 && data.starts_with(b"ICC_PROFILE\0") {
            continue;
        }
        out.extend_from_slice(&jpeg[*at..end]);
    }
    out
}

#[test]
fn chunks_reassemble_and_rest_is_unchanged() {
    let (w, h) = (40, 24);
    let data = cmyk(w, h);
    let image = Image {
        width: w,
        height: h,
        pixels: Pixels::Cmyk,
        data: &data,
    };
    let options = EncodeOptions {
        ycc: Some(false),
        ..EncodeOptions::default()
    };
    let plain = encode(&image, &options).unwrap();
    assert_eq!(encode_with_icc(&image, &options, None).unwrap(), plain);
    // Three chunks: two full and a tail.
    let profile: Vec<u8> = (0..2 * ICC_CHUNK + 1000).map(|i| (i % 253) as u8).collect();
    let with = encode_with_icc(&image, &options, Some(&profile)).unwrap();
    assert_eq!(reassemble(&with), profile);
    assert_eq!(strip_icc(&with), plain);
    assert_eq!(
        (with.len() - plain.len()) as u64,
        icc_markers_size(profile.len())
    );
    // APP2 comes right after the Adobe marker (APP14), before the tables.
    let codes: Vec<u8> = markers(&with).iter().map(|m| m.0).collect();
    assert_eq!(&codes[..4], [0xEE, 0xE2, 0xE2, 0xE2]);

    // The streaming encoder gives the same bytes; without a profile, the former ones.
    let stream = |icc: Option<&[u8]>| {
        let mut encoder = Encoder::with_icc(w, h, Pixels::Cmyk, &options, icc).unwrap();
        let mut out = encoder.output().to_vec();
        encoder.consume();
        for rows in data.chunks(w as usize * 4 * 5) {
            encoder.write_rows(rows).unwrap();
            out.extend_from_slice(encoder.output());
            encoder.consume();
        }
        encoder.finish().unwrap();
        out.extend_from_slice(encoder.output());
        out
    };
    assert_eq!(stream(Some(&profile)), with);
    assert_eq!(stream(None), plain);
}

#[test]
fn bad_profiles_are_usage_errors() {
    let data = cmyk(8, 8);
    let image = Image {
        width: 8,
        height: 8,
        pixels: Pixels::Cmyk,
        data: &data,
    };
    let options = EncodeOptions::default();
    let empty = encode_with_icc(&image, &options, Some(&[])).unwrap_err();
    assert_eq!(empty.kind, ErrorKind::Usage);
    let most = vec![1u8; ICC_CHUNK * ICC_CHUNKS_MAX];
    assert!(encode_with_icc(&image, &options, Some(&most)).is_ok());
    let over = vec![1u8; ICC_CHUNK * ICC_CHUNKS_MAX + 1];
    let error = encode_with_icc(&image, &options, Some(&over)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Usage);
    let error = Encoder::with_icc(8, 8, Pixels::Cmyk, &options, Some(&over))
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Usage);
}
