//! A raster preview of a PDF page.
//!
//! - The preview file of a page ([`preview_file`]; brief S1-21, R7, API: brief S1-46, R3) is on its
//!   own render: `ifpdf_render` plates, the composite, sRGB and simple smoothing ([`preview`]).
//! - The colour proof on the CLI devices (brief S1-47, P5b): gray ([`gray_from_composite`]) and a
//!   flat image with PNG, JPEG and TIFF files ([`Image`]).
//! - An RGB or gray device page by the standard (brief S1-71 P2b): rendering in device space and
//!   k × k averaging ([`device_max_k`]).
//! - The 1-bit image of the gray path (brief S1-78 P5b): screen or error diffusion of a gray
//!   [`Image`] ([`Image::halftone`]) and its PBM, PNG and TIFF files ([`OneBitImage`]).
//! - A viewer's inks (brief S1-190): the preview's averaged plates before the composite
//!   ([`preview_plates_max_k`]) and one sRGB link for many composites, and one Lab colour to and
//!   from it ([`SrgbLink`]).
//!
//! # Examples
//!
//! ```no_run
//! use ifpdf_model::{Bytes, Document, Limits};
//! use ifpdf_preview::{PreviewOptions, preview};
//!
//! let bytes = std::fs::read("input.pdf")?;
//! let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
//! let page = doc.page(1).ok_or("no page 1")??;
//! let shown = preview(&doc, &page, &PreviewOptions::default())?;
//! // `rgb` holds 3 bytes per pixel, row by row.
//! println!("{} x {} pixels, {} bytes", shown.width, shown.height, shown.rgb.len());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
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

// The preview from plates (brief S1-21, R5, R6, R11) and the preview file on it (R7).
mod composite;
mod device;
mod encode;
mod file;
mod image;
mod onebit;
mod plates;
mod srgb;
pub use composite::{Composed, NO_EQUIVALENT, block_average, compose, shift};
pub use encode::{EncodeError, PngRows, pixels_per_meter};
pub use file::{
    Data, Encoded, Error, FileOptions, Format, MAX_INPUT_BYTES, MAX_OUTPUT_PIXELS, MESSAGES_MAX,
    Outcome, check_input, preview_file,
};
/// The records of the objects a drawn page leaves out.
pub use ifpdf_model::{
    Omissions, Omitted, Painted, REASONS, REPAIR_REASONS, Repaired, RepairedSet,
};
pub use image::{FileProfile, Image, Samples, TiffCompression, png_keyword};
pub use onebit::{Halftone, OneBitCompression, OneBitImage, Screen, ScreenInk, ScreenPage};
pub use plates::{
    DevicePage, ImageRows, NO_AA, PageRows, Preview, PreviewOptions, PreviewPlates, device_max_k,
    device_memory, device_rows_max_k, own_memory, preview, preview_max_k, preview_plates_max_k,
    proof_image_max_k, proof_rows_max_k, screen_page,
};
pub use srgb::{SrgbLink, gray_from_composite, narrow, srgb_from_composite};

#[cfg(test)]
mod tests;
