//! The separation API options and their check. The defaults are a project decision: all pages, 300
//! ppi (a plate of the print size), MediaBox, 8 bit, lossless TIFF (as gs `tiffsep`), JPEG 90,
//! composite, prefix `p`, print annotations, no 'draft'.

use ifpdf_host::check_output_name;
use ifpdf_model::{AnnotationChoice, BoxKind, LayerChoice, ObjId};
pub use ifpdf_render::Media;

use crate::downscale::DOWNSCALE_MAX;
use crate::{Error, OneBit, OneBitCompression};

/// The plate format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// TIFF, always LZW.
    Tiff,
    Png,
    Jpeg,
    /// PSD CMYK (`psdcmyk`, `psdcmyk16`): the plates of a page are the channels of one file
    /// `FileNames::composite(page, "psd")`: C, M, Y, K, then the spot inks in ascending order of
    /// the name bytes. Only `plates: true`, `composite: false`, `compression: None`; `icc` is
    /// resource 1039. The limits of the format description (sides up to 30 000, up to 52 spot
    /// inks, a name up to 255 bytes) are `separate.size` by the census before the first raster.
    ///
    Psd,
}

/// The compression of the TIFF files, plates and composite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Compression {
    /// LZW is the default, as in gs `tiffsep`.
    Lzw,
    None,
}

/// The composite format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompositeFormat {
    /// TIFF CMYK 8 bits with the compression [`Options::compression`].
    Tiff,
    /// PAM CMYK 8 bits (`pamcmyk32`).
    Pam,
    /// JPEG CMYK 8 bits (`jpegcmyk`): 255 − ink, quality [`Options::quality`],
    /// `icc` in APP2 markers; a side up to 65 500.
    Jpeg,
}

/// The plate bit depth.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bits {
    Eight,
    Sixteen,
}

/// The largest length of `prefix`, in bytes.
pub const PREFIX_MAX_BYTES: usize = 64;

/// The separation options. Profiles compare equal when they are the same set
/// (`ifpdf_render::Profiles`).
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Page numbers from 1, in output order; `None` means all.
    pub pages: Option<Vec<u32>>,
    /// The resolution on both axes, 1…65 535. Separation takes the resolution only from
    /// [`Options::axes`]: with `resolution` this field has no effect.
    pub ppi: u32,
    /// The resolution per axis (rx, ry), fractional: each axis in 1…65 535, otherwise
    /// `separate.ticket`; none by default, meaning `ppi` on both axes.
    pub resolution: Option<[f64; 2]>,
    /// The canvas: [`Media::Page`] by default, so the raster equals the page box. An invalid
    /// canvas is `render.options` of the render.
    pub media: Media,
    /// The page box.
    pub page_box: BoxKind,
    pub bits: Bits,
    pub format: Format,
    /// The JPEG quality 1…100: the `Format::Jpeg` plates and the `CompositeFormat::Jpeg`
    /// composite; other formats do not read it.
    pub quality: u8,
    /// The CMYK composite `<P><N>.tif` (TIFF 8 bits): every plate by the CMYK of its solid ink,
    /// cut at 100 %. At 16 bits it is only without plates and in TIFF, by the same sums, the value
    /// is ink (`tiff64nc`). An ink without a CMYK equivalent is left out. Without plate files the
    /// inks are added at the resolution of the render, before `device_link` and `downscale`; with
    /// them the composite is made of the finished plates.
    pub composite: bool,
    /// The beginning of the file names, 1…64 bytes.
    pub prefix: String,
    /// Which annotations are drawn, as `ifpdf_render::Options::annotations`. [`AnnotationChoice::Print`].
    pub annotations: AnnotationChoice,
    /// Which layers are on, as `ifpdf_render::Options::layers`, for the census of the inks and the
    /// render alike. [`LayerChoice::Document`].
    pub layers: LayerChoice,
    /// 'Draft': what is not ready is skipped with a list instead of a refusal.
    pub draft: bool,
    /// The appearances a viewer makes for a print annotation without `/AP`
    /// (`ifpdf_render::Options::viewer_appearances`): the border of a `Link` is drawn. `true` by
    /// default; `false` keeps such a page `annotation_synth`, which the 'draft' skips.
    ///
    pub viewer_appearances: bool,
    /// Black point compensation of ICC conversions: passed to the render unchanged; the default
    /// is as in `ifpdf_render::Options`.
    pub bpc: bool,
    /// 'Keep black' (`ifpdf_render::Options::keep_black`): passed to the render unchanged, like
    /// `bpc`; off by default.
    pub keep_black: ifpdf_render::KeepBlack,
    /// The inks that are not on the device (`ifpdf_render::Options::unavailable`): there is no
    /// plate, and the ink is drawn through its alternate, where an object that overprints it knocks
    /// it out (ISO 32000-2, 8.6.7). An ink that is not named here overprints as in print, in a
    /// composite without plate files too. Empty (the default) means the output is unchanged.
    ///
    pub unavailable: Vec<Vec<u8>>,
    /// The colour conversion profiles: the default is the built-in ones, as for the render.
    ///
    pub profiles: ifpdf_render::Profiles,
    /// The TIFF compression of plates and composite: the default is LZW, the output is
    /// unchanged.
    pub compression: Compression,
    /// The plate files are written (the default); if not, only the composite. It also picks the
    /// glyph raster under the transparency compositor: with plate files the glyph-path fill of
    /// the separation devices (`tiffsep`, `tiffsep1`, `psdcmyk`, `psdcmyk16`), without them the
    /// bitmap of the CMYK composite devices (`tiff32nc`, `pamcmyk32`, …). A separation output
    /// written without plate files (`-dNoSeparationFiles`, refused today) must keep the
    /// glyph-path fill, so it cannot reach the render as `plates: false` alone. Without plate
    /// files at 8 bits it also turns on the composite contone samples.
    ///
    ///
    pub plates: bool,
    /// The composite format: TIFF (the default), PAM or JPEG CMYK (`jpegcmyk`).
    pub composite_format: CompositeFormat,
    /// The output profile `profiles` goes as an ICC tag in a TIFF composite (`tiff32nc`), in
    /// APP2 markers in a JPEG composite and as resource 1039 in PSD; the default is none.
    ///
    pub icc: bool,
    /// Downscale factor N, 1…8 (`-dDownScaleFactor`): the page renders as without it, W × H, and
    /// every file gets ⌊W/N⌋ × ⌊H/N⌋, each pixel the mean of an N × N render block
    /// (`downscale.rs`). Also rx/N ≥ 1 and ry/N ≥ 1, else `separate.ticket`. 1 (the default):
    /// output as without it.
    pub downscale: u32,
    /// Printer's keys (`ifpdf_render::Options::keys`): passed to the render and to the
    /// census of the pages unchanged. The default — output as without them.
    ///
    pub keys: ifpdf_render::Keys,
    /// Device link profile (`-sDeviceLinkProfile`), a printer's option: the bytes of an ICC
    /// profile of class `link`, CMYK → CMYK, else `separate.ticket`. The page renders as without
    /// it; then every pixel of the process plates goes through the link (`link.rs`), before the
    /// downscale; spot plates do not change, a pixel with no process ink stays without ink. A
    /// composite without plate files goes through it with its spot inks added. `None` (the
    /// default) — output as without it.
    pub device_link: Option<std::sync::Arc<[u8]>>,
    /// 1-bit output: screened plates (`tiffsep1`) or the diffused composite (`tiffscaled4`),
    /// [`OneBit`]. 8-bit TIFF only. `None` (the default) — output as without it.
    ///
    pub onebit: Option<OneBit>,
    /// A window of the page raster ([`ifpdf_render::Window`]): every plate file and the
    /// composite are the window's size. `None` (the default) — the whole page.
    pub window: Option<ifpdf_render::Window>,
    /// The page moved on the medium by (tx, ty) pt after `/Rotate`, x to the right and y up
    /// ([`ifpdf_render::Options::translate`]): the files keep the size of [`Options::media`].
    /// `None` (the default) — the page in place.
    pub translate: Option<[f64; 2]>,
    /// Which filter the images go through ([`ifpdf_render::Options::image_filter`]): passed to the
    /// render unchanged. The default — as the file asks.
    pub image_filter: ifpdf_render::ImageFilter,
    /// The places (stream, byte offset) of operands that page content leaves at its end, before an
    /// operator the caller appended: the `pdf.content` line on them as extra operands of that
    /// operator is no fault of the file and is left out. Empty (the default) — every line.
    ///
    pub leftover: std::collections::BTreeSet<(ObjId, usize)>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            pages: None,
            ppi: 300,
            resolution: None,
            media: Media::Page,
            page_box: BoxKind::Media,
            bits: Bits::Eight,
            format: Format::Tiff,
            quality: 90,
            composite: true,
            prefix: "p".to_string(),
            annotations: AnnotationChoice::Print,
            layers: LayerChoice::Document,
            draft: false,
            viewer_appearances: true,
            bpc: ifpdf_render::Options::default().bpc,
            keep_black: ifpdf_render::KeepBlack::OFF,
            unavailable: Vec::new(),
            profiles: ifpdf_render::Profiles::default(),
            compression: Compression::Lzw,
            plates: true,
            composite_format: CompositeFormat::Tiff,
            icc: false,
            downscale: 1,
            keys: ifpdf_render::Keys::default(),
            device_link: None,
            onebit: None,
            leftover: std::collections::BTreeSet::new(),
            window: None,
            translate: None,
            image_filter: ifpdf_render::ImageFilter::default(),
        }
    }
}

fn options_error(text: impl Into<String>) -> Error {
    Error::new("separate.ticket", text)
}

fn page_error(text: impl Into<String>) -> Error {
    Error::new("separate.page", text)
}

impl Options {
    /// The resolution per axis (rx, ry): `resolution` or `ppi` on both axes.
    pub fn axes(&self) -> [f64; 2] {
        match self.resolution {
            Some(pair) => pair,
            None => [f64::from(self.ppi); 2],
        }
    }

    /// A check without a document: everything except the page numbers past the limit.
    pub fn check(&self) -> Result<(), Error> {
        let [rx, ry] = self.axes();
        if ![rx, ry].iter().all(|r| (1.0..=65_535.0).contains(r)) {
            return Err(options_error(if rx == ry {
                format!("ppi {rx} is outside 1…65 535")
            } else {
                format!("resolution {rx} × {ry} is outside 1…65 535")
            }));
        }
        let n = self.downscale;
        if !(1..=DOWNSCALE_MAX).contains(&n) {
            return Err(options_error(format!(
                "downscale {n} is outside 1…{DOWNSCALE_MAX}"
            )));
        }
        if [rx, ry].iter().any(|r| r / f64::from(n) < 1.0) {
            return Err(options_error(format!(
                "downscale {n}: resolution {rx} × {ry} divided by {n} is below 1"
            )));
        }
        // A window equals the crop of its page; the downscale means blocks and error diffusion
        // carries error from pixels outside the window, so neither can.
        if let Some(window) = &self.window {
            if n > 1 {
                return Err(options_error(format!(
                    "window {window:?}: not with downscale {n}"
                )));
            }
            if self.onebit.is_some() {
                return Err(options_error(format!(
                    "window {window:?}: not with a 1-bit output"
                )));
            }
        }
        if self.format == Format::Jpeg && self.bits == Bits::Sixteen {
            return Err(options_error("JPEG is 8 bits only, but bits is 16"));
        }
        let jpeg_composite = self.composite && self.composite_format == CompositeFormat::Jpeg;
        if (self.format == Format::Jpeg || jpeg_composite) && !(1..=100).contains(&self.quality) {
            return Err(options_error(format!(
                "jpeg_quality {} is outside 1…100",
                self.quality
            )));
        }
        if self.format == Format::Psd {
            if !self.plates || self.composite {
                return Err(options_error(
                    "PSD is a plate channel file: plates: true and composite: false are required",
                ));
            }
            if self.compression != Compression::None {
                return Err(options_error(
                    "PSD has no compression: compression is None only",
                ));
            }
        }
        if self.bits == Bits::Sixteen
            && self.composite
            && (self.plates || self.composite_format != CompositeFormat::Tiff)
        {
            return Err(options_error(
                "a 16-bit composite is TIFF only and without plates (plates: false); otherwise the composite is 8 bits only",
            ));
        }
        if !self.plates && !self.composite {
            return Err(options_error(
                "nothing to write: no plates and no composite",
            ));
        }
        match &self.onebit {
            None => {}
            Some(_) if self.format != Format::Tiff || self.bits != Bits::Eight => {
                return Err(options_error("1-bit output is 8-bit TIFF only"));
            }
            Some(OneBit::Plates { screens, .. }) => {
                if !self.plates || self.composite || n != 1 {
                    return Err(options_error(
                        "1-bit plates: plates: true, composite: false and downscale 1 are required",
                    ));
                }
                if screens.axes() != [rx, ry] {
                    return Err(options_error(format!(
                        "1-bit plates: screens of {:?} ppi, resolution {rx} × {ry}",
                        screens.axes()
                    )));
                }
            }
            Some(OneBit::Composite { compression, .. }) => {
                if self.plates || !self.composite || self.composite_format != CompositeFormat::Tiff
                {
                    return Err(options_error(
                        "1-bit composite: plates: false and a TIFF composite are required",
                    ));
                }
                if matches!(
                    compression,
                    OneBitCompression::G3 | OneBitCompression::G4 | OneBitCompression::Mh
                ) {
                    return Err(options_error(
                        "CCITT compression is defined for bilevel images (TIFF 6.0 §10, §11), not for a CMYK composite",
                    ));
                }
            }
        }
        if let Some(bytes) = &self.device_link {
            crate::link::open(bytes)?;
        }
        check_prefix(&self.prefix)?;
        if let Some(pages) = &self.pages {
            check_pages(pages, None)?;
        }
        Ok(())
    }
}

/// `prefix`: 1…64 bytes; it and `<P>1`…`<P>9` pass the file name check
/// (`ifpdf_host::check_output_name`; `<P>1`…`<P>9` catch `COM` and `LPT`: the composite `COM1.tif`
/// is reserved).
pub fn check_prefix(prefix: &str) -> Result<(), Error> {
    if prefix.is_empty() {
        return Err(options_error("prefix is empty"));
    }
    if prefix.len() > PREFIX_MAX_BYTES {
        return Err(options_error(format!(
            "prefix is longer than {PREFIX_MAX_BYTES} bytes: {}",
            prefix.len()
        )));
    }
    let mut names = vec![prefix.to_string()];
    names.extend((1..=9).map(|digit| format!("{prefix}{digit}")));
    for name in names {
        if let Err(error) = check_output_name(&name) {
            return Err(options_error(format!("prefix {prefix:?}: {}", error.text)));
        }
    }
    Ok(())
}

/// The page numbers: not empty, from 1, without repeats, not above `count` if it is known.
pub fn check_pages(pages: &[u32], count: Option<usize>) -> Result<(), Error> {
    if pages.is_empty() {
        return Err(page_error("page list is empty"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for &page in pages {
        if page == 0 {
            return Err(page_error("pages are numbered from 1, but 0 was given"));
        }
        if !seen.insert(page) {
            return Err(page_error(format!("page {page} is repeated")));
        }
        if let Some(count) = count
            && usize::try_from(page).map_or(true, |page| page > count)
        {
            return Err(page_error(format!(
                "no page {page}: the document has {count}"
            )));
        }
    }
    Ok(())
}
