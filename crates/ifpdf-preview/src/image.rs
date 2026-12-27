//! A flat 8-bit image and its files: PNG, JPEG and TIFF of the proof by device. There are no
//! writers of our own for grey and TIFF — `ifpdf_plates`:
//!
//! - PNG RGB and RGBA — as [`Preview::png`](crate::Preview::png);
//! - PNG and JPEG grey — `ifpdf_plates::png_gray_with_icc`, `jpeg_gray_with_icc` of 255 − L (they
//!   write 255 − v, that is L): PNG — type 0, JPEG — one component;
//! - JPEG RGB — `ifpdf_jpeg::encode_with_icc`, `S420`, JFIF density — ppi;
//! - TIFF RGB and grey — `ifpdf_plates::tiff_image_at`: the samples as is, the profile — by tag
//!   34675, the resolution per axis.
//!
//! The profile of the pixels goes into PNG and JPEG by [`FileProfile`]; without it the files are
//! as before.

use crate::encode::{EncodeError, jpeg_rgb};

pub use ifpdf_plates::{TiffCompression, png_keyword};

/// Profile the pixels of a PNG or JPEG file are in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileProfile<'a> {
    /// Built-in sRGB of RGB pixels (`sRGB.icc`, these bytes): PNG — `sRGB` with intent 1 and
    /// `gAMA` 45455, no `iCCP`, as gs writes its own sRGB (M26) with the `gAMA` PNG 3rd ed.
    /// §11.3.2.5 recommends; JPEG — APP2 `ICC_PROFILE` with the bytes. Grey pixels — error.
    Srgb(&'a [u8]),
    /// ICC profile `bytes`: PNG — `iCCP` with the keyword made of `name` ([`png_keyword`]; none
    /// left — error); JPEG — APP2 `ICC_PROFILE` (ICC.1:2010, B.4), cut in 65 519-byte pieces.
    Icc { name: &'a [u8], bytes: &'a [u8] },
}

impl FileProfile<'_> {
    /// Bytes of the profile.
    pub fn bytes(&self) -> &[u8] {
        match *self {
            FileProfile::Srgb(bytes) | FileProfile::Icc { bytes, .. } => bytes,
        }
    }
}

/// The pixel samples, 8 bits each.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Samples {
    /// Brightness, 255 is white.
    Gray,
    /// R, G, B.
    Rgb,
    /// R, G, B, alpha.
    Rgba,
}

impl Samples {
    /// Bytes per pixel.
    pub fn channels(self) -> usize {
        match self {
            Samples::Gray => 1,
            Samples::Rgb => 3,
            Samples::Rgba => 4,
        }
    }
}

/// A flat image: rows top to bottom without alignment, `width × height × channels` bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub samples: Samples,
    pub data: Vec<u8>,
}

/// An `ifpdf_plates` writer error with the format name.
fn plates(format: &'static str) -> impl Fn(ifpdf_plates::Error) -> EncodeError {
    move |e| EncodeError::plates(format, &e)
}

/// Built-in sRGB given for grey pixels.
pub(crate) fn srgb_on_gray(format: &str) -> EncodeError {
    EncodeError::new(format!(
        "{format}: grey pixels with the built-in sRGB profile"
    ))
}

/// JFIF without density, as RGB at ppi above 65,535: in APP0 units 0 and density 1 × 1 (bytes
/// 13–17; JFIF 1.02: units 0 — only the aspect ratio). gs writes ppi modulo 65,536 (measurement
/// V), at 65,536 — zero density, and JFIF 1.02 requires non-zero ('should'). The file must begin
/// with SOI and APP0 `JFIF\0`; otherwise — an error, the bytes are not touched.
///
fn no_density(jpeg: &mut [u8]) -> Result<(), EncodeError> {
    let jfif = jpeg.get(..4) == Some(&[0xFF, 0xD8, 0xFF, 0xE0][..])
        && jpeg.get(6..11) == Some(&b"JFIF\0"[..]);
    match jpeg.get_mut(13..18) {
        Some(density) if jfif => {
            density.copy_from_slice(&[0, 0, 1, 0, 1]);
            Ok(())
        }
        _ => Err(EncodeError::new(
            "JPEG: no JFIF APP0 right after SOI to clear the density in",
        )),
    }
}

impl Image {
    /// The size is not zero, and the sample length is `width × height × channels`.
    fn check(&self, format: &str) -> Result<(), EncodeError> {
        if self.width == 0 || self.height == 0 {
            return Err(EncodeError::new(format!(
                "{format}: size {} × {}",
                self.width, self.height
            )));
        }
        let need = u64::from(self.width)
            .saturating_mul(u64::from(self.height))
            .saturating_mul(self.samples.channels() as u64);
        if self.data.len() as u64 != need {
            return Err(EncodeError::new(format!(
                "{format}: samples {}, need {need}",
                self.data.len()
            )));
        }
        Ok(())
    }

    /// The ink of a gray `ifpdf_plates` plate from the brightness: 255 − L.
    fn ink(&self) -> Vec<u8> {
        self.data.iter().map(|&l| 255 - l).collect()
    }

    /// PNG 8 bits: gray is type 0, RGB is type 2, RGBA is type 6; `pHYs` follows `ppi`; colour
    /// chunks follow `profile` ([`FileProfile`]), `None` means none.
    pub fn png(&self, ppi: u32, profile: Option<FileProfile<'_>>) -> Result<Vec<u8>, EncodeError> {
        self.check("PNG")?;
        // Every 8-bit PNG of the crate through one row writer.
        crate::encode::png_rows(
            self.width,
            self.height,
            self.samples,
            &self.data,
            ppi,
            profile,
        )
    }

    /// JPEG of quality `quality` (1…100), JFIF density `ppi`: gray has one component, RGB has
    /// `S420`; a ppi above 65 535 means no density (units 0, density 1 × 1), for gray and for RGB
    /// alike. Alpha is a refusal. The profile `profile` goes into APP2 `ICC_PROFILE` markers
    /// ([`FileProfile`]), `None` means none.
    pub fn jpeg(
        &self,
        ppi: u32,
        quality: u8,
        profile: Option<FileProfile<'_>>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("JPEG")?;
        let icc = profile.as_ref().map(FileProfile::bytes);
        match self.samples {
            Samples::Gray => {
                if let Some(FileProfile::Srgb(_)) = profile {
                    return Err(srgb_on_gray("JPEG"));
                }
                let dense = u16::try_from(ppi).ok();
                let mut bytes = ifpdf_plates::jpeg_gray_with_icc(
                    self.width,
                    self.height,
                    ifpdf_plates::Ink::U8(&self.ink()),
                    dense.unwrap_or(u16::MAX),
                    quality,
                    icc,
                )
                .map_err(plates("JPEG"))?;
                if dense.is_none() {
                    no_density(&mut bytes)?;
                }
                Ok(bytes)
            }
            Samples::Rgb => jpeg_rgb(self.width, self.height, &self.data, ppi, quality, icc),
            Samples::Rgba => Err(EncodeError::new(
                "JPEG without alpha: a transparent background is PNG only",
            )),
        }
    }

    /// The image downscaled by factor `n`: output pixel (x, y) takes the block [xN, xN + N) × [yN,
    /// yN + N) of this image, rows counted from the top; each stored sample (255 is white) becomes
    /// (Σ + ⌊N²/2⌋) div N², the rule of `ifpdf_plates::downscale_add` and `downscale_mean` the
    /// CMYK plates follow. The right and bottom remainders are dropped: the output is ⌊W/N⌋ ×
    /// ⌊H/N⌋. `n` 0 or 1 gives a copy; an empty output (a side shorter than `n`) is an error.
    ///
    pub fn downscale(&self, n: u32) -> Result<Image, EncodeError> {
        self.check("downscale")?;
        let n = n.max(1);
        if n == 1 {
            return Ok(self.clone());
        }
        let width = ifpdf_plates::downscale_side(self.width, n);
        let height = ifpdf_plates::downscale_side(self.height, n);
        if width == 0 || height == 0 {
            return Err(EncodeError::new(format!(
                "downscale {n}: image {} × {} gives {width} × {height}",
                self.width, self.height
            )));
        }
        let channels = self.samples.channels();
        let row = self.width as usize * channels;
        let mut sums = vec![0u32; width as usize * channels];
        let mut data = Vec::with_capacity(sums.len() * height as usize);
        for block in self
            .data
            .chunks_exact(row * n as usize)
            .take(height as usize)
        {
            sums.fill(0);
            for line in block.chunks_exact(row) {
                ifpdf_plates::downscale_add(&mut sums, line, n, channels);
            }
            data.extend(
                sums.iter().map(|&sum| {
                    u8::try_from(ifpdf_plates::downscale_mean(sum, n)).unwrap_or(u8::MAX)
                }),
            );
        }
        Ok(Image {
            width,
            height,
            samples: self.samples,
            data,
        })
    }

    /// TIFF 8 bits, gray or RGB, compression `compression`, profile `icc` in tag 34675, file cap
    /// `cap`. Alpha is a refusal. The same as [`Image::tiff_at`] with `ppi` on both axes.
    pub fn tiff(
        &self,
        ppi: u32,
        compression: TiffCompression,
        icc: Option<&[u8]>,
        cap: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        self.tiff_at([f64::from(ppi); 2], compression, icc, cap)
    }

    /// [`Image::tiff`] with a resolution per axis (rx, ry) in ppi: tags 282 and 283 hold r to
    /// 1/1000, as the CMYK files; an integer r gives the bytes of [`Image::tiff`].
    ///
    pub fn tiff_at(
        &self,
        resolution: [f64; 2],
        compression: TiffCompression,
        icc: Option<&[u8]>,
        cap: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("TIFF")?;
        let samples = match self.samples {
            Samples::Gray => ifpdf_plates::TiffSamples::Gray,
            Samples::Rgb => ifpdf_plates::TiffSamples::Rgb,
            Samples::Rgba => {
                return Err(EncodeError::new(
                    "TIFF without alpha: a transparent background is PNG only",
                ));
            }
        };
        ifpdf_plates::tiff_image_at(
            self.width,
            self.height,
            samples,
            &self.data,
            resolution,
            compression,
            icc,
            cap,
        )
        .map_err(plates("TIFF"))
    }
}
