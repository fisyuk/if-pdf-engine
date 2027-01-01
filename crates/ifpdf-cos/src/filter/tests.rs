//
//
use super::*;
use crate::ErrorKind;
use crate::testing::{BitWriter, ascii_hex, ascii85, lzw_encode, noise, run_length, zlib};

const LARGE: usize = 1 << 24;
const SMALL: usize = 4096;

/// Decoding without a counter limit: the result, warnings or an error.
fn run(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
) -> Result<(Vec<u8>, Vec<&'static str>), Error> {
    let mut out = Vec::new();
    let warnings = decode(
        data,
        filters,
        params,
        LARGE,
        &mut Work::new(usize::MAX),
        |block| out.extend_from_slice(block),
    )?;
    Ok((out, warnings.iter().map(|warning| warning.code).collect()))
}

fn plain(data: &[u8], filters: &[Filter]) -> Result<(Vec<u8>, Vec<&'static str>), Error> {
    run(data, filters, &vec![Params::default(); filters.len()])
}

fn clean(data: &[u8], filters: &[Filter]) -> Vec<u8> {
    let (out, warnings) = plain(data, filters).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    out
}

fn kind(data: &[u8], filters: &[Filter]) -> ErrorKind {
    plain(data, filters).unwrap_err().kind
}

#[test]
fn names_and_abbreviations() {
    for (name, filter) in [
        (&b"FlateDecode"[..], Filter::Flate),
        (b"Fl", Filter::Flate),
        (b"LZWDecode", Filter::Lzw),
        (b"LZW", Filter::Lzw),
        (b"ASCIIHexDecode", Filter::AsciiHex),
        (b"AHx", Filter::AsciiHex),
        (b"ASCII85Decode", Filter::Ascii85),
        (b"A85", Filter::Ascii85),
        (b"RunLengthDecode", Filter::RunLength),
        (b"RL", Filter::RunLength),
    ] {
        assert_eq!(Filter::from_name(name), Some(filter));
    }
    assert_eq!(Filter::from_name(b"DCTDecode"), None);
}

#[test]
fn lzw_standard_example_has_known_answer() {
    // ISO 32000-1:2008, §7.4.4.2, example 2.
    let encoded = [0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
    let expected = [0x2D, 0x2D, 0x2D, 0x2D, 0x2D, 0x41, 0x2D, 0x2D, 0x2D, 0x42];
    for early_change in [true, false] {
        let (out, warnings) = run(&encoded, &[Filter::Lzw], &[Params { early_change }]).unwrap();
        assert_eq!(out, expected);
        assert!(warnings.is_empty());
    }
}

#[test]
fn encoders_round_trip_through_every_filter_and_chain() {
    let data = [noise(3000, 4, 3), vec![0; 9], noise(3001, 200, 5)].concat();
    assert_eq!(clean(&zlib(&data), &[Filter::Flate]), data);
    assert_eq!(
        clean(
            &[ascii_hex(&data).as_slice(), b"7 >\n"].concat(),
            &[Filter::AsciiHex]
        ),
        [data.as_slice(), &[0x70]].concat()
    );
    assert_eq!(clean(&ascii85(&data), &[Filter::Ascii85]), data);
    assert_eq!(clean(&run_length(&data), &[Filter::RunLength]), data);
    for early_change in [false, true] {
        for late in [0, 5] {
            let encoded = lzw_encode(&data, early_change, late);
            let (out, _) = run(&encoded.bytes, &[Filter::Lzw], &[Params { early_change }]).unwrap();
            assert_eq!(out, data, "{early_change} {late}");
        }
    }
    let four = ascii85(&[ascii_hex(&run_length(&zlib(&data))).as_slice(), b">"].concat());
    let chain = [
        Filter::Ascii85,
        Filter::AsciiHex,
        Filter::RunLength,
        Filter::Flate,
    ];
    assert_eq!(clean(&four, &chain), data);
    assert_eq!(
        plain(&four, &[chain.as_slice(), &[Filter::Flate]].concat())
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        run(b"41>", &[Filter::AsciiHex], &[]).unwrap_err().kind,
        ErrorKind::Malformed
    );
}

#[test]
fn broken_codecs_are_malformed() {
    let codes = |codes: &[usize], padding: u8| {
        let mut bits = BitWriter::default();
        for code in codes {
            bits.write(*code, 9);
        }
        bits.finish(padding)
    };
    assert_eq!(
        clean(&codes(&[256, 65, 66, 258, 257], 0), &[Filter::Lzw]),
        b"ABAB"
    );
    for broken in [
        codes(&[256, 65, 300, 257], 0),
        codes(&[256, 258, 257], 0),
        codes(&[256, 65, 66], 0),
        codes(&[65, 257], 0xff),
        [codes(&[65, 257], 0), vec![0]].concat(),
    ] {
        assert_eq!(
            kind(&broken, &[Filter::Lzw]),
            ErrorKind::Malformed,
            "{broken:?}"
        );
    }
    for (filter, data) in [
        (Filter::Ascii85, &b"9jqo^v~>"[..]),
        (Filter::Ascii85, b"9jzqo^~>"),
        (Filter::Ascii85, b"s8W-\"~>"),
        (Filter::Ascii85, b"9jqo^9~>"),
        (Filter::Ascii85, b"9jqo^"),
        (Filter::AsciiHex, b"4G>"),
        (Filter::AsciiHex, b"41"),
        (Filter::AsciiHex, b"41>41"),
        (Filter::RunLength, &[3, 1, 2, 128]),
        (Filter::RunLength, &[0, 1]),
        (Filter::RunLength, &[0, 1, 128, 0]),
    ] {
        assert_eq!(
            kind(data, &[filter]),
            ErrorKind::Malformed,
            "{filter:?} {data:?}"
        );
    }
    // §7.4.3: 'Man ' is an example of the standard; the greatest group is 2^32−1.
    assert_eq!(clean(b"9jqo^~>", &[Filter::Ascii85]), b"Man ");
    assert_eq!(clean(b"s8W-! ~ >", &[Filter::Ascii85]), [0xff; 4]);
}

/// The warning code and the result for each zlib defect.
#[test]
fn flate_defects_follow_the_table() {
    let data = noise(20_000, 7, 11);
    let packed = zlib(&data);
    let (body, checksum) = packed.split_at(packed.len() - 4);
    let flate = |bytes: &[u8]| plain(bytes, &[Filter::Flate]);

    // Cut inside the data: everything decoded and `pdf.flate_truncated`.
    let (out, warnings) = flate(packed.get(..packed.len() / 2).unwrap()).unwrap();
    assert!(!out.is_empty() && data.starts_with(&out), "{}", out.len());
    assert_eq!(warnings, ["pdf.flate_truncated"]);
    // Shorter than the 2-byte header: empty, like no data.
    for short in [&b""[..], b"\r"] {
        assert_eq!(
            flate(short).unwrap(),
            (Vec::new(), vec!["pdf.flate_truncated"]),
            "{short:?}"
        );
    }

    // The sum is missing or incomplete: the whole output and `pdf.flate_checksum`.
    for cut in [0, 1, 3] {
        let bytes = [body, checksum.get(..cut).unwrap()].concat();
        assert_eq!(
            flate(&bytes).unwrap(),
            (data.clone(), vec!["pdf.flate_checksum"]),
            "{cut}"
        );
    }
    // A wrong sum is a refusal.
    let mut wrong = packed.clone();
    *wrong.last_mut().unwrap() ^= 1;
    let error = flate(&wrong).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
    assert!(error.message.contains("adler32"), "{error}");

    // A tail inside `/Length`: one EOL — silently, more white space — `pdf.flate_padding`, anything
    // else — `pdf.flate_tail`.
    for eol in [&b"\r"[..], b"\n", b"\r\n"] {
        assert_eq!(
            flate(&[&packed, eol].concat()).unwrap(),
            (data.clone(), vec![])
        );
    }
    for padding in [&b"\r\n  \n"[..], b"\n\n", b" "] {
        assert_eq!(
            flate(&[&packed, padding].concat()).unwrap(),
            (data.clone(), vec!["pdf.flate_padding"])
        );
    }
    assert_eq!(
        flate(&[&packed, &b"\nx"[..]].concat()).unwrap(),
        (data.clone(), vec!["pdf.flate_tail"])
    );
    // The sum is omitted, an EOL after the data: only `pdf.flate_checksum`.
    assert_eq!(
        flate(&[body, b"\n"].concat()).unwrap(),
        (data.clone(), vec!["pdf.flate_checksum"])
    );

    // A wrong zlib header.
    for header in [&b"\x78\x9d"[..], b"\x79\x9c", b"\x78\xbb"] {
        let bytes = [header, packed.get(2..).unwrap()].concat();
        assert_eq!(
            flate(&bytes).unwrap_err().kind,
            ErrorKind::Malformed,
            "{header:?}"
        );
    }

    // The old reading of xref streams: any tail is `pdf.flate_tail`.
    let mut out = Vec::new();
    let warnings = inflate(&[&packed, &b"\n"[..]].concat(), LARGE, |block| {
        out.extend_from_slice(block)
    })
    .unwrap();
    assert_eq!(out, data);
    assert_eq!(
        warnings.iter().map(|w| w.code).collect::<Vec<_>>(),
        ["pdf.flate_tail"]
    );
    assert!(inflate(&packed, LARGE, |_| {}).unwrap().is_empty());
}

/// Decode with a budget and return the error and the number of bytes received by `append`.
fn capped(data: &[u8], filters: &[Filter], budget: usize) -> (Result<Vec<Warning>, Error>, usize) {
    let mut received = 0;
    let params = vec![Params::default(); filters.len()];
    let result = decode(
        data,
        filters,
        &params,
        budget,
        &mut Work::new(usize::MAX),
        |block| received += block.len(),
    );
    (result, received)
}

#[test]
fn every_filter_stops_at_the_budget() {
    let bomb = vec![0; 1000 * SMALL];
    let z_bomb = [vec![b'z'; bomb.len() / 4], b"~>".to_vec()].concat();
    for (filter, data) in [
        (Filter::Lzw, lzw_encode(&bomb, true, 0).bytes),
        (Filter::Flate, zlib(&bomb)),
        (Filter::RunLength, run_length(&bomb)),
        (Filter::Ascii85, z_bomb),
    ] {
        let (result, received) = capped(&data, &[filter], SMALL);
        assert_eq!(result.unwrap_err().code(), "pdf.limit", "{filter:?}");
        assert!(received <= SMALL, "{filter:?}: {received}");
        let (result, received) = capped(&data, &[filter], LARGE);
        result.unwrap();
        assert_eq!(received, bomb.len(), "{filter:?}");
    }
    let (result, received) = capped(b"41>", &[], 2);
    assert_eq!((result.unwrap_err().code(), received), ("pdf.limit", 0));
}

#[test]
fn budget_applies_to_every_link_of_a_chain() {
    let text = [vec![b' '; 1000 * SMALL], b"41>".to_vec()].concat();
    let chain = [Filter::RunLength, Filter::AsciiHex];
    let packed = run_length(&text);
    let (result, received) = capped(&packed, &chain, SMALL);
    assert_eq!(result.unwrap_err().code(), "pdf.limit");
    assert_eq!(received, 0);
    assert_eq!(clean(&packed, &chain), b"A");
}

/// The work counter is held by the caller: each link is subtracted from it, and exhaustion names
/// the shared budget, not the stream budget.
#[test]
fn work_counter_is_charged_by_every_link() {
    let text = [vec![b' '; 1000], b"41>".to_vec()].concat();
    let packed = run_length(&text);
    let chain = [Filter::RunLength, Filter::AsciiHex];
    let mut work = Work::new(10_000);
    decode(
        &packed,
        &chain,
        &[Params::default(); 2],
        LARGE,
        &mut work,
        |_| {},
    )
    .unwrap();
    assert_eq!(work.left(), 10_000 - text.len() - 1);
    let mut work = Work::new(500);
    let error = decode(
        &packed,
        &chain,
        &[Params::default(); 2],
        LARGE,
        &mut work,
        |_| {},
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
    assert!(
        error
            .message
            .contains("total decompression budget of the file"),
        "{error}"
    );
}

/// An error costs what was done: a link that fails after output takes the bytes it produced
/// beside those of the links before it, a link stopped by its cap takes the whole cap.
#[test]
fn work_counter_is_charged_on_an_error() {
    let given = 3 * SMALL;
    let text = [b"41".repeat(given), b"!".to_vec()].concat();
    let packed = run_length(&text);
    let chain = [Filter::RunLength, Filter::AsciiHex];
    let left = |budget: usize| {
        let mut work = Work::new(LARGE);
        let result = decode(
            &packed,
            &chain,
            &[Params::default(); 2],
            budget,
            &mut work,
            |_| {},
        );
        (result.unwrap_err().kind, LARGE - work.left())
    };
    assert_eq!(left(LARGE), (ErrorKind::Malformed, text.len() + given));
    assert_eq!(left(SMALL), (ErrorKind::Limit, SMALL));
}

/// The data of the tests of what a filter reads, 1 MB each.
const READ: usize = 1 << 20;

/// Flate data that begin with `count` empty stored blocks (RFC 1951, 3.2.4) and end with one of
/// `last`.
fn stored(count: usize, last: &[u8]) -> Vec<u8> {
    let len = last.len() as u16;
    let mut sum = flate::Adler::default();
    sum.update(last);
    [
        &[0x78, 0x01][..],
        &[0, 0, 0, 0xff, 0xff].repeat(count),
        &[1],
        &len.to_le_bytes(),
        &(!len).to_le_bytes(),
        last,
        &sum.value().to_be_bytes(),
    ]
    .concat()
}

/// One decode with a counter of `room`: the codes of its warnings or the kind of its error, and what
/// the counter lost.
fn taken(
    data: &[u8],
    filter: Filter,
    budget: usize,
    room: usize,
) -> (Result<Vec<&'static str>, ErrorKind>, usize) {
    let mut work = Work::new(room);
    let params = [Params::default()];
    let result = decode(data, &[filter], &params, budget, &mut work, |_| {});
    let result = result
        .map(|warnings| warnings.iter().map(|warning| warning.code).collect())
        .map_err(|error| error.kind);
    if filter == Filter::Flate {
        // The decode with points charges the same.
        let mut indexed = Work::new(room);
        let points = 1 << 15;
        let _ = decode_indexed(data, None, budget, &mut indexed, |_| {}, false, 1, points);
        assert_eq!(indexed.left(), work.left(), "decode_indexed");
    }
    (result, room - work.left())
}

/// A decode charges at least half of the bytes its first filter looked at. Catches: the output
/// charged alone, the place of the end marker or the length of the data taken for the bytes read,
/// an addition that refuses its own call.
#[test]
fn work_counter_is_charged_for_bytes_read() {
    let blanks = vec![b' '; READ];
    let after = |start: &[u8], rest: &[u8]| [start, rest].concat();
    let mut clear = BitWriter::default();
    for _ in 0..READ * 8 / 9 {
        clear.write(256, 9);
    }
    clear.write(257, 9);
    let empty = zlib(b"");
    // Input that gives nothing, then blanks after the end: half of the whole.
    for (name, filter, data) in [
        ("hex", Filter::AsciiHex, after(&blanks, b">")),
        ("85", Filter::Ascii85, after(&blanks, b"~>")),
        ("flate", Filter::Flate, stored(READ / 5, b"")),
        ("lzw", Filter::Lzw, clear.finish(0)),
        ("hex tail", Filter::AsciiHex, after(b">", &blanks)),
        (
            "85 tail",
            Filter::Ascii85,
            [b"~", &blanks[READ / 2..], b">", &blanks[READ / 2..]].concat(),
        ),
        ("flate tail", Filter::Flate, after(&empty, &blanks)),
        (
            "flate tail without the sum",
            Filter::Flate,
            after(&empty[..empty.len() - 4], &blanks),
        ),
    ] {
        let (result, lost) = taken(&data, filter, LARGE, LARGE);
        assert!(result.is_ok(), "{name}: {result:?}");
        assert_eq!(lost, data.len() / 2, "{name}");
    }
    // Other bytes after the end are not read.
    let other = vec![b'x'; READ];
    let (result, lost) = taken(&after(b">", &other), Filter::AsciiHex, LARGE, LARGE);
    assert_eq!(result, Err(ErrorKind::Malformed));
    assert!(lost < 16, "{lost}");
    let (result, lost) = taken(&after(&empty, &other), Filter::Flate, LARGE, LARGE);
    assert_eq!(result, Ok(vec!["pdf.flate_tail"]));
    assert!(lost < 16, "{lost}");
    // An error and a limit after the blanks.
    let broken = after(&blanks, b"?");
    let (result, lost) = taken(&broken, Filter::AsciiHex, LARGE, LARGE);
    assert_eq!(
        (result, lost),
        (Err(ErrorKind::Malformed), broken.len() / 2)
    );
    let long = after(&blanks, &[&b"41".repeat(2_000)[..], b">"].concat());
    let (result, lost) = taken(&long, Filter::AsciiHex, 1_000, LARGE);
    assert_eq!(result, Err(ErrorKind::Limit));
    assert!((READ / 2..long.len() / 2).contains(&lost), "{lost}");
    // The addition takes what is left and refuses nothing.
    let (result, lost) = taken(&after(&blanks, b">"), Filter::AsciiHex, LARGE, READ / 4);
    assert_eq!((result, lost), (Ok(vec![]), READ / 4));
}

/// A structural chain keeps the count of its output, which its check of whole rows reads: here
/// the input is over twice the output.
#[test]
fn structural_rows_are_counted_by_the_output() {
    let row = [0, 1, 2, 3, 4, 5, 6];
    let data = stored(1_000, &row.repeat(3));
    let (out, warnings) = decode_structural(
        &data,
        &[Filter::Flate],
        &[Params::default()],
        Some(pred(15, 1, 8, 6)),
        None,
        &mut Work::new(LARGE),
        false,
    )
    .unwrap();
    assert_eq!(out, row[1..].repeat(3));
    assert!(warnings.is_empty(), "{warnings:?}");
}

// Predictors: the encoding is here, the reverse is the adapter; relations, not numbers.
//

fn pred(kind: i64, colors: i64, bits: i64, columns: i64) -> Predictor {
    Predictor::new(kind, colors, bits, columns).unwrap()
}

/// Decoding with the predictor of the last link.
fn run_pred(data: &[u8], filters: &[Filter], predictor: Predictor) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    decode_predicted(
        data,
        filters,
        &vec![Params::default(); filters.len()],
        Some(predictor),
        LARGE,
        &mut Work::new(usize::MAX),
        |block| out.extend_from_slice(block),
    )?;
    Ok(out)
}

/// The samples of a row of `bits` bits, the most significant first.
fn sample(row: &[u8], s: usize, bits: usize) -> u32 {
    if bits == 16 {
        return u32::from(u16::from_be_bytes([row[2 * s], row[2 * s + 1]]));
    }
    let bit = s * bits;
    (u32::from(row[bit / 8]) >> (8 - bits - bit % 8)) & ((1 << bits) - 1)
}

fn put(row: &mut [u8], s: usize, bits: usize, v: u32) {
    if bits == 16 {
        row[2 * s..2 * s + 2].copy_from_slice(&(v as u16).to_be_bytes());
        return;
    }
    let bit = s * bits;
    row[bit / 8] |= (v << (8 - bits - bit % 8)) as u8;
}

/// The TIFF 2 encoder by definition: the difference with the sample of the same component on the
/// left.
fn tiff_encode(raw: &[u8], colors: usize, bits: usize, columns: usize) -> Vec<u8> {
    let row_len = (colors * bits * columns).div_ceil(8);
    let mask = if bits == 16 {
        0xFFFF
    } else {
        (1u32 << bits) - 1
    };
    let mut out = Vec::new();
    for row in raw.chunks(row_len) {
        let mut enc = vec![0u8; row_len];
        for s in 0..colors * columns {
            let left = if s >= colors {
                sample(row, s - colors, bits)
            } else {
                0
            };
            put(
                &mut enc,
                s,
                bits,
                sample(row, s, bits).wrapping_sub(left) & mask,
            );
        }
        out.extend(enc);
    }
    out
}

/// The PNG encoder by RFC 2083 §6 with a tag per row.
fn png_encode(raw: &[u8], bpp: usize, row_len: usize, tags: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev = vec![0u8; row_len];
    for (y, row) in raw.chunks(row_len).enumerate() {
        let tag = tags[y % tags.len()];
        out.push(tag);
        for i in 0..row_len {
            let a = if i >= bpp { row[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let pred = match tag {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let (pa, pb, pc) = (
                        (p - i16::from(a)).abs(),
                        (p - i16::from(b)).abs(),
                        (p - i16::from(c)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push(row[i].wrapping_sub(pred));
        }
        prev.copy_from_slice(row);
    }
    out
}

#[test]
fn predictors_invert_their_encoders_at_every_bpc() {
    for bits in [1usize, 2, 4, 8, 16] {
        for colors in [1usize, 3, 4] {
            let columns = 7;
            let row_len = (colors * bits * columns).div_ceil(8);
            let rows = 5;
            let mut raw = noise(row_len * rows, 255, (bits * 31 + colors) as u32);
            // The padding bits of a row are zeros, as in the encoder.
            let used = colors * bits * columns;
            if used % 8 != 0 {
                for row in raw.chunks_mut(row_len) {
                    let last = row.len() - 1;
                    row[last] &= 0xFFu8 << (8 - used % 8);
                }
            }
            let tiff = tiff_encode(&raw, colors, bits, columns);
            let p = pred(2, colors as i64, bits as i64, columns as i64);
            let out = run_pred(&zlib(&tiff), &[Filter::Flate], p).unwrap();
            assert_eq!(out, raw, "TIFF {bits} bits, {colors} components");
            let bpp = (colors * bits).div_ceil(8);
            let png = png_encode(&raw, bpp, row_len, &[0, 1, 2, 3, 4]);
            for kind in 10..=15 {
                let p = pred(kind, colors as i64, bits as i64, columns as i64);
                let out = run_pred(&zlib(&png), &[Filter::Flate], p).unwrap();
                assert_eq!(out, raw, "PNG {kind}, {bits} bits, {colors} components");
                let out = run_pred(&lzw_encode(&png, true, 0).bytes, &[Filter::Lzw], p).unwrap();
                assert_eq!(out, raw, "LZW PNG {kind}");
            }
        }
    }
}

#[test]
fn png_tag_five_stops_after_previous_rows() {
    let raw = noise(5 * 4, 255, 7);
    for k in 0..4 {
        let mut png = png_encode(&raw, 1, 5, &[0, 1, 2, 3]);
        png[k * 6] = 5 + k as u8;
        let mut out = Vec::new();
        let error = decode_predicted(
            &zlib(&png),
            &[Filter::Flate],
            &[Params::default()],
            Some(pred(15, 1, 8, 5)),
            LARGE,
            &mut Work::new(usize::MAX),
            |block| out.extend_from_slice(block),
        )
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed);
        assert_eq!(out, raw[..5 * k], "row {k}");
    }
}

#[test]
fn incomplete_last_row_is_not_given() {
    let raw = noise(5 * 3, 255, 9);
    let png = png_encode(&raw, 1, 5, &[2]);
    let out = run_pred(&zlib(&png[..15]), &[Filter::Flate], pred(12, 1, 8, 5)).unwrap();
    assert_eq!(out, raw[..10]);
}

/// 8 bits, or 16 bits as the high byte `v` and the low byte `v ^ 0x5A`.
///
fn s196_pattern(bits: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for r in 0..6usize {
        for c in 0..12usize {
            let v = ((37 + 29 * r + 17 * c) % 256) as u8;
            out.push(v);
            if bits == 16 {
                out.push(v ^ 0x5A);
            }
        }
    }
    out
}

/// Decoding through Flate with the predictor and the tail switch: the bytes and the warning codes.
fn run_tail(data: &[u8], predictor: Predictor, tail: bool) -> (Vec<u8>, Vec<&'static str>) {
    let mut out = Vec::new();
    let mut work = Work::new(usize::MAX);
    work.set_tail(tail);
    let warnings = decode_predicted(
        &zlib(data),
        &[Filter::Flate],
        &[Params::default()],
        Some(predictor),
        LARGE,
        &mut work,
        |block| out.extend_from_slice(block),
    )
    .unwrap();
    (out, warnings.iter().map(|warning| warning.code).collect())
}

/// The predictor rows of a stream that ends inside a row. With the switch on, the tail is passed
/// decoded over its own bytes (Paeth: the left, up and up-left neighbours; TIFF 16: two-byte
/// samples, an odd byte dropped) with one `pdf.gs_repair`; with the switch off, it is dropped
/// without a warning. Encoding a padded row and cutting the encoded bytes equals encoding the
/// partial row over its own bytes (each byte depends on bytes before it only).
#[test]
fn incomplete_last_predictor_row_is_passed_with_the_switch() {
    let raw = s196_pattern(8);
    let mut padded = raw.clone();
    padded.resize(80, 0);
    // 7 whole rows of 10 bytes and 2 bytes.
    let png = png_encode(&padded, 1, 10, &[4]);
    let png = &png[..7 * 11 + 1 + 2];
    let tiff = tiff_encode(&padded, 1, 8, 10);
    let tiff = &tiff[..72];
    for (name, data, predictor) in [
        ("PNG Paeth", png, pred(15, 1, 8, 10)),
        ("TIFF 8", tiff, pred(2, 1, 8, 10)),
    ] {
        assert_eq!(
            run_tail(data, predictor, true),
            (raw.clone(), vec!["pdf.gs_repair"]),
            "{name}"
        );
        assert_eq!(
            run_tail(data, predictor, false),
            (raw[..70].to_vec(), vec![]),
            "{name}, switch off"
        );
    }
    // 16 bits, rows of 10 samples: 7 whole rows and 2 samples (4 bytes).
    let raw = s196_pattern(16);
    let mut padded = raw.clone();
    padded.resize(160, 0);
    let tiff = tiff_encode(&padded, 1, 16, 10);
    let p = pred(2, 1, 16, 10);
    assert_eq!(
        run_tail(&tiff[..144], p, true),
        (raw.clone(), vec!["pdf.gs_repair"])
    );
    let (out, _) = run_tail(&tiff[..143], p, true);
    assert_eq!(out, raw[..142]);
}

#[test]
fn predictor_parameters_are_checked_at_creation() {
    for (p, c, b, w) in [
        (7, 1, 8, 1),
        (16, 1, 8, 1),
        (3, 1, 8, 1),
        (15, 0, 8, 1),
        (15, 257, 8, 1),
        (2, 61, 8, 1),
        (15, 1, 3, 1),
        (2, 1, 32, 1),
        (15, 1, 8, 0),
        (15, 1, 8, -5),
    ] {
        let error = Predictor::new(p, c, b, w).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Malformed, "{p} {c} {b} {w}");
    }
    assert!(Predictor::new(15, 256, 8, 1).is_ok());
    assert!(Predictor::new(2, 60, 8, 1).is_ok());
}

#[test]
fn predictor_row_longer_than_budget_is_limit_before_allocation() {
    let error = decode_predicted(
        &zlib(b"\0\0"),
        &[Filter::Flate],
        &[Params::default()],
        Some(pred(15, 1, 8, i32::MAX as i64)),
        SMALL,
        &mut Work::new(usize::MAX),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn predictor_after_other_links_and_only_on_flate_or_lzw() {
    let raw = noise(10, 255, 3);
    let png = png_encode(&raw, 1, 5, &[1]);
    let mut hexed = ascii_hex(&zlib(&png));
    if !hexed.ends_with(b">") {
        hexed.push(b'>');
    }
    let out = run_pred(
        &hexed,
        &[Filter::AsciiHex, Filter::Flate],
        pred(15, 1, 8, 5),
    )
    .unwrap();
    assert_eq!(out, raw);
    let error = run_pred(&hexed, &[Filter::AsciiHex], pred(15, 1, 8, 5)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Malformed);
}

/// The end of the coded data is the byte after the end-of-data code, whatever stands behind it, and
/// there is none one byte earlier; a byte the decoder refuses ends the walk.
#[test]
fn coded_data_end_at_their_end_of_data_code() {
    let walk = |filter, early_change, data: &[u8]| {
        coded_end(
            filter,
            Params { early_change },
            data,
            &mut usize::MAX.clone(),
        )
    };
    let text = noise(9000, 26, 7);
    let zlib = zlib(&text);
    // The checksum is not asked for: the cut takes it and the last byte before it.
    let body = zlib.len() - 4;
    for (filter, early, data, cut) in [
        (Filter::RunLength, true, run_length(&text), 1),
        (
            Filter::AsciiHex,
            true,
            [&ascii_hex(&text)[..], b">"].concat(),
            1,
        ),
        (Filter::Ascii85, true, ascii85(&text), 1),
        (Filter::Ascii85, true, b"ab ~ \n>".to_vec(), 1),
        // 9000 bytes of noise: the codes grow from 9 to 12 bits.
        (Filter::Lzw, true, lzw_encode(&text, true, 0).bytes, 1),
        (Filter::Lzw, false, lzw_encode(&text, false, 0).bytes, 1),
        (Filter::Flate, true, zlib.clone(), 5),
    ] {
        let name = format!("{filter:?}, early {early}");
        let more = [&data[..], b" EI 0 g 128 >"].concat();
        assert_eq!(walk(filter, early, &more), Some(data.len()), "{name}");
        let short = data.get(..data.len() - cut).unwrap();
        assert_eq!(walk(filter, early, short), None, "{name}, cut");
        // The walk pays what it reads, and ends where that is spent.
        let mut work = data.len() - cut;
        assert_eq!(
            coded_end(
                filter,
                Params {
                    early_change: early
                },
                &more,
                &mut work
            ),
            None
        );
        assert_eq!(work, 0, "{name}");
    }
    assert_eq!(walk(Filter::AsciiHex, true, b"41 EI <41>"), None);
    // A code beyond the table; `z` inside a group.
    assert_eq!(walk(Filter::Lzw, true, b"\x80\x7f\xff\xff\xff"), None);
    assert_eq!(walk(Filter::Ascii85, true, b"abz~>"), None);
    // The greatest group and the one after it, among others.
    for (group, ends) in [(b"s8W-!", true), (b"s8W-\"", false)] {
        let data = [&[b'!'; 15], &group[..], &[b'!'; 25], b"~>"].concat();
        assert_eq!(plain(&data, &[Filter::Ascii85]).is_ok(), ends);
        assert_eq!(walk(Filter::Ascii85, true, &data).is_some(), ends);
    }
    // A checksum cut after two bytes, and a wrong one.
    let cut = [zlib.get(..body + 2).unwrap(), b" EI"].concat();
    assert_eq!(walk(Filter::Flate, true, &cut), Some(body + 2));
    let wrong = [zlib.get(..body).unwrap(), &[!zlib[body]], b"EI "].concat();
    assert_eq!(walk(Filter::Flate, true, &wrong), Some(body));
}
