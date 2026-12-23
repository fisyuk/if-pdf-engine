//! LZW oracle: the encoder before the run path is the reference; the new encoder gives the same
//! stream of bytes on random strips with any cutting of the `feed` input, the same refusal at the
//! ceiling and the same stream across the overflow of the table generation.

use super::*;

//
mod oracle {
    use super::{CLEAR, Capped, EOI, Error, FIRST, LIMIT, MASK, SLOTS};

    #[derive(Clone, Copy, Default)]
    struct Slot {
        key: u32,
        code: u16,
        generation: u32,
    }

    pub(super) struct Lzw {
        slots: Vec<Slot>,
        generation: u32,
        next: u16,
        width: u32,
        acc: u32,
        bits: u32,
        prefix: Option<u16>,
    }

    impl Lzw {
        pub(super) fn new() -> Self {
            Self {
                slots: vec![Slot::default(); SLOTS],
                generation: 0,
                next: FIRST,
                width: 9,
                acc: 0,
                bits: 0,
                prefix: None,
            }
        }

        pub(super) fn begin(&mut self, out: &mut Capped) -> Result<(), Error> {
            self.reset();
            self.prefix = None;
            self.acc = 0;
            self.bits = 0;
            self.emit(out, CLEAR)
        }

        pub(super) fn feed(&mut self, out: &mut Capped, data: &[u8]) -> Result<(), Error> {
            for &byte in data {
                let Some(prefix) = self.prefix else {
                    self.prefix = Some(u16::from(byte));
                    continue;
                };
                let key = (u32::from(prefix) << 8) | u32::from(byte);
                match self.find(key) {
                    Ok(code) => self.prefix = Some(code),
                    Err(at) => {
                        self.emit(out, prefix)?;
                        if let Some(slot) = self.slots.get_mut(at) {
                            *slot = Slot {
                                key,
                                code: self.next,
                                generation: self.generation,
                            };
                        }
                        self.next += 1;
                        self.advance(out)?;
                        self.prefix = Some(u16::from(byte));
                    }
                }
            }
            Ok(())
        }

        pub(super) fn finish(&mut self, out: &mut Capped) -> Result<(), Error> {
            if let Some(prefix) = self.prefix.take() {
                self.emit(out, prefix)?;
                self.next += 1;
                self.advance(out)?;
            }
            self.emit(out, EOI)?;
            if self.bits > 0 {
                let byte = (self.acc << (8 - self.bits)) as u8;
                out.push_byte(byte)?;
                self.acc = 0;
                self.bits = 0;
            }
            Ok(())
        }

        fn advance(&mut self, out: &mut Capped) -> Result<(), Error> {
            if self.next == LIMIT {
                self.emit(out, CLEAR)?;
                self.reset();
            } else if u32::from(self.next) > (1u32 << self.width) - 1 {
                self.width += 1;
            }
            Ok(())
        }

        fn reset(&mut self) {
            self.generation = self.generation.wrapping_add(1);
            if self.generation == 0 {
                self.slots.fill(Slot::default());
                self.generation = 1;
            }
            self.next = FIRST;
            self.width = 9;
        }

        fn find(&self, key: u32) -> Result<u16, usize> {
            let mut at = (key.wrapping_mul(0x9E37_79B1) >> 19) as usize & MASK;
            loop {
                match self.slots.get(at) {
                    Some(slot) if slot.generation == self.generation => {
                        if slot.key == key {
                            return Ok(slot.code);
                        }
                    }
                    _ => return Err(at),
                }
                at = (at + 1) & MASK;
            }
        }

        fn emit(&mut self, out: &mut Capped, code: u16) -> Result<(), Error> {
            self.acc = (self.acc << self.width) | u32::from(code);
            self.bits += self.width;
            while self.bits >= 8 {
                self.bits -= 8;
                out.push_byte((self.acc >> self.bits) as u8)?;
            }
            self.acc &= (1u32 << self.bits) - 1;
            Ok(())
        }
    }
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

    /// Uniform in 0..n (n > 0).
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Log-uniform in 1..=most.
    fn log(&mut self, most: usize) -> usize {
        let bits = usize::BITS - most.leading_zeros();
        let top = 1usize << self.below(bits as usize + 1);
        (1 + self.below(top)).min(most)
    }
}

/// A strip: rows of width `width`, interleaved with runs of one byte (up to 10⁵ long), noise from
/// an alphabet of `alphabet` bytes and 16-bit words (period 2); runs go across row boundaries.
fn strip(rng: &mut Rng, total: usize) -> Vec<u8> {
    let size = rng.log(256);
    let mut alphabet: Vec<u8> = (0..=255u8).collect();
    for i in (1..alphabet.len()).rev() {
        let j = rng.below(i + 1);
        alphabet.swap(i, j);
    }
    alphabet.truncate(size);
    let mut data = Vec::with_capacity(total);
    while data.len() < total {
        let left = total - data.len();
        let pick = |rng: &mut Rng| alphabet[rng.below(alphabet.len())];
        match rng.below(4) {
            0 | 1 => {
                let byte = pick(rng);
                let len = rng.log(100_000).min(left);
                data.extend(std::iter::repeat_n(byte, len));
            }
            2 => {
                let len = rng.log(4096).min(left);
                data.extend((0..len).map(|_| pick(rng)));
            }
            _ => {
                let word = [pick(rng), pick(rng)];
                let len = rng.log(20_000).min(left);
                data.extend(word.iter().copied().cycle().take(len));
            }
        }
    }
    data
}

/// The stream of the new encoder: strips `strips`, the input of each in random pieces (including
/// empty ones and one byte at a time).
fn encode_new(lzw: &mut Lzw, rng: &mut Rng, strips: &[Vec<u8>], cap: u64) -> (Vec<u8>, bool) {
    let mut out = Capped::new(cap);
    let result = (|| {
        for data in strips {
            lzw.begin(&mut out)?;
            let mut rest = data.as_slice();
            while !rest.is_empty() {
                let n = match rng.below(4) {
                    0 => 0,
                    1 => 1,
                    2 => rng.log(64),
                    _ => rng.log(rest.len()),
                }
                .min(rest.len());
                let (head, tail) = rest.split_at(n);
                lzw.feed(&mut out, head)?;
                rest = tail;
            }
            lzw.feed(&mut out, &[])?;
            lzw.finish(&mut out)?;
        }
        Ok::<(), Error>(())
    })();
    let failed = matches!(result, Err(Error::Cap { .. }));
    assert!(result.is_ok() || failed, "{result:?}");
    (out.into_vec(), failed)
}

/// The reference stream: strips `strips`, the input in rows of width `width`.
fn encode_old(strips: &[Vec<u8>], width: usize, cap: u64) -> (Vec<u8>, bool) {
    let mut lzw = oracle::Lzw::new();
    let mut out = Capped::new(cap);
    let result = (|| {
        for data in strips {
            lzw.begin(&mut out)?;
            for row in data.chunks(width.max(1)) {
                lzw.feed(&mut out, row)?;
            }
            lzw.finish(&mut out)?;
        }
        Ok::<(), Error>(())
    })();
    let failed = matches!(result, Err(Error::Cap { .. }));
    assert!(result.is_ok() || failed, "{result:?}");
    (out.into_vec(), failed)
}

#[test]
fn runs_give_the_oracle_stream_on_random_strips() {
    let mut rng = Rng(0x5137_0001);
    let mut cases = 0;
    let mut bytes = 0usize;
    while cases < 10_000 {
        // several strips by one encoder, as strips of one file
        let count = 1 + rng.below(3);
        let width = 1 + rng.below(5000);
        let strips: Vec<Vec<u8>> = (0..count)
            .map(|_| {
                let total = if rng.below(50) == 0 {
                    100_000 + rng.below(100_000)
                } else {
                    rng.log(1 << 14)
                };
                strip(&mut rng, total)
            })
            .collect();
        bytes += strips.iter().map(Vec::len).sum::<usize>();
        let (old, _) = encode_old(&strips, width, u64::MAX);
        let (new, _) = encode_new(&mut Lzw::new(), &mut rng, &strips, u64::MAX);
        assert!(old == new, "case {cases}: width {width}, strips {count}");
        cases += count;
    }
    assert!(bytes > 10_000_000, "too little input: {bytes}");
}

#[test]
fn clear_inside_a_run_gives_the_oracle_stream() {
    // the table is almost full, then a long run: Clear falls on the run path
    let mut rng = Rng(0x5137_0002);
    for case in 0..200 {
        let mut lzw = Lzw::new();
        let mut out = Capped::new(u64::MAX);
        lzw.begin(&mut out).unwrap();
        let mut data = Vec::new();
        // a run, so that the run path already knows long `b^k`
        let byte = rng.below(256) as u8;
        let long = 200 + rng.below(3000);
        data.extend(std::iter::repeat_n(byte, long));
        lzw.feed(&mut out, &data).unwrap();
        // noise until a few entries are left before Clear
        let stop = LIMIT - 1 - rng.below(40) as u16;
        while lzw.next < stop || lzw.next > LIMIT - 1 {
            let noise = [rng.next() as u8];
            data.extend_from_slice(&noise);
            lzw.feed(&mut out, &noise).unwrap();
        }
        let run: Vec<u8> = std::iter::repeat_n(byte, 1 + rng.below(20_000)).collect();
        data.extend_from_slice(&run);
        lzw.feed(&mut out, &run).unwrap();
        lzw.finish(&mut out).unwrap();
        let (old, _) = encode_old(&[data], usize::MAX, u64::MAX);
        assert!(old == out.into_vec(), "case {case}");
    }
}

#[test]
fn cap_fails_at_the_same_byte_as_the_oracle() {
    let mut rng = Rng(0x5137_0003);
    for case in 0..2000 {
        let width = 1 + rng.below(300);
        let total = rng.log(1 << 13);
        let second = rng.log(1 << 12);
        let strips = vec![strip(&mut rng, total), strip(&mut rng, second)];
        let (full, _) = encode_old(&strips, width, u64::MAX);
        let cap = rng.below(full.len() + 2) as u64;
        let (old, old_failed) = encode_old(&strips, width, cap);
        let (new, new_failed) = encode_new(&mut Lzw::new(), &mut rng, &strips, cap);
        assert_eq!(old_failed, new_failed, "case {case}: ceiling {cap}");
        assert_eq!(old.len(), new.len(), "case {case}: ceiling {cap}");
        assert!(old == new, "case {case}: ceiling {cap}");
    }
}

#[test]
fn generation_overflow_gives_the_oracle_stream() {
    // The table keeps entries of small generations, then the generation jumps to u32::MAX and
    // passes through 0: without cleaning at the overflow the old entries of generations 1, 2, …
    // would come back to life.
    let mut rng = Rng(0x5137_0004);
    for start in [u32::MAX - 3, u32::MAX - 1, u32::MAX] {
        let make = |rng: &mut Rng, n: usize| -> Vec<Vec<u8>> {
            (0..n)
                .map(|i| {
                    let total = if i % 3 == 0 { 30_000 } else { rng.log(4000) };
                    strip(rng, total)
                })
                .collect()
        };
        let before = make(&mut rng, 12);
        let after = make(&mut rng, 12);
        let mut lzw = Lzw::new();
        let (mut new, _) = encode_new(&mut lzw, &mut rng, &before, u64::MAX);
        let small = lzw.generation;
        assert!((12..1000).contains(&small), "generation {small}");
        lzw.generation = start;
        new.extend(encode_new(&mut lzw, &mut rng, &after, u64::MAX).0);
        assert!(
            (1..=small).contains(&lzw.generation),
            "the generation did not pass through 0: {}",
            lzw.generation
        );
        let (mut old, _) = encode_old(&before, 97, u64::MAX);
        old.extend(encode_old(&after, 97, u64::MAX).0);
        assert!(old == new, "generation start {start}");
    }
}
