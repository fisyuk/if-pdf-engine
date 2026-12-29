//! Preview files: PNG RGB or RGBA 8 bit (`png` 0.18, `Compression::Fast`, without `tIME` and text,
//! `pHYs`) and JPEG RGB (`ifpdf_jpeg::encode`, subsampling `S420`).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use crate::image::{FileProfile, Image, Samples};
use crate::{ImageRows, Preview};

/// `gAMA` of sRGB: 1/2.2 × 100 000, rounded (PNG 3rd ed. §11.3.2.5, recommended with `sRGB`).
const SRGB_GAMMA: u32 = 45_455;

/// A failure to write the preview file.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct EncodeError {
    pub text: String,
    /// The ceiling in bytes the file exceeded (`ifpdf_plates::Error::Cap`); `None`: another failure.
    pub cap: Option<u64>,
}

impl EncodeError {
    /// An error without a ceiling.
    pub fn new(text: impl Into<String>) -> Self {
        EncodeError {
            text: text.into(),
            cap: None,
        }
    }

    /// An `ifpdf_plates` writer error with the format name.
    pub(crate) fn plates(format: &str, error: &ifpdf_plates::Error) -> Self {
        EncodeError {
            text: format!("{format}: {error}"),
            cap: match error {
                ifpdf_plates::Error::Cap { cap } => Some(*cap),
                _ => None,
            },
        }
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for EncodeError {}

/// Pixels per metre from pixels per inch: ⌊(ppi·10 000 + 127) / 254⌋, as for PNG plates.
pub fn pixels_per_meter(ppi: u32) -> u32 {
    ifpdf_plates::pixels_per_meter(f64::from(ppi))
}

/// PNG samples: RGB or, with alpha, RGBA per pixel.
fn png_samples(preview: &Preview) -> Vec<u8> {
    match &preview.alpha {
        None => preview.rgb.clone(),
        Some(alpha) => {
            let mut out = Vec::with_capacity(preview.rgb.len() / 3 * 4);
            for (rgb, &a) in preview.rgb.as_chunks::<3>().0.iter().zip(alpha) {
                out.extend_from_slice(rgb);
                out.push(a);
            }
            out
        }
    }
}

/// PNG RGB or RGBA 8 bit (R5 item 7) through [`PngRows`], fed row by row.
pub(crate) fn png_color(
    width: u32,
    height: u32,
    alpha: bool,
    samples: &[u8],
    ppi: u32,
    profile: Option<FileProfile<'_>>,
) -> Result<Vec<u8>, EncodeError> {
    let kind = if alpha { Samples::Rgba } else { Samples::Rgb };
    png_rows(width, height, kind, samples, [f64::from(ppi); 2], profile)
}

/// The PNG of a whole image through [`PngRows`], fed row by row.
pub(crate) fn png_rows(
    width: u32,
    height: u32,
    kind: Samples,
    samples: &[u8],
    resolution: [f64; 2],
    profile: Option<FileProfile<'_>>,
) -> Result<Vec<u8>, EncodeError> {
    let mut png = PngRows::at(resolution, profile);
    png.start(width, height, kind)?;
    let row = (width as usize).saturating_mul(kind.channels()).max(1);
    for line in samples.chunks(row) {
        png.push(line)?;
    }
    png.finish()
}

/// The bytes of an `IDAT` chunk of [`PngRows`]: fixed, so the file does not depend on how the rows
/// arrive.
const IDAT_BYTES: usize = 1 << 20;

/// The memory the PNG stream writes into, shared with [`PngRows`].
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The PNG writer of the preview's 8-bit images by rows: every 8-bit PNG of this crate comes from
/// it, so an image written whole and the same image written by rows give the same bytes. Gray is
/// type 0, RGB type 2, RGBA type 6, 8 bits; `Compression::Fast`, `pHYs` by the resolution, no
/// `tIME` or text. Colour chunks by `profile` ([`FileProfile`]): none — no colour chunk;
/// [`FileProfile::Srgb`] — `sRGB` with intent 1 and `gAMA` 45455 (PNG 3rd ed. §11.3.2.5), no
/// `iCCP` or `cHRM`, and a refusal on gray; [`FileProfile::Icc`] — `iCCP` written by hand before
/// the image data (`png` 0.18 names the profile `_`). The `png` crate's stream writer with `IDAT`
/// chunks of 1 MiB; it has no fall-back to stored deflate blocks, so an incompressible image can
/// grow by the deflate overhead.
///
/// As an [`ImageRows`] consumer, [`ImageRows::begin`] starts a new file and drops the rows of an
/// earlier attempt; [`PngRows::finish`] gives the file once the last row is in.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PngRows, PreviewOptions, Samples, proof_rows_max_k};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let mut png = PngRows::new(72, None);
/// let rows = proof_rows_max_k(&doc, &page, &PreviewOptions::default(), 4, Samples::Rgb, &mut png)?;
/// std::fs::write("page.png", png.finish()?)?;
/// println!("k = {}", rows.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct PngRows<'p> {
    resolution: [f64; 2],
    profile: Option<FileProfile<'p>>,
    out: Shared,
    stream: Option<png::StreamWriter<'static, Shared>>,
}

impl fmt::Debug for PngRows<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PngRows")
            .field("resolution", &self.resolution)
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

fn codec(error: png::EncodingError) -> EncodeError {
    EncodeError::new(format!("PNG: {error}"))
}

impl<'p> PngRows<'p> {
    /// A writer of files at `ppi` with the colour chunks of `profile`; no file until
    /// [`PngRows::start`] or [`ImageRows::begin`].
    pub fn new(ppi: u32, profile: Option<FileProfile<'p>>) -> PngRows<'p> {
        PngRows::at([f64::from(ppi); 2], profile)
    }

    /// [`PngRows::new`] with a resolution per axis (rx, ry) in ppi: `pHYs` by the rule of the
    /// PNG plates, `ifpdf_plates::pixels_per_meter`.
    pub fn at(resolution: [f64; 2], profile: Option<FileProfile<'p>>) -> PngRows<'p> {
        PngRows {
            resolution,
            profile,
            out: Shared::default(),
            stream: None,
        }
    }

    /// A new file of `width × height` pixels of `samples`: the header and colour chunks; the rows
    /// of an earlier file are dropped.
    pub fn start(&mut self, width: u32, height: u32, samples: Samples) -> Result<(), EncodeError> {
        self.stream = None;
        self.out = Shared::default();
        if width == 0 || height == 0 {
            return Err(EncodeError::new(format!("PNG: size {width} × {height}")));
        }
        let mut encoder = png::Encoder::new(self.out.clone(), width, height);
        encoder.set_color(match samples {
            Samples::Gray => png::ColorType::Grayscale,
            Samples::Rgb => png::ColorType::Rgb,
            Samples::Rgba => png::ColorType::Rgba,
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let [xppu, yppu] = self.resolution.map(ifpdf_plates::pixels_per_meter);
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu,
            yppu,
            unit: png::Unit::Meter,
        }));
        let iccp = match self.profile {
            None => None,
            Some(FileProfile::Srgb(_)) if samples == Samples::Gray => {
                return Err(crate::image::srgb_on_gray("PNG"));
            }
            Some(FileProfile::Srgb(_)) => {
                encoder.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
                encoder.set_source_gamma(png::ScaledFloat::from_scaled(SRGB_GAMMA));
                None
            }
            Some(FileProfile::Icc { name, bytes }) => Some(
                ifpdf_plates::png_iccp(name, bytes)
                    .map_err(|e| EncodeError::new(format!("PNG: {e}")))?,
            ),
        };
        let mut writer = encoder.write_header().map_err(codec)?;
        if let Some(data) = iccp {
            writer
                .write_chunk(png::chunk::ChunkType(*b"iCCP"), &data)
                .map_err(codec)?;
        }
        self.stream = Some(
            writer
                .into_stream_writer_with_size(IDAT_BYTES)
                .map_err(codec)?,
        );
        Ok(())
    }

    /// The next row, top to bottom: width × channels bytes.
    pub fn push(&mut self, row: &[u8]) -> Result<(), EncodeError> {
        let Some(stream) = self.stream.as_mut() else {
            return Err(EncodeError::new("PNG: a row before the header"));
        };
        std::io::Write::write_all(stream, row).map_err(|e| EncodeError::new(format!("PNG: {e}")))
    }

    /// The file once the last row is in: the rest of the image data and `IEND`.
    pub fn finish(&mut self) -> Result<Vec<u8>, EncodeError> {
        let Some(stream) = self.stream.take() else {
            return Err(EncodeError::new("PNG: no file started"));
        };
        stream.finish().map_err(codec)?;
        let out = std::mem::take(&mut self.out);
        let mut file = std::mem::take(&mut *out.0.lock().unwrap_or_else(PoisonError::into_inner));
        // The file grew by doubling: the caller holds its bytes only.
        file.shrink_to_fit();
        Ok(file)
    }
}

impl ImageRows for PngRows<'_> {
    fn begin(
        &mut self,
        _k: u8,
        width: u32,
        height: u32,
        samples: Samples,
    ) -> Result<(), ifpdf_render::Error> {
        self.start(width, height, samples)
            .map_err(|e| ifpdf_render::Error::Options(e.text))
    }

    fn row(&mut self, row: &[u8]) -> Result<(), ifpdf_render::Error> {
        self.push(row)
            .map_err(|e| ifpdf_render::Error::Options(e.text))
    }
}

/// JPEG RGB: `ifpdf_jpeg::encode_with_icc`, subsampling `S420`, JFIF density — `ppi` on both axes,
/// above 65,535 none (units 0, 1 × 1); profile `icc` — APP2 `ICC_PROFILE` markers (ICC.1:2010,
/// B.4), `None` — none.
pub(crate) fn jpeg_rgb(
    width: u32,
    height: u32,
    rgb: &[u8],
    ppi: u32,
    quality: u8,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, EncodeError> {
    ifpdf_jpeg::encode_with_icc(
        &ifpdf_jpeg::Image {
            width,
            height,
            pixels: ifpdf_jpeg::Pixels::Rgb,
            data: rgb,
        },
        &jpeg_options(ppi, quality),
        icc,
    )
    .map_err(|e| EncodeError::new(format!("JPEG: {}", e.message)))
}

impl Preview {
    /// A flat preview image: RGB or, with alpha, RGBA.
    pub fn image(&self) -> Image {
        Image {
            width: self.width,
            height: self.height,
            samples: if self.alpha.is_some() {
                Samples::Rgba
            } else {
                Samples::Rgb
            },
            data: png_samples(self),
        }
    }

    /// PNG RGB (without alpha) or RGBA (with alpha), 8 bits; `pHYs` follows `ppi`.
    pub fn png(&self, ppi: u32) -> Result<Vec<u8>, EncodeError> {
        png_color(
            self.width,
            self.height,
            self.alpha.is_some(),
            &png_samples(self),
            ppi,
            None,
        )
    }

    /// JPEG RGB: `ifpdf_jpeg::encode`, quality `quality` (1…100), `S420` sampling, JFIF density
    /// `ppi` (above 65 535 there is no density). With alpha it is a refusal: JPEG has none.
    pub fn jpeg(&self, ppi: u32, quality: u8) -> Result<Vec<u8>, EncodeError> {
        if self.alpha.is_some() {
            return Err(EncodeError::new(
                "JPEG without alpha: a transparent background is PNG only",
            ));
        }
        jpeg_rgb(self.width, self.height, &self.rgb, ppi, quality, None)
    }
}

/// The preview JPEG parameters.
fn jpeg_options(ppi: u32, quality: u8) -> ifpdf_jpeg::EncodeOptions {
    ifpdf_jpeg::EncodeOptions {
        quality,
        subsampling: ifpdf_jpeg::Subsampling::S420,
        ycc: None,
        ppi: u16::try_from(ppi).ok(),
    }
}
