//! JPEG of a grey plate: `ifpdf_jpeg` (libjpeg-turbo 3.2.1, baseline, `islow`), `Pixels::Gray` with
//! 255 − v, the quality and the JFIF density = ppi. 8 bit only. Compression by rows
//! (`ifpdf_jpeg::Encoder`, the same bytes as whole compression), the output — into the file sink
//! with the page ceiling.

use std::io::{Seek, Write};
use std::sync::Arc;

use ifpdf_jpeg::{EncodeOptions, Encoder, Pixels, Subsampling};

use crate::buf::Capped;
use crate::error::Error;
use crate::out::Out;
use crate::page::{FileContent, FileFormat, FileSpec};
use crate::tiff::one_file;
use crate::{Ink, PlateSpec};

/// The largest JPEG side: `JPEG_MAX_DIMENSION` of libjpeg-turbo 3.2.1
/// (`crates/ifpdf-jpeg/vendor/libjpeg-turbo-3.2.1/src/jmorecfg.h`, line 158).
pub const JPEG_MAX_SIDE: u32 = 65_500;

/// Rows in one call of the encoder.
const BLOCK_ROWS: usize = 64;

/// Gray JPEG plate: the file holds 255 − v; `Empty` is white (255 everywhere).
pub fn jpeg_gray(w: u32, h: u32, ink: Ink<'_>, ppi: u16, quality: u8) -> Result<Vec<u8>, Error> {
    jpeg_gray_with_icc(w, h, ink, ppi, quality, None)
}

/// [`jpeg_gray`] with an optional ICC profile in APP2 `ICC_PROFILE` markers after JFIF
/// (ICC.1:2010, B.4), cut as `ifpdf_jpeg::encode_with_icc` cuts it; `None` gives the same
/// bytes as [`jpeg_gray`].
pub fn jpeg_gray_with_icc(
    w: u32,
    h: u32,
    ink: Ink<'_>,
    ppi: u16,
    quality: u8,
    icc: Option<&[u8]>,
) -> Result<Vec<u8>, Error> {
    if w == 0 || h == 0 {
        return Err(Error::Usage(format!("size {w} × {h}")));
    }
    check(w, h, [f64::from(ppi); 2], quality)?;
    ink.check(w, h)?;
    let spec = PlateSpec {
        bits: ink.bits(),
        equivalent: None,
    };
    let mut file = FileSpec::new(
        FileContent::Plate(0),
        FileFormat::Jpeg { quality },
        Capped::new(u64::MAX),
    );
    if let Some(icc) = icc {
        file = file.with_icc(Arc::from(icc));
    }
    one_file(w, h, u32::from(ppi), vec![spec], &[ink], file, u64::MAX)
}

/// The JFIF density of one axis: ⌊r + ½⌋, `None` above 65,535 (two bytes of APP0).
pub fn jfif_density(r: f64) -> Option<u16> {
    let whole = (r + 0.5).floor();
    (whole <= f64::from(u16::MAX)).then_some(whole as u16)
}

/// The side, ppi and quality.
fn check(w: u32, h: u32, ppi: [f64; 2], quality: u8) -> Result<(), Error> {
    if w > JPEG_MAX_SIDE || h > JPEG_MAX_SIDE {
        return Err(Error::Size {
            what: "JPEG side",
            need: u64::from(w.max(h)),
            limit: u64::from(JPEG_MAX_SIDE),
        });
    }
    crate::page::check_resolution(ppi)?;
    if !(1..=100).contains(&quality) {
        return Err(Error::Usage(format!("quality {quality} is outside 1…100")));
    }
    Ok(())
}

/// A JPEG file in a write: rows accumulate in a block and are compressed, the encoder output — into
/// the sink.
pub(crate) struct JpegFile<W> {
    encoder: Encoder,
    out: Out<W>,
    block: Vec<u8>,
    stride: usize,
    /// The Ydensity that still has to be put into APP0, and the start of the file while it is
    /// shorter than 18 bytes (the encoder gives bytes in parts).
    ydensity: Option<(u16, Vec<u8>)>,
}

impl<W: Write + Seek> JpegFile<W> {
    /// The JFIF density per axis — ⌊r + ½⌋, not more than 65,535: the encoder writes Xdensity to
    /// both axes, Ydensity is set at the start of the file before the write — bytes 16–17 (14–15
    /// — Xdensity), if SOI is followed by APP0 `JFIF\0`, otherwise `Codec`. Profile `icc` — APP2
    /// markers after APP0.
    pub(crate) fn start(
        out: Out<W>,
        (w, h): (u32, u32),
        ppi: [f64; 2],
        quality: u8,
        icc: Option<&[u8]>,
    ) -> Result<Self, Error> {
        check(w, h, ppi, quality)?;
        let [x, y] = ppi.map(|r| jfif_density(r).unwrap_or(u16::MAX));
        let options = EncodeOptions {
            quality,
            // For grey the sampling does not apply: one component, 1 × 1.
            subsampling: Subsampling::S420,
            ycc: None,
            ppi: Some(x),
        };
        let encoder = Encoder::with_icc(w, h, Pixels::Gray, &options, icc)
            .map_err(|err| Error::Codec(err.to_string()))?;
        let stride = w as usize;
        let mut file = JpegFile {
            encoder,
            out,
            block: Vec::new(),
            stride,
            ydensity: (y != x).then(|| (y, Vec::new())),
        };
        file.drain()?;
        Ok(file)
    }

    fn drain(&mut self) -> Result<(), Error> {
        if let Some((y, head)) = &mut self.ydensity {
            head.extend_from_slice(self.encoder.output());
            self.encoder.consume();
            if head.len() < 18 {
                return Ok(());
            }
            let jfif = head.get(..4) == Some(&[0xFF, 0xD8, 0xFF, 0xE0][..])
                && head.get(6..11) == Some(&b"JFIF\0"[..]);
            match head.get_mut(16..18) {
                Some(at) if jfif => at.copy_from_slice(&y.to_be_bytes()),
                _ => return Err(Error::Codec("no APP0 JFIF after SOI".into())),
            }
            self.out.write(head)?;
            self.ydensity = None;
            return Ok(());
        }
        self.out.write(self.encoder.output())?;
        self.encoder.consume();
        Ok(())
    }

    fn flush_block(&mut self) -> Result<(), Error> {
        if self.block.is_empty() {
            return Ok(());
        }
        self.encoder
            .write_rows(&self.block)
            .map_err(|err| Error::Codec(err.to_string()))?;
        self.block.clear();
        self.drain()
    }

    /// CMYK composite `jpegcmyk`: `Pixels::Cmyk` without YCC, all components 1 × 1, without
    /// JFIF and density; the profile — by APP2 markers after APP14.
    pub(crate) fn start_cmyk(
        out: Out<W>,
        (w, h): (u32, u32),
        ppi: [f64; 2],
        quality: u8,
        icc: Option<&[u8]>,
    ) -> Result<Self, Error> {
        check(w, h, ppi, quality)?;
        let options = EncodeOptions {
            quality,
            subsampling: Subsampling::S420,
            ycc: Some(false),
            ppi: None,
        };
        let encoder = Encoder::with_icc(w, h, Pixels::Cmyk, &options, icc)
            .map_err(|err| Error::Codec(err.to_string()))?;
        let mut file = JpegFile {
            encoder,
            out,
            block: Vec::new(),
            stride: w as usize * 4,
            ydensity: None,
        };
        file.drain()?;
        Ok(file)
    }

    /// A row in file values.
    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.block.capacity() == 0 {
            self.block
                .try_reserve_exact(self.stride.saturating_mul(BLOCK_ROWS))
                // Not the output ceiling: lack of memory is an encoder error, as for TIFF
                // strips.
                .map_err(|_| Error::Codec("no memory for the JPEG row block".into()))?;
        }
        self.block.extend_from_slice(data);
        if self.block.len() >= self.stride.saturating_mul(BLOCK_ROWS) {
            self.flush_block()?;
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<(W, u64), Error> {
        self.flush_block()?;
        self.encoder
            .finish()
            .map_err(|err| Error::Codec(err.to_string()))?;
        self.drain()?;
        if self.ydensity.is_some() {
            return Err(Error::Codec("JPEG is shorter than the JFIF header".into()));
        }
        self.out.finish()
    }
}
