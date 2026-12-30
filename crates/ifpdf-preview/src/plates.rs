//! The page preview from plates: 8-bit plates are drawn by `ifpdf_render::render` at k × the
//! render's resolution ([`Options::axes`]), the composite and alpha — [`crate::composite`],
//! sRGB — [`crate::srgb`].
//!
//! The preview is a print proof by the recipe profile, not a screen view: spot inks by the
//! equivalent, overprint always, `DeviceGray` 0 — dark grey (R5 item 8).

use std::ops::Range;
use std::sync::Arc;

use ifpdf_model::{Document, Page, Warning};
use ifpdf_render::{
    Bits, ColorLimits, Error, Limits, Missing, Options, Plates, Process, Profiles, Rendered,
    Samples as Plane, geometry, render, render_rows,
};

use crate::composite::{BlockFn, Composed, Composer, GROUP_BYTES, Out, RowBuffers, compose_polled};
use crate::device::Averager;
use crate::image::{Image, Samples};
use crate::onebit::ScreenPage;
use crate::srgb::Link;

/// Smoothing had to be switched off: the raster at k × the render's resolution
/// ([`Options::axes`]) did not pass the limits that grow with the resolution (R6). Memory is not
/// one of them: its refusal is final.
pub const NO_AA: &str = "render.aa";

/// The preview parameters. `render` is the resolution, box, annotations, 'draft', limits and
/// profiles; the bit depth and the 'smooth colour' mask of the preview are its own (8 bits, no
/// mask).
#[derive(Clone, Debug)]
pub struct PreviewOptions {
    pub render: Options,
    /// Smoothing at k × the render's resolution ([`Options::axes`]) with averaging (R6); on by
    /// default.
    pub antialias: bool,
    /// A transparent background: alpha by the share of subpixels with ink (R5 item 6).
    pub transparent: bool,
    /// Every tint over 0 stays over 0 in the raster the picture is averaged from: `false` by
    /// default, when a tint under 1/256 (0.39 %) is 0 there. The page is then drawn in 16 bits, and
    /// each sample is taken to 8 bits once, at the end: 0 stays 0, a sample over 0 is at least 1. So
    /// a faint paint inside groups is seen too, and the means may differ from those of a call without
    /// it, by that lift and by the rules of the 16-bit compositor. On a page with transparency
    /// [`Plates::shared`] may be there, all 0, where the usual call has none.
    ///
    /// Read by [`preview`], [`preview_max_k`], [`preview_plates_max_k`], [`preview_plates_beside`]
    /// and [`crate::spot_colours`], which so share a store. [`proof_image_max_k`],
    /// [`proof_rows_max_k`], [`device_max_k`], [`device_rows_max_k`] and [`screen_page`] set their
    /// own bits, and it is not read. With a process of RGB or gray 16 bits are refused
    /// (`render.options`). It costs the raster of 16 bits: twice the memory of the plates.
    pub keep_faint: bool,
    /// The ICC profile the picture of [`proof_image_max_k`] and [`proof_rows_max_k`] ends in, RGB or
    /// gray by its samples, in place of the `rgb` or `gray` of the set, which then is only the
    /// source of DeviceRGB or DeviceGray. Nothing else reads it.
    #[doc(hidden)]
    pub target: Option<Arc<[u8]>>,
}

impl Default for PreviewOptions {
    fn default() -> Self {
        PreviewOptions {
            render: Options::default(),
            antialias: true,
            transparent: false,
            keep_faint: false,
            target: None,
        }
    }
}

/// The preview of a page at the render's resolution ([`Options::axes`] of `render`).
#[derive(Clone, Debug)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// The actual smoothing factor: 4, 2 or 1 (R6).
    pub k: u8,
    /// The C, M, Y, K composite per pixel (R5 item 2).
    pub cmyk: Vec<u8>,
    /// sRGB R, G, B per pixel (R5 item 3): from `cmyk`, and with a transparent background from the
    /// composite over the painted subpixels ([`crate::Composed::ink`]).
    pub rgb: Vec<u8>,
    /// The alpha of a transparent background (R5 item 6).
    pub alpha: Option<Vec<u8>>,
    /// The render warnings, the repairs of 'draft', `preview.equivalent`, `render.aa`.
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
    /// The records of what the render left out ([`ifpdf_render::Rendered::omitted`]), of the
    /// attempt whose raster this is.
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
}

/// The preview memory beyond the plates on the `w × h` grid, in bytes (R11): the composite and RGB;
/// with a transparent background also the alpha and the composite over the painted subpixels.
pub fn own_memory(w: u32, h: u32, transparent: bool) -> u64 {
    let area = u64::from(w).saturating_mul(u64::from(h));
    area.saturating_mul(4 + 3 + 5 * u64::from(transparent))
}

/// The render limits that grow with the resolution: at a smaller k they may pass (R6) — size,
/// samples, edges, records and work of fills, pieces of strokes, steps of colour functions (the
/// functions per pixel count too). The others — fonts, spot inks, profiles, images and their
/// codecs — do not depend on k: refusal at once. Memory is not here: k does not depend on it,
/// otherwise the output would depend on the machine.
const BY_RESOLUTION: [&str; 10] = [
    "size",
    "pixels",
    "edges",
    "records",
    "work",
    "stroke_segments",
    "stroke_edges",
    "stroke_thin_pixels",
    "stroke_width",
    "function_ops",
];

/// The render limits at `to` ppi from the limits `base` at `from` ppi: every limit that grows
/// with the resolution — in the ratio [`Limits::for_ppi`]`(to)` to [`Limits::for_ppi`]`(from)`;
/// the default limits give exactly `for_ppi(to)`, the caller's — the same factor. The others
/// (memory too) — as in `base`. The colour limits `color` likewise: their `function_ops` in the
/// ratio [`ColorLimits::for_ppi`]`(to)` to `for_ppi(from)`, the rest as in `color`.
///
fn limits_at(base: &Limits, color: &ColorLimits, from: u32, to: u32) -> (Limits, ColorLimits) {
    let (a, b) = (Limits::for_ppi(from), Limits::for_ppi(to));
    let (ca, cb) = (ColorLimits::for_ppi(from), ColorLimits::for_ppi(to));
    let scale = |v: u64, f: u64, t: u64| {
        if f == t || f == 0 {
            v
        } else {
            u64::try_from(u128::from(v) * u128::from(t) / u128::from(f)).unwrap_or(u64::MAX)
        }
    };
    let color = ColorLimits {
        function_ops: scale(color.function_ops, ca.function_ops, cb.function_ops),
        ..*color
    };
    let limits = Limits {
        pixels: scale(base.pixels, a.pixels, b.pixels),
        work: scale(base.work, a.work, b.work),
        records: scale(base.records, a.records, b.records),
        shade_pieces: scale(base.shade_pieces, a.shade_pieces, b.shade_pieces),
        stroke_thin_pixels: scale(
            base.stroke_thin_pixels,
            a.stroke_thin_pixels,
            b.stroke_thin_pixels,
        ),
        ..*base
    };
    (limits, color)
}

/// Whether to repeat the render with a smaller k after this error.
fn by_resolution(error: &Error) -> bool {
    matches!(error, Error::Limit { what, .. } if BY_RESOLUTION.contains(what))
}

/// The limit at which the attempt with this k stopped — for the text [`NO_AA`].
fn stop(k: u8, what: &str, need: u64, limit: u64) -> String {
    format!("k = {k}: {what}: need {need}, limit {limit}")
}

/// The preview of a page (R5, R6, R11).
///
/// k comes from the parameters: 4 with smoothing, otherwise 1; a retry with a smaller k (2, then 1
/// with [`NO_AA`], the text naming the limits at which k = 4 and 2 stopped) happens only after a
/// refusal by a limit that grows with the resolution (the size of the k-raster or the render's
/// [`BY_RESOLUTION`] in the middle of a run). The k-raster is drawn at k × the render's resolution
/// (rx, ry) ([`Options::axes`]: `render.resolution`, else `render.ppi` on both axes). The render
/// limits at k are scaled as [`Limits::for_ppi`] of ⌈max(k·rx, k·ry)⌉ to that of ⌈max(rx, ry)⌉
/// (`limits_at`), the memory is `limits.memory` less the preview memory. Memory is not a choice of
/// k: a preview memory above `limits.memory` or a render memory refusal is an error at any k (with
/// the preview memory). The k-raster is drawn in passes by the memory plan and merged into the
/// preview as it goes: only the preview is whole in memory.
///
pub fn preview(doc: &Document, page: &Page<'_>, o: &PreviewOptions) -> Result<Preview, Error> {
    preview_max_k(doc, page, o, if o.antialias { 4 } else { 1 })
}

/// The preview with the largest k = `max_k`: k from {4, 2, 1}, not above `max_k` (0 counts as 1),
/// with the same fallback as [`preview`], and [`NO_AA`] if k = 1 had to be taken at `max_k` > 1.
/// The field `antialias` is not read: [`preview`] is a call with 4 when it is set, otherwise with 1.
///
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, preview_max_k};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let shown = preview_max_k(&doc, &page, &PreviewOptions::default(), 4)?;
/// println!("{} x {} pixels, k = {}", shown.width, shown.height, shown.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn preview_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
) -> Result<Preview, Error> {
    let base = base_options(o);
    let (rendered, composed, k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| own_memory(w, h, o.transparent),
        |options, k, kh, w, h| streamed(doc, page, options, k, kh, w, h, o.transparent),
    )?;
    Error::cancel_wins(
        &o.render.cancel,
        finish(doc, rendered, composed, k, max_k, o, &stops),
    )
}

/// The print-proof image the command line writes, without a whole-page composite: `Samples::Rgb`
/// is [`Preview::rgb`], `Samples::Rgba` is [`Preview::image`] of a transparent preview,
/// `Samples::Gray` is [`crate::gray_from_composite`] of [`Preview::cmyk`], byte for byte, with
/// the same k, warnings and skips as [`preview_max_k`] with the same arguments. `samples` agrees
/// with `o.transparent` (`Rgba` with it, `Rgb` and `Gray` without), otherwise `render.options`.
///
///
/// Each finished preview row goes into the image at once, so no whole composite, ink composite or
/// sRGB is held: only the image (w·h·channels) and buffers of a few rows. The reserve of the
/// preview's loop over k is still [`own_memory`], as for [`preview_max_k`], so the render takes the
/// same passes and k.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, Samples, proof_image_max_k};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let proof = proof_image_max_k(&doc, &page, &PreviewOptions::default(), 4, Samples::Rgb)?;
/// let png = proof.image.png(72, None)?;
/// println!("{} bytes, k = {}", png.len(), proof.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn proof_image_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    samples: Samples,
) -> Result<DevicePage, Error> {
    let mut image = Collect::default();
    let rows = proof_rows_max_k(doc, page, o, max_k, samples, &mut image)?;
    Ok(rows.page(image.image()))
}

/// The rows of [`proof_image_max_k`]: the same k, warnings and skips, its image's rows handed to
/// `rows` as each finishes, top to bottom, so the image is never held whole. Each attempt at a k
/// starts with [`ImageRows::begin`]; the rows of an earlier attempt are void.
///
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
/// println!("{} bytes, k = {}", png.finish()?.len(), rows.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn proof_rows_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    samples: Samples,
    rows: &mut dyn ImageRows,
) -> Result<PageRows, Error> {
    if (samples == Samples::Rgba) != o.transparent {
        return Err(Error::Options(format!(
            "proof image: samples {samples:?} with a transparent background {}",
            o.transparent
        )));
    }
    let mut base = o.render.clone();
    base.bits = Bits::Eight;
    base.smooth_mask = false;
    // Only the link of the picture reads this set; the plates are made with that of `base`.
    let shown = match &o.target {
        None => o.render.profiles.clone(),
        Some(target) => {
            let set = o.render.profiles.bytes();
            let (gray, rgb) = (Arc::clone(target), Arc::clone(target));
            Profiles::new(gray, rgb, Arc::from(set.cmyk), Arc::from(set.output))
        }
    };
    let (rendered, composed, k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| own_memory(w, h, o.transparent),
        |options, k, kh, w, h| {
            rows.begin(k, w, h, samples)?;
            streamed_rows(
                doc,
                page,
                options,
                (k, kh, w, h),
                samples,
                &shown,
                &mut *rows,
            )
        },
    )?;
    Error::cancel_wins(&o.render.cancel, {
        let Rendered {
            mut warnings,
            repairs,
            skipped,
            omitted,
            repaired,
            noted,
            ..
        } = rendered;
        warnings.extend(repairs);
        warnings.extend(composed);
        if let Some(warning) = no_aa(k, max_k, &stops) {
            warnings.push(warning);
        }
        Ok(PageRows {
            k,
            warnings,
            skipped,
            omitted,
            repaired,
            noted,
        })
    })
}

/// The consumer of a page image's rows: [`proof_rows_max_k`] and [`device_rows_max_k`] hand it the
/// rows as each finishes; [`PngRows`](crate::PngRows) writes them into a PNG file.
///
pub trait ImageRows {
    /// A new attempt at k = `k`: an image of `width × height` pixels of `samples`. The rows of an
    /// earlier attempt are void.
    fn begin(&mut self, k: u8, width: u32, height: u32, samples: Samples) -> Result<(), Error>;

    /// The next row, top to bottom: width × channels bytes.
    fn row(&mut self, row: &[u8]) -> Result<(), Error>;
}

/// What [`proof_rows_max_k`] and [`device_rows_max_k`] return beside the rows: the k, warnings and
/// skips of [`DevicePage`].
#[derive(Clone, Debug)]
pub struct PageRows {
    /// The actual smoothing factor: 4, 2 or 1.
    pub k: u8,
    /// The warnings and repairs of the render, [`NO_AA`].
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
    /// The records of what the render left out ([`ifpdf_render::Rendered::omitted`]), of the
    /// attempt whose raster this is.
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
}

impl PageRows {
    fn page(self, image: Image) -> DevicePage {
        DevicePage {
            image,
            k: self.k,
            warnings: self.warnings,
            skipped: self.skipped,
            omitted: self.omitted,
            repaired: self.repaired,
            noted: self.noted,
        }
    }
}

/// The whole image from the rows (the collecting wrappers [`proof_image_max_k`] and
/// [`device_max_k`]): allocated once per attempt, at its size.
struct Collect {
    image: Image,
}

impl Default for Collect {
    fn default() -> Self {
        Collect {
            image: Image {
                width: 0,
                height: 0,
                samples: Samples::Rgb,
                data: Vec::new(),
            },
        }
    }
}

impl Collect {
    /// The image; rows that never came are 0.
    fn image(mut self) -> Image {
        let size =
            self.image.width as usize * self.image.height as usize * self.image.samples.channels();
        self.image.data.resize(size, 0);
        self.image
    }
}

impl ImageRows for Collect {
    fn begin(&mut self, _k: u8, width: u32, height: u32, samples: Samples) -> Result<(), Error> {
        self.image = Image {
            width,
            height,
            samples,
            data: Vec::new(),
        };
        self.image
            .data
            .reserve_exact(width as usize * height as usize * samples.channels());
        Ok(())
    }

    fn row(&mut self, row: &[u8]) -> Result<(), Error> {
        self.image.data.extend_from_slice(row);
        Ok(())
    }
}

/// The RGB or gray device page at the render's resolution ([`Options::axes`] of `render`): the
/// image in the device space, k, the warnings and skips of the render; also the print-proof image
/// ([`proof_image_max_k`]).
#[derive(Clone, Debug)]
pub struct DevicePage {
    /// `Samples::Rgb`, `Rgba` (transparent background) or `Gray`.
    pub image: Image,
    /// The actual smoothing factor: 4, 2 or 1.
    pub k: u8,
    /// The warnings and repairs of the render, [`NO_AA`].
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
    /// The records of what the render left out ([`ifpdf_render::Rendered::omitted`]), of the
    /// attempt whose raster this is.
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
}

/// The memory of a device page on top of the render, on the grid `w × h`, in bytes: the image
/// w·h·`channels` and the row sums 4·w·(`channels` + 1). The raster line buffer of the
/// averaging, k·w·`channels` bytes per pass (at most 16·w), is not counted: it is small next to
/// the image, and counting it by k would change the cost closure of `by_k` shared with the
/// preview.
pub fn device_memory(w: u32, h: u32, channels: usize) -> u64 {
    let channels = channels as u64;
    u64::from(w)
        .saturating_mul(u64::from(h))
        .saturating_mul(channels)
        .saturating_add(
            4u64.saturating_mul(u64::from(w))
                .saturating_mul(channels + 1),
        )
}

/// The RGB or gray device page with the largest k = `max_k`: the choice of k, the limits at k ×
/// the render's resolution, the fall-back 4 → 2 → 1 with [`NO_AA`] and the refusal by memory go
/// by the same loop as in [`preview_max_k`]; the k-raster (k × the render's resolution) is drawn
/// as a stream and averaged along the way in the device space ([`crate::device`]).
/// `render.process` is `Rgb` or `Gray`; `transparent` is the alpha (`render.alpha`), only with
/// `Rgb`; otherwise `render.options`. The field `antialias` is not read.
///
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, device_max_k};
/// use ifpdf_render::Process;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let mut options = PreviewOptions::default();
/// options.render.process = Process::Rgb;
/// let device = device_max_k(&doc, &page, &options, 4)?;
/// println!("{} x {} pixels, k = {}", device.image.width, device.image.height, device.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn device_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
) -> Result<DevicePage, Error> {
    let mut image = Collect::default();
    let rows = device_rows_max_k(doc, page, o, max_k, &mut image)?;
    Ok(rows.page(image.image()))
}

/// The rows of [`device_max_k`]: the same k, warnings and skips, its image's rows handed to `rows`
/// as each finishes, top to bottom, so the image is never held whole. Each attempt at a k starts
/// with [`ImageRows::begin`]; the rows of an earlier attempt are void.
///
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PngRows, PreviewOptions, device_rows_max_k};
/// use ifpdf_render::Process;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let mut options = PreviewOptions::default();
/// options.render.process = Process::Rgb;
/// let mut png = PngRows::new(72, None);
/// let rows = device_rows_max_k(&doc, &page, &options, 4, &mut png)?;
/// println!("{} bytes, k = {}", png.finish()?.len(), rows.k);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn device_rows_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    rows: &mut dyn ImageRows,
) -> Result<PageRows, Error> {
    let samples = match (o.render.process, o.transparent) {
        (Process::Rgb, false) => Samples::Rgb,
        (Process::Rgb, true) => Samples::Rgba,
        (Process::Gray, false) => Samples::Gray,
        (Process::Gray, true) => {
            return Err(Error::Options(
                "device page: a transparent background is only for process Rgb, got Gray".into(),
            ));
        }
        (Process::Cmyk, _) => {
            return Err(Error::Options(
                "device page: process must be Rgb or Gray, got Cmyk".into(),
            ));
        }
    };
    let mut base = o.render.clone();
    base.bits = Bits::Eight;
    base.smooth_mask = false;
    base.alpha = o.transparent;
    let (rendered, (), k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| device_memory(w, h, samples.channels()),
        |options, k, kh, w, h| {
            rows.begin(k, w, h, samples)?;
            let mut averager = Averager::new(k, kh, w, h, samples);
            let rendered = {
                let out = &mut *rows;
                let mut sink = |y0: u32, plates: Plates| averager.feed(y0, &plates, &mut *out);
                render_rows(doc, page, options, &mut sink)?
            };
            averager.finish(&mut *rows)?;
            Ok((rendered, ()))
        },
    )?;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        omitted,
        repaired,
        noted,
        ..
    } = rendered;
    warnings.extend(repairs);
    if let Some(warning) = no_aa(k, max_k, &stops) {
        warnings.push(warning);
    }
    Error::cancel_wins(
        &o.render.cancel,
        Ok(PageRows {
            k,
            warnings,
            skipped,
            omitted,
            repaired,
            noted,
        }),
    )
}

/// The screen input of `pbmraw` and `pngmono`: the gray device page at the render's resolution
/// ([`Options::axes`] of `render`), rendered at k = 1 (the screened devices never anti-alias) with
/// [`Bits::Sixteen`] and `screen` (`ifpdf_render::Options::screen`); per pixel the value `w` the
/// default screen takes, 65535 is white (`Options::screen` says which paint gives which value). A
/// page the render composes for gs comes back with 8-bit samples; they are widened by 257. The
/// limits and refusals are those of [`device_max_k`] at `max_k` 1; its own memory is 2 bytes per
/// pixel. `render.process` is `Gray` and `transparent` is off, otherwise `render.options`. The
/// fields `antialias`, `render.bits` and `render.screen` are not read; a window is
/// `render.options`.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, Screen, ScreenInk, screen_page};
/// use ifpdf_render::Process;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let mut options = PreviewOptions::default();
/// options.render.process = Process::Gray;
/// let page = screen_page(&doc, &page, &options)?;
/// let ppi = f64::from(options.render.ppi);
/// let screen = Screen::new(ppi, ppi, ScreenInk::Gray)?;
/// let one = page.halftone(&screen)?;
/// println!("{} x {} pixels", one.width, one.height);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn screen_page(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
) -> Result<ScreenPage, Error> {
    // The screen phase of a window is out of scope.
    if let Some(window) = o.render.window {
        return Err(Error::Options(format!(
            "screen page: not with a window, got {window:?}"
        )));
    }
    if o.render.process != Process::Gray || o.transparent {
        return Err(Error::Options(format!(
            "screen page: process must be Gray without a transparent background, got {:?}{}",
            o.render.process,
            if o.transparent { " with one" } else { "" }
        )));
    }
    let mut base = o.render.clone();
    base.bits = Bits::Sixteen;
    base.screen = true;
    base.smooth_mask = false;
    base.alpha = false;
    let (rendered, (width, height, data), _, _) = by_k(
        doc,
        page,
        &base,
        1,
        |w, h| u64::from(w).saturating_mul(u64::from(h)).saturating_mul(2),
        |options, _, _, width, height| {
            let (w, h) = (width as usize, height as usize);
            let mut data = vec![u16::MAX; w.saturating_mul(h)];
            let mut sink = |y0: u32, rows: Plates| {
                let Some(plane) = rows.planes.first() else {
                    return Err(Error::Options("screen page: no gray plane".into()));
                };
                let width = rows.width as usize;
                for j in 0..rows.height as usize {
                    let y = y0 as usize + j;
                    let Some(dst) = data.get_mut(y * w..(y + 1) * w) else {
                        break;
                    };
                    match &plane.samples {
                        Plane::U8(v) => {
                            let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                            for (d, &s) in dst.iter_mut().zip(src) {
                                *d = 257 * u16::from(s);
                            }
                        }
                        Plane::U16(v) => {
                            let src = v.get(j * width..(j + 1) * width).unwrap_or_default();
                            for (d, &s) in dst.iter_mut().zip(src) {
                                *d = s;
                            }
                        }
                    }
                }
                Ok(())
            };
            let rendered = render_rows(doc, page, options, &mut sink)?;
            Ok((rendered, (width, height, data)))
        },
    )?;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        omitted,
        repaired,
        noted,
        ..
    } = rendered;
    warnings.extend(repairs);
    Error::cancel_wins(
        &o.render.cancel,
        Ok(ScreenPage {
            width,
            height,
            data,
            warnings,
            skipped,
            omitted,
            repaired,
            noted,
        }),
    )
}

/// The loop over k — one for the preview and the device page: k from {4, 2, 1}, not more than
/// `max_k` (0 — as 1); the geometry at the render's resolution (rx, ry) ([`Options::axes`]; its
/// refusal — as with the render: after the census); memory `own(w, h)` beyond the render larger
/// than `limits.memory` — the refusal `memory` before the render at any k; `draw(options at k ×
/// (rx, ry), k, height of the k-raster, w, h)` — a streaming render with its own row sink. A repeat
/// with a smaller k — only after a refusal by a limit that grows with the resolution
/// ([`BY_RESOLUTION`]); the result also holds the limits at which k > 1 stopped (the text
/// [`NO_AA`]).
#[allow(clippy::type_complexity)]
fn by_k<T>(
    doc: &Document,
    page: &Page<'_>,
    base: &Options,
    max_k: u8,
    own: impl Fn(u32, u32) -> u64,
    draw: impl FnMut(&Options, u8, u32, u32, u32) -> Result<(Rendered, T), Error>,
) -> Result<(Rendered, T, u8, Vec<String>), Error> {
    // The rule "cancel wins" for the entry functions that draw through here.
    Error::cancel_wins(&base.cancel, by_k_tries(doc, page, base, max_k, own, draw))
}

/// The attempts of [`by_k`]; a cancelled attempt is never retried at a smaller k.
fn by_k_tries<T>(
    doc: &Document,
    page: &Page<'_>,
    base: &Options,
    max_k: u8,
    own: impl Fn(u32, u32) -> u64,
    mut draw: impl FnMut(&Options, u8, u32, u32, u32) -> Result<(Rendered, T), Error>,
) -> Result<(Rendered, T, u8, Vec<String>), Error> {
    // The geometry at the render's resolution. Its refusal — as with the render: after the census
    // (what is not ready — as a list).
    let size = match geometry(page, base) {
        Ok(read) => read.value,
        Err(error) => {
            return match render(doc, page, base) {
                Err(rendered) => Err(rendered),
                Ok(_) => Err(error),
            };
        }
    };
    // A window: the output grid is the window's.
    let (w, h) = match base.window {
        Some(window) => (window.width, window.height),
        None => (size.width, size.height),
    };
    let extra = own(w, h);
    let memory = base.limits.memory;
    let ks = [4u8, 2, 1].into_iter().filter(|&k| k <= max_k.max(1));
    // Where the attempts with k > 1 stopped.
    let mut stops = Vec::new();
    for k in ks {
        let last = k == 1;
        let mut options = base.clone();
        // Only a picture asked at k 1 is a rough one; one asked at a larger k that falls back to
        // k 1 is the exact one.
        options.rough_window &= max_k <= 1;
        // The raster is averaged by k, so one pixel of the picture is k times as many of its pixels.
        // Above what the render takes, this k stops; at k 1 the caller's value goes on as it is and
        // the render refuses a wrong one.
        options.output_pixel = base.output_pixel.saturating_mul(k);
        if k > 1 && options.output_pixel > 16 {
            stops.push(format!("k = {k}: output_pixel × k exceeds 16"));
            continue;
        }
        match base.resolution {
            // The render takes its resolution from `resolution` and ignores `ppi`: the k-attempt
            // scales both axes by k, and its limits follow ⌈max(rx, ry)⌉.
            Some([rx, ry]) if k > 1 => {
                let (kx, ky) = (rx * f64::from(k), ry * f64::from(k));
                let (from, to) = (rx.max(ry).ceil(), kx.max(ky).ceil());
                if !(kx.is_finite() && ky.is_finite()) || to > f64::from(u32::MAX) {
                    stops.push(format!("k = {k}: the resolution × k exceeds 2³²"));
                    continue;
                }
                options.resolution = Some([kx, ky]);
                // `from` ≤ `to` ≤ 2³² − 1 and the base axes are at least 1 (checked by the
                // geometry above), so both casts are exact.
                (options.limits, options.color) =
                    limits_at(&base.limits, &base.color, from as u32, to as u32);
            }
            Some(_) => {}
            None => {
                let Some(ppi) = base.ppi.checked_mul(u32::from(k)) else {
                    stops.push(format!("k = {k}: ppi × k exceeds 2³²"));
                    continue;
                };
                options.ppi = ppi;
                if k > 1 {
                    (options.limits, options.color) =
                        limits_at(&base.limits, &base.color, base.ppi, ppi);
                }
            }
        }
        // At k = 1 the k-raster is the page raster (its height, not a window's).
        let kh = if last {
            size.height
        } else {
            match geometry(page, &options) {
                Ok(read) => read.value.height,
                Err(Error::Limit { what, need, limit }) => {
                    stops.push(stop(k, what, need, limit));
                    continue;
                }
                Err(error) => {
                    stops.push(format!("k = {k}: {error}"));
                    continue;
                }
            }
        };
        // A window: the k-raster window (k·x, k·y + d, k·w, k·h) with the page's d = H_k − k·H,
        // averaged with shift 0; past the k-raster it is paper.
        let kh = match base.window {
            Some(window) => {
                let d = crate::composite::shift(kh, k, size.height);
                let k64 = i64::from(k);
                let side = |v: u32| u32::try_from(u64::from(v) * u64::from(k)).ok();
                let at = |v: i64| i32::try_from(v).ok();
                match (
                    at(i64::from(window.x) * k64),
                    at(i64::from(window.y) * k64 + d),
                    side(window.width),
                    side(window.height),
                ) {
                    (Some(x), Some(y), Some(width), Some(height)) => {
                        options.window = Some(ifpdf_render::Window {
                            x,
                            y,
                            width,
                            height,
                        });
                        height
                    }
                    _ => {
                        stops.push(format!("k = {k}: the k-raster window {window:?} × {k}"));
                        continue;
                    }
                }
            }
            None => kh,
        };
        // The k-raster — by render passes by the memory plan: only the result is in memory
        // whole; if its memory is not there — a refusal before the render at any k.
        //
        if extra > memory {
            return Err(Error::Limit {
                what: "memory",
                need: extra,
                limit: memory,
            });
        }
        options.limits.memory = memory - extra;
        match draw(&options, k, kh, w, h) {
            Ok((rendered, out)) => return Ok((rendered, out, k, stops)),
            // A k-raster window past the render's side range falls back as a k-raster would.
            Err(Error::Options(text)) if !last && base.window.is_some() => {
                stops.push(format!("k = {k}: {text}"));
                continue;
            }
            Err(error) if !last && by_resolution(&error) && !base.cancel.is_cancelled() => {
                if let Error::Limit { what, need, limit } = error {
                    stops.push(stop(k, what, need, limit));
                }
                continue;
            }
            Err(Error::Limit {
                what: "memory",
                need,
                limit,
            }) => {
                return Err(Error::Limit {
                    what: "memory",
                    need: need.saturating_add(extra),
                    limit: limit.saturating_add(extra),
                });
            }
            Err(error) => return Err(error),
        }
    }
    // k = 1 is always tried last and returns.
    Err(Error::Limit {
        what: "memory",
        need: extra,
        limit: memory,
    })
}

/// The warning [`NO_AA`], if k = 1 had to be taken at `max_k` > 1.
fn no_aa(k: u8, max_k: u8, stops: &[String]) -> Option<Warning> {
    (max_k > 1 && k == 1).then(|| Warning {
        code: NO_AA,
        text: format!(
            "smoothing is off: the k × ppi raster does not fit the limits ({})",
            stops.join("; ")
        ),
        object: None,
        offset: None,
    })
}

/// The render at k × the render's resolution as a stream: the rows of the passes are combined
/// into the preview as they go ([`Composer`]); `kh` — the height of the k-raster.
///
#[allow(clippy::too_many_arguments)]
fn streamed(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    k: u8,
    kh: u32,
    w: u32,
    h: u32,
    alpha: bool,
) -> Result<(Rendered, Composed), Error> {
    let mut composer: Option<Composer> = None;
    let mut sink = |y0: u32, rows: Plates| {
        let rows = narrowed(rows);
        composer
            .get_or_insert_with(|| {
                Composer::new(&rows, kh, k, w, h, alpha).with_cancel(options.cancel.clone())
            })
            .feed(y0, rows);
        Ok(())
    };
    let mut rendered = render_rows(doc, page, options, &mut sink)?;
    rendered.plates = narrowed(rendered.plates);
    let composed = match composer {
        Some(composer) => composer.finish(),
        None => compose_polled(&rendered.plates, k, w, h, alpha, &options.cancel),
    };
    Ok((rendered, composed))
}

/// The image rows of [`proof_rows_max_k`] (P2): each finished preview row is converted at once, by
/// the link and in the pieces of the whole-page path ([`finish`], the command line's `pixels`):
/// RGB and RGBA by rows of w pixels, gray by pieces of [`crate::srgb::CHUNK`] pixels of the whole
/// image; each converted image row goes to the consumer. Held: one row of the composite, ink
/// composite, alpha, RGB and the image, and for gray the composite not yet converted, 4·(w + 4096)
/// bytes, and the gray pixels not yet handed out, 2·w + 4096 bytes, both allocated once.
///
struct ProofRows<'r> {
    w: usize,
    samples: Samples,
    /// The link (sRGB, or gray for `Samples::Gray`); its error, or the first conversion or
    /// consumer error, is returned once the render ends.
    link: Result<Link, Error>,
    cmyk: Vec<u8>,
    ink: Vec<u8>,
    alpha: Vec<u8>,
    rgb: Vec<u8>,
    /// Gray: the composite not yet converted (less than one piece between rows, one row more within
    /// [`ProofRows::convert`]; its capacity is set once, so it never grows).
    pending: Vec<u8>,
    /// The image row (RGB, RGBA), or the gray pixels converted and not yet handed out.
    line: Vec<u8>,
    out: &'r mut dyn ImageRows,
}

impl<'r> ProofRows<'r> {
    fn new(
        w: u32,
        samples: Samples,
        profiles: &ifpdf_render::Profiles,
        out: &'r mut dyn ImageRows,
    ) -> ProofRows<'r> {
        let w = w as usize;
        let alpha = samples == Samples::Rgba;
        let gray = samples == Samples::Gray;
        let (link, rgb) = match samples {
            Samples::Gray => (Link::gray(profiles), 0),
            Samples::Rgb => (Link::new(profiles), 0),
            Samples::Rgba => (Link::new(profiles), 3 * w),
        };
        let piece = crate::srgb::CHUNK;
        ProofRows {
            w,
            samples,
            link,
            cmyk: vec![0u8; 4 * w],
            ink: vec![0u8; if alpha { 4 * w } else { 0 }],
            alpha: vec![0u8; if alpha { w } else { 0 }],
            rgb: vec![0u8; rgb],
            pending: Vec::with_capacity(if gray { 4 * (w + piece) } else { 0 }),
            line: if gray {
                Vec::with_capacity(2 * w + piece)
            } else {
                vec![0u8; w * samples.channels()]
            },
            out,
        }
    }

    fn convert(&mut self) -> Result<(), Error> {
        let link = self.link.as_ref().map_err(Clone::clone)?;
        let w = self.w;
        let row = w.max(1);
        match self.samples {
            Samples::Rgb => {
                link.apply(&self.cmyk, &mut self.line, row)?;
                self.out.row(&self.line)
            }
            Samples::Rgba => {
                link.apply(&self.ink, &mut self.rgb, row)?;
                for ((px, rgb), &a) in self
                    .line
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(self.rgb.as_chunks::<3>().0)
                    .zip(&self.alpha)
                {
                    *px = [rgb[0], rgb[1], rgb[2], a];
                }
                self.out.row(&self.line)
            }
            Samples::Gray => {
                self.pending.extend_from_slice(&self.cmyk);
                let piece = crate::srgb::CHUNK;
                let whole = self.pending.len() / (4 * piece) * piece;
                self.gray(whole)
            }
        }
    }

    /// Gray: the first `pixels` of the pending composite converted in pieces, and the whole rows
    /// among the converted pixels handed out.
    fn gray(&mut self, pixels: usize) -> Result<(), Error> {
        let link = self.link.as_ref().map_err(Clone::clone)?;
        let at = self.line.len();
        self.line.resize(at + pixels, 0);
        link.apply(
            self.pending.get(..4 * pixels).unwrap_or_default(),
            self.line.get_mut(at..).unwrap_or_default(),
            crate::srgb::CHUNK,
        )?;
        self.pending.drain(..4 * pixels);
        let w = self.w.max(1);
        let rows = self.line.len() / w;
        for row in self.line.chunks_exact(w).take(rows) {
            self.out.row(row)?;
        }
        self.line.drain(..rows * w);
        Ok(())
    }

    /// The end once the last row is in: the rest of the gray pieces, or the first error.
    fn finish(mut self) -> Result<(), Error> {
        self.link.as_ref().map_err(Clone::clone)?;
        if self.samples == Samples::Gray && !self.pending.is_empty() {
            self.gray(self.pending.len() / 4)?;
        }
        Ok(())
    }
}

impl Out for ProofRows<'_> {
    fn row(&mut self, _i: usize) -> RowBuffers<'_> {
        let alpha = self.samples == Samples::Rgba;
        (
            Some(&mut self.cmyk),
            alpha.then_some(&mut self.ink[..]),
            alpha.then_some(&mut self.alpha[..]),
        )
    }

    fn done(&mut self, _i: usize) {
        if self.link.is_ok()
            && let Err(error) = self.convert()
        {
            self.link = Err(error);
        }
    }
}

/// The render at k × the render's resolution as a stream into the proof image's rows (P2): as
/// [`streamed`], the rows of the passes go through the [`Composer`] straight into [`ProofRows`]
/// and on to `rows`; the [`crate::NO_EQUIVALENT`] warnings.
fn streamed_rows(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    (k, kh, w, h): (u8, u32, u32, u32),
    samples: Samples,
    profiles: &ifpdf_render::Profiles,
    rows: &mut dyn ImageRows,
) -> Result<(Rendered, Vec<Warning>), Error> {
    let alpha = samples == Samples::Rgba;
    let mut target = Some(rows);
    let mut composer: Option<Composer<ProofRows<'_>>> = None;
    let mut sink = |y0: u32, plates: Plates| {
        if composer.is_none()
            && let Some(out) = target.take()
        {
            let out = ProofRows::new(w, samples, profiles, out);
            composer = Some(
                Composer::with_out(&plates, kh, k, w, h, alpha, out)
                    .with_cancel(options.cancel.clone()),
            );
        }
        if let Some(composer) = composer.as_mut() {
            composer.feed(y0, plates);
        }
        Ok(())
    };
    let rendered = render_rows(doc, page, options, &mut sink)?;
    let composer = match (composer, target) {
        (Some(composer), _) => composer,
        (None, Some(out)) => {
            let plates = &rendered.plates;
            let out = ProofRows::new(w, samples, profiles, out);
            let mut composer = Composer::with_out(plates, plates.height, k, w, h, alpha, out)
                .with_cancel(options.cancel.clone());
            composer.rows(plates, 0);
            composer
        }
        (None, None) => return Ok((rendered, Vec::new())),
    };
    let (out, warnings) = composer.into_out();
    out.finish()?;
    Ok((rendered, warnings))
}

/// The rows of the preview's sRGB conversion between two cancel polls.
const SRGB_BAND: usize = 64;

fn finish(
    doc: &Document,
    rendered: Rendered,
    composed: Composed,
    k: u8,
    max_k: u8,
    o: &PreviewOptions,
    stops: &[String],
) -> Result<Preview, Error> {
    let w = composed.width;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        omitted,
        repaired,
        noted,
        ..
    } = rendered;
    warnings.extend(repairs);
    warnings.extend(composed.warnings);
    if let Some(warning) = no_aa(k, max_k, stops) {
        warnings.push(warning);
    }
    let mut rgb = vec![0u8; 3 * composed.cmyk.len() / 4];
    // By rows (R5 item 3); a transparent background — the ink colour without paper (S2).
    let source = composed.ink.as_deref().unwrap_or(&composed.cmyk);
    // Through the store of `render.kept`.
    let link = Link::kept(doc, &o.render)?;
    let row = (w as usize).max(1);
    // In bands of `SRGB_BAND` rows with a cancel poll before each; the transform still gets
    // pieces of one row, so the bytes do not depend on the band.
    for (src, dst) in source
        .chunks(4 * row * SRGB_BAND)
        .zip(rgb.chunks_mut(3 * row * SRGB_BAND))
    {
        if o.render.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        link.apply(src, dst, row)?;
    }
    Ok(Preview {
        width: composed.width,
        height: composed.height,
        k,
        cmyk: composed.cmyk,
        rgb,
        alpha: composed.alpha,
        warnings,
        skipped,
        omitted,
        repaired,
        noted,
    })
}

/// The render options of the preview's loop over k: `o.render` with 8 bits, or 16 where a faint tint
/// is kept ([`PreviewOptions::keep_faint`]), and no 'smooth colour' mask (the preview's own).
pub(crate) fn base_options(o: &PreviewOptions) -> Options {
    let mut base = o.render.clone();
    base.bits = match o.keep_faint {
        true => Bits::Sixteen,
        false => Bits::Eight,
    };
    base.smooth_mask = false;
    base
}

/// Plates of 16 bits as the composer takes them: 0 stays 0, any other sample is at least 1
/// ([`PreviewOptions::keep_faint`]). Plates of 8 bits as they are.
fn narrowed(mut plates: Plates) -> Plates {
    if plates.bits == Bits::Eight {
        return plates;
    }
    plates.bits = Bits::Eight;
    let planes = plates.planes.iter_mut().map(|plane| &mut plane.samples);
    for samples in planes.chain(&mut plates.shared) {
        if let Plane::U16(wide) = samples {
            let byte = |&v: &u16| (v >> 8).max(u16::from(v != 0)) as u8;
            *samples = Plane::U8(wide.iter().map(byte).collect());
        }
    }
    plates
}

/// The averaged plates of a page ([`preview_plates_max_k`]): the preview's plates on its
/// output grid, before the composite.
#[derive(Clone, Debug)]
pub struct PreviewPlates {
    /// The plates on the output grid of [`preview_max_k`] (the window's, or the page's), 8 bits:
    /// the render's named planes in its order with their names and equivalents, and its shared
    /// buffer if it has one, each averaged over k × k blocks as the composite averages them;
    /// `capacity` and `free` are the render's. Rows no raster row reaches are paper (0).
    pub plates: Plates,
    /// What the functions of [`preview_plates_beside`] made of the same blocks: one set of plates
    /// for each, in the order given, with the names, equivalents, `capacity`, `free` and shared
    /// buffer of `plates`. Empty without functions.
    pub beside: Vec<Plates>,
    /// The actual smoothing factor: 4, 2 or 1 (R6).
    pub k: u8,
    /// The render warnings, the repairs of 'draft', `render.aa`: the list of [`preview_max_k`]
    /// without its `preview.equivalent` entries, which [`crate::compose`] of the shown plates
    /// gives.
    pub warnings: Vec<Warning>,
    /// What was skipped in 'draft'.
    pub skipped: Vec<Missing>,
    /// The records of what the render left out ([`ifpdf_render::Rendered::omitted`]), of the
    /// attempt whose raster this is.
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
    /// What of the plates and of their equivalents depends on the output profile, and the CMYK
    /// profiles of the page, of the same render ([`ifpdf_render::Rendered::output_dependence`]).
    pub output_dependence: ifpdf_render::OutputDependence,
}

/// The averaged plates of the preview with the largest k = `max_k`: the plates that
/// [`preview_max_k`] merges into its composite, on its output grid, with the same loop over k (4
/// → 2 → 1), limits at k, window, cancel and fall-back with [`NO_AA`]. A viewer that shows a
/// subset of inks keeps them and recomposes on every ink change without a new render.
///
/// - **The relation.** At the same k (see the memory below) and with the same arguments,
///   [`crate::compose`]`(&plates, 1, width, height, false).cmyk` is [`Preview::cmyk`] of
///   [`preview_max_k`], and [`crate::SrgbLink::convert`] of it is [`Preview::rgb`] when
///   `transparent` is off.
/// - **Warnings.** The render warnings, the repairs, then [`NO_AA`]. The [`crate::NO_EQUIVALENT`]
///   warnings concern the composite: they come from [`crate::compose`] of the plates shown, so a
///   hidden plate without an equivalent raises none.
/// - **Memory.** The result is reserved before the render at its bound, (4 +
///   `render.color.spots`) · w · h bytes on the w × h output grid: above `limits.memory` it is the
///   `memory` refusal, as with the preview. The render gets the rest, so it may take more passes
///   than for [`preview_max_k`], and on a page near a limit summed over passes fall back one k
///   earlier: [`PreviewPlates::k`] gives the k taken.
/// - **Options.** `antialias` is not read, as with [`preview_max_k`]; nor is `transparent`, since
///   the plates do not depend on it. `render.kept` is honoured by the render.
/// - **Sample values.** With [`ifpdf_render::ImageFilter::Off`] in `render.image_filter` a pixel
///   of an image takes one sample only at `max_k` 1: above it the k × k average mixes two samples
///   on a sample edge.
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{PreviewOptions, SrgbLink, compose, preview_plates_max_k};
/// use ifpdf_render::Plates;
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let o = PreviewOptions::default();
/// let all = preview_plates_max_k(&doc, &page, &o, 4)?;
/// // Show Cyan and Black only.
/// let mut shown: Plates = all.plates.clone();
/// shown
///     .planes
///     .retain(|plane| [&b"Cyan"[..], b"Black"].contains(&plane.name.as_bytes()));
/// let (w, h) = (shown.width, shown.height);
/// let composite = compose(&shown, 1, w, h, false);
/// let rgb = SrgbLink::new(&o.render.profiles)?.convert(&composite.cmyk)?;
/// println!("{w} x {h} pixels, k = {}, {} bytes", all.k, rgb.len());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn preview_plates_max_k(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
) -> Result<PreviewPlates, Error> {
    preview_plates_beside(doc, page, o, max_k, &[])
}

/// [`preview_plates_max_k`] that also lends the samples of every block to the functions `beside`
/// and keeps what they make of them: [`PreviewPlates::beside`] has one set of plates for each
/// function, in the order given. The mean takes the k × k samples of a pixel to one value; a
/// function takes what else a viewer wants of them, the greatest or the mean through a curve.
///
/// - **What a function gets.** One call is one row of output pixels of one plane ([`crate::BlockRow`]) and
///   the row of the answer, a byte a pixel, all 0. It is called for the shared buffer of free
///   places too, with no ink.
/// - **The mean** is that of [`preview_plates_max_k`]: the same bytes at the same k. With no
///   function this is that call.
/// - **Purity.** Up to `render.threads` threads call one function at once, each for other rows, so
///   it is `Sync`; the order of the calls is not promised. The same input gives the same bytes only
///   if what a function writes depends on nothing but its arguments.
/// - **Void rows.** An attempt at a larger k that a limit refuses may have called the functions
///   already: its planes are dropped. The answer is of the attempt [`PreviewPlates::k`] names.
/// - **Memory.** Every function reserves as much as the mean: (1 + n) · (4 + `render.color.spots`) ·
///   w · h bytes in all, before the render; above `limits.memory` it is the `memory` refusal. The
///   render gets the rest, so on a heavy page a function can change the number of its passes, and
///   near a limit summed over passes the k. A render in several passes neither puts a page record
///   into a [`ifpdf_render::KeptDocument`] nor is served by one. A caller who raises
///   `limits.memory` by n · (4 + `render.color.spots`) · w · h gives the render what it had
///   without the functions.
/// - **A panic** in a function is a panic of the call. Its message may be lost: that of a helper
///   thread is replaced.
///
/// # Examples
///
/// The greatest sample of a block, so that a lone dot stays visible. The block length is a constant
/// of the function, chosen by the number of rows: blocks of a length the compiler does not know are
/// many times slower.
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_preview::{BlockRow, PreviewOptions, preview_plates_beside};
///
/// fn greatest<const K: usize>(rows: &[&[u8]], out: &mut [u8]) {
///     for row in rows {
///         for (out, block) in out.iter_mut().zip(row.as_chunks::<K>().0) {
///             *out = block.iter().fold(*out, |most, &s| most.max(s));
///         }
///     }
/// }
///
/// let bytes = std::fs::read("input.pdf")?;
/// let doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let page = doc.page(1).ok_or("no page 1")??;
/// let most = |b: &BlockRow<'_>, out: &mut [u8]| match b.rows.len() {
///     4 => greatest::<4>(b.rows, out),
///     2 => greatest::<2>(b.rows, out),
///     _ => greatest::<1>(b.rows, out),
/// };
/// let all = preview_plates_beside(&doc, &page, &PreviewOptions::default(), 4, &[&most])?;
/// println!("k = {}, {} set beside the mean", all.k, all.beside.len());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn preview_plates_beside(
    doc: &Document,
    page: &Page<'_>,
    o: &PreviewOptions,
    max_k: u8,
    beside: &[&BlockFn<'_>],
) -> Result<PreviewPlates, Error> {
    let base = base_options(o);
    let spots = base.color.spots;
    let (rendered, store, k, stops) = by_k(
        doc,
        page,
        &base,
        max_k,
        |w, h| plates_memory(w, h, spots, beside.len()),
        |options, k, kh, w, h| streamed_plates(doc, page, options, k, kh, w, h, beside),
    )?;
    let Rendered {
        mut warnings,
        repairs,
        skipped,
        omitted,
        repaired,
        noted,
        output_dependence,
        ..
    } = rendered;
    warnings.extend(repairs);
    if let Some(warning) = no_aa(k, max_k, &stops) {
        warnings.push(warning);
    }
    Error::cancel_wins(
        &o.render.cancel,
        Ok(PreviewPlates {
            plates: store.plates,
            beside: store.beside,
            k,
            warnings,
            skipped,
            omitted,
            repaired,
            noted,
            output_dependence,
        }),
    )
}

/// The memory bound of [`PreviewPlates::plates`] on the `w × h` grid, in bytes: 4 process planes
/// and `spots` planes ([`ifpdf_render::ColorLimits::spots`]: the named spot planes and the shared
/// buffer), one byte per pixel each; as much again for each of the `beside` sets of
/// [`PreviewPlates::beside`].
fn plates_memory(w: u32, h: u32, spots: usize, beside: usize) -> u64 {
    let planes = u64::try_from(spots).unwrap_or(u64::MAX).saturating_add(4);
    let sets = u64::try_from(beside).unwrap_or(u64::MAX).saturating_add(1);
    u64::from(w)
        .saturating_mul(u64::from(h))
        .saturating_mul(planes)
        .saturating_mul(sets)
}

/// The averaged plates as [`Composer`] hands their rows over ([`Out::PLANES`]), and one more set of
/// plates for each function of the call ([`Composer::with_beside`]).
pub(crate) struct PlateStore {
    pub(crate) plates: Plates,
    pub(crate) beside: Vec<Plates>,
}

impl PlateStore {
    /// Paper plates on the `w × h` grid with the names, equivalents, capacity, free places and
    /// shared buffer of the render's plates `head`; the same `beside` times more.
    pub(crate) fn new(head: &Plates, w: u32, h: u32, beside: usize) -> PlateStore {
        let area = w as usize * h as usize;
        let paper = || Plates {
            width: w,
            height: h,
            bits: Bits::Eight,
            planes: head
                .planes
                .iter()
                .map(|plane| ifpdf_render::Plane {
                    name: plane.name.clone(),
                    samples: Plane::U8(vec![0u8; area]),
                    equivalent: plane.equivalent,
                })
                .collect(),
            capacity: head.capacity,
            free: head.free,
            shared: head.shared.as_ref().map(|_| Plane::U8(vec![0u8; area])),
        };
        PlateStore {
            plates: paper(),
            beside: (0..beside).map(|_| paper()).collect(),
        }
    }
}

impl Out for PlateStore {
    const PLANES: bool = true;

    fn row(&mut self, _i: usize) -> RowBuffers<'_> {
        (None, None, None)
    }

    fn done(&mut self, _i: usize) {}

    fn planes(&mut self, rows: Range<usize>, run: usize) -> Vec<Vec<&mut [u8]>> {
        let row = self.plates.width as usize;
        let mut runs: Vec<Vec<&mut [u8]>> = Vec::new();
        runs.resize_with(rows.len().div_ceil(run.max(1)), Vec::new);
        let sets = std::iter::once(&mut self.plates).chain(&mut self.beside);
        let planes = sets.flat_map(|set| {
            let named = set.planes.iter_mut().map(|p| &mut p.samples);
            named.chain(set.shared.as_mut())
        });
        for samples in planes {
            let Plane::U8(v) = samples else {
                continue;
            };
            let lines = v.get_mut(rows.start * row..rows.end * row);
            let chunks = lines.unwrap_or_default().chunks_mut((run * row).max(1));
            for (planes, chunk) in runs.iter_mut().zip(chunks) {
                planes.push(chunk);
            }
        }
        runs
    }
}

/// The render at k × ppi as a stream into the averaged plates: as [`streamed`], the rows of the
/// passes go through the [`Composer`], here into a [`PlateStore`] made from the head of the first
/// rows, on the threads of the call ([`Composer::with_threads`]); its [`crate::NO_EQUIVALENT`]
/// warnings are dropped. The functions `beside` get the same blocks.
#[allow(clippy::too_many_arguments)]
fn streamed_plates(
    doc: &Document,
    page: &Page<'_>,
    options: &Options,
    k: u8,
    kh: u32,
    w: u32,
    h: u32,
    beside: &[&BlockFn<'_>],
) -> Result<(Rendered, PlateStore), Error> {
    let compose = |head: &Plates, raster_h: u32| {
        let out = PlateStore::new(head, w, h, beside.len());
        Composer::with_out(head, raster_h, k, w, h, false, out)
            .with_beside(beside)
            .with_cancel(options.cancel.clone())
            .with_threads(options.threads, GROUP_BYTES)
    };
    let mut composer: Option<Composer<PlateStore>> = None;
    let mut sink = |y0: u32, rows: Plates| {
        let rows = narrowed(rows);
        composer
            .get_or_insert_with(|| compose(&rows, kh))
            .feed(y0, rows);
        Ok(())
    };
    // The bands of a pass go to the composer one by one, never joined.
    let mut banded = options.clone();
    banded.stream_bands = true;
    let mut rendered = render_rows(doc, page, &banded, &mut sink)?;
    rendered.plates = narrowed(rendered.plates);
    let composer = match composer {
        Some(composer) => composer,
        None => {
            let plates = &rendered.plates;
            let mut composer = compose(plates, plates.height);
            composer.rows(plates, 0);
            composer
        }
    };
    let (store, _) = composer.into_out();
    Ok((rendered, store))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(what: &'static str) -> Error {
        Error::Limit {
            what,
            need: 2,
            limit: 1,
        }
    }

    /// N2: a repeat — only by limits that grow with the resolution; memory — no. R4: the default
    /// limits at k × ppi — exactly `for_ppi(k × ppi)` (memory — its own); the given ones — by the
    /// same factor; up to 600 ppi — as is. The colour `function_ops` likewise by
    /// [`ColorLimits::for_ppi`].
    #[test]
    fn limits_follow_for_ppi() {
        let memory = 123 << 20;
        for (ppi, k) in [(72u32, 4u32), (150, 4), (300, 4), (600, 2), (1200, 4)] {
            let base = Limits {
                memory,
                ..Limits::for_ppi(ppi)
            };
            assert_eq!(
                limits_at(&base, &ColorLimits::for_ppi(ppi), ppi, k * ppi),
                (
                    Limits {
                        memory,
                        ..Limits::for_ppi(k * ppi)
                    },
                    ColorLimits::for_ppi(k * ppi)
                ),
                "{ppi} × {k}"
            );
        }
        let custom = Limits {
            pixels: 1000,
            work: 77,
            ..Limits::default()
        };
        let color = ColorLimits {
            function_ops: 1000,
            ..ColorLimits::default()
        };
        assert_eq!(limits_at(&custom, &color, 72, 288), (custom, color));
        let (at, color_at) = limits_at(&custom, &color, 300, 1200);
        assert_eq!((at.pixels, at.work, at.edges), (4000, 154, custom.edges));
        assert_eq!(color_at.function_ops, 4000);
    }

    #[test]
    fn retry_only_by_resolution() {
        for what in ["pixels", "edges", "work", "size", "stroke_segments"] {
            assert!(by_resolution(&limit(what)), "{what}");
        }
        for what in [
            "memory",
            "spots",
            "links",
            "image_bytes",
            "codec_memory",
            "font_loads",
            "items",
        ] {
            assert!(!by_resolution(&limit(what)), "{what}");
        }
        assert!(!by_resolution(&Error::NotReady(Vec::new())));
    }
}
