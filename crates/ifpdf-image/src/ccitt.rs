//! CCITT: `hayro-ccitt` with `strict: true` (as gs at `/DamagedRowsBeforeError 0`) and the
//! gs rules in a wrapper.

use hayro_ccitt::{DecodeSettings, Decoder, DecoderContext, EncodingMode};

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
struct Rows {
    out: Vec<u8>,
    row: Vec<u8>,
    columns: u32,
    black_is_1: bool,
}

impl Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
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
        self.out.extend_from_slice(&self.row);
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

/// Decompression: no more than `rows` rows. A code error — G, the rows before it are delivered
/// (K20); with `/DamagedRowsBeforeError` > 0, `/EndOfLine true` and K ≥ 0 gs repairs the row — R7+.
pub(crate) fn decode(
    data: &[u8],
    params: &Params,
    rows: u32,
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
    if params.byte_align && !params.end_of_line && params.k >= 0 && eol {
        // gs aligns the input after each row, hayro-ccitt does not at an EOL (M6).
        return Err(not_ready(
            "CCITT: /EncodedByteAlign with EOL without /EndOfLine",
        ));
    }
    // `/Rows` acts only with `/EndOfBlock false` (K21); gs always looks for the end of the block.
    let rows = if !params.end_of_block && params.rows > 0 {
        params.rows.min(rows)
    } else {
        rows
    };
    let settings = DecodeSettings {
        columns: params.columns,
        rows,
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
    let mut sink = Rows {
        out: Vec::with_capacity(params.row_bytes().saturating_mul(rows.min(4096) as usize)),
        row: vec![0; params.row_bytes()],
        columns: params.columns,
        black_is_1: params.black_is_1,
    };
    let mut context = DecoderContext::new(settings);
    if let Err(error) = hayro_ccitt::decode(data, &mut sink, &mut context) {
        if params.damaged_rows > 0 && params.end_of_line && params.k >= 0 {
            notes.not_ready("CCITT: damaged row with /DamagedRowsBeforeError");
        } else {
            notes.repair(format!("CCITT: code error ({error:?}), the rows before it"));
        }
    }
    Ok(sink.out)
}
