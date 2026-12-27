//
//

use super::*;

/// Counting by each pixel.
fn reference(rows: &[(&[u8], Equivalent)], out: &mut [u8]) {
    for (x, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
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

#[test]
fn blank_rows_fast_path_equals_reference() {
    let mut state = 0x5137_0006u64;
    let mut next = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    for case in 0..20_000 {
        // every tenth row reaches over two blocks of 256
        let width = next(if case % 10 == 0 { 701 } else { 70 }) as usize;
        let plates = next(6) as usize;
        // plates: empty, empty with one ink byte, shorter and longer than the row
        let data: Vec<Vec<u8>> = (0..plates)
            .map(|_| {
                let len = (width as i64 + next(5) as i64 - 2).max(0) as usize;
                let mut row = vec![0u8; len];
                if len > 0 && next(3) == 0 {
                    let at = next(len as u64) as usize;
                    row[at] = 1 + next(255) as u8;
                }
                row
            })
            .collect();
        let eqs: Vec<Equivalent> = (0..plates)
            .map(|_| Equivalent([0, 1, 2, 3].map(|_| next(u64::from(FULL) + 1) as u16)))
            .collect();
        let rows: Vec<(&[u8], Equivalent)> = data.iter().map(Vec::as_slice).zip(eqs).collect();
        // output with a remainder not a multiple of 4 and with garbage: the remainder is not
        // touched
        let len = 4 * width + next(4) as usize;
        let junk = next(256) as u8;
        let (mut want, mut got) = (vec![junk; len], vec![junk; len]);
        reference(&rows, &mut want);
        composite_row8(&rows, &mut got);
        assert_eq!(got, want, "case {case}");
    }
}

/// 257 plates of the largest ink and equivalent are the largest sum `u32` holds. One plate more,
/// here of 3 · 43,691, puts the sum at 2³² + 2: cut to 32 bits it would be 0, not 255.
#[test]
fn sums_at_the_u32_border_equal_reference() {
    let mut rows = vec![([255u8; 5].as_slice(), Equivalent([u16::MAX; 4])); 257];
    for plates in [257, 258] {
        assert_eq!(rows.len(), plates);
        let (mut want, mut got) = (vec![0u8; 20], vec![0u8; 20]);
        reference(&rows, &mut want);
        composite_row8(&rows, &mut got);
        assert_eq!(got, want, "{plates} plates");
        assert_eq!(got, [255; 20], "{plates} plates");
        rows.push((&[3; 5], Equivalent([43_691; 4])));
    }
}
