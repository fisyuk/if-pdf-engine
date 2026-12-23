//! PNG of a grey plate: `png` 0.18, grey 8 or 16 bit, without alpha, `gAMA`, `iCCP`, `tIME` and
//! text. `pHYs` is ⌊(r·10,000 + 127) / 254⌋ pixels per metre per axis. `Compression::Fast` —
//! `fdeflate` (the bytes do not depend on the `flate2` backend), the filter is the crate default
//! for `Fast` (`Adaptive`). The write is a `StreamWriter` with a row per `write_all` call, into
//! the file sink — the same bytes with any cutting of rows. An ICC profile in `iCCP` only from
//! [`png_gray_with_icc`]; plate files have none.
//!

use std::io::{Seek, Write};
use std::sync::{Arc, Mutex, PoisonError};

use crate::buf::Capped;
use crate::error::Error;
use crate::out::Out;
use crate::page::{FileContent, FileFormat, FileSpec};
use crate::tiff::one_file;
use crate::{Bits, Ink, PlateSpec};

/// Gray PNG plate: the file holds 255 − v or 65535 − v (big-endian, as PNG requires).
pub fn png_gray(w: u32, h: u32, ink: Ink<'_>, ppi: u32, cap: u64) -> Result<Vec<u8>, Error> {
    png_gray_with_icc(w, h, ink, ppi, cap, None)
}

/// ICC profile of a PNG file: the profile bytes and the name its `iCCP` keyword is made of
/// ([`png_keyword`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PngIcc<'a> {
    pub name: &'a [u8],
    pub profile: &'a [u8],
}

/// [`png_gray`] with an optional ICC profile in an `iCCP` chunk before the image data;
/// `None` gives the same bytes as [`png_gray`]. An empty keyword or an empty profile is
/// [`Error::Usage`].
pub fn png_gray_with_icc(
    w: u32,
    h: u32,
    ink: Ink<'_>,
    ppi: u32,
    cap: u64,
    icc: Option<PngIcc<'_>>,
) -> Result<Vec<u8>, Error> {
    ink.check(w, h)?;
    if w == 0 || h == 0 {
        return Err(Error::Usage(format!("size {w} × {h}")));
    }
    if ppi == 0 {
        return Err(Error::Usage("ppi 0".into()));
    }
    let spec = PlateSpec {
        bits: ink.bits(),
        equivalent: None,
    };
    let mut file = FileSpec::new(FileContent::Plate(0), FileFormat::Png, Capped::new(cap));
    if let Some(icc) = icc {
        file = file
            .with_icc(Arc::from(icc.profile))
            .with_icc_name(Arc::from(icc.name));
    }
    one_file(w, h, ppi, vec![spec], &[ink], file, cap)
}

/// PNG keyword of an `iCCP` profile name (PNG 3rd ed. §11.3.2.3: 1 to 79 bytes of Latin-1
/// 32–126 and 161–255, no leading, trailing or consecutive spaces), made in the order gs
/// 10.08.0 makes it: a byte outside 32–126 and 161–255 becomes a space; a run of spaces becomes
/// one; leading spaces go; the rest is cut to 79 bytes; then a trailing space goes. Nothing left
/// — `None` (gs: `invalid keyword`, no page).
pub fn png_keyword(name: &[u8]) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(name.len().min(80));
    for &byte in name {
        let byte = if matches!(byte, 32..=126 | 161..=255) {
            byte
        } else {
            b' '
        };
        if byte == b' ' && out.last().is_none_or(|&last| last == b' ') {
            continue;
        }
        out.push(byte);
    }
    out.truncate(79);
    if out.last() == Some(&b' ') {
        out.pop();
    }
    (!out.is_empty()).then_some(out)
}

/// Data of an `iCCP` chunk (PNG 3rd ed. §11.3.2.3): keyword of `name` ([`png_keyword`]), a
/// null separator, compression method 0 and the profile as a zlib stream of
/// `fdeflate::compress_to_vec` (bytes do not depend on the `flate2` backend). An empty keyword
/// or an empty profile is [`Error::Usage`].
pub fn png_iccp(name: &[u8], profile: &[u8]) -> Result<Vec<u8>, Error> {
    let Some(mut data) = png_keyword(name) else {
        return Err(Error::Usage(
            "ICC profile name has no byte a PNG keyword allows".into(),
        ));
    };
    if profile.is_empty() {
        return Err(Error::Usage("ICC profile is empty".into()));
    }
    data.extend_from_slice(&[0, 0]);
    data.extend_from_slice(&fdeflate::compress_to_vec(profile));
    Ok(data)
}

/// Pixels per metre from pixels per inch: ⌊(r·10,000 + 127) / 254⌋ (for an integer r the same as in
/// integers: a quotient with a fraction is at least 1/254 away from an integer).
pub(crate) fn pixels_per_meter(r: f64) -> u32 {
    let ppm = ((r * 10_000.0 + 127.0) / 254.0).floor();
    if ppm >= 0.0 {
        ppm.min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

/// The file sink and the first write error. The `png` writer owns its own copy of [`Tap`] and loses
/// the `IEND` write errors when it is dropped — they are seen here.
struct TapState<W> {
    out: Option<Out<W>>,
    error: Option<Error>,
}

struct Tap<W>(Arc<Mutex<TapState<W>>>);

impl<W: Write + Seek + 'static> Write for Tap<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.error.is_some() {
            return Err(std::io::Error::other("writing has already failed"));
        }
        let written = match state.out.as_mut() {
            Some(out) => out.write(data),
            None => Err(Error::Codec("PNG file is already closed".into())),
        };
        match written {
            Ok(()) => Ok(data.len()),
            Err(err) => {
                let text = err.to_string();
                state.error = Some(err);
                Err(std::io::Error::other(text))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A PNG file being written.
pub(crate) struct PngFile<W: Write + Seek + 'static> {
    stream: png::StreamWriter<'static, Tap<W>>,
    state: Arc<Mutex<TapState<W>>>,
}

impl<W: Write + Seek + 'static> PngFile<W> {
    pub(crate) fn start(
        out: Out<W>,
        w: u32,
        h: u32,
        bits: Bits,
        ppi: [f64; 2],
        iccp: Option<&[u8]>,
    ) -> Result<Self, Error> {
        let state = Arc::new(Mutex::new(TapState {
            out: Some(out),
            error: None,
        }));
        let mut encoder = png::Encoder::new(Tap(Arc::clone(&state)), w, h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(match bits {
            Bits::Eight => png::BitDepth::Eight,
            Bits::Sixteen => png::BitDepth::Sixteen,
        });
        encoder.set_compression(png::Compression::Fast);
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: pixels_per_meter(ppi[0]),
            yppu: pixels_per_meter(ppi[1]),
            unit: png::Unit::Meter,
        }));
        // `iCCP` by hand: `png` 0.18 names the profile `_`.
        let stream = encoder.write_header().and_then(|mut writer| {
            if let Some(data) = iccp {
                writer.write_chunk(png::chunk::ChunkType(*b"iCCP"), data)?;
            }
            writer.into_stream_writer()
        });
        match stream {
            Ok(stream) => Ok(PngFile { stream, state }),
            Err(err) => Err(Self::failed(&state, &err.to_string())),
        }
    }

    /// The write error if there was one, otherwise the codec's.
    fn failed(state: &Mutex<TapState<W>>, text: &str) -> Error {
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .error
            .take()
            .unwrap_or_else(|| Error::Codec(text.to_string()))
    }

    /// A row in file values.
    pub(crate) fn row(&mut self, data: &[u8]) -> Result<(), Error> {
        self.stream
            .write_all(data)
            .map_err(|err| Self::failed(&self.state, &err.to_string()))
    }

    pub(crate) fn finish(self) -> Result<(W, u64), Error> {
        let PngFile { stream, state } = self;
        // end of stream; the `png` writer writes `IEND` when it is dropped.
        let finished = stream.finish();
        if let Err(err) = finished {
            return Err(Self::failed(&state, &err.to_string()));
        }
        let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(err) = guard.error.take() {
            return Err(err);
        }
        match guard.out.take() {
            Some(out) => out.finish(),
            None => Err(Error::Codec("PNG file is already closed".into())),
        }
    }
}
