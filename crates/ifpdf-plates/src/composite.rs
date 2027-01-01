//! CMYK composite by the `tiffsep` rule (measurement Z3, Z4): K_c = min(255, ⌊Σᵢ vᵢ·eᵢ,c / 32760⌋)
//! — the sum entirely in integers, one division. At 16 bits the same with 65535 (gs is not measured
//! there).

use crate::Equivalent;

/// 100 % in frac.
pub const FULL: u16 = 32760;

/// Pixels summed at once: the sums of a block live on the stack.
const BLOCK: usize = 256;
/// The most plates whose sum fits in `u32`: 257 · 255 · 65,535 < 2³² ([`Equivalent`] is any
/// `u16`).
const U32_PLATES: usize = 257;

/// Composite row: `rows` are the plate rows (ink 0…255, all of length w) with their equivalents;
/// `out` is 4·w bytes of C, M, Y, K. Places without a name are not passed here.
pub fn composite_row8(rows: &[(&[u8], Equivalent)], out: &mut [u8]) {
    let pixels = out.as_chunks_mut::<4>().0;
    if rows.len() > U32_PLATES {
        return many_plates(rows, pixels);
    }
    for (at, block) in pixels.chunks_mut(BLOCK).enumerate() {
        let from = at * BLOCK;
        let mut sums = [[0u32; BLOCK]; 4];
        let mut inked = false;
        for (row, Equivalent(e)) in rows {
            let end = row.len().min(from + block.len());
            // A row without ink adds nothing; a short row ends in zeros.
            let Some(values) = row.get(from..end).filter(|values| !blank(values)) else {
                continue;
            };
            inked = true;
            for (sum, &ec) in sums.iter_mut().zip(e) {
                if ec == 0 {
                    continue;
                }
                for (acc, &v) in sum.iter_mut().zip(values) {
                    *acc += u32::from(v) * u32::from(ec);
                }
            }
        }
        if !inked {
            block.fill([0; 4]);
            continue;
        }
        let [c, m, y, k] = &sums;
        for (pixel, (((c, m), y), k)) in block.iter_mut().zip(c.iter().zip(m).zip(y).zip(k)) {
            *pixel = [c, m, y, k].map(|acc| (acc / u32::from(FULL)).min(255) as u8);
        }
    }
}

/// More plates than `u32` sums hold: pixel by pixel in `u64`.
fn many_plates(rows: &[(&[u8], Equivalent)], pixels: &mut [[u8; 4]]) {
    for (x, pixel) in pixels.iter_mut().enumerate() {
        let mut sum = [0u64; 4];
        for (row, Equivalent(e)) in rows {
            let v = u64::from(row.get(x).copied().unwrap_or(0));
            if v == 0 {
                continue;
            }
            for (acc, ec) in sum.iter_mut().zip(e) {
                *acc += v * u64::from(*ec);
            }
        }
        for (dst, acc) in pixel.iter_mut().zip(sum) {
            *dst = (acc / u64::from(FULL)).min(255) as u8;
        }
    }
}

/// [`composite_row8`] at 16 bits: ink 0…65535, `out` is 4·w samples of C, M, Y, K. A process ink
/// alone gives its own values.
pub fn composite_row16(rows: &[(&[u16], Equivalent)], out: &mut [u16]) {
    for (at, block) in out.as_chunks_mut::<4>().0.chunks_mut(BLOCK).enumerate() {
        let from = at * BLOCK;
        // `u32` holds two plates of full ink and no more.
        let mut sums = [[0u64; BLOCK]; 4];
        for (row, Equivalent(e)) in rows {
            let end = row.len().min(from + block.len());
            let Some(values) = row.get(from..end) else {
                continue;
            };
            if values.iter().all(|v| *v == 0) {
                continue;
            }
            for (sum, &ec) in sums.iter_mut().zip(e).filter(|(_, ec)| **ec != 0) {
                for (acc, &v) in sum.iter_mut().zip(values) {
                    *acc += u64::from(v) * u64::from(ec);
                }
            }
        }
        let [c, m, y, k] = &sums;
        for (pixel, (((c, m), y), k)) in block.iter_mut().zip(c.iter().zip(m).zip(y).zip(k)) {
            *pixel = [c, m, y, k].map(|acc| (acc / u64::from(FULL)).min(65535) as u16);
        }
    }
}

/// All bytes are zero: by words of 8 bytes, the remainder — by byte.
fn blank(row: &[u8]) -> bool {
    let (words, tail) = row.as_chunks::<8>();
    words.iter().all(|word| u64::from_ne_bytes(*word) == 0) && tail.iter().all(|&byte| byte == 0)
}

#[cfg(test)]
mod tests;
