//! 1-bit files: TIFF bilevel, TIFF 1-bit CMYK, PBM P4 and PNG 1-bit gray. Each writer is a
//! pure function of its input.
//!
//! - Input: planes of packed rows, most significant bit first (bit 7 is the leftmost pixel),
//!   each row padded to a whole byte, 1 = ink (on gray devices 1 = black); padding bits of the
//!   output are 0.
//! - TIFF bilevel (TIFF 6.0 section 3): SamplesPerPixel 1, BitsPerSample 1, Photometric 1, so
//!   the file holds 0 = ink. TIFF 1-bit CMYK (section 16): SamplesPerPixel 4, BitsPerSample 1, 1,
//!   1, 1, Photometric 5, InkSet 1, chunky (C, M, Y, K bits of a pixel side by side), 1 = ink.
//!   The other tags, the strip rule (⌊65 536 / row bytes⌋ rows) and an ICC profile only when
//!   given follow the 8-bit writers ([`crate::tiff_image`]); BigTIFF when the encoded strips do
//!   not fit in 2³² − 1 bytes. [`OneBitRows`] writes the file strip by strip as its rows come.
//!
//! - PBM: Netpbm P4 (<https://netpbm.sourceforge.net/doc/pbm.html>), `P4\n<W> <H>\n` and the
//!   rows, 1 = black; no comment line.
//! - PNG: PNG 3rd edition, bit depth 1, colour type 0, 0 = black; `pHYs` and `iCCP` as
//!   [`crate::png_gray_with_icc`].

use std::io::{Seek, Write};
use std::sync::Arc;

use crate::buf::Capped;
use crate::ccitt::{g3_strip, g4_strip, mh_strip};
use crate::error::Error;
use crate::lzw::Lzw;
use crate::out::{Budget, Out};
use crate::packbits::packbits_strip;
use crate::page::LZW_BYTES;
use crate::png_gray::{PngIcc, pixels_per_meter, png_iccp};
use crate::size::{TIFF_MAX, rows_per_strip};
use crate::tiff::{Layout, TiffFile};
use crate::{Bits, TiffCompression};

/// Compression of a 1-bit TIFF file; the value of the Compression tag in brackets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OneBitCompression {
    /// No compression (1).
    None,
    /// LZW (5), the encoder of the 8-bit files.
    Lzw,
    /// PackBits (32773), TIFF 6.0 section 9.
    PackBits,
    /// CCITT Group 3, one-dimensional Modified Huffman rows with EOL, no T4Options tag (3).
    G3,
    /// CCITT Group 4, ITU-T T.6 (4).
    G4,
    /// Modified Huffman, TIFF 6.0 section 10 (2): the T.4 one-dimensional codes of each row from
    /// a byte boundary, no EOL (`-sCompression=crle`).
    Mh,
}

impl OneBitCompression {
    /// The value of TIFF tag 259.
    pub fn tag(self) -> u16 {
        match self {
            OneBitCompression::None => 1,
            OneBitCompression::Lzw => 5,
            OneBitCompression::PackBits => 32773,
            OneBitCompression::G3 => 3,
            OneBitCompression::G4 => 4,
            OneBitCompression::Mh => 2,
        }
    }
}

/// Bytes of a packed row of `bits` bits.
fn row_bytes(bits: u32) -> usize {
    (bits as usize).div_ceil(8)
}

/// The strip encoder: rows of `width` bits each (`w` on a bilevel file, `4·w` on CMYK), packed
/// and padded to a byte, as the file stores them, into the bytes of one strip. CCITT codes bit
/// 0 as the colour T.4 calls white.
#[doc(hidden)]
pub fn onebit_strip(
    compression: OneBitCompression,
    width: u32,
    rows: &[u8],
) -> Result<Vec<u8>, Error> {
    let bytes = row_bytes(width);
    if bytes == 0 || !rows.len().is_multiple_of(bytes) {
        return Err(Error::Usage(format!(
            "strip of {} bytes, rows of {width} bits",
            rows.len()
        )));
    }
    Ok(match compression {
        OneBitCompression::None => rows.to_vec(),
        OneBitCompression::Lzw => {
            let mut out = Capped::new(u64::MAX);
            let mut lzw = Lzw::new();
            lzw.begin(&mut out)?;
            lzw.feed(&mut out, rows)?;
            lzw.finish(&mut out)?;
            out.into_raw()
        }
        OneBitCompression::PackBits => packbits_strip(rows, bytes),
        OneBitCompression::G3 => g3_strip(rows, bytes, width),
        OneBitCompression::G4 => g4_strip(rows, bytes, width),
        OneBitCompression::Mh => mh_strip(rows, bytes, width),
    })
}

/// What the PackBits encoder holds for each byte of a row, at most: a run of 16 bytes and a literal
/// byte (`packbits.rs`), both doubled by growth.
pub(crate) const PACKBITS_ROW: u64 = 2 * (16 + 1);

/// The most bytes [`onebit_strip`] gives for `rows` rows of `row` bytes each, of any width that
/// packs into them.
///
/// - PackBits, a row of n bytes: n + ⌈n / 5⌉. A literal run costs a byte more than its data. Before
///   the next one there is a replicate run of 3 or more bytes, which saves a byte, or two of 2: at
///   most a byte more in five (byte runs of 1, 2 and 2). 128 literal bytes a header are below that.
/// - LZW: ⌈3 × raw / 2⌉ + 4, as [`crate::worst_size`].
/// - CCITT, a row of w = 8 × `row` pixels: 7w + 47 bits. A pass code is 4 bits and a vertical one
///   at most 7, each for at least a pixel. A horizontal one is 3 bits and two runs, whose codes take
///   at most 6 bits a pixel (a white run of one). A row adds at most an empty run at each end (10
///   bits, the black one), the EOL (12) and the fill to a byte (7). A strip ends with EOFB, 24 bits,
///   and the fill to a byte: 4 bytes.
pub(crate) fn strip_bound(compression: OneBitCompression, row: u64, rows: u64) -> u64 {
    match compression {
        OneBitCompression::None => rows.saturating_mul(row),
        OneBitCompression::PackBits => rows.saturating_mul(row.saturating_add(row.div_ceil(5))),
        OneBitCompression::Lzw => rows
            .saturating_mul(row)
            .saturating_mul(3)
            .div_ceil(2)
            .saturating_add(4),
        OneBitCompression::G3 | OneBitCompression::G4 | OneBitCompression::Mh => row
            .saturating_mul(7 * 8)
            .saturating_add(47)
            .div_ceil(8)
            .saturating_mul(rows)
            .saturating_add(4),
    }
}

/// The plane holds `h` rows of `w` bits: its row length in bytes.
fn check(w: u32, h: u32, plane: &[u8]) -> Result<usize, Error> {
    let bytes = row_bytes(w);
    if w == 0 || h == 0 {
        return Err(Error::Usage(format!("size {w} × {h}")));
    }
    let need = (bytes as u64).saturating_mul(u64::from(h));
    if plane.len() as u64 != need {
        return Err(Error::Usage(format!(
            "plane of {} bytes, need {need} for {w} × {h}",
            plane.len()
        )));
    }
    Ok(bytes)
}

/// Padding bits after `w` bits of each row of `bytes` bytes set to 0.
fn clear_padding(data: &mut [u8], bytes: usize, w: u32) {
    let keep = w % 8;
    if keep == 0 {
        return;
    }
    let mask = 0xFFu8 << (8 - keep);
    for row in data.chunks_mut(bytes) {
        if let Some(last) = row.last_mut() {
            *last &= mask;
        }
    }
}

/// A packed row of `w` bits, 1 = ink, turned into file polarity: 0 = ink, padding 0.
pub(crate) fn file_polarity(row: &mut [u8], w: u32) {
    row.iter_mut().for_each(|b| *b = !*b);
    clear_padding(row, row.len().max(1), w);
}

/// Rows of a plane in file polarity appended to `out`: 0 = ink, padding 0.
fn invert(rows: &[u8], bytes: usize, w: u32, out: &mut Vec<u8>) {
    let from = out.len();
    out.extend(rows.iter().map(|b| !b));
    if let Some(own) = out.get_mut(from..) {
        clear_padding(own, bytes, w);
    }
}

/// The refusal of a CCITT compression of a 1-bit CMYK file.
fn check_ccitt(planes: usize, compression: OneBitCompression) -> Result<(), Error> {
    use OneBitCompression::{G3, G4, Mh};
    if planes == 4 && matches!(compression, G3 | G4 | Mh) {
        return Err(Error::Usage(
            "CCITT compression on a 1-bit CMYK file: TIFF 6.0 defines it for bilevel images only"
                .to_string(),
        ));
    }
    Ok(())
}

/// The 8 bits of a byte, each the first of four: the bits of one plane in a chunky CMYK row.
#[allow(clippy::indexing_slicing)] // Evaluated at compile time.
const SPREAD: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut x = 0;
        while x < 8 {
            if byte >> (7 - x) & 1 == 1 {
                table[byte] |= 1 << (31 - 4 * x);
            }
            x += 1;
        }
        byte += 1;
    }
    table
};

/// A 1-bit TIFF from its rows in order, top to bottom: one raw and one encoded strip are in
/// memory at a time. One plane gives a bilevel file (the tags of [`tiff_bilevel`]), four planes,
/// C, M, Y, K, a chunky CMYK one (the tags of [`tiff_cmyk1`]).
pub struct OneBitRows<W: Write + Seek> {
    file: TiffFile,
    out: Out<W>,
    compression: OneBitCompression,
    /// Width in pixels and the bits of a file row.
    w: u32,
    width: u32,
    planes: usize,
    /// Rows still to come.
    left: u32,
    /// The file rows of the strip being gathered, and the bytes of a whole one.
    strip: Vec<u8>,
    strip_bytes: usize,
}

impl<W: Write + Seek> OneBitRows<W> {
    /// A file `w × h` of `planes` planes, 1 or 4, into the empty sink `out`: the resolution per
    /// axis (rx, ry) in ppi, the ICC profile `icc` in tag 34675 only when given, the cap `cap` on
    /// the file bytes. The header is written at once.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        w: u32,
        h: u32,
        planes: usize,
        resolution: [f64; 2],
        compression: OneBitCompression,
        icc: Option<&[u8]>,
        cap: u64,
        out: W,
    ) -> Result<Self, Error> {
        let limit = TIFF_MAX;
        Self::with_limit(w, h, planes, resolution, compression, icc, cap, limit, out)
    }

    /// [`OneBitRows::new`] with the largest classic file `limit`.
    #[allow(clippy::too_many_arguments)]
    fn with_limit(
        w: u32,
        h: u32,
        planes: usize,
        resolution: [f64; 2],
        compression: OneBitCompression,
        icc: Option<&[u8]>,
        cap: u64,
        limit: u64,
        out: W,
    ) -> Result<Self, Error> {
        check_ccitt(planes, compression)?;
        let (samples, photometric) = match planes {
            1 => (1u16, 1u16),
            4 => (4, 5),
            _ => return Err(Error::Usage(format!("{planes} planes of a 1-bit file"))),
        };
        let width = w
            .checked_mul(u32::from(samples))
            .ok_or_else(|| Error::Usage(format!("size {w} × {h}")))?;
        let layout = Layout {
            w,
            h,
            samples,
            bits: Bits::Eight,
            photometric,
            compression: TiffCompression::None,
            ppi: resolution,
            inkset: samples == 4,
            one_bit: Some(compression.tag()),
        };
        let mut out = Out::new(out, Budget::new(cap));
        let file = TiffFile::start_at(layout, icc.map(Arc::from), false, limit, &mut out)?;
        let strip_bytes = file.rps().saturating_mul(layout.row_bytes());
        let mut strip = Vec::new();
        strip
            .try_reserve_exact(strip_bytes)
            .map_err(|_| Error::Codec("no memory for the TIFF strip rows".into()))?;
        Ok(OneBitRows {
            file,
            out,
            compression,
            w,
            width,
            planes,
            left: h,
            strip,
            strip_bytes,
        })
    }

    /// The next row: the packed row of each plane, 1 = ink, whatever its padding bits.
    pub fn row(&mut self, planes: &[&[u8]]) -> Result<(), Error> {
        let bytes = row_bytes(self.w);
        if planes.len() != self.planes || planes.iter().any(|plane| plane.len() != bytes) {
            return Err(Error::Usage(format!(
                "{} planes in a 1-bit row, need {} of {bytes} bytes",
                planes.len(),
                self.planes
            )));
        }
        let Some(left) = self.left.checked_sub(1) else {
            return Err(Error::Usage("more 1-bit rows than the height".into()));
        };
        self.left = left;
        match planes {
            [plane] => invert(plane, bytes, self.w, &mut self.strip),
            _ => interleave(planes, self.w, &mut self.strip),
        }
        if self.strip.len() >= self.strip_bytes || left == 0 {
            let data = onebit_strip(self.compression, self.width, &self.strip)?;
            self.file.strip(&mut self.out, &data)?;
            self.strip.clear();
        }
        Ok(())
    }

    /// The most memory, bytes, such a file holds beside its sink: the raw strip and the encoded one
    /// (at most [`strip_bound`], doubled by the growth of its buffer), the first strips kept for a
    /// BigTIFF ([`TiffFile::strip`]), the LZW encoder, and the strip offsets and byte counts (two
    /// `u64` per strip with growth and their copies at the end).
    pub fn reserve(w: u32, h: u32, planes: usize, compression: OneBitCompression) -> u64 {
        let row = u64::from(w).saturating_mul(planes as u64).div_ceil(8);
        let rows = u64::from(rows_per_strip(row, h));
        let encoder = match compression {
            OneBitCompression::Lzw => LZW_BYTES,
            OneBitCompression::PackBits => row.saturating_mul(PACKBITS_ROW),
            _ => 0,
        };
        strip_bound(compression, row, rows)
            .saturating_mul(3)
            .saturating_add(6)
            .saturating_add(row.saturating_mul(rows))
            .saturating_add(encoder)
            .saturating_add(u64::from(h).div_ceil(rows.max(1)).saturating_mul(48))
    }

    /// The end of the file: the sink and the file length. All rows are in.
    pub fn finish(mut self) -> Result<(W, u64), Error> {
        self.file.finish(&mut self.out)?;
        self.out.finish()
    }
}

/// The packed rows `planes` of `w` pixels, 1 = ink, as one chunky row of `planes.len()` (4) bits a
/// pixel, 1 = ink, padding 0, appended to `out`.
fn interleave(planes: &[&[u8]], w: u32, out: &mut Vec<u8>) {
    let bytes = row_bytes(w);
    let end = out.len() + (w as usize * 4).div_ceil(8);
    let last = match w % 8 {
        0 => 0xFF,
        keep => 0xFFu8 << (8 - keep),
    };
    for x in 0..bytes {
        let mask = if x + 1 == bytes { last } else { 0xFF };
        let mut pixels = 0u32;
        for (k, plane) in planes.iter().enumerate() {
            let byte = plane.get(x).copied().unwrap_or(0) & mask;
            pixels |= SPREAD.get(usize::from(byte)).copied().unwrap_or(0) >> k;
        }
        out.extend_from_slice(&pixels.to_be_bytes());
    }
    out.truncate(end);
}

/// TIFF bilevel (`tiffsep1` plates, `tiffscaled`): one plane `plane`, 1 = ink, written with
/// Photometric 1 as 0 = ink; the resolution per axis (rx, ry) in ppi, to 1/1000 as the 8-bit
/// files; ICC profile `icc` in tag 34675 only when given; file cap `cap`. The rows of `plane`
/// through [`OneBitRows`].
pub fn tiff_bilevel(
    w: u32,
    h: u32,
    plane: &[u8],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let bytes = check(w, h, plane)?;
    let out = Capped::new(cap);
    let mut file = OneBitRows::new(w, h, 1, resolution, compression, icc, cap, out)?;
    for row in plane.chunks(bytes) {
        file.row(&[row])?;
    }
    Ok(file.finish()?.0.into_vec())
}

/// TIFF 1-bit CMYK (`tiffsep -dBitsPerComponent=1` composite, `tiffscaled4`): planes C, M, Y,
/// K, 1 = ink each, interleaved into chunky rows of 4·w bits, 1 = ink; the rest as
/// [`tiff_bilevel`]. G3, G4 and Modified Huffman are refused (`Error::Usage`): TIFF 6.0 sections
/// 10 and 11 define the CCITT compressions for bilevel images, and gs is not measured with them
/// on these devices.
pub fn tiff_cmyk1(
    w: u32,
    h: u32,
    planes: [&[u8]; 4],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    check_ccitt(4, compression)?;
    let mut bytes = 0;
    for plane in planes {
        bytes = check(w, h, plane)?;
    }
    let out = Capped::new(cap);
    let mut file = OneBitRows::new(w, h, 4, resolution, compression, icc, cap, out)?;
    let [c, m, y, k] = planes.map(|plane| plane.chunks(bytes));
    for (((c, m), y), k) in c.zip(m).zip(y).zip(k) {
        file.row(&[c, m, y, k])?;
    }
    Ok(file.finish()?.0.into_vec())
}

/// PBM P4 (`pbmraw`): `P4\n<W> <H>\n`, then the rows of `plane`, 1 = black, padding 0. One
/// image; several pages are the caller's.
pub fn pbm(w: u32, h: u32, plane: &[u8]) -> Result<Vec<u8>, Error> {
    let bytes = check(w, h, plane)?;
    let mut out = format!("P4\n{w} {h}\n").into_bytes();
    let start = out.len();
    out.extend_from_slice(plane);
    if let Some(rows) = out.get_mut(start..) {
        clear_padding(rows, bytes, w);
    }
    Ok(out)
}

/// PNG 1-bit gray (`pngmono`, `pngmonod`): `plane` with 1 = black written as 0 = black; `pHYs`
/// from the resolution per axis, as [`crate::png_gray`]; file cap `cap`. No `iCCP`.
pub fn png_mono(
    w: u32,
    h: u32,
    plane: &[u8],
    resolution: [f64; 2],
    cap: u64,
) -> Result<Vec<u8>, Error> {
    png_mono_with_icc(w, h, plane, resolution, cap, None)
}

/// [`png_mono`] with an optional ICC profile in an `iCCP` chunk before the image data, as
/// [`crate::png_gray_with_icc`]; `None` gives the bytes of [`png_mono`].
pub fn png_mono_with_icc(
    w: u32,
    h: u32,
    plane: &[u8],
    resolution: [f64; 2],
    cap: u64,
    icc: Option<PngIcc<'_>>,
) -> Result<Vec<u8>, Error> {
    let bytes = check(w, h, plane)?;
    crate::page::check_resolution(resolution)?;
    let iccp = icc.map(|i| png_iccp(i.name, i.profile)).transpose()?;
    let mut data = Vec::with_capacity(plane.len());
    invert(plane, bytes, w, &mut data);
    let codec = |e: png::EncodingError| Error::Codec(e.to_string());
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, w, h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::One);
        encoder.set_compression(png::Compression::Fast);
        let [rx, ry] = resolution;
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: pixels_per_meter(rx),
            yppu: pixels_per_meter(ry),
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header().map_err(codec)?;
        if let Some(chunk) = &iccp {
            writer
                .write_chunk(png::chunk::ChunkType(*b"iCCP"), chunk)
                .map_err(codec)?;
        }
        writer.write_image_data(&data).map_err(codec)?;
        writer.finish().map_err(codec)?;
    }
    if buf.len() as u64 > cap {
        return Err(Error::Cap { cap });
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// The IFD at `at` by a reader of its own (TIFF 6.0, section 2; the BigTIFF design): its
    /// strips by StripOffsets and StripByteCounts, their offsets and the offset of the next IFD.
    fn ifd(file: &[u8], at: usize) -> (Vec<&[u8]>, Vec<usize>, usize) {
        let int = |at: usize, n: usize| crate::tiff::le(&file[at..at + n]) as usize;
        let big = file[2] == 43;
        let (head, size, room) = if big { (8, 20, 8) } else { (2, 12, 4) };
        let count = int(at, head);
        let values = |tag: usize| -> Vec<usize> {
            let entry = (0..count)
                .map(|k| at + head + k * size)
                .find(|&e| int(e, 2) == tag)
                .expect("the tag");
            let each = match int(entry + 2, 2) {
                4 => 4,
                16 => 8,
                kind => panic!("type {kind} of tag {tag}"),
            };
            let n = int(entry + 4, room);
            let from = if n * each <= room {
                entry + 4 + room
            } else {
                int(entry + 4 + room, room)
            };
            (0..n).map(|k| int(from + k * each, each)).collect()
        };
        let (offsets, counts) = (values(273), values(279));
        let strips = offsets.iter().zip(&counts);
        let strips = strips.map(|(&at, &n)| &file[at..at + n]).collect();
        (strips, offsets, int(at + head + count * size, room))
    }

    /// The offset of the first IFD.
    fn first(file: &[u8]) -> usize {
        let at = if file[2] == 43 { 8..16 } else { 4..8 };
        crate::tiff::le(&file[at]) as usize
    }

    /// The limit by the sum of the strips: a file whose sum is the limit is the classic file; one
    /// byte less, and it turns into BigTIFF at its last strip, with the strips of the classic file
    /// read by its own tags, alone and as a page of a joined file. Noise without compression has
    /// one strip before byte 16. A top of solid ink in G4 has two: its rows are the zero bits of
    /// the file, one code each, and white rows are runs of the other colour.
    #[test]
    fn bigtiff_in_place_at_the_sum() {
        // 16 rows of 4,096 bytes are a strip: three strips, the last one short.
        let (w, h) = (32_765u32, 37u32);
        let bytes = row_bytes(w);
        let mut state = 0x5346_0001u32;
        let mut noise = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        let full: Vec<u8> = (0..bytes * h as usize).map(&mut noise).collect();
        let mut top = full.clone();
        top[..32 * bytes].fill(0xFF);
        let icc = [7u8; 333];
        for (compression, icc, plane, before) in [
            (OneBitCompression::None, None, &full, 1),
            (OneBitCompression::None, Some(icc.as_slice()), &full, 1),
            (OneBitCompression::G4, Some(icc.as_slice()), &top, 2),
        ] {
            let mut data = Vec::new();
            invert(plane, bytes, w, &mut data);
            let strips: Vec<Vec<u8>> = data
                .chunks(16 * bytes)
                .map(|rows| onebit_strip(compression, w, rows).unwrap())
                .collect();
            assert_eq!(strips.len(), 3);
            let sum = strips.iter().map(|s| s.len() as u64 + 9).sum::<u64>()
                + icc.map_or(0, |icc| icc.len() as u64)
                + 1024;
            let written = |limit| {
                let out = Cursor::new(Vec::new());
                let (res, cap) = ([300.0; 2], u64::MAX);
                let mut file =
                    OneBitRows::with_limit(w, h, 1, res, compression, icc, cap, limit, out)
                        .unwrap();
                for row in plane.chunks(bytes) {
                    file.row(&[row]).unwrap();
                }
                let (out, len) = file.finish().unwrap();
                assert_eq!(len, out.get_ref().len() as u64);
                out.into_inner()
            };
            let case = format!("{compression:?}, icc {}", icc.is_some());
            let classic = written(sum);
            assert_eq!(&classic[..4], b"II\x2a\x00", "{case}");
            let (read, offsets, _) = ifd(&classic, first(&classic));
            assert!(read == strips, "{case}: classic");
            assert_eq!(offsets[0], 8, "{case}");
            assert_eq!(offsets.iter().filter(|&&at| at < 16).count(), before);

            let big = written(sum - 1);
            assert_eq!(&big[..4], b"II\x2b\x00", "{case}");
            let (read, offsets, next) = ifd(&big, first(&big));
            assert!(read == strips, "{case}: BigTIFF");
            assert!(offsets.iter().all(|&at| at >= 16), "{case}: {offsets:?}");
            assert_eq!(next, 0, "{case}");

            let mut joined = crate::TiffPages::new(Cursor::new(Vec::new()), 2).unwrap();
            joined.add(&big).unwrap();
            joined.add(&classic).unwrap();
            let joined = joined.finish().unwrap().into_inner();
            let (one, _, next) = ifd(&joined, first(&joined));
            let (two, _, _) = ifd(&joined, next);
            assert!(one == strips && two == strips, "{case}: joined");
        }
    }
}
