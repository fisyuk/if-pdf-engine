//! CCITT: `hayro-ccitt` with `strict: true` (as gs at `/DamagedRowsBeforeError 0`) and the
//! gs rules in a wrapper.

use hayro_ccitt::{DecodeError, DecodeSettings, Decoder, DecoderContext, EncodingMode};
use ifpdf_cos::filter::Work;

use crate::data::charge_pixels;
use crate::{Error, Notes, not_ready};

/// CCITT `/DecodeParms`; gs defaults (§6.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Params {
    pub k: i64,
    /// Only from `/DecodeParms`, 1728 by default (K19).
    pub columns: u32,
    pub rows: u32,
    pub end_of_line: bool,
    pub byte_align: bool,
    pub end_of_block: bool,
    pub black_is_1: bool,
    pub damaged_rows: i64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            k: 0,
            columns: 1728,
            rows: 0,
            end_of_line: false,
            byte_align: false,
            end_of_block: true,
            black_is_1: false,
            damaged_rows: 0,
        }
    }
}

impl Params {
    /// Bytes per output row.
    pub fn row_bytes(&self) -> usize {
        (self.columns as usize).div_ceil(8)
    }

    /// The decoder's memory estimate: the output row and two lists of changes of 4 bytes per
    /// column.
    pub fn memory(&self) -> u64 {
        self.row_bytes() as u64 + 8 * u64::from(self.columns) + 8
    }
}

/// Rows of ⌈Columns/8⌉ bytes in one stream.
struct Rows<'a> {
    out: Vec<u8>,
    row: Vec<u8>,
    columns: u32,
    black_is_1: bool,
    /// Drop the next row: the leading row of [`lead`].
    skip: bool,
    /// Compare the rows with those of another reading instead of keeping them.
    given: Option<Given<'a>>,
}

/// The rows of the reading as given, against which the order of gs is compared.
struct Given<'a> {
    left: &'a [u8],
    same: bool,
    /// The order of gs has a row behind the last one as given.
    more: bool,
}

impl Decoder for Rows<'_> {
    fn push_row(&mut self, changes: &[u32]) {
        if std::mem::take(&mut self.skip) {
            return;
        }
        // A row starts white; the colour changes at each position.
        let white = if self.black_is_1 { 0x00 } else { 0xFF };
        self.row.fill(white);
        let mut black = false;
        let mut from = 0u32;
        let paint = |row: &mut Vec<u8>, a: u32, b: u32| {
            for x in a..b.min(self.columns) {
                if let Some(byte) = row.get_mut(x as usize / 8) {
                    *byte ^= 0x80 >> (x % 8);
                }
            }
        };
        for &change in changes {
            if black {
                paint(&mut self.row, from, change);
            }
            black = !black;
            from = change;
        }
        if black {
            paint(&mut self.row, from, self.columns);
        }
        match &mut self.given {
            None => self.out.extend_from_slice(&self.row),
            Some(given) => match given.left.split_at_checked(self.row.len()) {
                Some((row, left)) => {
                    given.same &= row == self.row;
                    given.left = left;
                }
                None => {
                    given.same = false;
                    given.more = true;
                }
            },
        }
    }
}

/// The data begin with an EOL: at least 11 zero bits, then a 1 (T.4 §4.1.2; zeros beyond 11 are
/// fill).
fn starts_with_eol(data: &[u8]) -> bool {
    let mut zeros = 0usize;
    for byte in data {
        if *byte == 0 {
            zeros += 8;
            continue;
        }
        zeros += byte.leading_zeros() as usize;
        return zeros >= 11;
    }
    false
}

/// The EOLs of the first `rows` rows all end on a byte boundary, as the fill of an encoder that aligns
/// them puts them (TIFF 6.0, T4Options). The scan stops before two EOLs in a row, the end-of-block
/// code, which encoders do not fill; with `tagged` (K > 0) a tag bit 1 stands between them.
fn eols_end_on_byte(data: &[u8], tagged: bool, rows: u32) -> bool {
    let mut zeros = 0usize;
    let mut found = 0u32;
    // The last EOL, while nothing but its tag bit has followed it: whether it ends on a byte.
    let mut last: Option<bool> = None;
    let mut tag = false;
    for byte in data {
        if *byte == 0 {
            zeros += 8;
            tag = false;
            continue;
        }
        for bit in 0..8 {
            let first = std::mem::take(&mut tag);
            if byte & (0x80 >> bit) == 0 {
                zeros += 1;
                continue;
            }
            let eol = zeros >= 11;
            zeros = 0;
            if first {
                // The tag bit 1 right after an EOL.
                continue;
            }
            match last.take() {
                // Two EOLs in a row.
                Some(_) if eol => return true,
                Some(false) => return false,
                Some(true) => {
                    found += 1;
                    if found >= rows {
                        return true;
                    }
                }
                None => {}
            }
            if eol {
                last = Some(bit == 7);
                tag = tagged;
            }
        }
    }
    // An EOL without a row behind it decides nothing.
    true
}

/// One coded row of `columns` pixels, padded to a byte; its pixels do not matter. Put before the
/// data it hides their first EOL from hayro-ccitt, which then aligns after each row and only then
/// takes an EOL, the order of gs. K > 0: tag bit 0 and V0. K = 0: white make-up codes of 2560 and
/// 64 (ITU-T T.4, Tables 3a, 3b), then the rest in runs of 2 and 3 pixels (Table 2).
fn lead(k: i64, columns: u32) -> Vec<u8> {
    if k > 0 {
        return vec![0x40];
    }
    let mut out = Vec::new();
    let mut used = 0usize;
    let mut put = |code: u16, len: u32| {
        for at in (0..len).rev() {
            if used.is_multiple_of(8) {
                out.push(0u8);
            }
            if code >> at & 1 == 1
                && let Some(byte) = out.last_mut()
            {
                *byte |= 0x80 >> (used % 8);
            }
            used += 1;
        }
    };
    for _ in 0..columns / 2560 {
        put(0b0000_0001_1111, 12);
    }
    for _ in 0..columns % 2560 / 64 {
        put(0b11011, 5);
    }
    let mut left = columns % 64;
    match left {
        0 => put(0b0011_0101, 8),
        1 => put(0b00_0111, 6),
        _ => {
            let mut black = false;
            while left > 0 {
                let run = if left == 3 { 3 } else { 2 };
                match (black, run) {
                    (false, 2) => put(0b0111, 4),
                    (false, _) => put(0b1000, 4),
                    (true, 2) => put(0b11, 2),
                    (true, _) => put(0b10, 2),
                }
                left -= run;
                black = !black;
            }
        }
    }
    out
}

/// The note of rows gs does not draw as they are.
const EOL_ON_BYTE: &str = "CCITT: EOL patterns that end on a byte boundary under \
    /EncodedByteAlign are accepted before each row (ISO 32000-2, 7.4.6, Table 11)";

/// Decompression: no more than `rows` rows. A code error — G, the rows before it are delivered
/// (K20); with `/DamagedRowsBeforeError` > 0, `/EndOfLine true` and K ≥ 0 gs repairs the row — R7+.
/// The caller has charged the pixels of one reading; every further one is charged here to `work`.
pub(crate) fn decode(
    data: &mut Vec<u8>,
    params: &Params,
    rows: u32,
    work: &mut Work,
    notes: &mut Notes,
) -> Result<Vec<u8>, Error> {
    if params.columns == 0 {
        return Err(not_ready("CCITT /Columns 0"));
    }
    let eol = starts_with_eol(data);
    if params.end_of_line && !eol {
        // K16: with /EndOfLine true an EOL is mandatory before each row, and gs draws nothing.
        notes.repair("CCITT: /EndOfLine true without EOL before row 0: nothing");
        return Ok(Vec::new());
    }
    // `/Rows` acts only with `/EndOfBlock false` (K21); gs always looks for the end of the block.
    let rows = if !params.end_of_block && params.rows > 0 {
        params.rows.min(rows)
    } else {
        rows
    };
    let (out, error) = if params.byte_align && !params.end_of_line && params.k >= 0 && eol {
        aligned(data, params, rows, work, notes)?
    } else {
        read(data, params, rows, false, None).kept()
    };
    if let Some(error) = error {
        if params.damaged_rows > 0 && params.end_of_line && params.k >= 0 {
            notes.not_ready("CCITT: damaged row with /DamagedRowsBeforeError");
        } else {
            notes.repair(format!("CCITT: code error ({error:?}), the rows before it"));
        }
    }
    Ok(out)
}

/// Group 3 data that begin with an EOL under `/EncodedByteAlign true` without `/EndOfLine`
/// (measure `ccitt`): the rows and the code error of the reading taken. The filter "shall always
/// accept end-of-line bit patterns" and begins "each line at a byte boundary" (ISO 32000-2, 7.4.6,
/// Table 11); an EOL that starts on a byte and one that ends on a byte both meet this. gs skips to
/// a byte after each row and then takes an EOL, so it loses rows of the second kind. That order
/// never comes first: an EOL the skip cuts, with the bits after it, can read as a make-up code of
/// 1792 pixels and more, a wrong row without a code error. The rows of one reading at most are
/// held at a time: no limit counts those of a second.
fn aligned(
    data: &mut Vec<u8>,
    params: &Params,
    rows: u32,
    work: &mut Work,
    notes: &mut Notes,
) -> Result<(Vec<u8>, Option<DecodeError>), Error> {
    let as_given = eols_end_on_byte(data, params.k > 0, rows);
    let lead = lead(params.k, params.columns);
    let behind = lead.len();
    // A plain insert would double a full `Vec`.
    data.reserve_exact(behind);
    data.splice(0..0, lead);
    if !as_given {
        return Ok(read(data, params, rows, true, None).kept());
    }
    let given = read(
        data.get(behind..).unwrap_or_default(),
        params,
        rows,
        false,
        None,
    )
    .kept();
    let pixels = u64::from(params.columns).saturating_mul(u64::from(rows));
    charge_pixels(work, pixels)?;
    let gs = read(data, params, rows, true, Some(&given.0));
    if given.1.is_none() {
        if !gs.same() {
            notes.by_standard(EOL_ON_BYTE);
        }
        return Ok(given);
    }
    // Only `/EndOfLine true` asks for an EOL before each row; hayro-ccitt, once it has seen one,
    // stops at the first row without. So where the order of gs has more rows, they are the result.
    if !gs.more() {
        return Ok(given);
    }
    drop(given);
    charge_pixels(work, pixels)?;
    Ok(read(data, params, rows, true, None).kept())
}

/// One reading of the data.
struct Reading<'a> {
    sink: Rows<'a>,
    error: Option<DecodeError>,
}

impl Reading<'_> {
    fn kept(self) -> (Vec<u8>, Option<DecodeError>) {
        (self.sink.out, self.error)
    }

    /// The rows are those of the other reading, none missing.
    fn same(&self) -> bool {
        self.sink
            .given
            .as_ref()
            .is_some_and(|given| given.same && given.left.is_empty())
    }

    /// The other reading has fewer rows.
    fn more(&self) -> bool {
        self.sink.given.as_ref().is_some_and(|given| given.more)
    }
}

/// Decode with hayro-ccitt. `lead`: the data begin with the row of [`lead`], which is dropped.
/// `given`: compare the rows with these instead of keeping them.
fn read<'a>(
    data: &[u8],
    params: &Params,
    rows: u32,
    lead: bool,
    given: Option<&'a [u8]>,
) -> Reading<'a> {
    let settings = DecodeSettings {
        columns: params.columns,
        rows: rows.saturating_add(u32::from(lead)),
        end_of_block: true,
        end_of_line: params.end_of_line,
        rows_are_byte_aligned: params.byte_align,
        encoding: match params.k {
            k if k < 0 => EncodingMode::Group4,
            0 => EncodingMode::Group3_1D,
            _ => EncodingMode::Group3_2D,
        },
        strict: true,
    };
    let room = match given {
        None => params.row_bytes().saturating_mul(rows.min(4096) as usize),
        Some(_) => 0,
    };
    let mut sink = Rows {
        out: Vec::with_capacity(room),
        row: vec![0; params.row_bytes()],
        columns: params.columns,
        black_is_1: params.black_is_1,
        skip: lead,
        given: given.map(|left| Given {
            left,
            same: true,
            more: false,
        }),
    };
    let mut context = DecoderContext::new(settings);
    let error = hayro_ccitt::decode(data, &mut sink, &mut context).err();
    Reading { sink, error }
}

#[cfg(test)]
mod tests {
    use super::{Params, lead, read};

    /// The leading row at K = 0 is one row of the image's width and nothing more: a wrong code in a
    /// class of widths would lose every such image.
    #[test]
    fn the_leading_row_is_one_row() {
        for columns in [1, 3, 64, 2626] {
            let params = Params {
                columns,
                byte_align: true,
                ..Params::default()
            };
            let row = lead(0, columns);
            let settings_rows = 1;
            let reading = read(&row, &params, settings_rows, false, None);
            assert_eq!(reading.error, None, "{columns}");
            assert_eq!(reading.sink.out.len(), params.row_bytes(), "{columns}");
        }
    }
}
