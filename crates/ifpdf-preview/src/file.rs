//! The page preview file: a preview on our own render — plates, composite, sRGB and simple
//! antialiasing ([`crate::preview`]), a PNG or JPEG file.
//!
//! The course of [`preview_file`]:
//! 1. The input is larger than 64 MiB — `preview.limit`; options — `preview.ticket`,
//!    `preview.scale`.
//! 2. `ifpdf_model::Document::open`: an encrypted file (also with an empty password) —
//!    `preview.encrypted`, other open refusals — `preview.open`; no page — `preview.page`.
//! 3. The output size at ppi before the render: empty — `preview.scale`, more than 2²⁷ pixels or a
//!    JPEG side larger than 65,500 — `preview.limit`.
//! 4. The preview at the resource memory limit (the library default is 4 GiB); k — from the options
//!    (antialiasing — 4), not by memory; a render refusal — as is: `render.not_ready` with a list,
//!    `render.limit`, `pdf.*`.
//! 5. The file, warnings (without repeats, at most 100; what 'draft' skipped — `render.draft` of
//!    the render), the data. The document and page warnings are given also on a refusal of steps
//!    3–4.
//!
//! The preview is a print proof on the built-in profile set (ISO Coated v2 → sRGB,
//! `crates/ifpdf-color/profiles/`), not a screen view.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;

use ifpdf_host::Resources;
use ifpdf_model::{AnnotationChoice, BoxKind, Bytes, Document, ErrorKind, Page, Warning};
use ifpdf_render::{Options, geometry};
use schemars::JsonSchema;
use serde::Serialize;

use crate::encode::jpeg_rgb;
use crate::{
    EncodeError, ImageRows, PageRows, PngRows, PreviewOptions, Samples, proof_image_max_k,
    proof_rows_max_k,
};

/// The largest input, in bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
/// The largest output, in pixels: 2²⁷ ≈ 134 Mpx, checked before the render (A2 at 600 ppi is 139.2
/// Mpx: `preview.limit`). Below it the page is limited by the resource memory limit
/// (`crate::preview`): at k the render planes take (4 + n)·k²·W·H, plus the preview's reserve:
/// 7·W·H on a white background, 12·W·H on a transparent one; n is the spot-ink planes (with the
/// shared buffer `/All`). Within that reserve a PNG is drawn by [`crate::proof_rows_max_k`] into
/// [`PngRows`]: buffers of a few rows and the file; a JPEG by [`crate::proof_image_max_k`]: the
/// image (3·W·H) and buffers of a few rows.
///
pub const MAX_OUTPUT_PIXELS: u64 = 1 << 27;
/// No more warnings than this are kept in the result, then one `preview.messages`.
pub const MESSAGES_MAX: usize = 100;

/// The format of the preview file.
#[derive(Clone, Copy, Debug, Default, Serialize, JsonSchema, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Png,
    Jpeg,
}

/// The report data.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Data {
    /// The page number from 1.
    pub page: u32,
    /// The preview size, in pixels.
    pub width: u32,
    pub height: u32,
    /// The actual scale: ppi / 72.
    pub scale: f64,
    /// The actual resolution.
    pub ppi: u32,
    /// Smoothing was requested.
    pub antialias: bool,
    /// The actual smoothing factor: 4, 2 or 1.
    pub k: u8,
    pub format: Format,
}

/// The options of the preview file. The defaults are a project decision: page 1, 72 ppi (one
/// pixel per default user space unit, 1/72 inch: ISO 32000-1, 7.7.3.3, Table 30), CropBox,
/// printable annotations, smoothing, PNG on a white background, JPEG 90, no 'draft'.
///
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileOptions {
    /// The page number from 1.
    pub page: u32,
    /// The resolution on both axes, 1…65 535.
    pub ppi: u32,
    /// The page box.
    pub page_box: BoxKind,
    /// Which annotations are drawn, as `ifpdf_render::Options::annotations`. [`AnnotationChoice::Print`].
    pub annotations: AnnotationChoice,
    /// A transparent background: alpha by the share of painted subpixels, PNG only.
    pub transparent: bool,
    /// Smoothing: a render at k × ppi (k = 4, with a shortage of memory 2 or 1) and averaging of k
    /// × k blocks.
    pub antialias: bool,
    pub format: Format,
    /// The JPEG quality 1…100; PNG does not read it.
    pub quality: u8,
    /// 'Draft': what is not ready is skipped with a warning instead of a refusal.
    pub draft: bool,
}

impl Default for FileOptions {
    fn default() -> Self {
        FileOptions {
            page: 1,
            ppi: 72,
            page_box: BoxKind::Crop,
            annotations: AnnotationChoice::Print,
            transparent: false,
            antialias: true,
            format: Format::Png,
            quality: 90,
            draft: false,
        }
    }
}

/// An API error: a code and a text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Error {
    pub code: Cow<'static, str>,
    pub text: String,
}

impl Error {
    pub fn new(code: impl Into<Cow<'static, str>>, text: impl Into<String>) -> Self {
        Error {
            code: code.into(),
            text: text.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.text)
    }
}

impl std::error::Error for Error {}

fn options_error(text: impl Into<String>) -> Error {
    Error::new("preview.ticket", text)
}

fn scale_error(text: impl Into<String>) -> Error {
    Error::new("preview.scale", text)
}

impl FileOptions {
    /// A check without a document: the resolution, a transparent background with JPEG, the JPEG
    /// quality.
    pub fn check(&self) -> Result<(), Error> {
        if !(1..=65_535).contains(&self.ppi) {
            return Err(scale_error(format!("ppi {} is outside 1…65 535", self.ppi)));
        }
        if self.format == Format::Jpeg && self.transparent {
            return Err(options_error(
                "JPEG without alpha: a transparent background is PNG only",
            ));
        }
        if self.format == Format::Jpeg && !(1..=100).contains(&self.quality) {
            return Err(options_error(format!(
                "jpeg_quality {} is outside 1…100",
                self.quality
            )));
        }
        Ok(())
    }

    /// The preview parameters; memory and threads are resources.
    fn preview(&self, resources: Resources) -> PreviewOptions {
        let mut render = Options::new(self.ppi);
        render.page_box = self.page_box;
        render.annotations = self.annotations;
        render.draft = self.draft;
        render.limits.memory = resources.memory;
        render.threads = resources.threads;
        render.cancel = resources.cancel;
        PreviewOptions {
            render,
            antialias: self.antialias,
            transparent: self.transparent,
            keep_faint: false,
            target: None,
        }
    }
}

/// The preview file and the data.
#[derive(Clone, Debug)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub data: Data,
    /// The records of what the render of the file's raster left out
    /// ([`ifpdf_render::Rendered::omitted`]).
    pub omitted: ifpdf_render::Omissions,
    /// The records of what the same render drew with a repair
    /// ([`ifpdf_render::Rendered::repaired`]).
    pub repaired: ifpdf_render::RepairedSet,
    /// The records of what a warning of the same render concerns that skipped and replaced nothing
    /// ([`ifpdf_render::Rendered::noted`]).
    pub noted: ifpdf_render::RepairedSet,
}

/// The outcome of the call: the file or an error; the warnings (code, text) in order, also on a
/// refusal at steps 3–4.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub result: Result<Encoded, Error>,
    pub warnings: Vec<(&'static str, String)>,
}

/// The input is not larger than [`MAX_INPUT_BYTES`], otherwise `preview.limit`.
pub fn check_input(input: &[u8]) -> Result<(), Error> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Error::new("preview.limit", "input PDF exceeds 64 MiB"));
    }
    Ok(())
}

/// The preview of page `options.page` of the file `input`: a PNG or JPEG file.
pub fn preview_file(input: &[u8], options: &FileOptions, resources: Resources) -> Outcome {
    let mut notes = Notes::default();
    let cancel = resources.cancel.clone();
    let result = encode(input, options, resources, &mut notes);
    // The rule "cancel wins".
    let result = if cancel.is_cancelled() {
        Err(Error::new("render.cancelled", "the run is cancelled"))
    } else {
        result
    };
    Outcome {
        result,
        warnings: notes.flush(),
    }
}

fn encode(
    input: &[u8],
    s: &FileOptions,
    resources: Resources,
    notes: &mut Notes,
) -> Result<Encoded, Error> {
    check_input(input)?;
    s.check()?;
    // A preview draws: the gs reading.
    let doc = Document::open_gs_reading(
        Bytes::from(input.to_vec()),
        &ifpdf_model::Limits::default(),
        ifpdf_model::Repair::off(),
    )
    .map_err(|error| match error.kind {
        ErrorKind::Encrypted => Error::new(
            "preview.encrypted",
            format!("encrypted PDF cannot be opened: {}", error.message),
        ),
        _ => Error::new(
            "preview.open",
            format!(
                "could not open the PDF: {}: {}",
                error.kind.code(),
                error.message
            ),
        ),
    })?;
    let number = s.page;
    let page = match doc.page(number as usize) {
        Some(Ok(page)) => page,
        Some(Err(error)) => {
            return Err(Error::new(
                error.kind.code(),
                format!("page {number}: {}", error.message),
            ));
        }
        None => {
            return Err(Error::new("preview.page", format!("no page {number}")));
        }
    };
    for warning in doc.warnings() {
        notes.add(None, warning);
    }
    for warning in page.warnings() {
        notes.add(Some(number), warning);
    }
    // The document and page warnings — in the result also on a refusal.
    //
    let Drawn {
        rows: mut result,
        size: (width, height),
        bytes,
    } = draw(&doc, &page, s, resources, notes)?;
    Ok(Encoded {
        omitted: std::mem::take(&mut result.omitted),
        repaired: std::mem::take(&mut result.repaired),
        noted: std::mem::take(&mut result.noted),
        bytes,
        data: Data {
            page: number,
            width,
            height,
            scale: f64::from(s.ppi) / 72.0,
            ppi: s.ppi,
            antialias: s.antialias,
            k: result.k,
            format: s.format,
        },
    })
}

/// The PNG file of [`draw`] by rows: the size of the last attempt and the writer's own error,
/// which the render returns as an options error.
struct PngFile<'p> {
    png: PngRows<'p>,
    size: (u32, u32),
    error: Option<EncodeError>,
}

impl PngFile<'_> {
    fn fail(&mut self, error: EncodeError) -> ifpdf_render::Error {
        let out = ifpdf_render::Error::Options(error.text.clone());
        self.error = Some(error);
        out
    }
}

impl ImageRows for PngFile<'_> {
    fn begin(
        &mut self,
        _k: u8,
        width: u32,
        height: u32,
        samples: Samples,
    ) -> Result<(), ifpdf_render::Error> {
        self.size = (width, height);
        self.png
            .start(width, height, samples)
            .map_err(|e| self.fail(e))
    }

    fn row(&mut self, row: &[u8]) -> Result<(), ifpdf_render::Error> {
        self.png.push(row).map_err(|e| self.fail(e))
    }
}

/// What [`draw`] gives: k, warnings and skips, the image size and the file bytes.
struct Drawn {
    rows: PageRows,
    size: (u32, u32),
    bytes: Vec<u8>,
}

/// The page preview and file; the render warnings — in `notes`.
fn draw(
    doc: &Document,
    page: &Page<'_>,
    s: &FileOptions,
    resources: Resources,
    notes: &mut Notes,
) -> Result<Drawn, Error> {
    let options = s.preview(resources);
    // The output size at ppi — before the render. A geometry refusal — in `preview`: after the
    // census, as with the render (what is not ready — as a list).
    if let Ok(size) = geometry(page, &options.render).map(|read| read.value) {
        check_size(s.format, s.ppi, size.width, size.height)?;
    }
    // `preview` is `preview_max_k` with 4 or 1; the image comes without a whole composite.
    let samples = if options.transparent {
        Samples::Rgba
    } else {
        Samples::Rgb
    };
    let max_k = if options.antialias { 4 } else { 1 };
    let encode = |e: EncodeError| Error::new("preview.encode", e.text);
    // `Preview::png` and `Preview::jpeg` of the same pixels: the PNG by rows, never held
    // whole.
    let (result, size, file) = match s.format {
        Format::Png => {
            let mut png = PngFile {
                png: PngRows::new(s.ppi, None),
                size: (0, 0),
                error: None,
            };
            let rows = proof_rows_max_k(doc, page, &options, max_k, samples, &mut png);
            if let Some(error) = png.error.take() {
                return Err(encode(error));
            }
            let rows = rows.map_err(|e| render_error(s.page, &e))?;
            let file = png.png.finish().map_err(encode)?;
            (rows, png.size, file)
        }
        Format::Jpeg => {
            let result = proof_image_max_k(doc, page, &options, max_k, samples)
                .map_err(|e| render_error(s.page, &e))?;
            let image = &result.image;
            let file = if options.transparent {
                Err(EncodeError::new(
                    "JPEG without alpha: a transparent background is PNG only",
                ))
            } else {
                jpeg_rgb(
                    image.width,
                    image.height,
                    &image.data,
                    s.ppi,
                    s.quality,
                    None,
                )
            }
            .map_err(encode)?;
            let size = (image.width, image.height);
            let rows = PageRows {
                k: result.k,
                warnings: result.warnings,
                skipped: result.skipped,
                omitted: result.omitted,
                repaired: result.repaired,
                noted: result.noted,
            };
            (rows, size, file)
        }
    };
    // What 'draft' skipped the render has already named by the warning `render.draft`.
    for warning in &result.warnings {
        notes.add(Some(s.page), warning);
    }
    Ok(Drawn {
        rows: result,
        size,
        bytes: file,
    })
}

/// The output size at ppi: empty — `preview.scale`; more than [`MAX_OUTPUT_PIXELS`] or a JPEG side
/// larger than [`ifpdf_plates::JPEG_MAX_SIDE`] — `preview.limit`.
pub(crate) fn check_size(format: Format, ppi: u32, width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(scale_error(format!(
            "preview {width} × {height} pixels at {ppi} ppi: less than a pixel on a side"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_OUTPUT_PIXELS {
        return Err(Error::new(
            "preview.limit",
            format!(
                "preview {width} × {height} = {pixels} pixels exceeds the limit of {MAX_OUTPUT_PIXELS} (2²⁷); reduce ppi"
            ),
        ));
    }
    let side = width.max(height);
    if format == Format::Jpeg && side > ifpdf_plates::JPEG_MAX_SIDE {
        return Err(Error::new(
            "preview.limit",
            format!(
                "JPEG side {side} pixels exceeds {}",
                ifpdf_plates::JPEG_MAX_SIDE
            ),
        ));
    }
    Ok(())
}

/// A render refusal — the code as is (`render.not_ready`, `render.limit`, `pdf.*`).
fn render_error(number: u32, error: &ifpdf_render::Error) -> Error {
    match error {
        ifpdf_render::Error::NotReady(missing) => Error::new(
            "render.not_ready",
            format!(
                "page {number}: {}{}",
                ifpdf_render::missing_list(missing),
                ifpdf_render::DRAFT_HINT
            ),
        ),
        ifpdf_render::Error::Limit { what, need, limit } => Error::new(
            "render.limit",
            format!("page {number}: {what}: need {need}, limit {limit}"),
        ),
        ifpdf_render::Error::Pdf(error) => Error::new(
            error.kind.code(),
            format!("page {number}: {}", error.message),
        ),
        other => Error::new(other.code(), format!("page {number}: {other}")),
    }
}

/// The warnings of the result: 'page N: …', without repeats (code and text), at most
/// [`MESSAGES_MAX`], then one `preview.messages`.
#[derive(Default)]
struct Notes {
    kept: Vec<(&'static str, String)>,
    more: usize,
    seen: BTreeSet<(&'static str, String)>,
}

impl Notes {
    fn add(&mut self, number: Option<u32>, warning: &Warning) {
        let text = match number {
            Some(number) => format!("page {number}: {}", warning.text),
            None => warning.text.clone(),
        };
        if !self.seen.insert((warning.code, text.clone())) {
            return;
        }
        if self.kept.len() < MESSAGES_MAX {
            self.kept.push((warning.code, text));
        } else {
            self.more += 1;
        }
    }

    fn flush(self) -> Vec<(&'static str, String)> {
        let mut kept = self.kept;
        if self.more > 0 {
            kept.push((
                "preview.messages",
                format!("{} more warnings are not shown", self.more),
            ));
        }
        kept
    }
}
