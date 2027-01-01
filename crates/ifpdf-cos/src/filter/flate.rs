//! FlateDecode with a limit on the size of the result and an exact stream boundary.
//!
//! The zlib header (RFC 1950) and the adler32 checksum are parsed here, and the deflate data is
//! decompressed by `flate2` without the zlib wrapper. So it is visible where the stream ended:
//! inside the deflate data (`pdf.flate_truncated`), at the place of the sum (`pdf.flate_checksum`)
//! or before the end of `/Length` (the tail: one EOL — silently, more white space —
//! `pdf.flate_padding`, anything else — `pdf.flate_tail`). A wrong sum is a refusal, with the
//! repair kind `adler32` a warning (`pdf.repair_adler32`) and the data whole.
use flate2::{Decompress, FlushDecompress, Status};

use crate::error::{Error, Warning, limit, malformed};
use crate::lexer::whitespace;
use crate::repair::RepairKind;

/// What is allowed after the end of zlib inside the data.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Tail {
    /// Any tail is `pdf.flate_tail` (the old reading of xref streams in `pdfe-doc`).
    Exact,
    /// One EOL — silently (§7.3.8.2), more white space — `pdf.flate_padding`.
    Padded,
}

pub(super) const UNREADABLE: &str = "unreadable FlateDecode";
const TRUNCATED: &str = "incomplete FlateDecode";
const WRONG_SUM: &str =
    "FlateDecode: adler32 checksum differs from the data; the data is read whole";

pub(super) fn inflate(
    data: &[u8],
    budget: usize,
    append: impl FnMut(&[u8]),
    tail: Tail,
    adler32: bool,
) -> Result<Vec<Warning>, Error> {
    inflate_with(data, budget, append, tail, false, adler32, &mut 0)
}

/// The same; with `partial`, the bytes inflated by the call that reports a data error go to
/// `append` before the error (the bytes before the break of an `/ObjStm`); if they take the output
/// over `budget`, the error is the limit. `adler32` is the repair kind of that name: a wrong sum is
/// read on ([`finish`]). `read` becomes the count of the bytes of `data` up to the furthest one
/// looked at, after an error too.
pub(super) fn inflate_with(
    data: &[u8],
    budget: usize,
    mut append: impl FnMut(&[u8]),
    tail: Tail,
    partial: bool,
    adler32: bool,
    read: &mut usize,
) -> Result<Vec<Warning>, Error> {
    *read = data.len().min(2);
    let Some((header, body)) = data.split_first_chunk::<2>() else {
        // An empty stream or data shorter than the 2-byte header (RFC 1950 §2.2): a truncated
        // stream, whatever the one byte is (gs reads one CR byte as empty).
        return Ok(vec![truncated()]);
    };
    let [cmf, flg] = *header;
    if !valid_header(cmf, flg) {
        return Err(malformed(UNREADABLE));
    }
    let mut decoder = Decompress::new(false);
    let mut buffer = [0; 8192];
    let mut adler = Adler::default();
    loop {
        let previous_in = decoder.total_in();
        let previous_out = decoder.total_out();
        let input = body
            .get(previous_in as usize..)
            .ok_or_else(|| malformed(UNREADABLE))?;
        let result = decoder.decompress(input, &mut buffer, FlushDecompress::None);
        *read = 2 + decoder.total_in() as usize;
        let status = match result {
            Ok(status) => status,
            Err(_) if partial => {
                // Over the budget the limit is reported, as for whole data: the bytes kept must
                // not depend on the limit.
                if decoder.total_out() > budget as u64 {
                    return Err(limit("FlateDecode budget exceeded"));
                }
                let count = (decoder.total_out() - previous_out) as usize;
                if let Some(block) = buffer.get(..count) {
                    append(block);
                }
                return Err(malformed(UNREADABLE));
            }
            Err(_) => return Err(malformed(UNREADABLE)),
        };
        if decoder.total_out() > budget as u64 {
            return Err(limit("FlateDecode budget exceeded"));
        }
        let count = (decoder.total_out() - previous_out) as usize;
        let block = buffer.get(..count).ok_or_else(|| malformed(UNREADABLE))?;
        adler.update(block);
        append(block);
        if status == Status::StreamEnd {
            let rest = body
                .get(decoder.total_in() as usize..)
                .ok_or_else(|| malformed(UNREADABLE))?;
            return finish(rest, adler.value().to_be_bytes(), tail, adler32, read);
        }
        if decoder.total_in() == previous_in && decoder.total_out() == previous_out {
            return Ok(vec![truncated()]);
        }
    }
}

/// [`super::coded_end`] of FlateDecode: `work` pays the bytes read and those inflated. The end is
/// after the last block and after as many of the next four bytes as match the checksum: a missing,
/// cut or wrong one does not move it into what follows.
pub(super) fn coded_end(data: &[u8], work: &mut usize) -> Option<usize> {
    let (header, body) = data.split_first_chunk::<2>()?;
    let [cmf, flg] = *header;
    if !valid_header(cmf, flg) {
        return None;
    }
    let mut decoder = Decompress::new(false);
    let mut buffer = [0; 8192];
    let mut adler = Adler::default();
    loop {
        let (read, written) = (decoder.total_in(), decoder.total_out());
        let input = body.get(read as usize..)?;
        let input = input.get(..(*work).min(input.len())).unwrap_or(input);
        let result = decoder.decompress(input, &mut buffer, FlushDecompress::None);
        let count = (decoder.total_out() - written) as usize;
        let spent = (decoder.total_in() - read) as usize + count;
        *work = work.saturating_sub(spent);
        let status = result.ok()?;
        adler.update(buffer.get(..count)?);
        if status == Status::StreamEnd {
            let end = header.len() + decoder.total_in() as usize;
            let sum = adler.value().to_be_bytes();
            let rest = data.get(end..)?.iter();
            return Some(end + rest.zip(sum).take_while(|(byte, sum)| *byte == sum).count());
        }
        if spent == 0 {
            return None;
        }
    }
}

/// Method 8 (deflate) and a window of at most 32 KiB (RFC 1950, §2.2).
/// Whether `error` of [`inflate_with`] over `data` is a data error after a valid zlib
/// header: the message is that of a bad header too, which records no fault.
pub(super) fn data_error(error: &Error, data: &[u8]) -> bool {
    error.kind == crate::ErrorKind::Malformed
        && error.message == UNREADABLE
        && data
            .split_first_chunk::<2>()
            .is_some_and(|(header, _)| valid_header(header[0], header[1]))
}

/// A zlib header (RFC 1950, 2.2: CM 8, CINFO up to 7, FCHECK, no FDICT).
pub(super) fn valid_header(cmf: u8, flg: u8) -> bool {
    valid_cmf(cmf) && (u16::from(cmf) << 8 | u16::from(flg)) % 31 == 0 && flg & 0x20 == 0
}

fn valid_cmf(cmf: u8) -> bool {
    cmf & 0x0f == 8 && cmf >> 4 <= 7
}

/// The checksum and the tail after the end of the deflate data. A sum that is neither the data's
/// nor a cut start of it followed by white space only is wrong: a refusal, with `adler32` the first
/// four bytes (all, if fewer) are the wrong sum, `pdf.repair_adler32`, and the rest reads as the
/// tail after a right sum (RFC 1950 §2.3 asks for an error indication). `read` grows by the bytes
/// of `rest` up to the furthest one looked at.
pub(super) fn finish(
    rest: &[u8],
    expected: [u8; 4],
    tail: Tail,
    adler32: bool,
    read: &mut usize,
) -> Result<Vec<Warning>, Error> {
    let mut warnings = Vec::new();
    let start = *read;
    *read = start + expected.len().min(rest.len());
    // Whether only white space stands in `rest` from `from` on; the same bytes count once.
    let mut blank = |from: usize| {
        let after = rest.get(from..).unwrap_or_default();
        let other = after.iter().position(|byte| !whitespace(*byte));
        *read = (*read).max(start + from + other.map_or(after.len(), |at| at + 1));
        other.is_none()
    };
    let from = if rest.starts_with(&expected) {
        expected.len()
    } else {
        // The sum is missing or cut: the start of the sum, then only white space.
        let known = (0..expected.len().min(rest.len() + 1))
            .rev()
            .find(|count| expected.get(..*count) == rest.get(..*count) && blank(*count));
        match known {
            Some(known) => {
                warnings.push(Warning::new("pdf.flate_checksum", TRUNCATED));
                known
            }
            None if adler32 => {
                warnings.push(Warning::new(RepairKind::Adler32.code(), WRONG_SUM));
                expected.len()
            }
            None => return Err(malformed("invalid adler32 checksum in FlateDecode")),
        }
    };
    let after = rest.get(from..).unwrap_or_default();
    match tail {
        _ if after.is_empty() => {}
        Tail::Padded if matches!(after, b"\r" | b"\n" | b"\r\n") => {}
        Tail::Padded if blank(from) => warnings.push(Warning::new(
            "pdf.flate_padding",
            "white-space after FlateDecode beyond one EOL",
        )),
        _ => warnings.push(Warning::new(
            "pdf.flate_tail",
            "extra bytes after FlateDecode",
        )),
    }
    Ok(warnings)
}

pub(super) fn truncated() -> Warning {
    Warning::new("pdf.flate_truncated", TRUNCATED)
}

/// adler32 by RFC 1950, §8.2: the function of `zlib-rs` (vector where NEON or AVX2 is
/// available). The value is the same as that of the byte-by-byte count (the test is
/// `flate/tests.rs`).
pub(super) struct Adler(u32);

impl Default for Adler {
    fn default() -> Self {
        Self(1)
    }
}

impl Adler {
    pub(super) fn update(&mut self, bytes: &[u8]) {
        self.0 = zlib_rs::adler32::adler32(self.0, bytes);
    }

    pub(super) fn value(&self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests;
