//! CMYK 8 bit composite by the `tiffsep` rule (measurement Z3, Z4): K_c = min(255, ⌊Σᵢ vᵢ·eᵢ,c /
//! 32760⌋) — the sum entirely in `u64`, one division.

use crate::Equivalent;

/// 100 % in frac.
pub const FULL: u16 = 32760;

/// Composite row: `rows` are the plate rows (ink 0…255, all of length w) with their equivalents;
/// `out` is 4·w bytes of C, M, Y, K. Places without a name are not passed here.
pub fn composite_row8(rows: &[(&[u8], Equivalent)], out: &mut [u8]) {
    let pixels = out.as_chunks_mut::<4>().0;
    // A row without ink in all plates — zeros without counting by pixels.
    let width = pixels.len();
    if rows
        .iter()
        .all(|(row, _)| blank(row.get(..width).unwrap_or(row)))
    {
        pixels.fill([0; 4]);
        return;
    }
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

/// All bytes are zero: by words of 8 bytes, the remainder — by byte.
fn blank(row: &[u8]) -> bool {
    let (words, tail) = row.as_chunks::<8>();
    words.iter().all(|word| u64::from_ne_bytes(*word) == 0) && tail.iter().all(|&byte| byte == 0)
}

#[cfg(test)]
mod tests;
