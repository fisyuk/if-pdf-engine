//! Downscale of render rows: output pixel (x, y) takes the render block [xN, xN + N) × [yN, yN +
//! N), rows counted from the top; per plate, on ink values (0 — no ink), 8 and 16 bit alike: (Σ +
//! ⌊N²/2⌋) div N². The right and bottom remainders are dropped: the output is ⌊W/N⌋ × ⌊H/N⌋. No
//! standard describes it; the rule is a gs 10.08.0 measurement.
//!
//!
//! The reducer sits between the render and the page writer: it adds incoming render rows into one
//! accumulator row per plate and holds no render rows beyond it.

use ifpdf_render::{Plane, Plates, Samples};

use crate::Error;

/// The largest factor offered: gs draws garbage above it.
pub const DOWNSCALE_MAX: u32 = 8;

/// Output side of a render side `side` at factor `n` (n ≥ 1): the shared rule of
/// `ifpdf_plates::downscale_side`.
pub(crate) fn side(side: u32, n: u32) -> u32 {
    ifpdf_plates::downscale_side(side, n)
}

/// Row reducer of one page.
pub(crate) struct Reducer {
    n: u32,
    /// Render width W.
    width: u32,
    /// Output height H′: render rows from H′·N on are the bottom remainder.
    out_height: u32,
    /// Render rows taken so far: the next chunk starts at this row.
    taken: u32,
    /// Sums of the block row in progress: per plate, per output column.
    sums: Vec<Vec<u32>>,
}

fn internal(text: String) -> Error {
    Error::new("internal.encode", text)
}

/// A render sample: added as u32, the mean is stored back.
trait Sample: Copy + Into<u32> {
    fn mean(value: u32) -> Self;
}

impl Sample for u8 {
    fn mean(value: u32) -> u8 {
        u8::try_from(value).unwrap_or(u8::MAX)
    }
}

impl Sample for u16 {
    fn mean(value: u32) -> u16 {
        u16::try_from(value).unwrap_or(u16::MAX)
    }
}

/// The most memory, bytes, the reducer holds beside the render rows: the sums of a block row (a
/// `u32` per output column and plate) and the output rows of one call, at most the output page,
/// doubled by the growth of their buffers; it does not depend on the passes.
pub(crate) fn reserve(plates: u64, (width, height): (u32, u32), sample: u64) -> u64 {
    let rows = u64::from(height).saturating_mul(sample).saturating_mul(2);
    plates
        .saturating_mul(u64::from(width))
        .saturating_mul(rows.saturating_add(4))
}

impl Reducer {
    /// Reducer of a render raster `width × height` at factor `n` ≥ 2.
    pub(crate) fn new(n: u32, (width, height): (u32, u32)) -> Reducer {
        Reducer {
            n,
            width,
            out_height: side(height, n),
            taken: 0,
            sums: Vec::new(),
        }
    }

    /// Render rows `rows` from row `y0` (one sink call of the render). Returns the output
    /// rows they complete, with the output row of the first; none — `None`. Chunks come
    /// in row order without gaps; a block may span two chunks.
    pub(crate) fn push(&mut self, y0: u32, rows: &Plates) -> Result<Option<(u32, Plates)>, Error> {
        let n = self.n;
        if n < 2 || self.width < n || rows.width != self.width {
            return Err(internal(format!(
                "downscale {n}: render width {}, chunk width {}",
                self.width, rows.width
            )));
        }
        if y0 != self.taken {
            return Err(internal(format!(
                "downscale: rows from {y0}, expected from {}",
                self.taken
            )));
        }
        let out_width = side(self.width, n) as usize;
        if self.sums.is_empty() {
            self.sums = vec![vec![0; out_width]; rows.planes.len()];
        } else if self.sums.len() != rows.planes.len() {
            return Err(internal(format!(
                "downscale: {} plates, then {}",
                self.sums.len(),
                rows.planes.len()
            )));
        }
        let width = self.width as usize;
        let need = width.saturating_mul(rows.height as usize);
        let mut planes = Vec::with_capacity(rows.planes.len());
        let mut done = 0u32;
        for (plane, sums) in rows.planes.iter().zip(&mut self.sums) {
            if plane.samples.len() != need {
                return Err(internal(format!(
                    "downscale: {} samples, expected {need}",
                    plane.samples.len()
                )));
            }
            let shape = (width, y0, n, self.out_height);
            let (samples, count) = match &plane.samples {
                Samples::U8(values) => {
                    let (out, count) = reduce(values, sums, shape);
                    (Samples::U8(out), count)
                }
                Samples::U16(values) => {
                    let (out, count) = reduce(values, sums, shape);
                    (Samples::U16(out), count)
                }
            };
            done = count;
            planes.push(Plane {
                name: plane.name.clone(),
                samples,
                equivalent: plane.equivalent,
            });
        }
        self.taken = y0.saturating_add(rows.height);
        if done == 0 {
            return Ok(None);
        }
        // The first block row this chunk completes is the one row y0 lies in: the block rows
        // before it ended before y0.
        Ok(Some((
            y0 / n,
            Plates {
                width: out_width as u32,
                height: done,
                bits: rows.bits,
                planes,
                capacity: rows.capacity,
                free: rows.free,
                shared: None,
            },
        )))
    }
}

/// One plate of a chunk: adds its rows into `sums`, returns the completed output rows and
/// their count. `shape` — (render width, first render row, factor, output height). The block
/// sum and the mean are the shared rule of `ifpdf_plates` (`downscale_add`, `downscale_mean`).
fn reduce<T: Sample>(
    samples: &[T],
    sums: &mut [u32],
    (width, y0, n, out_height): (usize, u32, u32, u32),
) -> (Vec<T>, u32) {
    let mut out = Vec::new();
    let mut count = 0u32;
    for (y, row) in (y0..).zip(samples.chunks_exact(width)) {
        if y / n >= out_height {
            break;
        }
        ifpdf_plates::downscale_add(sums, row, n, 1);
        if y % n == n - 1 {
            out.extend(
                sums.iter()
                    .map(|&sum| T::mean(ifpdf_plates::downscale_mean(sum, n))),
            );
            sums.fill(0);
            count += 1;
        }
    }
    (out, count)
}

#[cfg(test)]
mod tests {
    use ifpdf_model::Name;

    use super::*;

    const W: u32 = 73;
    const H: u32 = 37;

    /// Pseudo-random samples (xorshift), the same on every run.
    fn noise(len: usize, seed: u64, max: u32) -> Vec<u32> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % (u64::from(max) + 1)) as u32
            })
            .collect()
    }

    fn raster(sixteen: bool) -> Vec<Vec<u32>> {
        let max = if sixteen { 65_535 } else { 255 };
        (0..5u64)
            .map(|k| noise((W * H) as usize, k + 1, max))
            .collect()
    }

    fn plates(raster: &[Vec<u32>], sixteen: bool, y0: u32, height: u32) -> Plates {
        let rows = (y0 * W) as usize..((y0 + height) * W) as usize;
        let planes = raster
            .iter()
            .enumerate()
            .map(|(k, plane)| {
                let part = &plane[rows.clone()];
                Plane {
                    name: Name::new(format!("Ink{k}")),
                    samples: if sixteen {
                        Samples::U16(part.iter().map(|&v| v as u16).collect())
                    } else {
                        Samples::U8(part.iter().map(|&v| v as u8).collect())
                    },
                    equivalent: Some([k as u16, 0, 0, 0]),
                }
            })
            .collect();
        Plates {
            width: W,
            height,
            bits: if sixteen {
                ifpdf_render::Bits::Sixteen
            } else {
                ifpdf_render::Bits::Eight
            },
            planes,
            capacity: 0,
            free: 0,
            shared: None,
        }
    }

    //
    fn direct(raster: &[Vec<u32>], n: u32) -> Vec<Vec<u32>> {
        let (w, h) = (W / n, H / n);
        raster
            .iter()
            .map(|plane| {
                let mut out = Vec::new();
                for y in 0..h {
                    for x in 0..w {
                        let mut sum = 0;
                        for by in 0..n {
                            for bx in 0..n {
                                sum += plane[((y * n + by) * W + x * n + bx) as usize];
                            }
                        }
                        out.push((sum + n * n / 2) / (n * n));
                    }
                }
                out
            })
            .collect()
    }

    /// Output of the reducer fed in chunks of `chunk` rows: per plate, rows by output y.
    fn fed(raster: &[Vec<u32>], sixteen: bool, n: u32, chunk: u32) -> Vec<Vec<u32>> {
        let mut reducer = Reducer::new(n, (W, H));
        let mut out = vec![Vec::new(); raster.len()];
        let mut next = 0u32;
        let mut y0 = 0;
        while y0 < H {
            let height = chunk.min(H - y0);
            if let Some((oy, rows)) = reducer
                .push(y0, &plates(raster, sixteen, y0, height))
                .unwrap()
            {
                assert_eq!(oy, next, "output rows in order, n {n}, chunk {chunk}");
                assert_eq!(rows.width, W / n);
                next += rows.height;
                for (plane, o) in rows.planes.iter().zip(&mut out) {
                    match &plane.samples {
                        Samples::U8(v) => o.extend(v.iter().map(|&s| u32::from(s))),
                        Samples::U16(v) => o.extend(v.iter().map(|&s| u32::from(s))),
                    }
                }
            }
            y0 += height;
        }
        assert_eq!(next, H / n, "all output rows, n {n}, chunk {chunk}");
        out
    }

    /// Chunks of 1, 7 and all rows give the same output, equal to the rule computed directly over
    /// the full raster.
    #[test]
    fn chunks_equal_the_direct_rule() {
        for sixteen in [false, true] {
            let raster = raster(sixteen);
            for n in [2, 3, 8] {
                let want = direct(&raster, n);
                for chunk in [1, 7, H] {
                    assert!(
                        fed(&raster, sixteen, n, chunk) == want,
                        "16 bit {sixteen}, n {n}, chunk {chunk}"
                    );
                }
            }
        }
    }

    #[test]
    fn out_of_order_rows_are_an_error() {
        let raster = raster(false);
        let mut reducer = Reducer::new(2, (W, H));
        reducer.push(0, &plates(&raster, false, 0, 3)).unwrap();
        let error = reducer
            .push(4, &plates(&raster, false, 4, 3))
            .err()
            .unwrap();
        assert_eq!(error.code, "internal.encode");
    }
}
