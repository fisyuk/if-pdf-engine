//! Block arithmetic of the downscale (P5a, decision 2): output pixel (x, y) takes the render
//! block [xN, xN + N) × [yN, yN + N), rows counted from the top; each stored sample becomes (Σ +
//! ⌊N²/2⌋) div N². The right and bottom remainders are dropped: the output is ⌊W/N⌋ × ⌊H/N⌋. No
//! standard describes it; the rule is a gs 10.08.0 measurement.
//!
//!
//! One rule for the CMYK plates of `ifpdf-separate` (ink values, 0 is no ink) and the gray and RGB
//! pixels of `ifpdf-preview` (stored samples, 255 is white): the caller passes the samples as
//! they are stored.

/// Output side of a render side `side` at factor `n`: ⌊side / n⌋; `n` 0 counts as 1.
pub fn downscale_side(side: u32, n: u32) -> u32 {
    side / n.max(1)
}

/// Adds one render row `row` into the block sums `sums` at factor `n`: a pixel is `channels`
/// samples side by side, and `sums` holds `channels` sums per output column, in the same order.
/// Output column x takes render pixels xN … xN + N − 1; pixels from ⌊W/N⌋·N on are the right
/// remainder and are not added. `n` and `channels` 0 count as 1.
pub fn downscale_add<T: Copy + Into<u32>>(sums: &mut [u32], row: &[T], n: u32, channels: usize) {
    let channels = channels.max(1);
    let block = (n.max(1) as usize).saturating_mul(channels);
    for (sums, block) in sums.chunks_exact_mut(channels).zip(row.chunks_exact(block)) {
        for (c, sum) in sums.iter_mut().enumerate() {
            let add = block
                .iter()
                .skip(c)
                .step_by(channels)
                .fold(0u32, |a, &v| a.saturating_add(v.into()));
            *sum = sum.saturating_add(add);
        }
    }
}

/// The stored sample of a block sum `sum` at factor `n`: (sum + ⌊N²/2⌋) div N²; `n` 0 counts as 1.
pub fn downscale_mean(sum: u32, n: u32) -> u32 {
    let area = u64::from(n.max(1)).pow(2);
    let mean = (u64::from(sum) + area / 2) / area;
    u32::try_from(mean).unwrap_or(u32::MAX)
}
