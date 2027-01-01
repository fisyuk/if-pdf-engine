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
//!
//! The rows are read by words of 64 bits and the codes are written as numbers; the tables stay
//! the strings of T.4, to be read against it.

/// A code: its bits as a number and their count, at most 13.
type Code = (u16, u8);

/// A code from a string of `0` and `1`.
const fn code(text: &str) -> Code {
    let mut bits = text.as_bytes();
    let (mut value, mut len) = (0u16, 0u8);
    while let [bit, rest @ ..] = bits {
        value = value << 1 | (*bit == b'1') as u16;
        len += 1;
        bits = rest;
    }
    (value, len)
}

/// A table of codes from their strings.
#[allow(clippy::indexing_slicing)] // Evaluated at compile time.
const fn codes<const N: usize>(texts: [&str; N]) -> [Code; N] {
    let mut table = [(0, 0); N];
    let mut i = 0;
    while i < N {
        table[i] = code(texts[i]);
        i += 1;
    }
    table
}

/// White terminating codes, run 0…63 (T.4 Table 2).
const WHITE_TERM: [Code; 64] = codes([
    "00110101", "000111", "0111", "1000", "1011", "1100", "1110", "1111", "10011", "10100",
    "00111", "01000", "001000", "000011", "110100", "110101", "101010", "101011", "0100111",
    "0001100", "0001000", "0010111", "0000011", "0000100", "0101000", "0101011", "0010011",
    "0100100", "0011000", "00000010", "00000011", "00011010", "00011011", "00010010", "00010011",
    "00010100", "00010101", "00010110", "00010111", "00101000", "00101001", "00101010", "00101011",
    "00101100", "00101101", "00000100", "00000101", "00001010", "00001011", "01010010", "01010011",
    "01010100", "01010101", "00100100", "00100101", "01011000", "01011001", "01011010", "01011011",
    "01001010", "01001011", "00110010", "00110011", "00110100",
]);

/// Black terminating codes, run 0…63 (T.4 Table 2).
const BLACK_TERM: [Code; 64] = codes([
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
]);

/// White make-up codes, run 64…1728 in steps of 64 (T.4 Table 3).
const WHITE_MAKEUP: [Code; 27] = codes([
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
]);

/// Black make-up codes, run 64…1728 in steps of 64 (T.4 Table 3).
const BLACK_MAKEUP: [Code; 27] = codes([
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
]);

/// Extended make-up codes of both colours, run 1792…2560 in steps of 64 (T.4 Table 3, note).
const EXTENDED_MAKEUP: [Code; 13] = codes([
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
]);

/// End of line (T.4 section 4.1.2).
const EOL: Code = code("000000000001");
/// Pass mode (T.4 Table 4).
const PASS: Code = code("0001");
/// Horizontal mode (T.4 Table 4).
const HORIZONTAL: Code = code("001");
/// Vertical modes by a1 − b1 = −3…3 (T.4 Table 4).
const VERTICAL: [Code; 7] = codes(["0000010", "000010", "010", "1", "011", "000011", "0000011"]);

/// Bits written most significant first: the last `used` (under 32 between the calls) bits of `acc`
/// are not in `out` yet.
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    used: u32,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter {
            out: Vec::new(),
            acc: 0,
            used: 0,
        }
    }

    fn code(&mut self, (value, len): Code) {
        self.acc = self.acc << len | u64::from(value);
        self.used += u32::from(len);
        if self.used >= 32 {
            self.used -= 32;
            let word = (self.acc >> self.used) as u32;
            self.out.extend_from_slice(&word.to_be_bytes());
        }
    }

    /// Fills the byte begun with zeros: the next code starts at a byte boundary.
    fn align(&mut self) {
        self.code((0, (self.used.wrapping_neg() % 8) as u8));
    }

    /// The bytes, the last one filled with zeros.
    fn finish(mut self) -> Vec<u8> {
        self.align();
        while self.used > 0 {
            self.used -= 8;
            self.out.push((self.acc >> self.used) as u8);
        }
        self.out
    }
}

/// The code of a run of `len` pixels of colour `black`: make-up 2560 while the run is at least
/// 2560, a make-up code for the multiple of 64, a terminating code for the rest (T.4 4.1.1).
fn run(bits: &mut BitWriter, mut len: u32, black: bool) {
    while len >= 2560 {
        bits.code(EXTENDED_MAKEUP.last().copied().unwrap_or_default());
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

/// Pixels `64·k` to `64·k + 63` of a packed row, the first one in the highest bit; beyond the row — 0.
fn word(row: &[u8], k: usize) -> u64 {
    let rest = row.get(k * 8..).unwrap_or_default();
    match rest.first_chunk::<8>() {
        Some(bytes) => u64::from_be_bytes(*bytes),
        None => {
            let bytes = rest.iter().zip([56, 48, 40, 32, 24, 16, 8, 0]);
            bytes.fold(0, |word, (&byte, at)| word | u64::from(byte) << at)
        }
    }
}

/// The first changing element after `a` (a pixel whose colour differs from the pixel before
/// it; before pixel 0 lies an imaginary pixel of colour 0), `w` if none. `a` −1 starts at 0.
fn next_change(row: &[u8], w: u32, a: i64) -> u32 {
    let from = u32::try_from(a + 1).unwrap_or(0);
    if from >= w {
        return w;
    }
    // Every pixel of the colour before `from` becomes 0: the change is the first 1.
    let turn = match from.checked_sub(1) {
        Some(before) if bit(row, before) == 1 => u64::MAX,
        _ => 0,
    };
    let mut k = from / 64;
    let mut pixels = (word(row, k as usize) ^ turn) & (u64::MAX >> (from % 64));
    while pixels == 0 {
        k += 1;
        if k >= w.div_ceil(64) {
            return w;
        }
        pixels = word(row, k as usize) ^ turn;
    }
    // The padding of the last word is not of the row.
    w.min(k * 64 + pixels.leading_zeros())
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

/// One row of T.6 codes against the reference row `reference`. A change of either row is searched
/// for once and kept until a0 reaches it.
fn g4_row(bits: &mut BitWriter, row: &[u8], reference: &[u8], w: u32) {
    let mut a0: i64 = -1;
    let mut colour = 0u8;
    let mut a1 = next_change(row, w, a0);
    // The first change of the reference after a0, of any colour.
    let mut change = next_change(reference, w, a0);
    while a0 < i64::from(w) {
        if i64::from(change) <= a0 {
            change = next_change(reference, w, a0);
        }
        let b1 = if change < w && bit(reference, change) == colour {
            next_change(reference, w, i64::from(change))
        } else {
            change
        };
        if b1 < a1 {
            let b2 = next_change(reference, w, i64::from(b1));
            if b2 < a1 {
                bits.code(PASS);
                a0 = i64::from(b2);
                continue;
            }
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
        a1 = next_change(row, w, a0);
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
    use super::*;

    /// Two rows of 10 pixels, all white, then 3 black and 7 white (bit 0 = white), give the T.4
    /// codes white 10 `00111`, then white 0 `00110101`, black 3 `10`, white 7 `1111`, each row
    /// padded to a byte (TIFF 6.0 section 10). Catches an EOL, a missing byte alignment between
    /// rows and a wrong first colour.
    #[test]
    fn mh_rows_from_byte_boundaries() {
        let rows = [0x00, 0x00, 0xE0, 0x00];
        assert_eq!(mh_strip(&rows, 2, 10), [0x38, 0x35, 0xBC]);
    }

    /// [`next_change`] by words against a walk by single pixels, from every start: rows of noise
    /// and of runs of 1, 63, 64, 65 and 128 pixels, widths at and beside the edge of a word, with
    /// padding of either colour.
    #[test]
    fn next_change_equals_a_walk_by_pixels() {
        let mut state = 0x5429_0001u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state >> 31 == 1
        };
        for w in [1u32, 63, 64, 65, 131] {
            for run in [0u32, 1, 63, 64, 65, 128] {
                for first in [false, true] {
                    // Pixels to the end of the last byte: the padding goes on as the row does.
                    let pixels: Vec<bool> = (0..w.div_ceil(8) * 8)
                        .map(|x| match run {
                            0 => noise(),
                            run => (x / run % 2 == 1) != first,
                        })
                        .collect();
                    let row: Vec<u8> = pixels
                        .chunks(8)
                        .map(|byte| byte.iter().fold(0, |b, &on| b << 1 | u8::from(on)))
                        .collect();
                    let at = |x: u32| x > 0 && pixels[x as usize - 1];
                    for a in -1..i64::from(w) {
                        let from = (a + 1) as u32;
                        let walked = (from..w).find(|&x| at(x + 1) != at(x)).unwrap_or(w);
                        let got = next_change(&row, w, a);
                        assert_eq!(got, walked, "w {w}, run {run}, first {first}, a {a}");
                    }
                }
            }
        }
    }
}
