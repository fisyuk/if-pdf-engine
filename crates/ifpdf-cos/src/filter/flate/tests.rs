//! adler32 of `zlib-rs` = the byte-by-byte count of RFC 1950; a wrong adler32 with and
//! without the repair kind `adler32`.

use super::{Adler, Tail, inflate_with};
use crate::error::{Error, Warning};
use crate::lexer::whitespace;
use crate::testing::zlib;

/// The adler32 module (RFC 1950, §9).
const ADLER_MOD: u32 = 65_521;
/// The largest portion after which the adler32 sums still do not overflow `u32`.
const ADLER_RUN: usize = 5_552;

/// Byte by byte, the remainder once per [`ADLER_RUN`] bytes.
fn reference(start: u32, bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (start & 0xFFFF, start >> 16);
    for run in bytes.chunks(ADLER_RUN) {
        for byte in run {
            low += u32::from(*byte);
            high += low;
        }
        low %= ADLER_MOD;
        high %= ADLER_MOD;
    }
    high << 16 | low
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn adler_equals_bytewise_on_every_length_and_split() {
    let mut rng = Rng(0x5137_0012);
    let most = 3 * ADLER_RUN;
    // random bytes and all 0xFF (the largest sums before the remainder)
    let noise: Vec<u8> = (0..most).map(|_| rng.next() as u8).collect();
    let full = vec![0xFFu8; most];
    for data in [&noise, &full] {
        for len in 0..=most {
            let bytes = &data[..len];
            let mut adler = Adler::default();
            // in pieces of random length, like the blocks of a decompressor
            let mut rest = bytes;
            while !rest.is_empty() {
                let n = (rng.next() as usize % 9000).min(rest.len());
                let (head, tail) = rest.split_at(n);
                adler.update(head);
                rest = tail;
            }
            assert_eq!(adler.value(), reference(1, bytes), "length {len}");
        }
    }
}

/// Inflate whole data with the Flate table of content streams: the bytes and the warning codes.
fn inflated(data: &[u8], adler32: bool) -> Result<(Vec<u8>, Vec<&'static str>), Error> {
    let mut out = Vec::new();
    let warnings = inflate_with(
        data,
        1 << 20,
        |block| out.extend_from_slice(block),
        Tail::Padded,
        false,
        adler32,
        &mut 0,
    )?;
    Ok((
        out,
        warnings
            .iter()
            .map(|warning: &Warning| warning.code)
            .collect(),
    ))
}

/// T1: the measured shapes of a wrong sum (four wrong bytes followed by nothing, an end-of-line or
/// other bytes; two wrong bytes), each against the same deflate data with the full right sum
/// followed by the same bytes.
#[test]
fn wrong_adler32_reads_as_its_right_twin_with_the_kind() {
    let data = b"0 1 0 0 k 10 10 80 80 re f\n".repeat(20);
    let packed = zlib(&data);
    let (deflate, right) = packed.split_at(packed.len() - 4);
    let wrong: Vec<u8> = right.iter().map(|byte| byte ^ 0xFF).collect();
    // The shape needs a wrong sum that is not white space, nor a cut start of the right one.
    assert!(!wrong.iter().any(|byte| whitespace(*byte)) && wrong[0] != right[0]);
    let code = "pdf.repair_adler32";
    for (sum, after) in [
        (&wrong[..], &b""[..]),
        (&wrong[..], b"\n"),
        (&wrong[..], b"xyz"),
        (&wrong[..2], b""),
    ] {
        let (twin_bytes, twin_codes) = inflated(&[deflate, right, after].concat(), true).unwrap();
        assert_eq!(twin_bytes, data);
        let (bytes, codes) = inflated(&[deflate, sum, after].concat(), true).unwrap();
        assert_eq!(bytes, twin_bytes, "{} {after:?}", sum.len());
        let expected: Vec<&str> = std::iter::once(code).chain(twin_codes).collect();
        assert_eq!(codes, expected, "{} {after:?}", sum.len());
    }
    // Without the kind: the refusal.
    let error = inflated(&[deflate, &wrong].concat(), false).unwrap_err();
    assert_eq!(error.message, "invalid adler32 checksum in FlateDecode");
    // A cut right sum followed by white space is the cut sum, not a wrong one.
    let (_, codes) = inflated(&[deflate, &right[..2], b"\n"].concat(), true).unwrap();
    assert_eq!(codes, ["pdf.flate_checksum"]);
}
