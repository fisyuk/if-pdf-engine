//! The 1-bit image of the gray path: the halftone of the 8-bit gray page image (the pixels
//! `tiffgray` writes, with or without the print proof) and its files through the
//! `ifpdf_plates` 1-bit writers.
//!
//! - [`Halftone::Screen`] (`pbmraw`, `pngmono`): the default gray screen at the render
//!   resolution, built once per run by the caller; on the device path it screens the 16-bit
//!   [`ScreenPage`] instead;
//! - [`Halftone::Diffuse`] (`pngmonod`, `tiffscaled`): the error diffusion of the plain sums of
//!   the N × N blocks of the full-size image (the mean of [`Image::downscale`] never runs before
//!   it); the right and bottom remainders are dropped.

use crate::encode::EncodeError;
use crate::image::{FileProfile, Image, Samples};

pub use ifpdf_plates::{OneBitCompression, Screen, ScreenInk};

/// The halftone of a gray page image.
#[derive(Clone, Copy, Debug)]
pub enum Halftone<'a> {
    /// The default screen, [`ScreenInk::Gray`] at the render resolution.
    Screen(&'a Screen),
    /// Error diffusion at factor `n` (0 and 1: none); `feature` turns on `-dMinFeatureSize`
    /// 2…4 (R35 §2.3).
    Diffuse { n: u32, feature: bool },
}

/// A 1-bit page: rows of ⌈width/8⌉ bytes, most significant bit first, 1 = black, padding 0.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OneBitImage {
    pub width: u32,
    pub height: u32,
    pub plane: Vec<u8>,
}

/// An `ifpdf_plates` writer error with the format name.
fn plates(format: &'static str) -> impl Fn(ifpdf_plates::Error) -> EncodeError {
    move |e| EncodeError::plates(format, &e)
}

impl Image {
    /// The 1-bit image of this gray image by `halftone`. Other samples, a wrong sample length or
    /// an empty output are errors.
    pub fn halftone(&self, halftone: Halftone<'_>) -> Result<OneBitImage, EncodeError> {
        let need = u64::from(self.width).saturating_mul(u64::from(self.height));
        if self.samples != Samples::Gray || self.data.len() as u64 != need {
            return Err(EncodeError::new(format!(
                "halftone: {:?} image {} × {} of {} samples",
                self.samples,
                self.width,
                self.height,
                self.data.len()
            )));
        }
        let w = self.width as usize;
        match halftone {
            Halftone::Screen(screen) => {
                let bytes = w.div_ceil(8);
                let mut plane = vec![0u8; bytes * self.height as usize];
                for ((y, line), out) in (0u32..)
                    .zip(self.data.chunks_exact(w.max(1)))
                    .zip(plane.chunks_exact_mut(bytes.max(1)))
                {
                    screen.row(y, line, out);
                }
                Ok(OneBitImage {
                    width: self.width,
                    height: self.height,
                    plane,
                })
            }
            Halftone::Diffuse { n, feature } => {
                let n = n.max(1);
                let width = ifpdf_plates::downscale_side(self.width, n);
                let height = ifpdf_plates::downscale_side(self.height, n);
                if width == 0 || height == 0 {
                    return Err(EncodeError::new(format!(
                        "halftone at downscale {n}: image {} × {} gives {width} × {height}",
                        self.width, self.height
                    )));
                }
                let bytes = (width as usize).div_ceil(8);
                let mut plane = vec![0u8; bytes * height as usize];
                let mut diffusion =
                    ifpdf_plates::Diffusion::new(ifpdf_plates::Diffuse::Gray, width, n, feature);
                let mut sums = vec![0u32; width as usize];
                for (block, out) in self
                    .data
                    .chunks_exact(w * n as usize)
                    .zip(plane.chunks_exact_mut(bytes))
                {
                    sums.fill(0);
                    for line in block.chunks_exact(w) {
                        ifpdf_plates::downscale_add(&mut sums, line, n, 1);
                    }
                    diffusion.row(&sums, &mut [out]);
                }
                Ok(OneBitImage {
                    width,
                    height,
                    plane,
                })
            }
        }
    }
}

/// The screen input of `pbmraw` and `pngmono` ([`crate::screen_page`]): per pixel the 16-bit
/// value `w` the default screen takes, 65535 is white, rows top to bottom; not a 16-bit gray
/// image.
#[derive(Clone, Debug)]
pub struct ScreenPage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u16>,
    /// The warnings and repairs of the render.
    pub warnings: Vec<ifpdf_model::Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<ifpdf_render::Missing>,
    /// The records of what the render left out ([`ifpdf_render::Rendered::omitted`]), of the
    /// attempt whose raster this is.
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
}

impl ScreenPage {
    /// The 1-bit image of this page by the default screen `screen` ([`Screen::row16`]); a wrong
    /// sample length is an error.
    pub fn halftone(&self, screen: &Screen) -> Result<OneBitImage, EncodeError> {
        let w = self.width as usize;
        if self.data.len() as u64 != u64::from(self.width).saturating_mul(u64::from(self.height)) {
            return Err(EncodeError::new(format!(
                "halftone: screen page {} × {} of {} samples",
                self.width,
                self.height,
                self.data.len()
            )));
        }
        let bytes = w.div_ceil(8);
        let mut plane = vec![0u8; bytes * self.height as usize];
        for ((y, line), out) in (0u32..)
            .zip(self.data.chunks_exact(w.max(1)))
            .zip(plane.chunks_exact_mut(bytes.max(1)))
        {
            screen.row16(y, line, out);
        }
        Ok(OneBitImage {
            width: self.width,
            height: self.height,
            plane,
        })
    }
}

impl OneBitImage {
    /// PBM P4 (`pbmraw`).
    pub fn pbm(&self) -> Result<Vec<u8>, EncodeError> {
        ifpdf_plates::pbm(self.width, self.height, &self.plane).map_err(plates("PBM"))
    }

    /// PNG 1-bit gray (`pngmono`, `pngmonod`): `pHYs` from `resolution`; the profile goes as
    /// for an 8-bit gray PNG ([`Image::png`]): an `iCCP` chunk, `None` means none; the built-in
    /// sRGB is an error.
    pub fn png(
        &self,
        resolution: [f64; 2],
        profile: Option<FileProfile<'_>>,
        cap: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        let icc = match profile {
            None => None,
            Some(FileProfile::Srgb(_)) => {
                return Err(EncodeError::new(
                    "PNG: grey pixels with the built-in sRGB profile",
                ));
            }
            Some(FileProfile::Icc { name, bytes }) => Some(ifpdf_plates::PngIcc {
                name,
                profile: bytes,
            }),
        };
        ifpdf_plates::png_mono_with_icc(self.width, self.height, &self.plane, resolution, cap, icc)
            .map_err(plates("PNG"))
    }

    /// TIFF bilevel (`tiffscaled`): Photometric 1, compression `compression`, the profile `icc`
    /// in tag 34675 when given, file cap `cap`.
    pub fn tiff(
        &self,
        resolution: [f64; 2],
        compression: OneBitCompression,
        icc: Option<&[u8]>,
        cap: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        ifpdf_plates::tiff_bilevel(
            self.width,
            self.height,
            &self.plane,
            resolution,
            compression,
            icc,
            cap,
        )
        .map_err(plates("TIFF"))
    }
}
