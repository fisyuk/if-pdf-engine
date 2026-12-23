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
//!   not fit in 2³² − 1 bytes.
//! - PBM: Netpbm P4 (<https://netpbm.sourceforge.net/doc/pbm.html>), `P4\n<W> <H>\n` and the
//!   rows, 1 = black; no comment line.
//! - PNG: PNG 3rd edition, bit depth 1, colour type 0, 0 = black; `pHYs` and `iCCP` as
//!   [`crate::png_gray_with_icc`].

use std::sync::Arc;

use crate::buf::Capped;
use crate::ccitt::{g3_strip, g4_strip, mh_strip};
use crate::error::Error;
use crate::lzw::Lzw;
use crate::out::{Budget, Out};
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

/// A plane in file polarity: 0 = ink, padding 0.
fn inverted(plane: &[u8], bytes: usize, w: u32) -> Vec<u8> {
    let mut data: Vec<u8> = plane.iter().map(|b| !b).collect();
    clear_padding(&mut data, bytes, w);
    data
}

/// A 1-bit TIFF of `samples` samples per pixel from file rows `data`.
#[allow(clippy::too_many_arguments)]
fn tiff_file(
    (w, h, samples, photometric): (u32, u32, u16, u16),
    data: &[u8],
    resolution: [f64; 2],
    compression: OneBitCompression,
    icc: Option<&[u8]>,
    cap: u64,
) -> Result<Vec<u8>, Error> {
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
    let bytes = layout.row_bytes();
    let rps = rows_per_strip(bytes as u64, h) as usize;
    let width = w.saturating_mul(u32::from(samples));
    let strips = data
        .chunks(rps.saturating_mul(bytes).max(1))
        .map(|rows| onebit_strip(compression, width, rows))
        .collect::<Result<Vec<_>, _>>()?;
    // Strips with their fill bytes, the profile, the IFD with two longs per strip.
    let size = strips
        .iter()
        .map(|s| s.len() as u64 + 1 + 8)
        .sum::<u64>()
        .saturating_add(icc.map_or(0, |icc| icc.len() as u64))
        .saturating_add(1024);
    let mut out = Out::new(Capped::new(cap), Budget::new(cap));
    let mut file = TiffFile::start(layout, icc.map(Arc::from), size > TIFF_MAX, &mut out)?;
    for strip in &strips {
        file.strip(&mut out, strip)?;
    }
    file.finish(&mut out)?;
    let (buf, _) = out.finish()?;
    Ok(buf.into_vec())
}

/// TIFF bilevel (`tiffsep1` plates, `tiffscaled`): one plane `plane`, 1 = ink, written with
/// Photometric 1 as 0 = ink; the resolution per axis (rx, ry) in ppi, to 1/1000 as the 8-bit
/// files; ICC profile `icc` in tag 34675 only when given; file cap `cap`.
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
    let data = inverted(plane, bytes, w);
    tiff_file((w, h, 1, 1), &data, resolution, compression, icc, cap)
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
    let out_bytes = row_bytes(w.saturating_mul(4));
    let mut data = vec![0u8; out_bytes.saturating_mul(h as usize)];
    for (y, row) in data.chunks_mut(out_bytes).enumerate() {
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
    tiff_file((w, h, 4, 5), &data, resolution, compression, icc, cap)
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
    let data = inverted(plane, bytes, w);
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
