//! The colour of a JPEG 2000 image without `/ColorSpace`: "the colour space information in the
//! JPEG 2000 data shall be used" (ISO 32000-2 §7.4.9). The choice of the `colr` box is the
//! renderer's (`ifpdf_image::open`), by the header: nothing is decoded.
use std::sync::Arc;

use ifpdf_content::{ColorSpace, Image, Src};
use ifpdf_image::{Error, JpxColor, Limits};
use ifpdf_model::filter::Work;
use ifpdf_model::{Document, Object};

use crate::pages::LIMIT;
use crate::read::VALUE;

/// The space of the data of one image object.
#[derive(Clone, Debug)]
pub struct Own {
    /// The device space that a `/Default*` of the stream replaces.
    device: Option<Device>,
    space: Arc<ColorSpace>,
}

#[derive(Clone, Copy, Debug)]
enum Device {
    Gray,
    Rgb,
    Cmyk,
}

impl Own {
    /// The space at a paint: the `/Default*` of its stream (ISO 32000-2 §8.6.5.6) or the space
    /// itself.
    pub fn at(&self, image: &Image) -> Arc<ColorSpace> {
        let replaced = match self.device {
            Some(Device::Gray) => &image.gray_default_space,
            Some(Device::Rgb) => &image.default_rgb,
            Some(Device::Cmyk) => &image.default_cmyk,
            None => &None,
        };
        replaced.as_ref().unwrap_or(&self.space).clone()
    }
}

/// The space that the header of `image` gives, read within `room` bytes, and the bytes to charge;
/// or the code and the reason of a refusal: the renderer does not draw such an image.
pub fn read(
    doc: &Document,
    image: &Image,
    room: u64,
) -> (Result<Own, (&'static str, String)>, u64) {
    let limits = Limits::default();
    let mut work = Work::new(usize::try_from(room).unwrap_or(usize::MAX));
    let before = work.left();
    let opened = ifpdf_image::open(doc, image, None, &limits, &mut work);
    // On an error too: the filters before the image's own are charged for what they gave.
    let charge = before.saturating_sub(work.left()) as u64;
    let found = match opened {
        Ok(opened) => {
            let layout = opened.layout();
            match &layout.jpx {
                Some(color) => Ok(own(color, layout.components)),
                None => Err((VALUE, "no colour space".to_string())),
            }
        }
        Err(error) => Err((code(&error), error.to_string())),
    };
    (found, charge)
}

fn code(error: &Error) -> &'static str {
    match error {
        Error::Limit { .. } => LIMIT,
        Error::Pdf(error) if error.kind == ifpdf_model::ErrorKind::Limit => LIMIT,
        Error::Drawn { was, .. } | Error::External { was, .. } => code(was),
        _ => VALUE,
    }
}

/// As `image_space` of `ifpdf-render` takes it. A profile in the data is no object of the file, so
/// neither it nor the renderer's own profiles are named.
fn own(color: &JpxColor, components: u8) -> Own {
    let (device, space) = match color {
        JpxColor::Gray => (Some(Device::Gray), ColorSpace::DeviceGray),
        JpxColor::Rgb => (Some(Device::Rgb), ColorSpace::DeviceRGB),
        JpxColor::Cmyk => (Some(Device::Cmyk), ColorSpace::DeviceCMYK),
        JpxColor::Lab(_) => (None, ColorSpace::Lab(Src::Inline(Object::Null))),
        JpxColor::SRgb
        | JpxColor::SGray
        | JpxColor::SYcc
        | JpxColor::Icc(_)
        | JpxColor::RommRgb => (
            None,
            ColorSpace::IccBased {
                n: components,
                p: None,
                alternate: None,
                alternate_dropped: false,
                profile: Src::Inline(Object::Null),
            },
        ),
    };
    Own {
        device,
        space: Arc::new(space),
    }
}
