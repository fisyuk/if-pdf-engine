//! Xref sections: a classic table (§7.5.4) with a trailer (§7.5.5) and an xref stream (§7.5.8). The
//! section entries are parsed here, the merge of the chain is in [`crate::file`].
use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::error::{Error, ErrorKind, Limits, Warning, limit, malformed, quote};
use crate::ledger::{self, Ledger};
use crate::lexer::{Lexer, boundary, whitespace};
use crate::object::{Dict, Name, ObjId, Object, Values};
use crate::repair::RepairKind;

/// A section entry before the merge.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Raw {
    Free {
        r#gen: u16,
    },
    Direct {
        offset: usize,
        r#gen: u16,
    },
    Packed {
        stream: u32,
        index: u32,
    },
    /// A compressed object whose object stream number does not fit a `u32` (`/W` allows a field of
    /// up to 8 bytes): a stream above every `/Size`, so the object is missing by ISO 32000-2
    /// Table 15. Kept apart from `Packed`, so it never names an object stream of the file.
    Beyond {
        field: u64,
        index: u32,
    },
    /// An entry `n` at offset 0 (`pdf.xref_zero`).
    Zero {
        r#gen: u16,
    },
}

/// The entries of a section by ascending number.
pub(crate) type Entries = Vec<(u32, Raw)>;

/// A classic table and its trailer.
#[derive(Debug)]
pub(crate) struct Table {
    pub(crate) start: usize,
    /// The end `>>` of the trailer.
    pub(crate) end: usize,
    pub(crate) entries: Entries,
    /// Subsections: the first number and the number of entries.
    pub(crate) subsections: Vec<(u32, u32)>,
    pub(crate) trailer: Dict,
    pub(crate) warnings: Vec<Warning>,
}

pub(crate) fn xref_entry() -> Error {
    malformed("invalid classic xref table entry")
}

/// A classic table at `offset` with its own limit `Limits::value_items` of the trailer.
#[cfg(test)]
pub(crate) fn read_table(
    bytes: &[u8],
    offset: usize,
    marker: usize,
    limits: &Limits,
    remaining: &mut usize,
) -> Result<Table, Error> {
    read_table_counted(
        &Ledger::new(limits, bytes.len()),
        false,
        bytes,
        offset,
        marker,
        limits,
        remaining,
        &mut limits.value_items.clone(),
    )
}

/// A classic table at `offset`. The word `xref` stands exactly at `offset`; for the newest section
/// white space or comments are allowed before it (`pdf.startxref`) — the caller checks that. The
/// trailer items count toward the shared open counter `items_left`. `fix_entry` — the kind
/// `xref_entry` (G7): a 19-byte entry (one EOL byte) and an in-use object 0 are read (as free),
/// one warning `pdf.repair_xref_entry` per section.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_table_counted(
    ledger: &Ledger,
    fix_entry: bool,
    bytes: &[u8],
    offset: usize,
    marker: usize,
    limits: &Limits,
    remaining: &mut usize,
    items_left: &mut usize,
) -> Result<Table, Error> {
    let source = bytes.get(..marker).unwrap_or_default();
    if !keyword_at(source, offset, b"xref") {
        return Err(malformed("/Prev does not point to an xref section").offset(offset));
    }
    let mut cursor = offset + b"xref".len();
    let mut entries = Entries::new();
    // The numbers read, start → end, to find a repeated one.
    let mut listed: BTreeMap<u32, u64> = BTreeMap::new();
    let mut subsections = Vec::new();
    let mut warnings = Vec::new();
    let (mut fixed_at, mut fixed_rows) = (None, 0usize);
    loop {
        cursor = skip_whitespace(source, cursor);
        if keyword_at(source, cursor, b"trailer") {
            let at = cursor + b"trailer".len();
            let mut values =
                Values::new(Lexer::new(source, at), None, limits, |at| at).sharing(*items_left);
            let parsed = values.value();
            *items_left = values.items_left;
            let trailer = match parsed {
                Ok(Some(Object::Dict(dict))) => dict,
                Ok(_) => return Err(malformed("unreadable trailer").offset(at)),
                Err(error) if error.kind == ErrorKind::Malformed => {
                    return Err(Error {
                        message: format!("unreadable trailer: {}", error.message),
                        ..error
                    });
                }
                Err(error) => return Err(error),
            };
            warnings.extend(values.warnings);
            if let Some(first) = fixed_at {
                warnings.push(
                    Warning::new(
                        RepairKind::XrefEntry.code(),
                        format!(
                            "classic xref table entries of 19 bytes or in-use object 0: {fixed_rows}"
                        ),
                    )
                    .at(None, first),
                );
            }
            if !entries.is_sorted_by_key(|(number, _)| *number) {
                entries.sort_unstable_by_key(|(number, _)| *number);
            }
            return Ok(Table {
                start: offset,
                end: values.lexer.position(),
                entries,
                subsections,
                trailer,
                warnings,
            });
        }
        if cursor >= source.len() {
            return Err(malformed("missing trailer").offset(cursor));
        }
        let header = cursor;
        let (first, after) = digits(source, cursor).ok_or_else(|| xref_entry().offset(header))?;
        let gap = skip_whitespace(source, after);
        if gap == after {
            return Err(xref_entry().offset(header));
        }
        let (count, after) = digits(source, gap).ok_or_else(|| xref_entry().offset(header))?;
        let first = u32::try_from(first).map_err(|_| xref_entry().offset(header))?;
        let count = u32::try_from(count).map_err(|_| xref_entry().offset(header))?;
        if count as usize > limits.entries.saturating_sub(entries.len()) {
            return Err(limit("too many xref entries").offset(header));
        }
        *remaining = remaining
            .checked_sub(count as usize)
            .ok_or_else(|| limit("xref chain entry limit exceeded").offset(header))?;
        ledger.charge(ledger::ROW, count as usize, header)?;
        entries.reserve(count as usize);
        let end = u64::from(first) + u64::from(count);
        let repeated = match listed.range(..=first).next_back() {
            Some((_, &before)) if before > u64::from(first) => Some(first),
            _ => listed
                .range(first..)
                .next()
                .map(|(&next, _)| next)
                .filter(|&next| u64::from(next) < end),
        };
        if count > 0 && repeated.is_none() {
            listed.insert(first, end);
        }
        subsections.push((first, count));
        cursor = skip_whitespace(source, after);
        for index in 0..count {
            let at = cursor;
            let number = first
                .checked_add(index)
                .ok_or_else(|| xref_entry().offset(at))?;
            let standard = source
                .get(at..at + 20)
                .ok_or_else(xref_entry)
                .and_then(|row| entry(row, number));
            let (raw, written, width) = match standard {
                Ok((raw, written)) => (raw, written, 20),
                Err(error) => match fix_entry.then(|| fixed_entry(source, at, number)).flatten() {
                    Some(fixed) => {
                        if fixed_at.is_none() {
                            fixed_at = Some(at);
                        }
                        fixed_rows += 1;
                        fixed
                    }
                    None => return Err(error.offset(at)),
                },
            };
            // Warnings are by the generation from the file, before clamping: for object 0 the
            // former `pdf.xref_free0` (65536 is also 'not 65535'), for the other free ones above
            // 65535 — `pdf.xref_free_gen`.
            let noted = warnings.len();
            match raw {
                Raw::Zero { .. } => warnings.push(
                    Warning::new("pdf.xref_zero", "xref entry n with offset 0")
                        .at(Some(ObjId::new(number, 0)), at),
                ),
                Raw::Free { r#gen } if number == 0 && written != u32::from(u16::MAX) => warnings
                    .push(
                        Warning::new("pdf.xref_free0", "object 0 generation is not 65535")
                            .at(Some(ObjId::new(0, r#gen)), at),
                    ),
                Raw::Free { r#gen } if written > u32::from(u16::MAX) => warnings.push(
                    free_gen(number, u64::from(written)).at(Some(ObjId::new(number, r#gen)), at),
                ),
                _ => {}
            }
            ledger.charge(ledger::WARNING, warnings.len() - noted, at)?;
            if repeated == Some(number) {
                return Err(malformed(format!(
                    "invalid classic xref table entry: number {number} is repeated"
                ))
                .offset(at));
            }
            entries.push((number, raw));
            cursor = at + width;
        }
    }
}

/// A free xref entry with a generation above 65535 (§7.5.4: 'The maximum generation number is
/// 65,535'): read with generation 65535, gs is silent (measurement Sh0.5).
fn free_gen(number: u32, written: u64) -> Warning {
    Warning::new(
        "pdf.xref_free_gen",
        format!(
            "free xref entry of object {number} has generation {written} greater than 65535 (ISO 32000-1 §7.5.4); read as 65535"
        ),
    )
}

/// An entry of exactly 20 bytes: 10 digits, SP, 5 digits, SP, `n` or `f`, a two-byte EOL — SP CR,
/// SP LF or CR LF (§7.5.4). The result is the entry and the generation as written: for a free entry
/// above 65535 — clamped to 65535 (R6), for an in-use one — a refusal.
fn entry(row: &[u8], number: u32) -> Result<(Raw, u32), Error> {
    let [field @ .., b' ', g0, g1, g2, g3, g4, b' ', kind, e0, e1] = row else {
        return Err(xref_entry());
    };
    let generation = [*g0, *g1, *g2, *g3, *g4];
    if field.len() != 10
        || !field.iter().chain(&generation).all(u8::is_ascii_digit)
        || !matches!((e0, e1), (b' ', b'\r') | (b' ', b'\n') | (b'\r', b'\n'))
    {
        return Err(xref_entry());
    }
    let offset = field.iter().fold(0usize, |value, digit| {
        value * 10 + usize::from(digit - b'0')
    });
    let r#gen = generation
        .iter()
        .fold(0u32, |value, digit| value * 10 + u32::from(digit - b'0'));
    let written = r#gen;
    if *kind == b'f' {
        let r#gen = u16::try_from(r#gen).unwrap_or(u16::MAX);
        return Ok((Raw::Free { r#gen }, written));
    }
    let r#gen = u16::try_from(r#gen).map_err(|_| xref_entry())?;
    match kind {
        b'n' if number == 0 => Err(malformed(
            "invalid classic xref table entry: object 0 is not free",
        )),
        b'n' if offset == 0 => Ok((Raw::Zero { r#gen }, written)),
        b'n' => Ok((Raw::Direct { offset, r#gen }, written)),
        _ => Err(xref_entry()),
    }
}

/// The kind `xref_entry`: a 20-byte entry with an in-use object 0 is free; a 19-byte entry — 10
/// digits, SP, 5 digits, SP, `n` or `f`, CR or LF. The result is the entry, the generation and the
/// width.
fn fixed_entry(source: &[u8], at: usize, number: u32) -> Option<(Raw, u32, usize)> {
    let free0 = |row: &[u8]| {
        let mut row = row.to_vec();
        if number == 0
            && let Some(kind) = row.get_mut(17)
            && *kind == b'n'
        {
            *kind = b'f';
        }
        entry(&row, number).ok()
    };
    if let Some(row) = source.get(at..at + 20)
        && let Some((raw, written)) = free0(row)
    {
        return Some((raw, written, 20));
    }
    let row = source.get(at..at + 19)?;
    if !matches!(row.get(18), Some(b'\r' | b'\n')) {
        return None;
    }
    let mut padded = row.get(..18)?.to_vec();
    padded.extend_from_slice(b" \n");
    free0(&padded).map(|(raw, written)| (raw, written, 19))
}

/// Digits at `at`, followed by a token boundary.
fn digits(source: &[u8], at: usize) -> Option<(u64, usize)> {
    let run = source
        .get(at..)?
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if run == 0 || run > 19 || source.get(at + run).is_some_and(|byte| !boundary(*byte)) {
        return None;
    }
    let value = source
        .get(at..at + run)?
        .iter()
        .fold(0u64, |value, digit| value * 10 + u64::from(digit - b'0'));
    Some((value, at + run))
}

pub(crate) fn skip_whitespace(source: &[u8], at: usize) -> usize {
    at + source
        .get(at..)
        .unwrap_or_default()
        .iter()
        .take_while(|byte| whitespace(**byte))
        .count()
}

/// The keyword `word` at `at`, followed by a token boundary or the end.
pub(crate) fn keyword_at(source: &[u8], at: usize, word: &[u8]) -> bool {
    source.get(at..).is_some_and(|rest| rest.starts_with(word))
        && source
            .get(at + word.len())
            .is_none_or(|byte| boundary(*byte))
}

/// Xref stream entries (§7.5.8.2–7.5.8.3, Tables 17–18) from the decoded data.
pub(crate) struct StreamLayout {
    pub(crate) widths: [usize; 3],
    pub(crate) row: usize,
    pub(crate) ranges: Vec<(u32, u32)>,
    pub(crate) predictor: bool,
}

impl StreamLayout {
    pub(crate) fn count(&self) -> usize {
        self.ranges.iter().map(|(_, count)| *count as usize).sum()
    }

    /// The expected size of the decoded data.
    pub(crate) fn expected(&self) -> Option<usize> {
        self.count()
            .checked_mul(self.row.checked_add(usize::from(self.predictor))?)
    }
}

pub(crate) fn structural_limit() -> Error {
    limit("total decompression budget for xref and /ObjStm exceeded")
}

/// `/W`, `/Index` and the predictor of the xref stream dictionary. The keys of Table 17 are direct.
pub(crate) fn stream_layout(
    dict: &Dict,
    size: u32,
    max_entries: usize,
) -> Result<StreamLayout, Error> {
    if size == 0 {
        return Err(malformed("zero /Size of the xref stream"));
    }
    let widths = direct_integers(dict, b"W")?.ok_or_else(|| malformed("missing /W"))?;
    let [kind, data, generation] = widths.as_slice() else {
        return Err(malformed("/W must contain three widths"));
    };
    if *data == 0 {
        return Err(malformed("zero width of a required /W field"));
    }
    let row = kind
        .checked_add(*data)
        .and_then(|row| row.checked_add(*generation))
        .ok_or_else(structural_limit)?;
    let index = direct_integers(dict, b"Index")?.unwrap_or_else(|| vec![0, size as usize]);
    let (pairs, remainder) = index.as_chunks::<2>();
    if pairs.is_empty() || !remainder.is_empty() {
        return Err(malformed(
            "/Index must contain pairs of index and entry count",
        ));
    }
    let mut end = 0usize;
    let mut count = 0usize;
    let mut ranges = Vec::with_capacity(pairs.len());
    for &[start, length] in pairs {
        let next = start
            .checked_add(length)
            .ok_or_else(|| malformed("/Index overflow"))?;
        // A subsection of zero entries is allowed (Table 17). A range may reach above `/Size`:
        // Table 17 makes `/Size` the trailer's, so those numbers are missing by Table 15, a rule of
        // the caller. The bound is the object number: the end of a range fits a `u32`.
        let fits = |value: usize| {
            u32::try_from(value).map_err(|_| malformed("overlapping or invalid /Index ranges"))
        };
        if start < end {
            return Err(malformed("overlapping or invalid /Index ranges"));
        }
        fits(next)?;
        end = next;
        count += length;
        if count > max_entries {
            return Err(limit("too many xref stream entries"));
        }
        ranges.push((fits(start)?, fits(length)?));
    }
    // A reference is refused by the caller; here it is the general path.
    let predictor = matches!(
        present(dict.get(b"Filter"), dict.get(b"DecodeParms"), Some(row)),
        Some((_, true))
    );
    Ok(StreamLayout {
        widths: [*kind, *data, *generation],
        row,
        ranges,
        predictor,
    })
}

/// Xref stream entries and warnings about them. Type 3 and above is a refusal (case 4: Ghostscript
/// repairs the xref). A free entry with a generation above 65535 — 65535 and `pdf.xref_free_gen`
/// for any number, 0 too (R6). The entries are by ascending number, as the ranges are. No field is
/// checked against `/Size`.
pub(crate) fn stream_entries(
    ledger: &Ledger,
    at: usize,
    data: &[u8],
    layout: &StreamLayout,
) -> Result<(Entries, Vec<Warning>), Error> {
    let mut warnings = Vec::new();
    let row = layout.row;
    let data = if layout.predictor {
        Cow::Owned(undo_png(data, row)?)
    } else {
        Cow::Borrowed(data)
    };
    let mut records = data.chunks_exact(row.max(1));
    let mut entries = Vec::with_capacity(layout.count());
    let [kind_width, data_width, gen_width] = layout.widths;
    for &(start, length) in &layout.ranges {
        for number in start..start + length {
            let record = records
                .next()
                .ok_or_else(|| malformed("incomplete xref entry"))?;
            let (kind, rest) = big_endian(record, kind_width)?;
            let (field, rest) = big_endian(rest, data_width)?;
            let (third, _) = big_endian(rest, gen_width)?;
            let kind = if kind_width == 0 { 1 } else { kind };
            // Table 18: the next free object number of a type 0 entry and the object stream of a
            // type 2 entry are not checked against `/Size`: a free entry is read with its
            // generation, as a classic table's free entry, and a compressed object of a stream
            // above `/Size` is the caller's rule (Table 15).
            let noted = warnings.len();
            let raw = match kind {
                0 => {
                    if third > u64::from(u16::MAX) {
                        warnings.push(free_gen(number, third));
                    }
                    Raw::Free {
                        r#gen: u16::try_from(third).unwrap_or(u16::MAX),
                    }
                }
                1 if number != 0 && field > 0 && third <= u64::from(u16::MAX) => Raw::Direct {
                    offset: usize::try_from(field).map_err(|_| malformed("invalid xref offset"))?,
                    r#gen: third as u16,
                },
                2 if number != 0 && field > 0 => {
                    let index =
                        u32::try_from(third).map_err(|_| malformed("invalid index in /ObjStm"))?;
                    match u32::try_from(field) {
                        Ok(stream) => Raw::Packed { stream, index },
                        Err(_) => Raw::Beyond { field, index },
                    }
                }
                // §7.5.8.3: an entry of another type is a reference to the null object.
                3.. => {
                    warnings.push(Warning::new(
                        "pdf.xref_type",
                        format!(
                            "xref stream entry {number} of type {kind} is a reference to null (§7.5.8.3)"
                        ),
                    ));
                    Raw::Free { r#gen: 0 }
                }
                _ => return Err(malformed("invalid xref entry type or fields")),
            };
            ledger.charge(ledger::WARNING, warnings.len() - noted, at)?;
            entries.push((number, raw));
        }
    }
    Ok((entries, warnings))
}

fn big_endian(bytes: &[u8], width: usize) -> Result<(u64, &[u8]), Error> {
    let (field, rest) = bytes
        .split_at_checked(width)
        .ok_or_else(|| malformed("incomplete xref column"))?;
    let value = field
        .iter()
        .try_fold(0u64, |value, byte| {
            value.checked_mul(256)?.checked_add(u64::from(*byte))
        })
        .ok_or_else(|| malformed("xref field too large"))?;
    Ok((value, rest))
}

/// The standard filter names: Table 6 of ISO 32000-2 (§7.4.1).
const STANDARD_FILTERS: [&[u8]; 10] = [
    b"ASCIIHexDecode",
    b"ASCII85Decode",
    b"LZWDecode",
    b"FlateDecode",
    b"RunLengthDecode",
    b"CCITTFaxDecode",
    b"JBIG2Decode",
    b"DCTDecode",
    b"JPXDecode",
    b"Crypt",
];

/// The first `/Filter` name of a structural stream outside Table 6 of ISO 32000-2, a name or an
/// item of an array: an unknown filter. A standard filter the engine does not decode here is
/// not unknown: it stays `pdf.unsupported` with any set.
pub(crate) fn unknown_filter(filter: Option<&Object>) -> Option<&[u8]> {
    match filter? {
        Object::Array(filters) => filters.iter().find_map(unknown_name),
        other => unknown_name(other),
    }
}

fn unknown_name(object: &Object) -> Option<&[u8]> {
    match object {
        Object::Name(name) if !STANDARD_FILTERS.contains(&name.as_bytes()) => Some(name.as_bytes()),
        _ => None,
    }
}

/// The present path of a structural stream: no filter, or `/FlateDecode` alone (a name or a
/// one-item array) with no predictor; with `row`, the row width of an xref stream by `/W`, also a
/// PNG predictor 10–15 with `/Colors 1`, `/BitsPerComponent 8` and `/Columns` equal to it. The
/// answer is (FlateDecode, PNG rows); `None` — every other shape, read by the general decoder.
/// `filter` and `parms` are the direct values of `/Filter` and `/DecodeParms`.
pub(crate) fn present(
    filter: Option<&Object>,
    parms: Option<&Object>,
    row: Option<usize>,
) -> Option<(bool, bool)> {
    let flate = |name: &Name| name.as_bytes() == b"FlateDecode";
    let params = match (filter, parms) {
        (None | Some(Object::Null), None | Some(Object::Null)) => return Some((false, false)),
        (Some(Object::Name(name)), None | Some(Object::Null)) if flate(name) => None,
        (Some(Object::Name(name)), Some(Object::Dict(params))) if flate(name) => Some(params),
        (Some(Object::Array(filters)), parms) => {
            let [Object::Name(name)] = filters.as_slice() else {
                return None;
            };
            if !flate(name) {
                return None;
            }
            match parms {
                None | Some(Object::Null) => None,
                Some(Object::Array(items)) => match items.as_slice() {
                    [Object::Dict(params)] => Some(params),
                    [Object::Null] => None,
                    _ => return None,
                },
                _ => return None,
            }
        }
        _ => return None,
    };
    let parameter = |key: &[u8], default: usize| match params {
        Some(params) => optional_int(params, key).ok().map(|v| v.unwrap_or(default)),
        None => Some(default),
    };
    match (parameter(b"Predictor", 1)?, row) {
        (1, _) => Some((true, false)),
        (10..=15, Some(width))
            if parameter(b"Colors", 1)? == 1
                && parameter(b"BitsPerComponent", 8)? == 8
                && parameter(b"Columns", 1)? == width =>
        {
            Some((true, true))
        }
        _ => None,
    }
}

fn undo_png(data: &[u8], width: usize) -> Result<Vec<u8>, Error> {
    let mut output: Vec<u8> = Vec::with_capacity(data.len());
    for row in data.chunks_exact(width + 1) {
        let (filter, row) = row
            .split_first()
            .ok_or_else(|| malformed("empty PNG predictor row"))?;
        let start = output.len();
        for (column, &value) in row.iter().enumerate() {
            let left = if column == 0 {
                0
            } else {
                output.last().copied().unwrap_or(0)
            };
            let up = start
                .checked_sub(width)
                .and_then(|row| output.get(row + column))
                .copied()
                .unwrap_or(0);
            let upper_left = if column == 0 {
                0
            } else {
                start
                    .checked_sub(width)
                    .and_then(|row| output.get(row + column - 1))
                    .copied()
                    .unwrap_or(0)
            };
            let prediction = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => u8::midpoint(left, up),
                4 => paeth(left, up, upper_left),
                _ => return Err(malformed("unknown PNG predictor row filter")),
            };
            output.push(value.wrapping_add(prediction));
        }
    }
    Ok(output)
}

fn paeth(left: u8, up: u8, upper_left: u8) -> u8 {
    let value = i16::from(left) + i16::from(up) - i16::from(upper_left);
    let a = value.abs_diff(i16::from(left));
    let b = value.abs_diff(i16::from(up));
    let c = value.abs_diff(i16::from(upper_left));
    if a <= b && a <= c {
        left
    } else if b <= c {
        up
    } else {
        upper_left
    }
}

/// A direct value of a key: a reference is an error.
pub(crate) fn direct<'a>(dict: &'a Dict, key: &[u8]) -> Result<Option<&'a Object>, Error> {
    match dict.get(key) {
        Some(Object::Ref(_)) => Err(malformed(format!(
            "parameter /{} must be a direct value",
            quote(key)
        ))),
        value => Ok(value),
    }
}

/// A direct non-negative integer or its absence.
pub(crate) fn optional_int(dict: &Dict, key: &[u8]) -> Result<Option<usize>, Error> {
    let name = quote(key);
    match dict.get(key) {
        None => Ok(None),
        Some(Object::Int(value)) => usize::try_from(*value)
            .map(Some)
            .map_err(|_| malformed(format!("/{name} must be a non-negative integer"))),
        Some(_) => Err(malformed(format!("/{name} must be a direct integer"))),
    }
}

pub(crate) fn required_int(dict: &Dict, key: &[u8]) -> Result<usize, Error> {
    optional_int(dict, key)?
        .ok_or_else(|| malformed(format!("missing /{} in the dictionary", quote(key))))
}

fn direct_integers(dict: &Dict, key: &[u8]) -> Result<Option<Vec<usize>>, Error> {
    let name = quote(key);
    match direct(dict, key)? {
        None => Ok(None),
        Some(Object::Array(items)) => items
            .iter()
            .map(|item| match item {
                Object::Int(value) => usize::try_from(*value)
                    .map_err(|_| malformed(format!("/{name} must be a non-negative integer"))),
                _ => Err(malformed(format!("/{name} must contain direct integers"))),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(malformed(format!("/{name} must be an array"))),
    }
}

/// The name `value` of the key `key` is direct.
pub(crate) fn direct_name(dict: &Dict, key: &[u8], value: &[u8]) -> bool {
    matches!(dict.get(key), Some(Object::Name(name)) if name.as_bytes() == value)
}

/// The `/Root` reference of the trailer or of the xref stream dictionary.
pub(crate) fn root_of(dict: &Dict) -> Result<Option<ObjId>, Error> {
    match dict.get(b"Root") {
        Some(Object::Ref(id)) => Ok(Some(*id)),
        Some(_) => Err(malformed("/Root must be a reference")),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
