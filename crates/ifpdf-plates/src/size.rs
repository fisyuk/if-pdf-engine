//! Worst-case estimates of the file size. An estimate is an upper bound: a file of any content is
//! not larger than it.
//!
//! - TIFF LZW: 1.5 · raw + 4 bytes per strip + the header. An LZW code is not wider than 12 bits
//!   and carries at least a byte (1.5 ×); per strip on top of that — Clear, EOI, padding to a byte
//!   and a filler byte, they are covered by the 9-bit codes of the table start and 4 bytes.
//! - TIFF uncompressed: raw + a filler byte per strip + the header.
//! - PNG (`fdeflate`, constant Huffman table, a literal not longer than 12 bits): 1.5 · raw with a
//!   filter byte per row + 64 bytes of zlib and tail + 12 bytes per each 4 KiB of IDAT + the
//!   header.
//! - JPEG (grey, baseline, standard tables): 2 × the largest measurement per 8 × 8 block at q 100 +
//!   a 1 × 1 file (`examples/jpeg_worst.rs`). Does not depend on quality: at q < 100 the file is
//!   smaller.

use crate::{Bits, Format, TiffCompression};

/// The largest TIFF without BigTIFF: the offsets are 32 bits.
pub const TIFF_MAX: u64 = u32::MAX as u64;

/// The signature, IHDR, pHYs, IEND.
const PNG_HEADER: u128 = 8 + 25 + 21 + 12;
/// The largest IDAT of the streaming `png` writer (4 KiB).
const PNG_CHUNK: u128 = 4096;
/// JPEG: 2 × 121 bytes per 8 × 8 block — the largest measurement (120.72, noise 0/255 at q 100)
/// with a 2× margin (M6).
const JPEG_BLOCK: u128 = 2 * 121;
/// JPEG: a white 1 × 1 file at q 100 (M6).
const JPEG_HEADER: u128 = 333;

/// Rows per TIFF strip: max(1, ⌊65,536 / row bytes⌋), not more than the height.
pub(crate) fn rows_per_strip(row_bytes: u64, h: u32) -> u32 {
    let rows = (65_536 / row_bytes.max(1)).max(1);
    u32::try_from(rows).unwrap_or(u32::MAX).min(h.max(1))
}

/// The worst-case size of a file of format `format` for `w × h` with `channels` channels.
pub fn worst_size(format: Format, w: u32, h: u32, bits: Bits, channels: u8) -> u64 {
    let row = u128::from(w) * u128::from(channels) * u128::from(bits.bytes());
    let raw = row * u128::from(h);
    let total = match format {
        Format::Tiff(compression) => {
            let rps = u128::from(rows_per_strip(u64::try_from(row).unwrap_or(u64::MAX), h));
            let strips = u128::from(h).div_ceil(rps);
            let body = match compression {
                TiffCompression::Lzw => (3 * raw).div_ceil(2) + 4 * strips,
                TiffCompression::None => raw + strips,
            };
            body + tiff_header(strips, channels)
        }
        Format::Png => {
            let filtered = u128::from(h) * (1 + row);
            let deflated = (3 * filtered).div_ceil(2) + 64;
            let chunks = deflated.div_ceil(PNG_CHUNK) + 1;
            deflated + 12 * chunks + PNG_HEADER
        }
        Format::Jpeg => {
            let blocks = u128::from(w.div_ceil(8)) * u128::from(h.div_ceil(8));
            JPEG_BLOCK * blocks * u128::from(channels) + JPEG_HEADER
        }
    };
    u64::try_from(total).unwrap_or(u64::MAX)
}

/// The worst-case size of a CMYK JPEG composite (`jpegcmyk`): the [`worst_size`] of a JPEG for 4
/// channels and the APP2 markers of an ICC profile of length `icc` (the profile and 18 bytes per
/// piece). The gray estimate holds here too: the components are 1 × 1 with the same tables, and the
/// extra bytes of the CMYK header (SOF and SOS for 4 components) are covered by the double reserve
/// per block (M6).
pub fn jpeg_cmyk_worst(w: u32, h: u32, icc: Option<usize>) -> u64 {
    worst_size(Format::Jpeg, w, h, Bits::Eight, 4)
        .saturating_add(icc.map_or(0, ifpdf_jpeg::icc_markers_size))
}

/// The header, an IFD of 14 entries, `BitsPerSample` of four channels, two RATIONALs, the arrays of
/// strip offsets and lengths.
fn tiff_header(strips: u128, channels: u8) -> u128 {
    let bits = if channels > 2 {
        2 * u128::from(channels)
    } else {
        0
    };
    let arrays = if strips > 1 { 8 * strips } else { 0 };
    8 + (2 + 12 * 14 + 4) + bits + 16 + arrays + 2
}
