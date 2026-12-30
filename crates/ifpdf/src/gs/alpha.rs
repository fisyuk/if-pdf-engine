//! The page of a device with alpha drawn as in print: the alpha of the device path and the
//! colour of the simulation over white.

use ifpdf_model::{Document, Page, Warning};
use ifpdf_preview::{
    Image, ImageRows, NO_AA, PageRows, PreviewOptions, Samples, device_rows_max_k, proof_rows_max_k,
};
use ifpdf_render::Error;

/// The RGBA rows of a page into `out`: over white they are the picture of `print`. `device` draws
/// the page on the device path with a transparent background, `print` as in print on white. The
/// smoothing factor of the first is the upper bound of the second. What was left out or repaired is
/// told by the second alone.
pub(super) fn rows(
    doc: &Document,
    page: &Page<'_>,
    (device, print): (&PreviewOptions, &PreviewOptions),
    max_k: u8,
    out: &mut dyn ImageRows,
) -> Result<PageRows, Error> {
    let mut plane = Plane::default();
    let first = device_rows_max_k(doc, page, device, max_k, &mut plane)?;
    let mut print = print.clone();
    let held = plane.alpha.len() as u64;
    print.render.limits.memory = print.render.limits.memory.saturating_sub(held);
    let mut merge = Merge {
        alpha: &plane.alpha,
        width: 0,
        at: 0,
        line: Vec::new(),
        out,
    };
    let mut second = proof_rows_max_k(doc, page, &print, first.k, Samples::Rgb, &mut merge)?;
    second.warnings = told(first.warnings, second.warnings);
    Ok(second)
}

/// The warnings of the simulation, and of the device pass the one that smoothing is off: the
/// simulation was then asked for none and does not say it.
fn told(device: Vec<Warning>, mut print: Vec<Warning>) -> Vec<Warning> {
    print.extend(device.into_iter().filter(|w| w.code == NO_AA));
    print
}

/// One pixel over nothing: `alpha` of the device path, `over` the colour over white. Alpha is
/// raised where the colour asks for more ink than it lets through, so the pixel over white is
/// `over`.
fn pixel(alpha: u8, over: [u8; 3]) -> [u8; 4] {
    let low = over.into_iter().min().unwrap_or_default();
    let alpha = alpha.max(255 - low);
    if alpha == 0 {
        return [255, 255, 255, 0];
    }
    let a = u32::from(alpha);
    let [r, g, b] = over.map(|c| {
        let ink = (u32::from(c) + a).saturating_sub(255);
        u8::try_from((ink * 255 + a / 2) / a).unwrap_or(u8::MAX)
    });
    [r, g, b, alpha]
}

/// The alpha plane of an RGBA page, one byte a pixel.
#[derive(Default)]
struct Plane {
    alpha: Vec<u8>,
}

impl ImageRows for Plane {
    fn begin(&mut self, _: u8, width: u32, height: u32, _: Samples) -> Result<(), Error> {
        self.alpha = Vec::with_capacity(width as usize * height as usize);
        Ok(())
    }

    fn row(&mut self, row: &[u8]) -> Result<(), Error> {
        self.alpha
            .extend(row.as_chunks::<4>().0.iter().map(|px| px[3]));
        Ok(())
    }
}

/// The RGB rows over white joined with the plane.
struct Merge<'a> {
    alpha: &'a [u8],
    width: usize,
    /// The first pixel of the next row.
    at: usize,
    line: Vec<u8>,
    out: &'a mut dyn ImageRows,
}

impl ImageRows for Merge<'_> {
    fn begin(&mut self, k: u8, width: u32, height: u32, _: Samples) -> Result<(), Error> {
        self.width = width as usize;
        self.at = 0;
        if self.alpha.len() != self.width * height as usize {
            return Err(Error::Options("the two passes differ in size".to_owned()));
        }
        self.out.begin(k, width, height, Samples::Rgba)
    }

    fn row(&mut self, row: &[u8]) -> Result<(), Error> {
        let alpha = self.alpha.get(self.at..).unwrap_or_default();
        self.at += self.width;
        self.line.clear();
        for (over, &alpha) in row.as_chunks::<3>().0.iter().zip(alpha) {
            self.line.extend(pixel(alpha, *over));
        }
        self.out.row(&self.line)
    }
}

/// The whole image of the rows, for a page that is scaled down.
pub(super) struct Whole(pub Image);

impl Whole {
    pub(super) fn new() -> Whole {
        Whole(Image {
            width: 0,
            height: 0,
            samples: Samples::Rgba,
            data: Vec::new(),
        })
    }
}

impl ImageRows for Whole {
    fn begin(&mut self, _: u8, width: u32, height: u32, samples: Samples) -> Result<(), Error> {
        let size = width as usize * height as usize * samples.channels();
        self.0 = Image {
            width,
            height,
            samples,
            data: Vec::with_capacity(size),
        };
        Ok(())
    }

    fn row(&mut self, row: &[u8]) -> Result<(), Error> {
        self.0.data.extend_from_slice(row);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smoothing lost to the memory limit is told once, whichever pass lost it; every other line
    /// of the device pass is the simulation's to tell.
    #[test]
    fn the_device_pass_tells_only_lost_smoothing() {
        let warning = |code: &'static str| Warning {
            code,
            text: String::new(),
            object: None,
            offset: None,
        };
        let codes = |device: &[&'static str], print: &[&'static str]| {
            let of = |codes: &[&'static str]| codes.iter().map(|code| warning(code)).collect();
            let told = told(of(device), of(print));
            told.iter().map(|w| w.code).collect::<Vec<_>>()
        };
        assert_eq!(codes(&["pdf.content", NO_AA], &[]), [NO_AA]);
        assert_eq!(codes(&["pdf.content"], &["pdf.content"]), ["pdf.content"]);
    }
}
