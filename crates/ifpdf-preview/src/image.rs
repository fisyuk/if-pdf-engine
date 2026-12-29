//! A flat 8-bit image and its files: PNG, JPEG and TIFF of the proof by device. There are no
//! writers of our own for grey and TIFF — `ifpdf_plates`:
//!
//! - PNG RGB and RGBA — as [`Preview::png`](crate::Preview::png);
//! - PNG and JPEG grey — `ifpdf_plates::png_gray_with_icc`, `jpeg_gray_with_icc` of 255 − L (they
//!   write 255 − v, that is L): PNG — type 0, JPEG — one component;
//! - JPEG RGB — `ifpdf_jpeg::encode_with_icc`, `S420`;
//! - TIFF RGB and grey — `ifpdf_plates::tiff_image_at`: the samples as is, the profile — by tag
//!   34675.
//!
//! Every format has a method with the resolution per axis (`png_at`, `jpeg_at`, `tiff_at`); the
//! density of each tag follows the rule of the plates.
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

/// JFIF without density, as RGB at ppi above 65,535: in APP0 units 0 and density 1 × 1 (JFIF 1.02:
/// units 0 — only the aspect ratio). gs writes ppi modulo 65,536 (measurement V), at 65,536 — zero
/// density, and JFIF 1.02 requires non-zero ('should').
///
fn no_density(jpeg: &mut [u8]) -> Result<(), EncodeError> {
    set_density(jpeg, 0, [1, 1])
}

/// The units and the density per axis in APP0 of a finished file (bytes 13–17): the encoder writes
/// one density to both axes. The file must begin with SOI and APP0 `JFIF\0`; otherwise — an error,
/// the bytes are not touched.
fn set_density(jpeg: &mut [u8], units: u8, density: [u16; 2]) -> Result<(), EncodeError> {
    let [[x1, x0], [y1, y0]] = density.map(u16::to_be_bytes);
    let jfif = jpeg.get(..4) == Some(&[0xFF, 0xD8, 0xFF, 0xE0][..])
        && jpeg.get(6..11) == Some(&b"JFIF\0"[..]);
    match jpeg.get_mut(13..18) {
        Some(tag) if jfif => {
            tag.copy_from_slice(&[units, x1, x0, y1, y0]);
            Ok(())
        }
        _ => Err(EncodeError::new(
            "JPEG: no JFIF APP0 right after SOI to set the density in",
        )),
    }
}

/// Adds one RGBA row into the block sums at factor `n`: per output pixel Σαr, Σαg, Σαb, Σα. At
/// N ≤ 8 a sum is at most 64 · 255².
fn add_weighted(sums: &mut [u32], row: &[u8], n: u32) {
    let blocks = row.chunks_exact(n as usize * 4);
    for (sums, block) in sums.as_chunks_mut::<4>().0.iter_mut().zip(blocks) {
        for &[r, g, b, a] in block.as_chunks::<4>().0 {
            let a = u32::from(a);
            for (sum, c) in sums.iter_mut().zip([r, g, b].map(u32::from)) {
                *sum = sum.saturating_add(a * c);
            }
            sums[3] = sums[3].saturating_add(a);
        }
    }
}

/// The RGBA pixel of the block sums of [`add_weighted`] at factor `n` ([`Image::downscale`]).
fn weighted([r, g, b, a]: [u32; 4], n: u32) -> [u8; 4] {
    let area = n.saturating_mul(n).max(1);
    let alpha = a.saturating_add((area - 1) / 2) / area;
    if alpha == 0 {
        return [255, 255, 255, 0];
    }
    let mean = |sum: u32| sum.saturating_add(a / 2) / a;
    [mean(r), mean(g), mean(b), alpha].map(|v| u8::try_from(v).unwrap_or(u8::MAX))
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
    /// chunks follow `profile` ([`FileProfile`]), `None` means none. The same as [`Image::png_at`]
    /// with `ppi` on both axes.
    pub fn png(&self, ppi: u32, profile: Option<FileProfile<'_>>) -> Result<Vec<u8>, EncodeError> {
        self.png_at([f64::from(ppi); 2], profile)
    }

    /// [`Image::png`] with a resolution per axis (rx, ry) in ppi: `pHYs` holds pixels per metre per
    /// axis by the rule of the PNG plates; an integer r on both axes gives the bytes of
    /// [`Image::png`].
    pub fn png_at(
        &self,
        resolution: [f64; 2],
        profile: Option<FileProfile<'_>>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("PNG")?;
        // Every 8-bit PNG of the crate through one row writer.
        crate::encode::png_rows(
            self.width,
            self.height,
            self.samples,
            &self.data,
            resolution,
            profile,
        )
    }

    /// JPEG of quality `quality` (1…100), JFIF density `ppi`: gray has one component, RGB has
    /// `S420`; a ppi above 65 535 means no density (units 0, density 1 × 1), for gray and for RGB
    /// alike. Alpha is a refusal. The profile `profile` goes into APP2 `ICC_PROFILE` markers
    /// ([`FileProfile`]), `None` means none. The same as [`Image::jpeg_at`] with `ppi` on both
    /// axes.
    pub fn jpeg(
        &self,
        ppi: u32,
        quality: u8,
        profile: Option<FileProfile<'_>>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.jpeg_at([f64::from(ppi); 2], quality, profile)
    }

    /// [`Image::jpeg`] with a resolution per axis (rx, ry) in ppi: the JFIF density is ⌊r + ½⌋ per
    /// axis by the rule of the JPEG plates (`ifpdf_plates::jfif_density`); above 65 535 on either
    /// axis there is none on both. An integer r on both axes gives the bytes of [`Image::jpeg`].
    ///
    pub fn jpeg_at(
        &self,
        resolution: [f64; 2],
        quality: u8,
        profile: Option<FileProfile<'_>>,
    ) -> Result<Vec<u8>, EncodeError> {
        self.check("JPEG")?;
        let icc = profile.as_ref().map(FileProfile::bytes);
        let density = match resolution.map(ifpdf_plates::jfif_density) {
            [Some(x), Some(y)] => Some([x, y]),
            _ => None,
        };
        let dense = density.map(|[x, _]| x);
        let mut bytes = match self.samples {
            Samples::Gray => {
                if let Some(FileProfile::Srgb(_)) = profile {
                    return Err(srgb_on_gray("JPEG"));
                }
                ifpdf_plates::jpeg_gray_with_icc(
                    self.width,
                    self.height,
                    ifpdf_plates::Ink::U8(&self.ink()),
                    dense.unwrap_or(u16::MAX),
                    quality,
                    icc,
                )
                .map_err(plates("JPEG"))?
            }
            Samples::Rgb => {
                // Above 65 535 the encoder writes no density.
                let ppi = dense.map_or(u32::MAX, u32::from);
                jpeg_rgb(self.width, self.height, &self.data, ppi, quality, icc)?
            }
            Samples::Rgba => {
                return Err(EncodeError::new(
                    "JPEG without alpha: a transparent background is PNG only",
                ));
            }
        };
        match density {
            None => no_density(&mut bytes)?,
            Some([x, y]) if x != y => set_density(&mut bytes, 1, [x, y])?,
            Some(_) => {}
        }
        Ok(bytes)
    }

    /// The image downscaled by factor `n`: output pixel (x, y) takes the block [xN, xN + N) × [yN,
    /// yN + N) of this image, rows counted from the top; each stored sample (255 is white) becomes
    /// (Σ + ⌊N²/2⌋) div N², the rule of `ifpdf_plates::downscale_add` and `downscale_mean` the
    /// CMYK plates follow. The right and bottom remainders are dropped: the output is ⌊W/N⌋ ×
    /// ⌊H/N⌋. `n` 0 or 1 gives a copy; an empty output (a side shorter than `n`) is an error.
    ///
    ///
    /// With alpha the alpha is (Σα + ⌊(N² − 1)/2⌋) div N², as gs, and a colour is the mean weighted
    /// by alpha, (Σαc + ⌊Σα/2⌋) div Σα; where the new alpha is 0 it is 255, as the render writes
    /// there. The samples of a PNG are not multiplied by alpha (PNG 3rd ed. 6.2).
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
                match self.samples {
                    Samples::Rgba => add_weighted(&mut sums, line, n),
                    _ => ifpdf_plates::downscale_add(&mut sums, line, n, channels),
                }
            }
            if self.samples == Samples::Rgba {
                data.extend(sums.as_chunks().0.iter().flat_map(|sum| weighted(*sum, n)));
                continue;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn image(samples: Samples, side: u32, data: Vec<u8>) -> Image {
        Image {
            width: side,
            height: side,
            samples,
            data,
        }
    }

    fn flat(samples: Samples) -> Image {
        image(samples, 2, vec![90; 4 * samples.channels()])
    }

    /// The density tags per axis. `pHYs` is r / 0.0254 to the nearest (gs writes 3957 at 100.5);
    /// JFIF is ⌊r + ½⌋, in gray and in RGB, which have a writer each; above 65 535 on one axis
    /// there is no density on both.
    #[test]
    fn density_per_axis() {
        let png = flat(Samples::Rgb).png_at([100.5, 50.0], None).unwrap();
        let at = png.windows(4).position(|w| w == b"pHYs").unwrap() + 4;
        let axis = |i: usize| u32::from_be_bytes(png[at + i..at + i + 4].try_into().unwrap());
        assert_eq!((axis(0), axis(4), png[at + 8]), (3957, 1969, 1));
        let jfif = |samples, resolution| {
            let jpeg = flat(samples).jpeg_at(resolution, 75, None).unwrap();
            let axis = |i: usize| u16::from_be_bytes([jpeg[i], jpeg[i + 1]]);
            (jpeg[13], axis(14), axis(16))
        };
        for samples in [Samples::Gray, Samples::Rgb] {
            assert_eq!(jfif(samples, [150.0, 300.0]), (1, 150, 300), "{samples:?}");
            assert_eq!(
                jfif(samples, [70_000.0, 35_000.0]),
                (0, 1, 1),
                "{samples:?}"
            );
            assert_eq!(
                jfif(samples, [35_000.0, 70_000.0]),
                (0, 1, 1),
                "{samples:?}"
            );
            let image = flat(samples);
            assert_eq!(
                image.jpeg_at([72.0; 2], 75, None),
                image.jpeg(72, 75, None),
                "{samples:?}"
            );
            assert_eq!(image.png_at([72.0; 2], None), image.png(72, None));
        }
    }

    /// The colour of an RGBA block is the mean weighted by alpha, a tie of the alpha goes down
    /// (gs: 127), and the colour under alpha 0 is white.
    #[test]
    fn downscaled_colour_is_weighted_by_alpha() {
        let clear = [0, 0, 0, 0];
        let red = [255, 0, 0, 255];
        let half = |block: [[u8; 4]; 4]| {
            let image = image(Samples::Rgba, 2, block.concat());
            image.downscale(2).unwrap().data
        };
        assert_eq!(half([clear, clear, red, red]), [255, 0, 0, 127]);
        assert_eq!(half([clear; 4]), [255, 255, 255, 0]);
        let faint = [10, 20, 30, 1];
        assert_eq!(half([clear, clear, clear, faint]), [255, 255, 255, 0]);
    }
}
