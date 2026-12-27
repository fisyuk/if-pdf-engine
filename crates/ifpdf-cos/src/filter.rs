//! Stream decompression: FlateDecode, LZWDecode, ASCIIHexDecode, ASCII85Decode, RunLengthDecode and
//! chains of them. ISO 32000-1:2008, §7.4.
//!
//! Each filter in the chain is limited by the same budget as the result and stops as soon as its
//! output exceeds the budget. Beyond that the output of all filters is limited by the work counter
//! [`Work`] held by the caller.
//!
//!
//!
use std::borrow::Cow;

use crate::error::{Error, Warning, limit, malformed, unsupported};
use crate::lexer::whitespace;

mod flate;
mod index;
mod predictor;
#[allow(unsafe_code)]
mod zran;

#[doc(hidden)]
pub use index::{FlateIndex, decode_indexed, resume};
pub use predictor::{MAX_COLORS_PNG, MAX_COLORS_TIFF, Predictor, PredictorKind};

/// The longest accepted filter chain.
pub const MAX_FILTERS: usize = 4;
/// How many bytes accumulate before being passed to `append`.
const CHUNK: usize = 8192;

/// A filter of the `/Filter` chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Filter {
    Flate,
    Lzw,
    AsciiHex,
    Ascii85,
    RunLength,
}

impl Filter {
    /// The full or abbreviated name (§8.9.7, Table 94); abbreviations are accepted for all filters
    /// alike.
    pub fn from_name(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"FlateDecode" | b"Fl" => Self::Flate,
            b"LZWDecode" | b"LZW" => Self::Lzw,
            b"ASCIIHexDecode" | b"AHx" => Self::AsciiHex,
            b"ASCII85Decode" | b"A85" => Self::Ascii85,
            b"RunLengthDecode" | b"RL" => Self::RunLength,
            _ => return None,
        })
    }
}

/// The checked `/DecodeParms` of one filter: `/EarlyChange` of LZW is significant (§7.4.4.3, Table
/// 8; default 1). The predictor of the last filter is passed separately — [`decode_predicted`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Params {
    pub early_change: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self { early_change: true }
    }
}

/// The remainder of the decompression work counter. The caller holds it: `File` does not keep a
/// counter, and the decompression result does not depend on what was decompressed before on the
/// same file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Work {
    left: usize,
    /// Pass the incomplete last predictor row; off in [`Work::new`].
    tail: bool,
    /// Pass the bytes inflated before a data error; off in [`Work::new`].
    partial: bool,
    /// The fault of the last decode with [`Work::set_partial`] on.
    fault: Option<Fault>,
}

/// The fault that ended a decode with the switch of [`Work::set_partial`] on, for a chain of one
/// `/FlateDecode` with or without a predictor; the error returned keeps its kind and message.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// Deflate data that does not decode after a valid zlib header.
    Inflate,
    /// A PNG predictor row whose algorithm tag is 5 or greater.
    PngTag,
}

impl Work {
    pub fn new(limit: usize) -> Self {
        Self {
            left: limit,
            tail: false,
            partial: false,
            fault: None,
        }
    }

    pub fn left(&self) -> usize {
        self.left
    }

    /// The switch of the incomplete last predictor row: on, a Flate or LZW predictor passes the
    /// bytes of a last row that ends inside the row, decoded over its own bytes, with the warning
    /// `pdf.gs_repair`; off (the default), the row is dropped. Measured for image data with
    /// `/Colors 1`: its caller is the image reader only.
    pub fn set_tail(&mut self, on: bool) {
        self.tail = on;
    }

    /// The switch of a decode fault: on, for a chain of one `/FlateDecode` (with or without a
    /// predictor), the inflater passes the bytes of the call that meets a data error before it,
    /// and the fault is recorded for [`Work::fault`]: a data error after a valid zlib header or a
    /// PNG row tag of 5 or more. A bad zlib header records nothing. Off (the default), the bytes
    /// of that call are dropped. Setting it clears the recorded fault.
    pub fn set_partial(&mut self, on: bool) {
        self.partial = on;
        self.fault = None;
    }

    /// The fault recorded by the last decode with [`Work::set_partial`] on.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }
}

/// Decompress `data` with the chain `filters` and parameters `params` (one per filter). `append`
/// receives the result in parts and in total not more than `budget` bytes.
///
/// The output of each filter is subtracted from `work`, and the filter stops as soon as the output
/// exceeds the remainder. An error costs as much: the whole cap of the filter that hit it, the bytes
/// produced before any other error. Without filters there is no decompression, and the counter does
/// not change ([`decode_predicted`] says whose duty those bytes are).
pub fn decode(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
) -> Result<Vec<Warning>, Error> {
    decode_predicted(data, filters, params, None, budget, work, append)
}

/// The same with a predictor on the output of the last filter (Flate or LZW): rows go to `append`
/// as decompression proceeds, a row error comes after the rows already delivered. A row longer than
/// `budget` is a failure before allocation. An incomplete last row is passed only with the switch
/// of [`Work::set_tail`] on.
///
/// The bytes of a stream without a filter are not subtracted from `work`: nothing is decompressed.
/// A caller that bounds the bytes it takes counts them itself, once.
pub fn decode_predicted(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    predictor: Option<Predictor>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
) -> Result<Vec<Warning>, Error> {
    decode_predicted_with(
        data, filters, params, predictor, budget, work, append, false,
    )
}

/// The same; `adler32` is the repair kind of that name for every FlateDecode link: a wrong sum is
/// `pdf.repair_adler32` and the data whole. The callers set it from the repair set of the file the
/// data belongs to.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_predicted_with(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    predictor: Option<Predictor>,
    budget: usize,
    work: &mut Work,
    mut append: impl FnMut(&[u8]),
    adler32: bool,
) -> Result<Vec<Warning>, Error> {
    if filters.len() > MAX_FILTERS {
        return Err(unsupported("filter chain longer than 4"));
    }
    if params.len() != filters.len() {
        return Err(malformed("/DecodeParms length differs from /Filter length"));
    }
    let mut links = filters.iter().zip(params);
    if predictor.is_some() && !matches!(filters.last(), Some(Filter::Flate | Filter::Lzw)) {
        return Err(malformed("predictor on neither Flate nor LZW"));
    }
    let Some((last, last_params)) = links.next_back() else {
        if data.len() > budget {
            return Err(over_budget());
        }
        append(data);
        return Ok(Vec::new());
    };
    let mut warnings = Vec::new();
    let mut current = Cow::Borrowed(data);
    for (filter, params) in links {
        let mut next = Vec::new();
        charged(budget, work, |cap, produced| {
            warnings.extend(link(
                *filter,
                *params,
                &current,
                cap,
                produced,
                |block| next.extend_from_slice(block),
                adler32,
                false,
            )?);
            Ok(())
        })?;
        current = Cow::Owned(next);
    }
    let mut unpredict = predictor
        .map(|p| predictor::Unpredict::new(p, budget))
        .transpose()?;
    // The fault is recorded only for a chain of one `/FlateDecode`.
    let single = work.partial && filters.len() == 1 && *last == Filter::Flate;
    let result = charged(budget, work, |cap, produced| {
        warnings.extend(link(
            *last,
            *last_params,
            &current,
            cap,
            produced,
            |block| match unpredict.as_mut() {
                Some(unpredict) => unpredict.push(block, &mut append),
                None => append(block),
            },
            adler32,
            single,
        )?);
        Ok(())
    });
    if let Err(error) = result {
        if single && flate::data_error(&error, &current) {
            work.fault = Some(Fault::Inflate);
        }
        return Err(error);
    }
    if let Some(mut unpredict) = unpredict {
        if let Some(error) = unpredict.error.take() {
            if single && error.message == predictor::TAG_5 {
                work.fault = Some(Fault::PngTag);
            }
            return Err(error);
        }
        if work.tail {
            warnings.extend(unpredict.tail(&mut append)?);
        }
    }
    Ok(warnings)
}

/// [`decode_predicted`] with `adler32`, the repair kind of that name in the caller's set, for every
/// FlateDecode link: a wrong sum is `pdf.repair_adler32` and the data whole. For data that belong
/// to no stream object, such as inline image data.
#[allow(clippy::too_many_arguments)]
pub fn decode_predicted_repair(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    predictor: Option<Predictor>,
    budget: usize,
    work: &mut Work,
    append: impl FnMut(&[u8]),
    adler32: bool,
) -> Result<Vec<Warning>, Error> {
    decode_predicted_with(
        data, filters, params, predictor, budget, work, append, adler32,
    )
}

/// A zlib stream exactly to the end of `data`: any tail after the end of zlib is `pdf.flate_tail`.
/// Only for the old reading of xref streams in `pdfe-doc`.
pub fn inflate(
    data: &[u8],
    budget: usize,
    append: impl FnMut(&[u8]),
) -> Result<Vec<Warning>, Error> {
    flate::inflate(data, budget, append, flate::Tail::Exact, false)
}

/// Decoding a structural stream (xref, `/ObjStm`): FlateDecode by the Flate table. On a data error
/// `append` has received every byte inflated before it ([`inflater_error`] tells such an error).
/// `adler32`: the repair kind of that name in the opener's set.
pub(crate) fn inflate_structural(
    data: &[u8],
    budget: usize,
    append: impl FnMut(&[u8]),
    adler32: bool,
) -> Result<Vec<Warning>, Error> {
    flate::inflate_with(data, budget, append, flate::Tail::Padded, true, adler32)
}

/// The inflater reported a data error: a bad zlib header or deflate data that does not decode. A
/// wrong or missing checksum and a limit are not such errors.
pub(crate) fn inflater_error(error: &Error) -> bool {
    error.kind == crate::ErrorKind::Malformed && error.message == flate::UNREADABLE
}

/// The structural entry: an xref stream or an `/ObjStm` under any chain of the general filters,
/// over [`decode`] and [`decode_predicted`] (ISO 32000-2 §7.5.7, §7.5.8.2).
///
/// `work` is the remainder of `Limits::structural`: the output of every link, the intermediate ones
/// included, is subtracted from it. A link before the last is capped by that remainder only, since
/// its output may be longer than the final one. The last link is capped by `xref_size`, the size
/// of an xref stream before the predictor, or by the remainder for an `/ObjStm`. An output of the
/// last link longer than `xref_size` is `pdf.malformed`; the remainder exceeded is `pdf.limit`. A
/// last predictor row that ends inside the row is `pdf.malformed`. `adler32`: the repair kind of
/// that name in the opener's set, for every FlateDecode link.
pub(crate) fn decode_structural(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    predictor: Option<Predictor>,
    xref_size: Option<usize>,
    work: &mut Work,
    adler32: bool,
) -> Result<(Vec<u8>, Vec<Warning>), Error> {
    if filters.len() > MAX_FILTERS {
        return Err(unsupported("filter chain longer than 4"));
    }
    let split = filters.len().saturating_sub(1);
    let (Some((leading, last)), Some((leading_params, last_params))) = (
        filters.split_at_checked(split),
        params.split_at_checked(split),
    ) else {
        return Err(malformed("/DecodeParms length differs from /Filter length"));
    };
    if last.is_empty() {
        // No filter: the bytes themselves count.
        work.left = work.left.checked_sub(data.len()).ok_or_else(over_budget)?;
        return Ok((data.to_vec(), Vec::new()));
    }
    let mut warnings = Vec::new();
    let mut middle = Vec::new();
    let input = if leading.is_empty() {
        data
    } else {
        let remainder = work.left;
        warnings.extend(decode_predicted_with(
            data,
            leading,
            leading_params,
            None,
            remainder,
            work,
            |block| middle.extend_from_slice(block),
            adler32,
        )?);
        &middle
    };
    let before = work.left;
    let budget = xref_size.unwrap_or(before);
    let mut out = Vec::new();
    warnings.extend(
        decode_predicted_with(
            input,
            last,
            last_params,
            predictor,
            budget,
            work,
            |block| out.extend_from_slice(block),
            adler32,
        )
        .map_err(|error| {
            if error.kind == crate::ErrorKind::Limit && xref_size.is_some() && budget <= before {
                malformed("decoded xref size exceeds /W and /Index")
            } else {
                error
            }
        })?,
    );
    if let Some(predictor) = predictor {
        let row = predictor.row_bytes() + u64::from(predictor.kind == PredictorKind::Png);
        let produced = (before - work.left) as u64;
        if row == 0 || !produced.is_multiple_of(row) {
            return Err(malformed(
                "last predictor row of a structural stream is incomplete",
            ));
        }
    }
    Ok((out, warnings))
}

/// The chains of an `/ObjStm` whose broken deflate data gs reads as plain FlateDecode, both
/// measured: FlateDecode last, under no predictor or a PNG one, after nothing or ASCIIHexDecode,
/// and not FlateDecode alone with no predictor (the present path).
pub(crate) fn breaks_like_flate(filters: &[Filter], predictor: Option<Predictor>) -> bool {
    let png = predictor.is_none_or(|predictor| predictor.kind == PredictorKind::Png);
    let shape = match filters {
        [Filter::Flate] => predictor.is_some(),
        [Filter::AsciiHex, Filter::Flate] => true,
        _ => false,
    };
    png && shape
}

/// What [`decode_structural_broken`] answers: the bytes, the warnings and the inflater's refusal
/// where the data broke.
pub(crate) type Broken = (Vec<u8>, Vec<Warning>, Option<Error>);

/// [`decode_structural`] of an `/ObjStm` for a chain of [`breaks_like_flate`]: an inflater data
/// error of the last link after whole predictor rows answers the bytes before it and that error;
/// a break inside a row, and every other error, is the refusal.
pub(crate) fn decode_structural_broken(
    data: &[u8],
    filters: &[Filter],
    params: &[Params],
    predictor: Option<Predictor>,
    work: &mut Work,
    adler32: bool,
) -> Result<Broken, Error> {
    let (Some((Filter::Flate, leading)), Some((_, leading_params))) =
        (filters.split_last(), params.split_last())
    else {
        return Err(malformed("/DecodeParms length differs from /Filter length"));
    };
    let mut warnings = Vec::new();
    let mut middle = Vec::new();
    let input = if leading.is_empty() {
        data
    } else {
        let remainder = work.left;
        warnings.extend(decode_predicted_with(
            data,
            leading,
            leading_params,
            None,
            remainder,
            work,
            |block| middle.extend_from_slice(block),
            adler32,
        )?);
        &middle
    };
    let budget = work.left;
    let mut unpredict = predictor
        .map(|p| predictor::Unpredict::new(p, budget))
        .transpose()?;
    let mut out = Vec::new();
    let mut produced = 0usize;
    let result = flate::inflate_with(
        input,
        budget,
        |block| {
            produced += block.len();
            match unpredict.as_mut() {
                Some(unpredict) => unpredict.push(block, &mut |row| out.extend_from_slice(row)),
                None => out.extend_from_slice(block),
            }
        },
        flate::Tail::Padded,
        true,
        adler32,
    );
    work.left = work.left.checked_sub(produced).ok_or_else(over_budget)?;
    if let Some(error) = unpredict
        .as_mut()
        .and_then(|unpredict| unpredict.error.take())
    {
        return Err(error);
    }
    let row = predictor.map_or(1, |p| {
        p.row_bytes() + u64::from(p.kind == PredictorKind::Png)
    });
    let whole = row != 0 && (produced as u64).is_multiple_of(row);
    match result {
        Ok(more) => {
            warnings.extend(more);
            if !whole {
                return Err(malformed(
                    "last predictor row of a structural stream is incomplete",
                ));
            }
            Ok((out, warnings, None))
        }
        Err(error) if inflater_error(&error) && whole => Ok((out, warnings, Some(error))),
        Err(error) => Err(error),
    }
}

/// A link with the limit `min(budget, work)`; its output is subtracted from `work`, on an error
/// too: the whole cap when the link hit it, else the bytes produced before the error. If the link
/// hit the remainder of the counter, not the stream budget, the refusal names the counter.
fn charged(
    budget: usize,
    work: &mut Work,
    run: impl FnOnce(usize, &mut usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let cap = budget.min(work.left);
    let mut produced = 0;
    let result = run(cap, &mut produced);
    let limited = matches!(&result, Err(error) if error.kind == crate::ErrorKind::Limit);
    work.left -= if limited { cap } else { produced.min(cap) };
    if limited && cap < budget {
        return Err(limit("total decompression budget of the file exceeded"));
    }
    result
}

/// One link; `produced` is the number of its output bytes, after an error too.
#[allow(clippy::too_many_arguments)]
fn link(
    filter: Filter,
    params: Params,
    data: &[u8],
    budget: usize,
    produced: &mut usize,
    mut append: impl FnMut(&[u8]),
    adler32: bool,
    partial: bool,
) -> Result<Vec<Warning>, Error> {
    if filter == Filter::Flate {
        let append = |block: &[u8]| {
            *produced += block.len();
            append(block);
        };
        return flate::inflate_with(data, budget, append, flate::Tail::Padded, partial, adler32);
    }
    let mut out = Output {
        append,
        buffer: Vec::with_capacity(CHUNK.min(budget)),
        left: budget,
    };
    let result = match filter {
        Filter::Lzw => lzw(data, params.early_change, &mut out),
        Filter::AsciiHex => ascii_hex(data, &mut out),
        Filter::Ascii85 => ascii85(data, &mut out),
        Filter::RunLength => run_length(data, &mut out),
        Filter::Flate => Err(malformed("unreadable FlateDecode")),
    };
    *produced = budget - out.left;
    result?;
    out.finish();
    Ok(Vec::new())
}

fn over_budget() -> Error {
    limit("decompression budget of the stream exceeded")
}

/// The output of a link: accumulates bytes and counts the budget before passing them on.
struct Output<F: FnMut(&[u8])> {
    append: F,
    buffer: Vec<u8>,
    left: usize,
}

impl<F: FnMut(&[u8])> Output<F> {
    fn reserve(&mut self, count: usize) -> Result<(), Error> {
        self.left = self.left.checked_sub(count).ok_or_else(over_budget)?;
        Ok(())
    }

    fn flush_full(&mut self) {
        if self.buffer.len() >= CHUNK {
            (self.append)(&self.buffer);
            self.buffer.clear();
        }
    }

    fn extend(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.reserve(bytes.len())?;
        self.buffer.extend_from_slice(bytes);
        self.flush_full();
        Ok(())
    }

    fn repeat(&mut self, byte: u8, count: usize) -> Result<(), Error> {
        self.reserve(count)?;
        self.buffer.resize(self.buffer.len() + count, byte);
        self.flush_full();
        Ok(())
    }

    fn finish(mut self) {
        if !self.buffer.is_empty() {
            (self.append)(&self.buffer);
        }
    }
}

fn skip_whitespace(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !whitespace(*byte))
        .unwrap_or(bytes.len());
    bytes.get(start..).unwrap_or_default()
}

/// After EOD only the white-space characters of §7.2 are allowed.
fn whitespace_tail(rest: &[u8], filter: &str) -> Result<(), Error> {
    if rest.iter().all(|byte| whitespace(*byte)) {
        Ok(())
    } else {
        Err(malformed(format!("data after EOD in {filter}")))
    }
}

/// ASCIIHexDecode, §7.4.2: white space is skipped, an odd last digit is padded with 0.
fn ascii_hex<F: FnMut(&[u8])>(data: &[u8], out: &mut Output<F>) -> Result<(), Error> {
    let mut high = None;
    for (index, &byte) in data.iter().enumerate() {
        if whitespace(byte) {
            continue;
        }
        if byte == b'>' {
            if let Some(high) = high {
                out.extend(&[high << 4])?;
            }
            return whitespace_tail(data.get(index + 1..).unwrap_or_default(), "ASCIIHexDecode");
        }
        let digit = char::from(byte)
            .to_digit(16)
            .ok_or_else(|| malformed("invalid character in ASCIIHexDecode"))?
            as u8;
        match high.take() {
            Some(high) => out.extend(&[high << 4 | digit])?,
            None => high = Some(digit),
        }
    }
    Err(malformed("ASCIIHexDecode without EOD"))
}

/// ASCII85Decode, §7.4.3. Errors: a character outside `!`…`u`, `z`, `~>` and white space; `z`
/// inside a group; a group greater than 2³²−1; a last group of one character.
fn ascii85<F: FnMut(&[u8])>(data: &[u8], out: &mut Output<F>) -> Result<(), Error> {
    let mut group = [0u8; 5];
    let mut count = 0;
    for (index, &byte) in data.iter().enumerate() {
        match byte {
            _ if whitespace(byte) => {}
            b'z' if count == 0 => out.extend(&[0; 4])?,
            b'z' => return Err(malformed("z inside an ASCII85Decode group")),
            b'!'..=b'u' => {
                *group
                    .get_mut(count)
                    .ok_or_else(|| malformed("unreadable ASCII85Decode"))? = byte - b'!';
                count += 1;
                if count == group.len() {
                    out.extend(&group_value(&group)?.to_be_bytes())?;
                    count = 0;
                }
            }
            b'~' => {
                let rest = skip_whitespace(data.get(index + 1..).unwrap_or_default());
                let rest = rest
                    .strip_prefix(b">")
                    .ok_or_else(|| malformed("invalid EOD in ASCII85Decode"))?;
                match count {
                    0 => {}
                    1 => {
                        return Err(malformed("last ASCII85Decode group has a single character"));
                    }
                    _ => {
                        for digit in group.iter_mut().skip(count) {
                            *digit = b'u' - b'!';
                        }
                        let bytes = group_value(&group)?.to_be_bytes();
                        out.extend(
                            bytes
                                .get(..count - 1)
                                .ok_or_else(|| malformed("unreadable ASCII85Decode"))?,
                        )?;
                    }
                }
                return whitespace_tail(rest, "ASCII85Decode");
            }
            _ => return Err(malformed("invalid character in ASCII85Decode")),
        }
    }
    Err(malformed("ASCII85Decode without EOD"))
}

fn group_value(group: &[u8; 5]) -> Result<u32, Error> {
    let value = group
        .iter()
        .fold(0u64, |value, digit| value * 85 + u64::from(*digit));
    u32::try_from(value).map_err(|_| malformed("ASCII85Decode group exceeds 2^32-1"))
}

/// RunLengthDecode, §7.4.5: EOD (128) is required, nothing after it.
fn run_length<F: FnMut(&[u8])>(data: &[u8], out: &mut Output<F>) -> Result<(), Error> {
    let mut rest = data;
    loop {
        let (&length, tail) = rest
            .split_first()
            .ok_or_else(|| malformed("RunLengthDecode without EOD"))?;
        rest = tail;
        match length {
            0..=127 => {
                let (run, tail) = rest
                    .split_at_checked(usize::from(length) + 1)
                    .ok_or_else(|| malformed("RunLengthDecode length is beyond the data"))?;
                out.extend(run)?;
                rest = tail;
            }
            128 => {
                return if rest.is_empty() {
                    Ok(())
                } else {
                    Err(malformed("data after EOD in RunLengthDecode"))
                };
            }
            _ => {
                let (&byte, tail) = rest
                    .split_first()
                    .ok_or_else(|| malformed("RunLengthDecode length is beyond the data"))?;
                out.repeat(byte, 257 - usize::from(length))?;
                rest = tail;
            }
        }
    }
}

const CLEAR: usize = 256;
const EOD: usize = 257;
const FIRST_FREE: usize = 258;
const FULL_TABLE: usize = 4096;

/// An LZW table entry: the previous entry, the last and first byte, the length.
#[derive(Clone, Copy)]
struct Entry {
    prefix: u16,
    last: u8,
    first: u8,
    length: u16,
}

/// LZWDecode, §7.4.4.2. The first code need not be Clear. A code greater than the table size and a
/// code equal to the size, without a previous code, is an error. After 4096 entries the codes up to
/// Clear are read as 12 bits without new entries. EOD is required; after it only zero bits up to
/// the end of the byte.
fn lzw<F: FnMut(&[u8])>(data: &[u8], early_change: bool, out: &mut Output<F>) -> Result<(), Error> {
    let broken = || malformed("unreadable LZWDecode");
    let mut table: Vec<Entry> = (0..FIRST_FREE)
        .map(|code| {
            let byte = code as u8;
            Entry {
                prefix: 0,
                last: byte,
                first: byte,
                length: 1,
            }
        })
        .collect();
    table.reserve(FULL_TABLE - FIRST_FREE);
    let mut bits = Bits {
        data,
        next: 0,
        value: 0,
        count: 0,
    };
    let mut previous: Option<usize> = None;
    let mut scratch = Vec::with_capacity(FULL_TABLE);
    loop {
        let width = code_width(table.len(), early_change);
        let code = bits
            .read(width)
            .ok_or_else(|| malformed("LZWDecode without EOD"))?;
        match code {
            CLEAR => {
                table.truncate(FIRST_FREE);
                previous = None;
            }
            EOD => return bits.finish(),
            _ => {
                let (source, extra) = match previous {
                    _ if code < table.len() => (code, None),
                    Some(previous) if code == table.len() => (
                        previous,
                        Some(table.get(previous).ok_or_else(broken)?.first),
                    ),
                    _ => return Err(malformed("invalid LZWDecode code")),
                };
                entry_bytes(&table, source, &mut scratch).ok_or_else(broken)?;
                scratch.extend(extra);
                out.extend(&scratch)?;
                if let Some(previous) = previous
                    && table.len() < FULL_TABLE
                {
                    let base = *table.get(previous).ok_or_else(broken)?;
                    let first = *scratch.first().ok_or_else(broken)?;
                    table.push(Entry {
                        prefix: previous as u16,
                        last: first,
                        first: base.first,
                        length: base.length + 1,
                    });
                }
                previous = Some(code);
            }
        }
    }
}

/// The code width by the number of entries. With `/EarlyChange 1` the width grows one code earlier:
/// the first 10-bit code comes after entry 511 (§7.4.4.2, Table 8).
fn code_width(entries: usize, early_change: bool) -> u32 {
    match entries + usize::from(early_change) {
        ..512 => 9,
        512..1024 => 10,
        1024..2048 => 11,
        _ => 12,
    }
}

/// The bytes of the entry `code` into `scratch` in forward order.
fn entry_bytes(table: &[Entry], code: usize, scratch: &mut Vec<u8>) -> Option<()> {
    scratch.clear();
    let mut current = *table.get(code)?;
    loop {
        scratch.push(current.last);
        if current.length <= 1 {
            break;
        }
        current = *table.get(usize::from(current.prefix))?;
    }
    scratch.reverse();
    Some(())
}

/// LZW codes from the most significant bit to the least.
struct Bits<'a> {
    data: &'a [u8],
    next: usize,
    value: u32,
    count: u32,
}

impl Bits<'_> {
    fn read(&mut self, width: u32) -> Option<usize> {
        while self.count < width {
            let byte = *self.data.get(self.next)?;
            self.next += 1;
            self.value = self.value << 8 | u32::from(byte);
            self.count += 8;
        }
        self.count -= width;
        let code = self.value >> self.count;
        self.value &= (1 << self.count) - 1;
        Some(code as usize)
    }

    fn finish(&self) -> Result<(), Error> {
        if self.value != 0 || self.next != self.data.len() {
            return Err(malformed("data after EOD in LZWDecode"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
