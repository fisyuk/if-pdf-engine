//! LZW of a TIFF strip (TIFF 6.0, p. 57–61): codes from the high bit, width 9…12 bits with early
//! change (as LZWDecode of PDF with `/EarlyChange 1`). A strip starts with Clear (256) and ends
//! with EOI (257), padded to a byte boundary. Clear is written right after entry 4093 is written to
//! the table: there are no entries ≥ 4094 (p. 60).
//!
//! The code width is counted by the encoder's entry count `next`: 10 bits when `next` has reached
//! 512, and so on. The decoder adds an entry one code later and changes the width one code earlier
//! (`EarlyChange`), so the moments coincide. After the last data code the decoder will still add an
//! entry, so the width of EOI is counted with it.
//!
//! Run path. The encoder is greedy: the prefix grows while the string 'prefix + byte' is in the
//! table. The LZW dictionary is closed under prefixes, so if it holds `b^m` (byte `b` m times), it
//! also holds `b^1…b^(m−1)`: the lengths of pure runs of a byte in the dictionary go in a row from
//! 1 to the longest. A run of length `r` ahead of the prefix `b` is therefore passed without a
//! search per byte: the prefix becomes `b^min(1 + r, m)`, and if the run is longer than `m` — code
//! `b^m`, entry `b^(m+1)`, and again from `b`. This is the same stream of codes that the
//! byte-by-byte pass gives. Run accounting is by code, not by byte. The entry `b^(k+1)` appears
//! only on a miss, when the prefix is `b^k` and the byte is `b`; since `b^(k+1)` is not in the
//! table, `k` is the longest run length of `b` in it. So a new entry is a run only if the prefix is
//! the code of the longest run of this byte (`top`): one comparison per miss, no table by codes.
//! The run path is switched on only at the point where a code is emitted, when the emitted code is
//! a run of a byte of length not less than [`RUN_MIN`] and the new prefix is the same byte. The
//! byte-by-byte path does not see runs and does no extra work per byte.
//!
//! The table is a hash of 8192 places, the slot is packed into a `u64`: generation, key 'prefix +
//! byte' and code (chosen by measurement: a hash with a slot structure, a packed slot and a direct
//! table `[code][byte]` on an almost empty sheet, a full-bleed image).
//!

use crate::buf::Capped;
use crate::error::Error;

const CLEAR: u16 = 256;
const EOI: u16 = 257;
const FIRST: u16 = 258;
/// The number of entries at which Clear is written (after entry 4093).
const LIMIT: u16 = 4094;
const SLOTS: usize = 8192;
const MASK: usize = SLOTS - 1;
/// No more than 4096 codes (12 bits); entry codes are less than [`LIMIT`].
const CODES: usize = 4096;
/// The smallest run length of the emitted code at which the run path is switched on (8 gives the
/// smallest encoding total).
const RUN_MIN: u32 = 8;

/// The encoder of one strip after another; the table is reused.
pub(crate) struct Lzw {
    slots: Box<[u64; SLOTS]>,
    generation: u32,
    next: u16,
    width: u32,
    acc: u32,
    bits: u32,
    prefix: Option<u16>,
    /// The longest run of byte `b` in the table: `(length << 16) | code` of the string `b^length`;
    /// after `reset` — `(1 << 16) | b`.
    top: [u32; 256],
    /// Run codes: `runs[b · CODES + k]` — the code of the string `b^k`; valid for 2 ≤ k ≤ the
    /// length `top[b]`.
    runs: Vec<u16>,
}

/// `top` after `reset`: every byte has a run of length 1, the byte itself.
fn top_reset(top: &mut [u32; 256]) {
    for (byte, top) in (0u32..).zip(top.iter_mut()) {
        *top = (1 << 16) | byte;
    }
}

impl Lzw {
    pub(crate) fn new() -> Self {
        let mut top = [0; 256];
        top_reset(&mut top);
        Self {
            slots: Box::new([0u64; SLOTS]),
            generation: 0,
            next: FIRST,
            width: 9,
            acc: 0,
            bits: 0,
            prefix: None,
            top,
            runs: vec![0u16; 256 * CODES],
        }
    }

    /// Begin a strip: Clear in 9 bits.
    pub(crate) fn begin(&mut self, out: &mut Capped) -> Result<(), Error> {
        self.reset();
        self.prefix = None;
        self.acc = 0;
        self.bits = 0;
        self.emit(out, CLEAR)
    }

    pub(crate) fn feed(&mut self, out: &mut Capped, data: &[u8]) -> Result<(), Error> {
        let (mut prefix, rest) = match (self.prefix, data.split_first()) {
            (Some(prefix), _) => (prefix, data),
            (None, Some((&byte, rest))) => (u16::from(byte), rest),
            (None, None) => return Ok(()),
        };
        let result = self.feed_from(out, &mut prefix, rest);
        self.prefix = Some(prefix);
        result
    }

    fn feed_from(&mut self, out: &mut Capped, prefix: &mut u16, data: &[u8]) -> Result<(), Error> {
        let mut rest = data;
        while let Some((&byte, tail)) = rest.split_first() {
            rest = tail;
            let key = (u32::from(*prefix) << 8) | u32::from(byte);
            match self.find(key) {
                Ok(code) => *prefix = code,
                Err(at) => {
                    let run = self.add(out, at, key, *prefix, byte)?;
                    *prefix = u16::from(byte);
                    // the emitted code is a run of `byte` of length run − 1, the new prefix is the
                    // same byte
                    if run > RUN_MIN {
                        rest = self.absorb(out, prefix, byte, rest)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The run path: the prefix is `byte`, ahead in `rest` is a run of the same byte. The prefix
    /// absorbs the run by the codes `byte^k`; returns the rest of the input after the run.
    fn absorb<'a>(
        &mut self,
        out: &mut Capped,
        prefix: &mut u16,
        byte: u8,
        rest: &'a [u8],
    ) -> Result<&'a [u8], Error> {
        let ahead = rest.iter().position(|&b| b != byte).unwrap_or(rest.len());
        let tail = rest.get(ahead..).unwrap_or_default();
        // the run length of the prefix and how many of its bytes ahead are not yet absorbed
        let mut have = 1usize;
        let mut left = ahead;
        loop {
            let most = usize::from(self.longest(byte));
            if left <= most - have {
                *prefix = self.run_code(byte, have + left)?;
                return Ok(tail);
            }
            left -= most - have;
            let code = self.run_code(byte, most)?;
            // `byte^(most+1)` is not in the table: run lengths in the dictionary go in a row
            let key = (u32::from(code) << 8) | u32::from(byte);
            let Err(at) = self.find(key) else {
                return Err(Error::Codec(format!(
                    "LZW: string of length {} is already in the table",
                    most + 1
                )));
            };
            self.add(out, at, key, code, byte)?;
            *prefix = u16::from(byte);
            have = 1;
            left -= 1;
        }
    }

    /// A miss: the code of the prefix, the entry 'prefix + byte' under the code `next`, then Clear
    /// or width growth. Returns the run length of the new entry (0 — not a run).
    fn add(
        &mut self,
        out: &mut Capped,
        at: usize,
        key: u32,
        prefix: u16,
        byte: u8,
    ) -> Result<u32, Error> {
        self.emit(out, prefix)?;
        let code = self.next;
        self.put(at, key, code);
        let mut len = 0;
        if let Some(top) = self.top.get_mut(usize::from(byte))
            && *top as u16 == prefix
        {
            len = (*top >> 16) + 1;
            *top = (len << 16) | u32::from(code);
            if let Some(slot) = self.runs.get_mut(usize::from(byte) * CODES + len as usize) {
                *slot = code;
            }
        }
        self.next += 1;
        self.advance(out)?;
        Ok(len)
    }

    /// The longest run length of `byte` in the table, at least 1.
    fn longest(&self, byte: u8) -> u16 {
        (self.top.get(usize::from(byte)).copied().unwrap_or(1 << 16) >> 16) as u16
    }

    /// The code of the string `byte^len` (1 ≤ len ≤ `longest(byte)`).
    fn run_code(&self, byte: u8, len: usize) -> Result<u16, Error> {
        if len == 1 {
            return Ok(u16::from(byte));
        }
        self.runs
            .get(usize::from(byte) * CODES + len)
            .copied()
            .ok_or_else(|| Error::Codec(format!("LZW: no string of length {len}")))
    }

    /// Finish a strip: the last code, EOI, padding with zeros to a byte.
    pub(crate) fn finish(&mut self, out: &mut Capped) -> Result<(), Error> {
        if let Some(prefix) = self.prefix.take() {
            self.emit(out, prefix)?;
            // the entry the decoder will add after reading this code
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

    /// After a new entry: Clear at 4094 entries, otherwise width growth.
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
            self.slots.fill(0);
            self.generation = 1;
        }
        self.next = FIRST;
        self.width = 9;
        top_reset(&mut self.top);
    }

    /// The code of entry `key` or a place for it: the slot is `(generation << 32) | (key << 12) |
    /// code`.
    fn find(&self, key: u32) -> Result<u16, usize> {
        let tag = u64::from(self.generation) << 32;
        let want = u64::from(key) << 12;
        let mut at = (key.wrapping_mul(0x9E37_79B1) >> 19) as usize & MASK;
        loop {
            match self.slots.get(at) {
                Some(&slot) if slot & 0xFFFF_FFFF_0000_0000 == tag => {
                    if slot & 0xFFFF_F000 == want {
                        return Ok((slot & 0xFFF) as u16);
                    }
                }
                _ => return Err(at),
            }
            at = (at + 1) & MASK;
        }
    }

    /// Entry `key` with code `code` at place `at` from [`Self::find`].
    fn put(&mut self, at: usize, key: u32, code: u16) {
        let tag = u64::from(self.generation) << 32;
        if let Some(slot) = self.slots.get_mut(at) {
            *slot = tag | (u64::from(key) << 12) | u64::from(code);
        }
    }

    #[inline]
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

#[cfg(test)]
mod tests;
