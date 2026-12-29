//! Plate files without knowing PDF: a gray TIFF plate (LZW or uncompressed), PNG and JPEG, a
//! CMYK composite in TIFF by the `tiffsep` rule, worst-case size estimates.
//!
//!
//! The input is the plate ink (0 is no ink), rows top to bottom. In a plate file 'black is ink':
//! 255 − v or 65535 − v; in a composite the ink is as is. The types of the `png` and `ifpdf-jpeg`
//! crates do not leak out.
//!
//! Writing is [`PageWriter`]: the rows of all plates in order, at once or in bands, into the
//! caller's `Write + Seek`; the TIFF bands of all files are compressed in parallel; a TIFF over 2³²
//! − 1 bytes is BigTIFF. The cap `cap` is the sum of the bytes of the page files: exceeding it is
//! [`Error::Cap`] by the actual size. The single-file functions ([`tiff_gray`], [`png_gray`],
//! [`jpeg_gray`], [`tiff_composite`]) are the same path into a buffer with a cap, one thread.
//!
#![deny(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

mod buf;
mod ccitt;
mod composite;
mod diffuse;
mod downscale;
mod error;
mod jpeg_gray;
mod lzw;
mod onebit;
mod out;
mod packbits;
mod page;
mod pam;
mod png_gray;
mod psd;
mod screen;
mod size;
mod tiff;
mod tiff_pages;

pub use composite::{FULL, composite_row8};
pub use diffuse::{Diffuse, Diffusion};
pub use downscale::{downscale_add, downscale_mean, downscale_side};
pub use error::Error;
pub use jpeg_gray::{JPEG_MAX_SIDE, jfif_density, jpeg_gray, jpeg_gray_with_icc};
pub use onebit::{
    OneBitCompression, onebit_strip, pbm, png_mono, png_mono_with_icc, tiff_bilevel,
    tiff_bilevel_to, tiff_cmyk1, tiff_cmyk1_to,
};
pub use page::{FileContent, FileFormat, FileSpec, PageWriter, PlateSpec};
pub use pam::pam_header;
pub use png_gray::{PngIcc, pixels_per_meter, png_gray, png_gray_with_icc, png_iccp, png_keyword};
pub use psd::{
    PSD_MAX_CHANNELS, PSD_MAX_SIDE, PSD_NAME_MAX, PsdChannels, PsdSpot, psd_check, psd_size,
};
pub use screen::{Screen, ScreenInk};
pub use size::{TIFF_MAX, jpeg_cmyk_worst, worst_size};
pub use tiff::{TiffSamples, tiff_composite, tiff_gray, tiff_image, tiff_image_at};
pub use tiff_pages::TiffPages;

/// Plate bit depth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bits {
    /// 8 bits.
    Eight,
    /// 16 bits.
    Sixteen,
}

impl Bits {
    /// Bytes per sample.
    pub fn bytes(self) -> u8 {
        match self {
            Bits::Eight => 1,
            Bits::Sixteen => 2,
        }
    }
}

/// Plate ink: rows top to bottom, `w × h` samples. `Empty` is no ink anywhere (no buffer), with the
/// bit depth of the file.
#[derive(Clone, Copy, Debug)]
pub enum Ink<'a> {
    /// 8 bits, 0…255.
    U8(&'a [u8]),
    /// 16 bits, 0…65535.
    U16(&'a [u16]),
    /// An empty plate.
    Empty(Bits),
}

impl Ink<'_> {
    /// The bit depth.
    pub fn bits(&self) -> Bits {
        match self {
            Ink::U8(_) => Bits::Eight,
            Ink::U16(_) => Bits::Sixteen,
            Ink::Empty(bits) => *bits,
        }
    }

    /// The buffer length equals `w × h` (always so for `Empty`).
    pub(crate) fn check(&self, w: u32, h: u32) -> Result<(), Error> {
        let need = u64::from(w) * u64::from(h);
        let have = match self {
            Ink::U8(data) => data.len() as u64,
            Ink::U16(data) => data.len() as u64,
            Ink::Empty(_) => return Ok(()),
        };
        if have == need {
            Ok(())
        } else {
            Err(Error::Usage(format!(
                "samples {have}, need {w} × {h} = {need}"
            )))
        }
    }
}

/// TIFF compression. The operation ticket has LZW only; `None` is for `tiffcmp` and tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TiffCompression {
    /// LZW (TIFF 6.0, p. 57–61).
    Lzw,
    /// Uncompressed.
    None,
}

/// File format for [`worst_size`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// TIFF.
    Tiff(TiffCompression),
    /// PNG (`Compression::Fast`, stream).
    Png,
    /// JPEG gray 8 bits (`ifpdf-jpeg`).
    Jpeg,
}

/// CMYK equivalent of a plate: frac 0…32760 per channel, like the numbers of `%%SeparationColor` of
/// `tiffsep`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Equivalent(pub [u16; 4]);

impl Equivalent {
    /// The process plates C, M, Y, K: 32760 on its own channel.
    pub const PROCESS: [Equivalent; 4] = [
        Equivalent([FULL, 0, 0, 0]),
        Equivalent([0, FULL, 0, 0]),
        Equivalent([0, 0, FULL, 0]),
        Equivalent([0, 0, 0, FULL]),
    ];
}
