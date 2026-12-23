//! The build against today's decode, the resume against the full decode; the cap on an index's
//! memory.
use flate2::{Compress, Compression, FlushCompress};

use super::{CAP, FlateIndex, decode_indexed, resume};
use crate::error::Error;
use crate::filter::{Filter, Params, Predictor, Work, decode_predicted_with};

/// Points every 32 KiB (the spacing is the caller's argument; the build refuses one below the
/// 32 KiB window).
const SPAN: u64 = 32 * 1024;

/// Deflate bits, least significant first (RFC 1951 §3.1.1).
struct Bits {
    out: Vec<u8>,
    acc: u64,
    count: u32,
}

impl Bits {
    fn new(out: Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            count: 0,
        }
    }

    fn put(&mut self, value: u32, count: u32) {
        self.acc |= u64::from(value) << self.count;
        self.count += count;
        while self.count >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.count -= 8;
        }
    }

    /// A Huffman code, most significant bit first (RFC 1951 §3.1.1).
    fn code(&mut self, code: u32, len: u32) {
        let reversed = (0..len).fold(0, |r, i| r | ((code >> i) & 1) << (len - 1 - i));
        self.put(reversed, len);
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }

    /// A stored block (§3.2.4).
    fn stored(&mut self, data: &[u8], last: bool) {
        self.put(u32::from(last), 1);
        self.put(0, 2);
        self.align();
        let len = data.len() as u16;
        self.out.extend_from_slice(&len.to_le_bytes());
        self.out.extend_from_slice(&(!len).to_le_bytes());
        self.out.extend_from_slice(data);
    }

    /// A block of fixed codes, literals only (§3.2.6).
    fn fixed(&mut self, data: &[u8], last: bool) {
        self.put(u32::from(last), 1);
        self.put(1, 2);
        for &byte in data {
            match byte {
                0..=143 => self.code(0x30 + u32::from(byte), 8),
                _ => self.code(0x190 + u32::from(byte) - 144, 9),
            }
        }
        self.code(0, 7);
    }

    fn finish(mut self) -> Vec<u8> {
        self.align();
        self.out
    }
}

/// Bytes that vary over a small alphabet (a linear congruential sequence), so that zlib's
/// encoder takes dynamic codes.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|i| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((x >> 16) % 23) as u8 + (i / 97 % 7) as u8 * 3
        })
        .collect()
}

/// Raw deflate blocks of zlib's encoder at `level`, a sync flush after every 4000 bytes (a block
/// end, byte-aligned; not the last block).
fn encoded(data: &[u8], level: u32) -> Vec<u8> {
    let mut compress = Compress::new(Compression::new(level), false);
    let mut out = Vec::with_capacity(data.len() * 2 + 1024);
    for chunk in data.chunks(4000) {
        let before = compress.total_in();
        compress
            .compress_vec(chunk, &mut out, FlushCompress::Sync)
            .expect("deflate");
        assert_eq!(compress.total_in() - before, chunk.len() as u64);
    }
    out
}

/// The kinds of block a stream is made of.
#[derive(Clone, Copy)]
enum Kinds {
    Stored,
    Fixed,
    Dynamic,
    Mixed,
}

/// A zlib stream (RFC 1950) of `raw` in blocks of at most 4000 bytes of the given kinds (so that no gap between points
/// exceeds 2·`SPAN`), and the
/// byte offsets where stored blocks end (byte-aligned block ends).
fn zlib(raw: &[u8], kinds: Kinds) -> (Vec<u8>, Vec<usize>) {
    let mut ends = Vec::new();
    let (head, rest) = match kinds {
        Kinds::Dynamic => (raw, &raw[..0]),
        Kinds::Mixed => raw.split_at(raw.len() * 2 / 5),
        Kinds::Stored | Kinds::Fixed => (&raw[..0], raw),
    };
    let mut prefix = vec![0x78, 0x01];
    if !head.is_empty() {
        prefix.extend(encoded(head, 6));
    }
    let mut bits = Bits::new(prefix);
    let chunks: Vec<&[u8]> = rest.chunks(4000).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let stored = match kinds {
            Kinds::Stored => true,
            Kinds::Mixed => i % 3 == 1,
            _ => false,
        };
        if stored {
            bits.stored(chunk, false);
            ends.push(bits.out.len());
        } else {
            bits.fixed(chunk, false);
        }
    }
    bits.fixed(&[], true);
    let mut out = bits.finish();
    let sum = zlib_rs::adler32::adler32(1, raw);
    out.extend_from_slice(&sum.to_be_bytes());
    (out, ends)
}

/// Rows of `row_bytes` with a PNG tag byte before each, the tags cycling through `tags`.
fn png_rows(rows: usize, row_bytes: usize, tags: &[u8]) -> Vec<u8> {
    let data = noise(rows * row_bytes, 7);
    data.chunks(row_bytes)
        .enumerate()
        .flat_map(|(i, row)| std::iter::once(tags[i % tags.len()]).chain(row.iter().copied()))
        .collect()
}

/// What a decode did: the `append` calls, the result, `Work::left`, `Work::fault`.
#[derive(Debug, PartialEq)]
struct Outcome {
    calls: Vec<Vec<u8>>,
    result: Result<Vec<(String, String)>, (crate::ErrorKind, String)>,
    left: usize,
    fault: Option<crate::filter::Fault>,
}

fn outcome(
    result: Result<Vec<crate::Warning>, Error>,
    calls: Vec<Vec<u8>>,
    work: &Work,
) -> Outcome {
    Outcome {
        calls,
        result: result
            .map(|w| {
                w.iter()
                    .map(|w| (w.code.to_string(), w.text.clone()))
                    .collect()
            })
            .map_err(|e| (e.kind, e.message.clone())),
        left: work.left(),
        fault: work.fault(),
    }
}

/// A case: data, predictor, budget, the switches.
struct Case {
    name: &'static str,
    data: Vec<u8>,
    predictor: Option<Predictor>,
    row_bytes: usize,
    budget: usize,
    partial: bool,
    tail: bool,
    adler32: bool,
}

fn case(name: &'static str, data: Vec<u8>) -> Case {
    Case {
        name,
        data,
        predictor: None,
        row_bytes: 300,
        budget: 1 << 30,
        partial: false,
        tail: false,
        adler32: false,
    }
}

fn work_of(case: &Case) -> Work {
    let mut work = Work::new(1 << 30);
    work.set_tail(case.tail);
    work.set_partial(case.partial);
    work
}

/// Today's decode and the build of one case, and the index.
fn both(case: &Case) -> (Outcome, Outcome, Option<FlateIndex>) {
    let mut work = work_of(case);
    let mut calls = Vec::new();
    let result = decode_predicted_with(
        &case.data,
        &[Filter::Flate],
        &[Params::default()],
        case.predictor,
        case.budget,
        &mut work,
        |b| calls.push(b.to_vec()),
        case.adler32,
    );
    let today = outcome(result, calls, &work);
    let mut work = work_of(case);
    let mut calls = Vec::new();
    let mut index = None;
    let result = decode_indexed(
        &case.data,
        case.predictor,
        case.budget,
        &mut work,
        |b| calls.push(b.to_vec()),
        case.adler32,
        case.row_bytes,
        SPAN,
    )
    .map(|(warnings, built)| {
        index = built;
        warnings
    });
    (today, outcome(result, calls, &work), index)
}

#[test]
fn indexed_build_equals_inflate() {
    let raw = noise(360_000, 1);
    let (stored, ends) = zlib(&raw, Kinds::Stored);
    let (fixed, _) = zlib(&raw, Kinds::Fixed);
    let (dynamic, _) = zlib(&raw, Kinds::Dynamic);
    let (mixed, mixed_ends) = zlib(&raw, Kinds::Mixed);
    let png = png_rows(1200, 301, &[0, 1, 2, 3, 4, 2, 4]);
    let (png_data, png_ends) = zlib(&png, Kinds::Mixed);
    let png_predictor = Predictor::new(15, 1, 8, 301).expect("predictor");
    let tiff_predictor = Predictor::new(2, 3, 8, 100).expect("predictor");
    let mut cases = vec![
        case("stored", stored.clone()),
        case("fixed", fixed),
        case("dynamic", dynamic),
        case("mixed", mixed.clone()),
        Case {
            predictor: Some(png_predictor),
            row_bytes: 301,
            ..case("png", png_data.clone())
        },
        Case {
            predictor: Some(tiff_predictor),
            ..case("tiff 2", mixed.clone())
        },
    ];
    // A corrupt byte past a point: the header of the block after the second stored block given
    // the reserved type 11 (RFC 1951 §3.2.3), a data error.
    let mut corrupt = mixed.clone();
    corrupt[mixed_ends[1]] |= 0b110;
    for partial in [false, true] {
        cases.push(Case {
            partial,
            ..case("corrupt", corrupt.clone())
        });
        cases.push(Case {
            partial,
            predictor: Some(png_predictor),
            row_bytes: 301,
            ..case("corrupt png", {
                let mut data = png_data.clone();
                data[png_ends[1]] |= 0b110;
                data
            })
        });
    }
    // Budgets below the output, every 1500 bytes: some end inside a call that takes a point.
    for budget in (0..120_000).step_by(1500) {
        cases.push(Case {
            budget,
            ..case("budget", mixed.clone())
        });
        cases.push(Case {
            budget,
            partial: true,
            ..case("budget corrupt", corrupt.clone())
        });
    }
    // Truncations: inside a block, and at a stored block's end (byte-aligned).
    cases.push(case("cut inside", mixed[..mixed.len() / 2].to_vec()));
    cases.push(case("cut at end", stored[..ends[24]].to_vec()));
    cases.push(case("cut at end, mixed", mixed[..mixed_ends[2]].to_vec()));
    cases.push(Case {
        tail: true,
        predictor: Some(png_predictor),
        row_bytes: 301,
        ..case("cut png, tail", png_data[..png_data.len() * 3 / 4].to_vec())
    });
    // A wrong sum, `adler32` off and on; a foreign tail after a right sum.
    let mut wrong = mixed.clone();
    *wrong.last_mut().expect("sum") ^= 1;
    cases.push(case("wrong sum", wrong.clone()));
    cases.push(Case {
        adler32: true,
        ..case("wrong sum, adler32", wrong)
    });
    let mut foreign = mixed.clone();
    foreign.extend_from_slice(b"\r\nxyz");
    cases.push(case("foreign tail", foreign));
    for case in &cases {
        let (today, built, _) = both(case);
        assert_eq!(built, today, "{}", case.name);
    }
    // The build takes points: the mixed stream keeps an index.
    let (_, _, index) = both(&case("mixed", mixed));
    assert!(index.is_some_and(|i| i.points.len() > 8));
}

/// The full decode's rows of `row_bytes`.
fn full_rows(data: &[u8], predictor: Option<Predictor>, row_bytes: usize) -> Vec<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut work = Work::new(1 << 30);
    decode_predicted_with(
        data,
        &[Filter::Flate],
        &[Params::default()],
        predictor,
        1 << 30,
        &mut work,
        |b| bytes.extend_from_slice(b),
        false,
    )
    .expect("decode");
    bytes.chunks_exact(row_bytes).map(<[u8]>::to_vec).collect()
}

#[test]
fn resume_from_every_point() {
    let rows = 1101;
    let plain = noise(rows * 300, 3);
    let png = png_rows(rows, 301, &[2, 4, 2, 2, 4]);
    // Rows wider than the spacing: points that share a row share its prior row. In fixed blocks of
    // 4000 bytes the points fall every 36,000 bytes, the 10th in the 9th row with the 9th, and the
    // last row ends 40,010 bytes after it (within 2·`SPAN`).
    let wide = png_rows(10, 40_000, &[2, 4]);
    let cases = [
        ("none", zlib(&plain, Kinds::Mixed).0, None, 300),
        (
            "png",
            zlib(&png, Kinds::Mixed).0,
            Some(Predictor::new(15, 1, 8, 301).expect("predictor")),
            301,
        ),
        (
            "tiff 2",
            zlib(&plain, Kinds::Mixed).0,
            Some(Predictor::new(2, 3, 8, 100).expect("predictor")),
            300,
        ),
        (
            "png wide",
            zlib(&wide, Kinds::Fixed).0,
            Some(Predictor::new(15, 1, 8, 40_000).expect("predictor")),
            40_000,
        ),
    ];
    for (name, data, predictor, row_bytes) in cases {
        let full = full_rows(&data, predictor, row_bytes);
        let mut work = Work::new(1 << 30);
        let (_, index) = decode_indexed(
            &data,
            predictor,
            1 << 30,
            &mut work,
            |_| {},
            false,
            row_bytes,
            SPAN,
        )
        .expect("decode");
        let index = index.expect("index");
        assert!(index.points.len() >= 8, "{name}: points");
        assert!(index.points.iter().any(|p| p.bits > 0), "{name}: bits");
        assert!(
            index.points.iter().any(|p| p.out % index.stride != 0),
            "{name}: a point inside a row"
        );
        assert_eq!(index.rows as usize, full.len(), "{name}");
        if name == "png wide" {
            let shared = index
                .points
                .windows(2)
                .any(|pair| pair[0].row == pair[1].row);
            assert!(shared, "{name}: points sharing a row");
        }
        for point in &index.points {
            for from in [point.row.saturating_sub(1), point.row, point.row + 1] {
                let mut got = Vec::new();
                resume(&data, &index, from, |y, row| {
                    got.push((y, row.to_vec()));
                    true
                })
                .expect("resume");
                let want: Vec<(u64, Vec<u8>)> = (from..)
                    .zip(full.iter().skip(from as usize).cloned())
                    .collect();
                assert!(got == want, "{name}: from row {from}");
                // Stopped after a row: exactly up to it.
                let stop = from + 2;
                let mut got = Vec::new();
                resume(&data, &index, from, |y, row| {
                    got.push((y, row.to_vec()));
                    y < stop
                })
                .expect("resume");
                let count = (stop + 1 - from) as usize;
                assert!(
                    got[..] == want[..count.min(want.len())],
                    "{name}: from row {from}, stopped"
                );
            }
        }
    }
}

/// A forged wide row: `/Columns` of 40,000 bytes, 250 rows in stored blocks of 4000 bytes, so
/// points fall every 36,000 bytes and the last row ends 64,250 bytes after the last point that
/// serves a row (within 2·`SPAN`: without a cap the index is kept). Taken whole, the 276 windows
/// and the PNG prior rows of about 249 rows hold about 19 MB, nearly twice the 10 MB the data
/// decode to; the build stops taking points within `CAP`, and the decode is today's.
#[test]
fn index_memory_is_capped() {
    let row_bytes = 40_000;
    let png = png_rows(250, row_bytes, &[2]);
    let (data, _) = zlib(&png, Kinds::Stored);
    let wide = Case {
        predictor: Some(Predictor::new(15, 1, 8, row_bytes as i64).expect("predictor")),
        row_bytes,
        ..case("wide", data)
    };
    let (today, built, index) = both(&wide);
    assert_eq!(built, today);
    assert!(index.is_none_or(|i| i.bytes() <= CAP));
}
