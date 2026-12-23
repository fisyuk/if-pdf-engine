//! `ImageMask` with `/Interpolate`: smoothing enlargement of a mask. Each sample is replaced by a
//! 4×4 block by the 5×5 neighbourhood of raw bits; the kernel is the Annex A table
//! (`data/image_mask_upscale.txt`, a black-box measurement of gs 10.08.0).

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The Annex A table with an origin header.
pub(crate) const TABLE: &str = include_str!("../data/image_mask_upscale.txt");

/// The parsed kernel.
struct Kernel {
    /// The block's symbol by inner index p; `None` — depends on the ring.
    core: [Option<u16>; 512],
    /// p → ring bit numbers and blocks by their combinations.
    outer: BTreeMap<u16, (Vec<u8>, Vec<u16>)>,
}

fn parse() -> Kernel {
    let mut outputs: BTreeMap<char, u16> = BTreeMap::new();
    let mut core = [None; 512];
    let mut outer = BTreeMap::new();
    let mut section = "";
    let mut core_row = 0usize;
    let mut pending: Option<(u16, Vec<u8>, Vec<u16>, usize)> = None;
    for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
        match line {
            "OUTPUTS" | "CORE" | "OUTER" => {
                section = match line {
                    "OUTPUTS" => "out",
                    "CORE" => "core",
                    _ => "outer",
                };
                continue;
            }
            _ => {}
        }
        match section {
            "out" => {
                for token in line.split_whitespace() {
                    if let Some((symbol, code)) = token.split_once('=')
                        && let (Some(symbol), Ok(code)) =
                            (symbol.chars().next(), u16::from_str_radix(code, 16))
                    {
                        outputs.insert(symbol, code);
                    }
                }
            }
            "core" => {
                for (i, symbol) in line.chars().enumerate() {
                    if let Some(slot) = core.get_mut(core_row * 64 + i) {
                        *slot = outputs.get(&symbol).copied();
                    }
                }
                core_row += 1;
            }
            "outer" => {
                if let Some((p, ring)) = line.split_once(':') {
                    let ring: Vec<u8> = ring
                        .split_whitespace()
                        .filter_map(|k| k.parse().ok())
                        .collect();
                    let count = 1usize << ring.len();
                    pending = p
                        .trim()
                        .parse()
                        .ok()
                        .map(|p| (p, ring, Vec::with_capacity(count), count));
                } else if let Some((p, ring, mut blocks, count)) = pending.take() {
                    blocks.extend(line.chars().filter_map(|s| outputs.get(&s).copied()));
                    if blocks.len() >= count {
                        outer.insert(p, (ring, blocks));
                    } else {
                        pending = Some((p, ring, blocks, count));
                    }
                }
            }
            _ => {}
        }
    }
    Kernel { core, outer }
}

fn table() -> &'static Kernel {
    static KERNEL: OnceLock<Kernel> = OnceLock::new();
    KERNEL.get_or_init(parse)
}

/// The position of bit (dx, dy) in the neighbourhood: (dy + 2)·5 + (dx + 2).
const fn at(dx: i32, dy: i32) -> u32 {
    ((dy + 2) * 5 + (dx + 2)) as u32
}

/// Ring number k → (dx, dy) (Annex A).
const RING: [(i32, i32); 16] = [
    (-2, -2),
    (-1, -2),
    (0, -2),
    (1, -2),
    (2, -2),
    (-2, -1),
    (2, -1),
    (-2, 0),
    (2, 0),
    (-2, 1),
    (2, 1),
    (-2, 2),
    (-1, 2),
    (0, 2),
    (1, 2),
    (2, 2),
];

/// A 4×4 block by the neighbourhood: bit (dy + 2)·5 + (dx + 2) is the raw bit N(dx, dy). Bit 15 −
/// (4i + j) of the result is the subsample of row i, column j; 1 is bit 1 of the new mask.
pub fn kernel(neighbourhood: u32) -> u16 {
    let kernel = table();
    let bit = |dx: i32, dy: i32| (neighbourhood >> at(dx, dy)) & 1;
    let mut p = 0usize;
    for dy in -1..=1 {
        for dx in -1..=1 {
            p |= (bit(dx, dy) as usize) << (3 * (dy + 1) + (dx + 1));
        }
    }
    if let Some(Some(block)) = kernel.core.get(p) {
        return *block;
    }
    let Some((ring, blocks)) = kernel.outer.get(&(p as u16)) else {
        return 0;
    };
    let mut i = 0usize;
    for (j, k) in ring.iter().enumerate() {
        if let Some(&(dx, dy)) = RING.get(usize::from(*k)) {
            i |= (bit(dx, dy) as usize) << j;
        }
    }
    blocks.get(i).copied().unwrap_or(0)
}

/// The enlarged 4w × 4h mask (rows of ⌈4w/8⌉ bytes) from `bits`, rows of `row_bytes` bytes, w × h
/// samples. The frame beyond the edge is ones; the columns between w and the end of the byte are
/// the padding bits as they are; at x ≡ 6, 7 (mod 8) the upper right bits of the window are 0
/// (§4.3).
pub fn upscale_mask(bits: &[u8], width: u32, height: u32, row_bytes: usize) -> Vec<u8> {
    let out_row = (4 * width as usize).div_ceil(8);
    let mut out = vec![0u8; out_row * 4 * height as usize];
    let raw = |x: i64, y: i64| -> u32 {
        if y < 0 || y >= i64::from(height) || x < 0 || x >= (row_bytes * 8) as i64 {
            return 1;
        }
        let byte = bits
            .get(y as usize * row_bytes + x as usize / 8)
            .copied()
            .unwrap_or(0);
        u32::from((byte >> (7 - x % 8)) & 1)
    };
    for y in 0..i64::from(height) {
        for x in 0..i64::from(width) {
            let mut n = 0u32;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    n |= raw(x + i64::from(dx), y + i64::from(dy)) << at(dx, dy);
                }
            }
            // The window's top row from the next byte has not been read yet.
            if x % 8 == 6 {
                n &= !(1 << at(2, -2));
            } else if x % 8 == 7 {
                n &= !((1 << at(1, -2)) | (1 << at(2, -2)));
            }
            let block = kernel(n);
            for i in 0..4usize {
                for j in 0..4usize {
                    if block & (1 << (15 - (4 * i + j))) != 0 {
                        let ox = 4 * x as usize + j;
                        let oy = 4 * y as usize + i;
                        if let Some(byte) = out.get_mut(oy * out_row + ox / 8) {
                            *byte |= 0x80 >> (ox % 8);
                        }
                    }
                }
            }
        }
    }
    out
}

/// The kernel table as in the file, without the header (to compare with Appendix A).
pub fn table_text() -> String {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect()
}
