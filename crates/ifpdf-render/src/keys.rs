//! Printer's keys of a render: options outside ISO 32000-2, all off by default.
//!

/// Keys of a render. The default changes nothing: the plates are the bytes of a render
/// without keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    /// Forced painting rules, passed to every interpreter of the page: the pass that
    /// counts inks and features takes `overprint_off` and `opaque` and ignores the three
    /// `drop_*` (the plates of dropped objects stay). Under `opaque` the compositor is
    /// decided as for a page without any sign of transparency in its resources.
    pub force: ifpdf_content::Force,
    /// Colour keys (`ifpdf_color::Overrides`): an intent that replaces the intents of the
    /// page, and the output profile, intent, black point compensation and black mode of
    /// the objects of a kind. The kind of an object is the kind of its paint event — text,
    /// image, vector (paths and shadings) — and everything painted inside a Type 3 glyph
    /// procedure is text; the order of objects does not matter.
    pub color: Option<std::sync::Arc<ifpdf_color::Overrides>>,
    /// Glyphs as Ghostscript 10.08 draws them with `-dNOCACHE`: a FreeType glyph of a fill is
    /// the pixel-centre fill of its outline at the integer origin on every buffer, and a Type
    /// 3 glyph with `d1` is cut and stroked as when its cache refuses. The caller leaves it
    /// off with anti-aliasing.
    pub no_glyph_cache: bool,
}

pub use ifpdf_color::{DeviceLink, DeviceLinkError};

/// The device link of the bytes of its profile, within the default limits of colour
/// ([`ifpdf_color::DeviceLink::new`]). The render itself applies no link: the caller sends
/// the finished process plates through it.
///
/// # Examples
///
/// ```no_run
/// let link = ifpdf_render::device_link(&std::fs::read("link.icc")?)?;
/// // Four process planes of one pixel each: cyan, magenta, yellow, black.
/// let (mut c, mut m, mut y, mut k) = ([255u8], [0u8], [0u8], [0u8]);
/// link.apply([&mut c[..], &mut m[..], &mut y[..], &mut k[..]])?;
/// println!("{c:?} {m:?} {y:?} {k:?}");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn device_link(bytes: &[u8]) -> Result<DeviceLink, DeviceLinkError> {
    DeviceLink::new(bytes, &ifpdf_color::Limits::default())
}
