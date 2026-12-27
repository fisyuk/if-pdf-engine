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
//!   not fit in 2³² − 1 bytes. The file is written strip by strip.
//! - PBM: Netpbm P4 (<https://netpbm.sourceforge.net/doc/pbm.html>), `P4\n<W> <H>\n` and the
//!   rows, 1 = black; no comment line.
//! - PNG: PNG 3rd edition, bit depth 1, colour type 0, 0 = black; `pHYs` and `iCCP` as
//!   [`crate::png_gray_with_icc`].

use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;

use crate::buf::Capped;
use crate::ccitt::{g3_strip, g4_strip, mh_strip};
use crate::error::Error;
use crate::lzw::Lzw;
use crate::out::{Budget, Out, io_error};
use crate::packbits::packbits_strip;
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

/// Rows of a plane in file polarity into the empty `out`: 0 = ink, padding 0.
fn invert(rows: &[u8], bytes: usize, w: u32, out: &mut Vec<u8>) {
    out.extend(rows.iter().map(|b| !b));
    clear_padding(out, bytes, w);
}

/// The tags of a 1-bit TIFF that depend on the caller, and where its size limits lie.
struct OneBitFile<'a> {
    /// Width, height, samples per pixel, Photometric.
    shape: (u32, u32, u16, u16),
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&'a [u8]>,
    cap: u64,
    /// The size over which the file is BigTIFF: [`TIFF_MAX`] but in the tests.
    limit: u64,
}

impl OneBitFile<'_> {
    /// The file into `out` strip by strip: `rows(from, bytes, strip)` appends the file rows that
    /// lie at `from..from + bytes` of the whole raster. The strips are not kept, so the size is
    /// known at the end only: the file starts classic, and where the sum of the strips with their
    /// fill bytes, two longs a strip, the profile and 1,024 bytes of the IFD passes the limit, it
    /// is written again from offset 0 as BigTIFF. The second file is longer, so nothing of the
    /// first one stays.
    fn write<W: Write + Seek>(
        &self,
        mut rows: impl FnMut(usize, usize, &mut Vec<u8>),
        out: &mut W,
    ) -> Result<u64, Error> {
        let extra = self.icc.map_or(0, |icc| icc.len() as u64);
        for big in [false, true] {
            let mut size = extra.saturating_add(1024);
            if !big && size > self.limit {
                continue;
            }
            let budget = Budget::new(self.cap);
            out.seek(SeekFrom::Start(0))
                .map_err(|err| io_error(&err, &budget))?;
            let mut out = Out::new(&mut *out, budget);
            if self.strips(&mut rows, big, &mut size, &mut out)? {
                return Ok(out.finish()?.1);
            }
        }
        Err(Error::Codec("1-bit TIFF: no form fits".into()))
    }

    /// One pass of [`OneBitFile::write`]; `false`: a classic file over the limit.
    fn strips<W: Write + Seek>(
        &self,
        rows: &mut impl FnMut(usize, usize, &mut Vec<u8>),
        big: bool,
        size: &mut u64,
        out: &mut Out<W>,
    ) -> Result<bool, Error> {
        let (w, h, samples, photometric) = self.shape;
        let layout = Layout {
            w,
            h,
            samples,
            bits: Bits::Eight,
            photometric,
            compression: TiffCompression::None,
            ppi: self.resolution,
            inkset: samples == 4,
            one_bit: Some(self.compression.tag()),
        };
        let bytes = layout.row_bytes();
        let total = bytes.saturating_mul(h as usize);
        let strip_bytes = (rows_per_strip(bytes as u64, h) as usize)
            .saturating_mul(bytes)
            .max(1);
        let width = w.saturating_mul(u32::from(samples));
        let mut file = TiffFile::start(layout, self.icc.map(Arc::from), big, out)?;
        let mut data = Vec::new();
        for from in (0..total).step_by(strip_bytes) {
            data.clear();
            rows(from, strip_bytes.min(total - from), &mut data);
            let strip = onebit_strip(self.compression, width, &data)?;
            *size = size.saturating_add(strip.len() as u64 + 1 + 8);
            if !big && *size > self.limit {
                return Ok(false);
            }
            file.strip(out, &strip)?;
        }
        file.finish(out)?;
        Ok(true)
    }
}

/// TIFF bilevel (`tiffsep1` plates, `tiffscaled`): one plane `plane`, 1 = ink, written with
/// Photometric 1 as 0 = ink; the resolution per axis (rx, ry) in ppi, to 1/1000 as the 8-bit
/// files; ICC profile `icc` in tag 34675 only when given; file cap `cap`. The bytes of
/// [`tiff_bilevel_to`].
pub fn tiff_bilevel(
    w: u32,
    h: u32,
    plane: &[u8],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut out = Capped::new(cap);
    tiff_bilevel_to(w, h, plane, resolution, compression, icc, cap, &mut out)?;
    Ok(out.into_vec())
}

/// [`tiff_bilevel`] into the sink `out`, an empty file, strip by strip: one strip is in memory
/// at a time. The result is the file length. After an error the sink holds a part of a file.
///
#[allow(clippy::too_many_arguments)]
pub fn tiff_bilevel_to<W: Write + Seek>(
    w: u32,
    h: u32,
    plane: &[u8],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
    out: &mut W,
) -> Result<u64, Error> {
    let file = OneBitFile {
        shape: (w, h, 1, 1),
        resolution,
        compression,
        icc,
        cap,
        limit: TIFF_MAX,
    };
    bilevel(&file, plane, out)
}

/// [`tiff_bilevel_to`] by the parameters of `file`.
fn bilevel<W: Write + Seek>(
    file: &OneBitFile<'_>,
    plane: &[u8],
    out: &mut W,
) -> Result<u64, Error> {
    let (w, h, ..) = file.shape;
    let bytes = check(w, h, plane)?;
    let rows = |from: usize, len: usize, strip: &mut Vec<u8>| {
        let rows = plane.get(from..from + len).unwrap_or_default();
        invert(rows, bytes, w, strip);
    };
    file.write(rows, out)
}

/// TIFF 1-bit CMYK (`tiffsep -dBitsPerComponent=1` composite, `tiffscaled4`): planes C, M, Y,
/// K, 1 = ink each, interleaved into chunky rows of 4·w bits, 1 = ink; the rest as
/// [`tiff_bilevel`]. G3, G4 and Modified Huffman are refused (`Error::Usage`): TIFF 6.0 sections
/// 10 and 11 define the CCITT compressions for bilevel images, and gs is not measured with them
/// on these devices. The bytes of [`tiff_cmyk1_to`].
pub fn tiff_cmyk1(
    w: u32,
    h: u32,
    planes: [&[u8]; 4],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
    let mut out = Capped::new(cap);
    tiff_cmyk1_to(w, h, planes, resolution, compression, icc, cap, &mut out)?;
    Ok(out.into_vec())
}

/// [`tiff_cmyk1`] into the sink `out`, as [`tiff_bilevel_to`]: one interleaved strip is in memory
/// at a time.
#[allow(clippy::too_many_arguments)]
pub fn tiff_cmyk1_to<W: Write + Seek>(
    w: u32,
    h: u32,
    planes: [&[u8]; 4],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
    out: &mut W,
) -> Result<u64, Error> {
    if matches!(
        compression,
        OneBitCompression::G3 | OneBitCompression::G4 | OneBitCompression::Mh
    ) {
        return Err(Error::Usage(
            "CCITT compression on a 1-bit CMYK file: TIFF 6.0 defines it for bilevel images only"
                .to_string(),
        ));
    }
    let mut bytes = 0;
    for plane in planes {
        bytes = check(w, h, plane)?;
    }
    let file = OneBitFile {
        shape: (w, h, 4, 5),
        resolution,
        compression,
        icc,
        cap,
        limit: TIFF_MAX,
    };
    let out_bytes = (w as usize * 4).div_ceil(8);
    let rows = |from: usize, len: usize, strip: &mut Vec<u8>| {
        strip.resize(len, 0);
        let first = from / out_bytes;
        for (y, row) in strip.chunks_mut(out_bytes).enumerate() {
            let y = first + y;
            for (k, plane) in planes.iter().enumerate() {
                let source = plane.get(y * bytes..(y + 1) * bytes).unwrap_or_default();
                for x in 0..w as usize {
                    let on = source.get(x / 8).is_some_and(|b| b >> (7 - x % 8) & 1 == 1);
                    let at = 4 * x + k;
                    if let (true, Some(byte)) = (on, row.get_mut(at / 8)) {
                        *byte |= 0x80 >> (at % 8);
                    }
                }
            }
        }
    };
    file.write(rows, out)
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

    /// The limit by the sum of today's rule: a file whose sum is the limit stays classic; one byte
    /// less, and the file is the one started as BigTIFF with the same strips, without a byte of
    /// the classic start.
    #[test]
    fn bigtiff_restart_at_the_sum() {
        // 16 rows of 4,096 bytes are a strip: three strips, the last one short.
        let (w, h) = (32_765u32, 37u32);
        let bytes = row_bytes(w);
        let mut state = 0x5346_0001u32;
        let plane: Vec<u8> = (0..bytes * h as usize)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let icc = [7u8; 333];
        for (compression, icc) in [
            (OneBitCompression::None, None),
            (OneBitCompression::None, Some(icc.as_slice())),
            (OneBitCompression::G4, Some(icc.as_slice())),
        ] {
            let mut data = Vec::new();
            invert(&plane, bytes, w, &mut data);
            let strips: Vec<Vec<u8>> = data
                .chunks(16 * bytes)
                .map(|rows| onebit_strip(compression, w, rows).unwrap())
                .collect();
            assert_eq!(strips.len(), 3);
            let sum = strips.iter().map(|s| s.len() as u64 + 9).sum::<u64>()
                + icc.map_or(0, |icc| icc.len() as u64)
                + 1024;
            let file = |limit| OneBitFile {
                shape: (w, h, 1, 1),
                resolution: [300.0; 2],
                compression,
                icc,
                cap: u64::MAX,
                limit,
            };
            let written = |limit| {
                let mut out = Cursor::new(Vec::new());
                let len = bilevel(&file(limit), &plane, &mut out).unwrap();
                assert_eq!(len, out.get_ref().len() as u64);
                out.into_inner()
            };
            let started = |big| {
                let layout = Layout {
                    w,
                    h,
                    samples: 1,
                    bits: Bits::Eight,
                    photometric: 1,
                    compression: TiffCompression::None,
                    ppi: [300.0; 2],
                    inkset: false,
                    one_bit: Some(compression.tag()),
                };
                let mut out = Out::new(Cursor::new(Vec::new()), Budget::new(u64::MAX));
                let mut file = TiffFile::start(layout, icc.map(Arc::from), big, &mut out).unwrap();
                for strip in &strips {
                    file.strip(&mut out, strip).unwrap();
                }
                file.finish(&mut out).unwrap();
                out.finish().unwrap().0.into_inner()
            };
            let case = format!("{compression:?}, icc {}", icc.is_some());
            assert!(written(sum) == started(false), "{case}: classic");
            assert!(written(sum - 1) == started(true), "{case}: BigTIFF");
        }
    }
}
