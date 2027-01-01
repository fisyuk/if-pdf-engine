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

/// At 16 bits every value of a process ink alone comes back, and the sums and the cut are those
/// of counting in `u128`; three plates of full ink on one channel are more than `u32`.
#[test]
fn sixteen_bits_equal_a_slow_count() {
    let codes: Vec<u16> = (0..=u16::MAX).collect();
    for (channel, ink) in Equivalent::PROCESS.into_iter().enumerate() {
        let mut out = vec![0u16; 4 * codes.len()];
        composite_row16(&[(&codes, ink)], &mut out);
        for (pixel, code) in out.as_chunks::<4>().0.iter().zip(&codes) {
            let mut want = [0; 4];
            want[channel] = *code;
            assert_eq!(*pixel, want, "channel {channel}");
        }
    }
    let [_, magenta, _, black] = Equivalent::PROCESS;
    let spot = Equivalent([0, FULL / 2, 1, FULL]);
    let full = vec![u16::MAX; codes.len()];
    let half: Vec<u16> = codes.iter().map(|v| v / 2).collect();
    let back: Vec<u16> = codes.iter().rev().copied().collect();
    let sets: [&[(&[u16], Equivalent)]; 3] = [
        &[(&full, black), (&full, spot), (&full, spot)],
        &[(&half, black), (&half, spot), (&back, magenta)],
        &[
            (&codes, black),
            (&half, spot),
            (&back, spot),
            (&codes, spot),
        ],
    ];
    for (n, rows) in sets.into_iter().enumerate() {
        let mut out = vec![0u16; 4 * codes.len()];
        composite_row16(rows, &mut out);
        for (x, pixel) in out.as_chunks::<4>().0.iter().enumerate() {
            let want = [0, 1, 2, 3].map(|c| {
                let sum: u128 = rows
                    .iter()
                    .map(|(row, e)| u128::from(row[x]) * u128::from(e.0[c]))
                    .sum();
                (sum / u128::from(FULL)).min(65535) as u16
            });
            assert_eq!(*pixel, want, "set {n}, pixel {x}");
        }
    }
}
