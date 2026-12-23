//! CCITT encoders of 1-bit rows: Modified Huffman rows of ITU-T T.4 (one-dimensional coding,
//! section 4.1; TIFF 6.0 Compression 3 without T4Options) and the two-dimensional coding of
//! ITU-T T.6 (TIFF 6.0 Compression 4). The code tables are T.4 Tables 1, 2 and 3 (terminating,
//! make-up and extended make-up codes) and T.4 Table 4 (pass, horizontal and vertical mode
//! codes, shared by T.6).
//!
//! Where the texts leave a choice, the bytes of gs 10.08.0 decide: bit 0 of a row is the
//! colour T.4 calls white and a row starts with it; on Compression 3 every row is preceded by
//! EOL, rows are not byte-aligned and a strip ends with zero fill to a byte, without RTC; on
//! Compression 4 each strip starts from an all-white reference line and ends with EOFB and
//! zero fill to a byte.

/// White terminating codes, run 0…63 (T.4 Table 2).
const WHITE_TERM: [&str; 64] = [
    "00110101", "000111", "0111", "1000", "1011", "1100", "1110", "1111", "10011", "10100",
    "00111", "01000", "001000", "000011", "110100", "110101", "101010", "101011", "0100111",
    "0001100", "0001000", "0010111", "0000011", "0000100", "0101000", "0101011", "0010011",
    "0100100", "0011000", "00000010", "00000011", "00011010", "00011011", "00010010", "00010011",
    "00010100", "00010101", "00010110", "00010111", "00101000", "00101001", "00101010", "00101011",
    "00101100", "00101101", "00000100", "00000101", "00001010", "00001011", "01010010", "01010011",
    "01010100", "01010101", "00100100", "00100101", "01011000", "01011001", "01011010", "01011011",
    "01001010", "01001011", "00110010", "00110011", "00110100",
];

/// Black terminating codes, run 0…63 (T.4 Table 2).
const BLACK_TERM: [&str; 64] = [
    "0000110111",
    "010",
    "11",
    "10",
    "011",
    "0011",
    "0010",
    "00011",
    "000101",
    "000100",
    "0000100",
    "0000101",
    "0000111",
    "00000100",
    "00000111",
    "000011000",
    "0000010111",
    "0000011000",
    "0000001000",
    "00001100111",
    "00001101000",
    "00001101100",
    "00000110111",
    "00000101000",
    "00000010111",
    "00000011000",
    "000011001010",
    "000011001011",
    "000011001100",
    "000011001101",
    "000001101000",
    "000001101001",
    "000001101010",
    "000001101011",
    "000011010010",
    "000011010011",
    "000011010100",
    "000011010101",
    "000011010110",
    "000011010111",
    "000001101100",
    "000001101101",
    "000011011010",
    "000011011011",
    "000001010100",
    "000001010101",
    "000001010110",
    "000001010111",
    "000001100100",
    "000001100101",
    "000001010010",
    "000001010011",
    "000000100100",
    "000000110111",
    "000000111000",
    "000000100111",
    "000000101000",
    "000001011000",
    "000001011001",
    "000000101011",
    "000000101100",
    "000001011010",
    "000001100110",
    "000001100111",
];

/// White make-up codes, run 64…1728 in steps of 64 (T.4 Table 3).
const WHITE_MAKEUP: [&str; 27] = [
    "11011",
    "10010",
    "010111",
    "0110111",
    "00110110",
    "00110111",
    "01100100",
    "01100101",
    "01101000",
    "01100111",
    "011001100",
    "011001101",
    "011010010",
    "011010011",
    "011010100",
    "011010101",
    "011010110",
    "011010111",
    "011011000",
    "011011001",
    "011011010",
    "011011011",
    "010011000",
    "010011001",
    "010011010",
    "011000",
    "010011011",
];

/// Black make-up codes, run 64…1728 in steps of 64 (T.4 Table 3).
const BLACK_MAKEUP: [&str; 27] = [
    "0000001111",
    "000011001000",
    "000011001001",
    "000001011011",
    "000000110011",
    "000000110100",
    "000000110101",
    "0000001101100",
    "0000001101101",
    "0000001001010",
    "0000001001011",
    "0000001001100",
    "0000001001101",
    "0000001110010",
    "0000001110011",
    "0000001110100",
    "0000001110101",
    "0000001110110",
    "0000001110111",
    "0000001010010",
    "0000001010011",
    "0000001010100",
    "0000001010101",
    "0000001011010",
    "0000001011011",
    "0000001100100",
    "0000001100101",
];

/// Extended make-up codes of both colours, run 1792…2560 in steps of 64 (T.4 Table 3, note).
const EXTENDED_MAKEUP: [&str; 13] = [
    "00000001000",
    "00000001100",
    "00000001101",
    "000000010010",
    "000000010011",
    "000000010100",
    "000000010101",
    "000000010110",
    "000000010111",
    "000000011100",
    "000000011101",
    "000000011110",
    "000000011111",
];

/// End of line (T.4 section 4.1.2).
const EOL: &str = "000000000001";
/// Pass mode (T.4 Table 4).
const PASS: &str = "0001";
/// Horizontal mode (T.4 Table 4).
const HORIZONTAL: &str = "001";
/// Vertical modes by a1 − b1 = −3…3 (T.4 Table 4).
const VERTICAL: [&str; 7] = ["0000010", "000010", "010", "1", "011", "000011", "0000011"];

/// Bits written most significant first.
struct BitWriter {
    out: Vec<u8>,
    acc: u8,
    used: u8,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter {
            out: Vec::new(),
            acc: 0,
            used: 0,
        }
    }

    /// A code written as a string of `0` and `1`.
    fn code(&mut self, code: &str) {
        for bit in code.bytes() {
            self.acc = (self.acc << 1) | u8::from(bit == b'1');
            self.used += 1;
            if self.used == 8 {
                self.out.push(self.acc);
                (self.acc, self.used) = (0, 0);
            }
        }
    }

    /// Fills the byte begun with zeros: the next code starts at a byte boundary.
    fn align(&mut self) {
        if self.used > 0 {
            self.out.push(self.acc << (8 - self.used));
            (self.acc, self.used) = (0, 0);
        }
    }

    /// The bytes, the last one filled with zeros.
    fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.out.push(self.acc << (8 - self.used));
        }
        self.out
    }
}

/// The code of a run of `len` pixels of colour `black`: make-up 2560 while the run is at least
/// 2560, a make-up code for the multiple of 64, a terminating code for the rest (T.4 4.1.1).
fn run(bits: &mut BitWriter, mut len: u32, black: bool) {
    let last = |codes: &[&'static str]| codes.last().copied().unwrap_or_default();
    while len >= 2560 {
        bits.code(last(&EXTENDED_MAKEUP));
        len -= 2560;
    }
    if len >= 64 {
        let k = (len / 64) as usize;
        let code = if k <= 27 {
            let table = if black { &BLACK_MAKEUP } else { &WHITE_MAKEUP };
            table.get(k - 1)
        } else {
            EXTENDED_MAKEUP.get(k - 28)
        };
        bits.code(code.copied().unwrap_or_default());
        len %= 64;
    }
    let table = if black { &BLACK_TERM } else { &WHITE_TERM };
    bits.code(table.get(len as usize).copied().unwrap_or_default());
}

/// Bit `x` of a packed row (bit 7 of byte 0 is pixel 0); beyond the row — 0.
fn bit(row: &[u8], x: u32) -> u8 {
    row.get((x / 8) as usize)
        .map_or(0, |byte| (byte >> (7 - x % 8)) & 1)
}

/// The first changing element after `a` (a pixel whose colour differs from the pixel before
/// it; before pixel 0 lies an imaginary pixel of colour 0), `w` if none. `a` −1 starts at 0.
fn next_change(row: &[u8], w: u32, a: i64) -> u32 {
    let mut p = u32::try_from(a + 1).unwrap_or(0);
    let mut prev = if p == 0 { 0 } else { bit(row, p - 1) };
    while p < w {
        let b = bit(row, p);
        if b != prev {
            return p;
        }
        prev = b;
        p += 1;
    }
    w
}

/// One row of Modified Huffman codes: runs from colour 0, alternating.
fn mh_row(bits: &mut BitWriter, row: &[u8], w: u32) {
    let mut x = 0u32;
    let mut colour = 0u8;
    while x < w {
        // A row starting with colour 1 has a white run of 0.
        let end = if bit(row, x) == colour {
            next_change(row, w, i64::from(x))
        } else {
            x
        };
        run(bits, end - x, colour == 1);
        x = end;
        colour ^= 1;
    }
}

/// A strip of Compression 3 without T4Options: EOL and the Modified Huffman codes of each row
/// of `row_bytes` bytes, `w` pixels wide; zero fill to a byte at the end.
pub(crate) fn g3_strip(rows: &[u8], row_bytes: usize, w: u32) -> Vec<u8> {
    let mut bits = BitWriter::new();
    for row in rows.chunks(row_bytes.max(1)) {
        bits.code(EOL);
        mh_row(&mut bits, row, w);
    }
    bits.finish()
}

/// A strip of Compression 2 (TIFF 6.0 section 10, Modified Huffman): the Modified Huffman codes
/// of each row of `row_bytes` bytes, `w` pixels wide, each row from a byte boundary, no EOL; zero
/// fill to a byte after each row.
pub(crate) fn mh_strip(rows: &[u8], row_bytes: usize, w: u32) -> Vec<u8> {
    let mut bits = BitWriter::new();
    for row in rows.chunks(row_bytes.max(1)) {
        mh_row(&mut bits, row, w);
        bits.align();
    }
    bits.finish()
}

/// One row of T.6 codes against the reference row `reference`.
fn g4_row(bits: &mut BitWriter, row: &[u8], reference: &[u8], w: u32) {
    let mut a0: i64 = -1;
    let mut colour = 0u8;
    while a0 < i64::from(w) {
        let a1 = next_change(row, w, a0);
        let mut b1 = next_change(reference, w, a0);
        while b1 < w && bit(reference, b1) == colour {
            b1 = next_change(reference, w, i64::from(b1));
        }
        let b2 = next_change(reference, w, i64::from(b1));
        if b2 < a1 {
            bits.code(PASS);
            a0 = i64::from(b2);
            continue;
        }
        let d = i64::from(a1) - i64::from(b1);
        if (-3..=3).contains(&d) {
            bits.code(VERTICAL.get((d + 3) as usize).copied().unwrap_or_default());
            a0 = i64::from(a1);
            colour ^= 1;
        } else {
            let a2 = next_change(row, w, i64::from(a1));
            let start = u32::try_from(a0).unwrap_or(0);
            bits.code(HORIZONTAL);
            run(bits, a1 - start, colour == 1);
            run(bits, a2 - a1, colour == 0);
            a0 = i64::from(a2);
        }
    }
}

/// A strip of Compression 4: the T.6 codes of each row of `row_bytes` bytes, `w` pixels wide,
/// the first row against an all-white reference; EOFB and zero fill to a byte at the end.
pub(crate) fn g4_strip(rows: &[u8], row_bytes: usize, w: u32) -> Vec<u8> {
    let mut bits = BitWriter::new();
    let white = vec![0u8; row_bytes];
    let mut reference: &[u8] = &white;
    for row in rows.chunks(row_bytes.max(1)) {
        g4_row(&mut bits, row, reference, w);
        reference = row;
    }
    bits.code(EOL);
    bits.code(EOL);
    bits.finish()
}

#[cfg(test)]
mod tests {
    use super::mh_strip;

    /// Two rows of 10 pixels, all white, then 3 black and 7 white (bit 0 = white), give the T.4
    /// codes white 10 `00111`, then white 0 `00110101`, black 3 `10`, white 7 `1111`, each row
    /// padded to a byte (TIFF 6.0 section 10). Catches an EOL, a missing byte alignment between
    /// rows and a wrong first colour.
    #[test]
    fn mh_rows_from_byte_boundaries() {
        let rows = [0x00, 0x00, 0xE0, 0x00];
        assert_eq!(mh_strip(&rows, 2, 10), [0x38, 0x35, 0xBC]);
    }
}
