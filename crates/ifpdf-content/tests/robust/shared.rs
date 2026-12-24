//! Byte replacements in content: shared by `tests/robust.rs` and the test over private samples.

use crate::common::*;
use ifpdf_content::{Interpreter, Options};
use ifpdf_model::{Bytes, Document, Limits};

/// The seed of the generators: the test is repeatable.
pub const SEED: u64 = 0x5112_c0de_2026_1128;

/// xorshift64*: pseudo-random numbers without dependencies.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The replacement bytes.
pub const REPLACEMENTS: [u8; 6] = [0x00, b'(', b'[', b'<', b'9', b'/'];

/// A run of the pages of a file (all or the first): the open and the run may refuse, but must not
/// crash.
pub fn exercise(bytes: &[u8], first_only: bool) {
    let Ok(doc) = Document::open(Bytes::from(bytes.to_vec()), &Limits::default()) else {
        return;
    };
    let Ok(read) = Interpreter::new(&doc, Options::default()) else {
        return;
    };
    let interpreter = read.value;
    let last = if first_only { 1 } else { doc.page_count() };
    for number in 1..=last {
        let Some(Ok(page)) = doc.page(number) else {
            continue;
        };
        let mut sink = Recorder {
            quiet: true,
            ..Recorder::default()
        };
        if interpreter.run(&page, &mut sink).is_ok() {
            assert_eq!(sink.depth, 0, "enter without leave");
        }
        let _ = interpreter.inks(&page);
    }
}

pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len())
        .position(|window| window == needle)
}

/// The replacement positions over all ranges of the file: all, if there are not more than 10,000,
/// otherwise 10,000 by the seed.
pub fn positions(ranges: &[std::ops::Range<usize>], rng: &mut Rng) -> Vec<usize> {
    let all: usize = ranges.iter().map(|range| range.len()).sum();
    let pick = |mut index: usize| {
        for range in ranges {
            if index < range.len() {
                return range.start + index;
            }
            index -= range.len();
        }
        0
    };
    if all <= 10_000 {
        return (0..all).map(pick).collect();
    }
    (0..10_000).map(|_| pick(rng.below(all))).collect()
}

/// Byte replacements in the data `ranges`: each position by each of six bytes.
pub fn mutate(
    bytes: &[u8],
    ranges: &[std::ops::Range<usize>],
    rng: &mut Rng,
    first_only: bool,
) -> usize {
    let mut runs = 0;
    let mut copy = bytes.to_vec();
    for position in positions(ranges, rng) {
        let original = copy[position];
        for replacement in REPLACEMENTS {
            copy[position] = replacement;
            exercise(&copy, first_only);
            runs += 1;
        }
        copy[position] = original;
    }
    runs
}
