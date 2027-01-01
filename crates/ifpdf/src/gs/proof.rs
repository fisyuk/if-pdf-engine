//! The print proof on the RGB and gray devices of the gs mode (R3, R5, R7, R10, R11) with
//! `-d<PREFIX>Proof`. Each selected page is a separate call of the `ifpdf_preview` API on the open
//! document: plates → CMYK composite → print profile → sRGB or sGrey. Only it computes colour; the
//! CLI chooses the parameters by the keys and writes files.
//!
//!
//! - by device — the samples and the file format ([`DEVICES`]): `png16m`, `jpeg`, `tiff24nc` —
//!   RGB on white; `pngalpha`, `png16malpha` — RGBA with a transparent background, as in gs;
//!   `pnggray`, `jpeggray`, `tiffgray` — a gray proof (`gray_from_composite`); `tiffscaled24`
//!   and `tiffscaled8` — `tiff24nc` and `tiffgray` with `-dDownScaleFactor` on the final
//!   pixels, as the PNG and JPEG devices take it; `pbmraw`, `pngmono` (the default screen),
//!   `pngmonod`, `tiffscaled` (the error diffusion) — the 1-bit halftone of the `tiffgray`
//!   image;
//!
//! - the computation of pixels ([`pixels`]) and the writing of a page ([`page_file`]) are separate:
//!   writing
//!   will also be called by the output in the device space;
//! - one anti-aliasing for text and graphics: the larger of `-dTextAlphaBits`,
//!   `-dGraphicsAlphaBits` (in gs they are separate);
//! - the files take their names at the end of the run ([`Files`]).
//!
//! Without `-d<PREFIX>Proof` the same page loop writes output in the device colour space:
//! `ifpdf_preview::device_max_k` with `process` `Rgb` or `Gray`, the device profile
//! ([`device_profiles`]) and the file profile of the pixels; `pbmraw` and `pngmono` screen
//! `ifpdf_preview::screen_page` there, the 16-bit screen input.
//!
//!
//! On both paths `png16m`, `pngalpha`, `png16malpha` and `pnggray` hand the image's rows to
//! `ifpdf_preview::PngRows` as each finishes (`proof_rows_max_k`, `device_rows_max_k`), so
//! the page image is never held whole. The other formats take the whole image as before.
//!

use std::sync::Arc;

use ifpdf_content::edit::annots::Drawing;
use ifpdf_preview::{
    EncodeError, FileProfile, Halftone, Image, ImageRows, OneBitCompression, OneBitImage, PngRows,
    Preview, PreviewOptions, Samples, Screen, ScreenInk, TiffCompression,
};

use super::alpha as transparency;
use super::boxes;
use super::cond;
use super::exec::{Opened, Report, repair_code};
use super::joined::{self, Joined};
use super::output::Output;
use super::plan::Plan;
use super::raster::{
    Sets, Stepped, downscale_factor, emit, last, leftover, min_feature, onebit_compression,
    resources, screen_beside_black, spots,
};
use super::simulated;
use super::switches::DOWNSCALED;
use crate::CliError;
use crate::files::Files;

/// The PNG file of a page by rows: the writer's own error, which the render returns as an options
/// error, is kept to be reported as the encoder's.
struct PngFile<'p> {
    png: PngRows<'p>,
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
        self.png
            .start(width, height, samples)
            .map_err(|e| self.fail(e))
    }

    fn row(&mut self, row: &[u8]) -> Result<(), ifpdf_render::Error> {
        self.png.push(row).map_err(|e| self.fail(e))
    }
}

/// The format of the page file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Png,
    Jpeg,
    Tiff,
    /// PBM P4 (`pbmraw`).
    Pbm,
}

/// The proof devices: the samples and the file format. `pngalpha`, `png16malpha` —
/// RGBA with a transparent background, as in gs.
pub const DEVICES: [(&str, Samples, Format); 14] = [
    ("png16m", Samples::Rgb, Format::Png),
    ("pngalpha", Samples::Rgba, Format::Png),
    ("png16malpha", Samples::Rgba, Format::Png),
    ("jpeg", Samples::Rgb, Format::Jpeg),
    ("tiff24nc", Samples::Rgb, Format::Tiff),
    ("tiffscaled24", Samples::Rgb, Format::Tiff),
    ("pnggray", Samples::Gray, Format::Png),
    ("jpeggray", Samples::Gray, Format::Jpeg),
    ("tiffgray", Samples::Gray, Format::Tiff),
    ("tiffscaled8", Samples::Gray, Format::Tiff),
    ("pbmraw", Samples::Gray, Format::Pbm),
    ("pngmono", Samples::Gray, Format::Png),
    ("pngmonod", Samples::Gray, Format::Png),
    ("tiffscaled", Samples::Gray, Format::Tiff),
];

/// The devices that average blocks of the page image by `-dDownScaleFactor` ([`DOWNSCALED`]); the
/// error diffusion devices sum the N × N blocks.
fn downscales(name: &str) -> bool {
    DOWNSCALED.contains(&name) || matches!(name, "tiffscaled" | "pngmonod")
}

/// `-dDownScaleFactor=N` of the RGB or gray device of the run, 1 where it has no effect. Before
/// rendering and before writing, the check of the CMYK devices.
pub(super) fn factor(plan: &Plan) -> Result<u32, CliError> {
    match downscales(plan.device.name) {
        true => downscale_factor(plan),
        false => Ok(1),
    }
}

/// The 1-bit halftone of a gray device: `Some(true)` — the default screen, `Some(false)` —
/// the error diffusion, `None` — an 8-bit device.
fn screened(name: &str) -> Option<bool> {
    match name {
        "pbmraw" | "pngmono" => Some(true),
        "pngmonod" | "tiffscaled" => Some(false),
        _ => None,
    }
}

/// The device line; other proofs give none.
fn device(name: &str) -> Result<(Samples, Format), CliError> {
    DEVICES
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|&(_, samples, format)| (samples, format))
        .ok_or_else(|| {
            CliError::new(
                "device.not_ready",
                format!("device {name} is not available yet"),
            )
        })
}

/// The parameters of the page file by the keys.
#[derive(Clone, Debug)]
pub struct FileParams {
    /// The resolution of the picture in the file per axis, in ppi: `-r`, or r/N with
    /// `-dDownScaleFactor=N`.
    pub resolution: [f64; 2],
    /// The JPEG quality 1…100: `-dJPEGQ`, and `=0` and no key — 75 (measurement A).
    pub quality: u8,
    /// The TIFF compression: `-sCompression=lzw` or no compression (`none`, the gs default,
    /// measurement A).
    pub compression: TiffCompression,
    /// The pixel profile: `rgb` or `gray` of the set — TIFF by tag 34675, PNG and JPEG by
    /// [`file_profile`].
    pub icc: Vec<u8>,
    /// Value of the switch the profile came from; `None` — built-in profile.
    pub icc_name: Option<String>,
    /// The TIFF file cap is the limit of the in-memory output of `ifpdf_separate`, as for the CMYK
    /// devices.
    pub cap: u64,
}

/// The JPEG quality by `-dJPEGQ`: 1…100 — as is; 0 and no key — 75. The other values on
/// JPEG devices were already rejected by the plan.
pub fn quality(plan: &Plan) -> u8 {
    match last(&plan.switches, "JPEGQ").and_then(|s| s.value.int()) {
        Some(q @ 1..=100) => q as u8,
        _ => 75,
    }
}

/// TIFF compression by `-sCompression`: `lzw` — LZW, otherwise none.
fn compression(plan: &Plan) -> TiffCompression {
    match last(&plan.switches, "Compression").and_then(|s| s.value.text()) {
        Some("lzw") => TiffCompression::Lzw,
        _ => TiffCompression::None,
    }
}

/// The pixels of the device page from the preview: gray — the gray proof of the composite, RGB and
/// RGBA —
/// the preview image.
pub fn pixels(
    proof: &Preview,
    samples: Samples,
    profiles: &ifpdf_render::Profiles,
) -> Result<Image, ifpdf_render::Error> {
    Ok(match samples {
        Samples::Gray => Image {
            width: proof.width,
            height: proof.height,
            samples,
            data: ifpdf_preview::gray_from_composite(&proof.cmyk, profiles)?,
        },
        Samples::Rgb | Samples::Rgba => proof.image(),
    })
}

/// Name of the built-in grey profile in PNG `iCCP`.
pub const BUILTIN_GRAY_NAME: &str = "sGrey-v4.icc";

/// Profile of a PNG or JPEG file of `samples` pixels: from a switch — `iCCP` named by its
/// value; built-in RGB — `sRGB`; built-in grey — `iCCP` named [`BUILTIN_GRAY_NAME`].
///
pub fn file_profile(samples: Samples, o: &FileParams) -> FileProfile<'_> {
    match (&o.icc_name, samples) {
        (Some(name), _) => FileProfile::Icc {
            name: name.as_bytes(),
            bytes: &o.icc,
        },
        (None, Samples::Gray) => FileProfile::Icc {
            name: BUILTIN_GRAY_NAME.as_bytes(),
            bytes: &o.icc,
        },
        (None, Samples::Rgb | Samples::Rgba) => FileProfile::Srgb(&o.icc),
    }
}

/// The page file by the device format; the PNG and JPEG profile — by [`file_profile`].
///
pub fn page_file(image: &Image, format: Format, o: &FileParams) -> Result<Vec<u8>, EncodeError> {
    let profile = Some(file_profile(image.samples, o));
    match format {
        Format::Png => image.png_at(o.resolution, profile),
        Format::Jpeg => image.jpeg_at(o.resolution, o.quality, profile),
        Format::Tiff => image.tiff_at(o.resolution, o.compression, Some(&o.icc), o.cap),
        Format::Pbm => Err(EncodeError::new("PBM: 1-bit devices only")),
    }
}

/// The 1-bit page file of a halftoned gray device: the halftone of the full-size
/// `tiffgray` image, then PBM, PNG with the profile chunks of `pnggray`, or a bilevel
/// TIFF with the profile of `tiffgray`; resolution r/N, as the 8-bit files.
fn onebit_file(
    image: &Image,
    halftone: Halftone<'_>,
    format: Format,
    o: &FileParams,
    compression: OneBitCompression,
) -> Result<Vec<u8>, EncodeError> {
    onebit_bytes(&image.halftone(halftone)?, format, o, compression)
}

/// The file of a 1-bit page.
fn onebit_bytes(
    one: &OneBitImage,
    format: Format,
    o: &FileParams,
    compression: OneBitCompression,
) -> Result<Vec<u8>, EncodeError> {
    match format {
        Format::Pbm => one.pbm(),
        Format::Png => one.png(o.resolution, Some(file_profile(Samples::Gray, o)), o.cap),
        Format::Tiff => one.tiff(o.resolution, compression, Some(&o.icc), o.cap),
        Format::Jpeg => Err(EncodeError::new("JPEG: no 1-bit file")),
    }
}

/// The pass budget of the streaming render on the raster devices without a banding switch: no
/// budget plan, so only the passes the memory limit needs are served from the first pass's
/// record. A budget of 256 MiB or 1 GiB was slower than one pass on M1's pages; the served
/// memory plan was faster than today's.
pub const PASS_BYTES: u64 = u64::MAX;

/// The smallest pass budget a banding switch sets: 256 MiB.
const PASS_FLOOR: u64 = 256 << 20;

/// The pass budget of a page: 0 on the device path of the screened 1-bit devices, whose
/// default screen does not stream; 0 for an output bitmap at most `-dMaxBitmap`; else
/// `-dBandBufferSpace`, or without it `-dBufferSpace`, at least [`PASS_FLOOR`]; else
/// [`PASS_BYTES`]. `-dBandHeight` has no action.
pub(super) fn pass_bytes(plan: &Plan, device_path: bool, bitmap: u64) -> u64 {
    if device_path && screened(plan.device.name) == Some(true) {
        return 0;
    }
    let bytes = |name| {
        last(&plan.switches, name)
            .and_then(|s| s.value.int())
            .map(|n| u64::try_from(n).unwrap_or(0))
    };
    if bytes("MaxBitmap").is_some_and(|max| bitmap <= max) {
        return 0;
    }
    match bytes("BandBufferSpace").or_else(|| bytes("BufferSpace")) {
        Some(n) => n.max(PASS_FLOOR),
        None => PASS_BYTES,
    }
}

/// The output bitmap of a page in bytes: width × height at the output resolution (the page at
/// `-r` over the downscale factor `factor`) × `bits` of a pixel. A page without a geometry
/// counts as the largest bitmap: its render refuses it.
pub(super) fn output_bitmap(
    page: &ifpdf_model::Page<'_>,
    render: &ifpdf_render::Options,
    factor: u32,
    bits: u64,
) -> u64 {
    let Ok(size) = ifpdf_render::geometry(page, render) else {
        return u64::MAX;
    };
    let (width, height) = (
        u64::from(size.value.width / factor.max(1)),
        u64::from(size.value.height / factor.max(1)),
    );
    width
        .saturating_mul(height)
        .saturating_mul(bits)
        .div_ceil(8)
}

/// The resolution of the plan per axis: `-r` with a fraction or a pair, else `ppi`.
fn axes(plan: &Plan) -> [f64; 2] {
    plan.resolution.unwrap_or([f64::from(plan.ppi); 2])
}

/// The render options of the plan at the anti-aliasing factor `k`, but for those of an input and of
/// the colour path, the device's own with `device_path`. The limits follow ⌈max(rx, ry)⌉, as those of the CMYK devices: beside a pair
/// `plan.ppi` holds the default of the device.
fn render_options(plan: &Plan, k: u8, device_path: bool) -> ifpdf_render::Options {
    let [rx, ry] = axes(plan);
    let mut render = ifpdf_render::Options::new(rx.max(ry).ceil() as u32);
    render.resolution = plan.resolution;
    // The canvas and `PageOffset`.
    render.media = plan.media;
    render.translate = plan.translate;
    render.draft = plan.draft;
    render.keys.force = super::keys::keys(&plan.switches).force;
    // `-dOverprint=/disable` has no action on the device path: nothing overprints there (D8).
    render.keys.force.overprint_off &= !device_path;
    // `-dNOCACHE` (any value) on the device path and the print proof alike, only without
    // anti-aliasing: gs text with it does not change there.
    render.keys.no_glyph_cache = k == 1 && last(&plan.switches, "NOCACHE").is_some();
    // At every k, as gs applies these switches with anti-aliasing too.
    render.image_filter = super::keys::image_filter(&plan.switches);
    super::raster::set_limits(plan).apply(&mut render.limits);
    render
}

/// Profiles of the device path: `-sDefault*Profile` or ours; the output (device) profile —
/// `-sOutputICCProfile`, else ours `sRGB.icc` or `sGrey-v4.icc` (`gray`). Output intents
/// are not read: with one `-dUsePDFX3Profile` is refused earlier.
pub fn device_profiles(plan: &Plan, gray: bool) -> Result<ifpdf_render::Profiles, CliError> {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let of = |name: &str, own: &[u8]| {
        profile_of(plan, name).map(|bytes| bytes.unwrap_or_else(|| Arc::from(own)))
    };
    Ok(ifpdf_render::Profiles::new(
        of("DefaultGrayProfile", b.gray)?,
        of("DefaultRGBProfile", b.rgb)?,
        of("DefaultCMYKProfile", b.cmyk)?,
        device_profile(plan, gray)?,
    ))
}

/// The profile of the device, that of the pixels and of the file on both paths:
/// `-sOutputICCProfile`, else ours `sRGB.icc` or `sGrey-v4.icc` (`gray`).
fn device_profile(plan: &Plan, gray: bool) -> Result<Arc<[u8]>, CliError> {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let own = if gray { b.gray } else { b.rgb };
    Ok(profile_of(plan, "OutputICCProfile")?.unwrap_or_else(|| Arc::from(own)))
}

/// The bytes of the file the profile switch `name` gives.
fn profile_of(plan: &Plan, name: &str) -> Result<Option<Arc<[u8]>>, CliError> {
    let Some(switch) = last(&plan.switches, name) else {
        return Ok(None);
    };
    let Some(path) = switch.value.text() else {
        return Ok(None);
    };
    std::fs::read(path)
        .map(|b| Some(Arc::from(b)))
        .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
}

/// The render options of the device path beside those of [`render_options`].
fn on_device(
    plan: &Plan,
    samples: Samples,
    profiles: &ifpdf_render::Profiles,
    render: &mut ifpdf_render::Options,
) {
    // Standard mode: `gs_mode` and `color_gs` stay off.
    render.process = match samples {
        Samples::Gray => ifpdf_render::Process::Gray,
        Samples::Rgb | Samples::Rgba => ifpdf_render::Process::Rgb,
    };
    // The composite contone samples (rules A, B) on every device of this path but the default
    // screen, whose `screen_page` renders the 16-bit screen input.
    render.contone_samples = screened(plan.device.name) != Some(true);
    render.profiles = profiles.clone();
}

/// Black point compensation by `-dBlackPtComp`, drawn as in print that of the way into the
/// plates: `=0` — off; `=1` and no switch — on.
fn bpc(plan: &Plan) -> bool {
    last(&plan.switches, "BlackPtComp").and_then(|s| s.value.int()) != Some(0)
}

/// Value of `-sOutputICCProfile`: the name of the file profile.
fn output_name(plan: &Plan) -> Option<String> {
    last(&plan.switches, "OutputICCProfile")
        .and_then(|s| s.value.text())
        .map(str::to_owned)
}

//
//
//
fn default_alpha(device: &str) -> i64 {
    if device == "pngalpha" { 4 } else { 1 }
}

/// The largest anti-aliasing factor k and the warning `switch.alpha`: k is the larger of the
/// values of `-dTextAlphaBits`, `-dGraphicsAlphaBits` (given or the device default); 1 — no
/// anti-aliasing, 2 — k not more than 2, 4 — k not more than 4. Values other than 1, 2, 4 were
/// already rejected by the plan.
pub fn alpha(plan: &Plan) -> (u8, Option<String>) {
    let of = |name: &str| {
        last(&plan.switches, name)
            .and_then(|s| s.value.int())
            .unwrap_or_else(|| default_alpha(plan.device.name))
    };
    let (text, graphics) = (of("TextAlphaBits"), of("GraphicsAlphaBits"));
    let k = match text.max(graphics) {
        n if n >= 4 => 4,
        n if n >= 2 => 2,
        _ => 1,
    };
    let warning = (text != graphics).then(|| {
        format!(
            "Warning: switch.alpha: -dTextAlphaBits={text} -dGraphicsAlphaBits={graphics}: one anti-aliasing for text and graphics; using {k}"
        )
    });
    (k, warning)
}

/// Preview API error: the code is `Error::code()`, the text is `<input>: page N: ` and the API
/// text without the code prefix; for a limit — the fields.
fn api(error: &ifpdf_render::Error, label: &str, number: u32) -> CliError {
    let code = error.code();
    let text = match error {
        ifpdf_render::Error::Limit { what, need, limit } => {
            format!("{what}: need {need}, limit {limit}")
        }
        other => {
            let shown = other.to_string();
            let prefix = format!("{code}: ");
            match shown.strip_prefix(&prefix) {
                Some(rest) => rest.to_owned(),
                None => shown,
            }
        }
    };
    CliError::new(code, format!("{label}: page {number}: {text}"))
}

fn model(label: &str, number: u32, e: ifpdf_model::Error) -> CliError {
    CliError::new(
        e.kind.code(),
        format!("{label}: page {number}: {}", e.message),
    )
}

/// Execute the proof device over the inputs already opened and checked (R7).
pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let (samples, format) = device(plan.device.name)?;
    let factor = factor(plan)?;
    let feature = if screened(plan.device.name) == Some(false) {
        min_feature(plan)?
    } else {
        false
    };
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "the device needs an output file"))?;
    let total: usize = opened
        .iter()
        .filter(|o| o.doc.is_some())
        .map(|o| o.pages.len())
        .sum();
    // R7, as `tiff32nc`: before the render; the pages of a TIFF device go into one file.
    let one_file = joined::path(plan.device.name, output, total)?;
    // PNG `iCCP` keyword of the device profile name — before rendering (gs: `invalid
    // keyword`, no page, M26).
    if format == Format::Png
        && let Some(name) = output_name(plan)
        && ifpdf_preview::png_keyword(name.as_bytes()).is_none()
    {
        return Err(CliError::new(
            "profile.name",
            format!(
                "-sOutputICCProfile={name}: no byte of the name is allowed in a PNG profile name (Latin-1 32-126, 161-255)"
            ),
        ));
    }
    // Where `raster::run` runs it.
    screen_beside_black(plan, opened)?;
    let drawings = super::black::run(plan, opened, report)?;
    // `pbmraw` and `pngmono`: the alpha switches have no action, as gs.
    //
    let (k, warning) = if screened(plan.device.name) == Some(true) {
        (1, None)
    } else {
        alpha(plan)
    };
    report.warnings.extend(warning);
    let device = (samples, format, (factor, feature));
    let mut files = Files::handled(report);
    let joined = one_file.map(|path| Joined::new(path, total, &files));
    let made = pages(
        plan,
        (output, joined.as_ref()),
        (opened, &drawings),
        report,
        &files,
        k,
        device,
    );
    let made = made.and_then(|()| joined.map_or(Ok(()), Joined::finish));
    files.end(made)
}

/// The page image downscaled by `n`, with or without the print proof: the render is
/// unchanged. A page with a side under `n` is refused before the render
/// ([`super::raster::leave_out_tiny`]).
fn scaled(image: Image, n: u32, label: &str, number: u32) -> Result<Image, CliError> {
    if n < 2 {
        return Ok(image);
    }
    image
        .downscale(n)
        .map_err(|e| encode_error(label, number, e))
}

/// The command-line error of a page file that was not written: over its ceiling, `separate.limit`,
/// as on the CMYK devices; else `internal.encode`.
fn encode_error(label: &str, number: u32, error: EncodeError) -> CliError {
    match error.cap {
        Some(cap) => CliError::new(
            "separate.limit",
            format!(
                "{label}: page {number}: the page file exceeds the limit of {cap} bytes; lower the resolution"
            ),
        ),
        None => CliError::new(
            "internal.encode",
            format!("{label}: page {number}: {}", error.text),
        ),
    }
}

/// Page by page: a preview call per page.
fn pages(
    plan: &Plan,
    (output, joined): (&Output, Option<&Joined<'_>>),
    (opened, drawings): (&[Opened], &[Drawing]),
    report: &mut Report,
    files: &Files,
    k: u8,
    (samples, format, (factor, feature)): (Samples, Format, (u32, bool)),
) -> Result<(), CliError> {
    let mut resources = resources(plan);
    resources.cancel = report.cancel.clone();
    let [rx, ry] = axes(plan);
    // The 1-bit devices: the screen is built once per run.
    let mode = screened(plan.device.name);
    let screen = match mode {
        Some(true) => Some(
            Screen::new(rx, ry, ScreenInk::Gray)
                .map_err(|e| CliError::new("switch.value", format!("-r{rx}x{ry}: screen: {e}")))?,
        ),
        _ => None,
    };
    let halftone = match (&screen, mode) {
        (Some(screen), _) => Some(Halftone::Screen(screen)),
        (None, Some(false)) => Some(Halftone::Diffuse { n: factor, feature }),
        _ => None,
    };
    let compression1 = onebit_compression(plan, OneBitCompression::None);
    let gray = samples == Samples::Gray;
    let target = device_profile(plan, gray)?;
    let file = FileParams {
        resolution: [rx, ry].map(|r| r / f64::from(factor)),
        quality: quality(plan),
        compression: compression(plan),
        icc: target.to_vec(),
        icc_name: output_name(plan),
        cap: ifpdf_separate::Limits::default().output_bytes,
    };
    let mut n = 0u32;
    let mut stream = Vec::new();
    let inputs = plan.inputs.iter().zip(opened).zip(drawings);
    for (index, ((source, o), drawing)) in inputs.enumerate() {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        report
            .progress
            .push(format!("Processing pages {first} through {last_page}."));
        // Repair codes — only by the end line, as for a raster.
        for w in doc.warnings().iter().filter(|w| !repair_code(w.code)) {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
        let device_path = simulated::on_device(plan, o);
        let mut render = render_options(plan, k, device_path);
        render.annotations = cond::annotations(&source.keys);
        render.layers = cond::layers(&source.keys);
        render.bpc = bpc(plan);
        if device_path {
            on_device(plan, samples, &device_profiles(plan, gray)?, &mut render);
        } else {
            // A glyph keeps the rule of its own (ISO 32000-2, 10.7.4) on a page with transparency
            // too: the proof shows the composite, not a plate file.
            render.glyph_bitmap_in_compositor = true;
        }
        render.limits.memory = resources.memory;
        render.threads = resources.threads;
        render.cancel = resources.cancel.clone();
        let mut options = PreviewOptions {
            render,
            antialias: k > 1,
            transparent: device_path && samples == Samples::Rgba,
            keep_faint: false,
            target: (!device_path).then(|| Arc::clone(&target)),
        };
        // The device path of an input drawn as in print, for its alpha.
        let alpha = match !device_path && samples == Samples::Rgba {
            true => Some(device_profiles(plan, gray)?),
            false => None,
        };
        let mut sets = Sets::new(plan, doc, o);
        for &number in &o.pages {
            n += 1;
            report.progress.push(format!("Page {number}"));
            if !device_path {
                options.render.profiles = sets.of(number)?;
            }
            let stepped = Stepped::of(drawing, &o.label, number)?;
            if stepped.left && !plan.draft {
                let force = options.render.keys.force;
                let keys = &source.keys;
                let census = spots(doc, number, keys, false, force, &o.label, &report.cancel)?;
                stepped.refuse_synth(census.synth, plan.draft)?;
            }
            options.render.viewer_appearances = stepped.viewer_appearances(plan.draft);
            let leftover = leftover(doc, drawing, number);
            // The render's lines of the page, less its note of the operands the step met.
            let lines = |warnings: &[ifpdf_model::Warning]| -> Vec<(&'static str, String)> {
                let met = |w: &ifpdf_model::Warning| {
                    leftover.is_some()
                        && w.object.zip(w.offset) == leftover
                        && w.code == "pdf.content"
                        && w.text.starts_with("extra operands for ")
                };
                (warnings.iter().filter(|w| !met(w)))
                    .map(|w| (w.code, format!("page {number}: {}", w.text)))
                    .collect()
            };
            let page = doc
                .page(number as usize)
                .ok_or_else(|| {
                    CliError::new("pages.not_found", format!("{}: page {number}", o.label))
                })?
                .map_err(|e| model(&o.label, number, e))?;
            // The box on every page; the selected one with a check of its area on the same
            // render parameters.
            let chosen = boxes::choose(&source.keys.boxes, |kind| boxes::drawn(&page, kind));
            options.render.page_box = chosen.kind;
            if let Some(name) = chosen.name {
                let label = format!("{}: page {number}", o.label);
                boxes::side(&page, &options.render, name, &label)?;
            }
            // The pass budget by the banding switches and the output bitmap.
            let bits = match (halftone.is_some(), samples) {
                (true, _) => 1,
                (false, Samples::Gray) => 8,
                (false, Samples::Rgb) => 24,
                (false, Samples::Rgba) => 32,
            };
            let bitmap = output_bitmap(&page, &options.render, factor, bits);
            options.render.pass_bytes = pass_bytes(plan, device_path, bitmap);
            // The render itself puts the page warnings into `Preview::warnings` — a loop of our own
            // over them would repeat them; the document's do not, they are above. The default
            // screen on the device path takes the 16-bit screen input.
            //
            if let (true, Some(screen)) = (device_path, &screen) {
                let page = ifpdf_preview::screen_page(doc, &page, &options)
                    .map_err(|e| api(&e, &o.label, number))?;
                let bytes = page
                    .halftone(screen)
                    .and_then(|one| onebit_bytes(&one, format, &file, compression1))
                    .map_err(|e| encode_error(&o.label, number, e))?;
                stepped.warnings(report, lines(&page.warnings));
                super::omitted::records(report, (index, &o.label, number), &page.omitted)?;
                emit(output, n, &bytes, &mut stream, files)?;
                continue;
            }
            let device = alpha.as_ref().map(|profiles| {
                let mut device = options.clone();
                device.transparent = true;
                device.target = None;
                device.render.keys.force.overprint_off = false;
                device.render.glyph_bitmap_in_compositor = false;
                on_device(plan, samples, profiles, &mut device.render);
                device
            });
            // `png16m`, `pngalpha`, `png16malpha`, `pnggray`: the rows into the PNG
            // writer, the same bytes as `page_file`.
            if format == Format::Png && halftone.is_none() && factor < 2 {
                let mut png = PngFile {
                    png: PngRows::at(file.resolution, Some(file_profile(samples, &file))),
                    error: None,
                };
                let rows = if device_path {
                    ifpdf_preview::device_rows_max_k(doc, &page, &options, k, &mut png)
                } else if let Some(device) = &device {
                    transparency::rows(doc, &page, (device, &options), k, &mut png)
                } else {
                    ifpdf_preview::proof_rows_max_k(doc, &page, &options, k, samples, &mut png)
                };
                let encode = |e: EncodeError| encode_error(&o.label, number, e);
                if let Some(error) = png.error.take() {
                    return Err(encode(error));
                }
                let rows = rows.map_err(|e| api(&e, &o.label, number))?;
                let bytes = png.png.finish().map_err(encode)?;
                stepped.warnings(report, lines(&rows.warnings));
                super::omitted::records(report, (index, &o.label, number), &rows.omitted)?;
                emit(output, n, &bytes, &mut stream, files)?;
                continue;
            }
            let (image, warnings, set) = if device_path {
                let page = ifpdf_preview::device_max_k(doc, &page, &options, k)
                    .map_err(|e| api(&e, &o.label, number))?;
                (page.image, page.warnings, page.omitted)
            } else if let Some(device) = &device {
                let mut whole = transparency::Whole::new();
                let page = transparency::rows(doc, &page, (device, &options), k, &mut whole)
                    .map_err(|e| api(&e, &o.label, number))?;
                (whole.0, page.warnings, page.omitted)
            } else {
                // The image without a whole composite: the same pixels as `preview_max_k` and
                // `pixels`.
                let proof = ifpdf_preview::proof_image_max_k(doc, &page, &options, k, samples)
                    .map_err(|e| api(&e, &o.label, number))?;
                (proof.image, proof.warnings, proof.omitted)
            };
            let bytes = match halftone {
                Some(halftone) => {
                    // The diffusion sums the blocks of the full-size image itself.
                    onebit_file(&image, halftone, format, &file, compression1)
                }
                None => {
                    let image = scaled(image, factor, &o.label, number)?;
                    page_file(&image, format, &file)
                }
            }
            .map_err(|e| encode_error(&o.label, number, e))?;
            stepped.warnings(report, lines(&warnings));
            super::omitted::records(report, (index, &o.label, number), &set)?;
            match joined {
                Some(joined) => joined.add(&bytes)?,
                None => emit(output, n, &bytes, &mut stream, files)?,
            }
        }
    }
    // Without `%d` — files in a row into one file or into stdout (R7), as in gs; the pages of a
    // TIFF are joined already, the one page of it is the file.
    if n > 0 && joined.is_none() {
        match output {
            Output::Stdout => report.data = stream,
            Output::File(t) if t.number.is_none() => files.put(&t.name(1), &stream)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{parse, plan};
    use super::*;

    fn plan_of(args: &[&str]) -> Plan {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let mut read = |_: &str| -> Result<String, String> { Err("no @-files".into()) };
        let items = parse::parse(&args, &mut read).expect("the switches parse");
        plan::plan(&items, None).expect("the plan builds")
    }

    /// The banding switches set the pass budget of a page by D6. Rollback RB11
    /// (`-dBandBufferSpace` read as `BandSpace`) turns the pair rows red.
    #[test]
    fn banding_switches_set_the_budget() {
        let budget = |device: &str, extra: &[&str], device_path: bool, bitmap: u64| {
            let device = format!("-sDEVICE={device}");
            let mut args = vec![device.as_str(), "-o", "out_%d.png"];
            args.extend_from_slice(extra);
            pass_bytes(&plan_of(&args), device_path, bitmap)
        };
        let png = |extra: &[&str]| budget("png16m", extra, false, 1000);
        let (big, small) = ("-dBufferSpace=1073741824", "-dBandBufferSpace=268435456");
        assert_eq!(png(&[]), PASS_BYTES, "no switch");
        assert_eq!(png(&[big]), 1 << 30, "-dBufferSpace at or above the floor");
        assert_eq!(
            png(&["-dBufferSpace=4000000"]),
            PASS_FLOOR,
            "below the floor"
        );
        assert_eq!(png(&["-dBufferSpace=0"]), PASS_FLOOR, "0: the floor");
        assert_eq!(png(&[big, small]), 256 << 20, "-dBandBufferSpace wins");
        let (small_any, big_band) = ("-dBufferSpace=268435456", "-dBandBufferSpace=1073741824");
        assert_eq!(
            png(&[small_any, big_band]),
            1 << 30,
            "in both orders of size"
        );
        // `-dMaxBitmap=X`: one pass for an output bitmap of X bytes, the budget for X + 1.
        let max = |bitmap| budget("png16m", &["-dMaxBitmap=1000", big], false, bitmap);
        assert_eq!(max(1000), 0, "the output bitmap at -dMaxBitmap");
        assert_eq!(max(1001), 1 << 30, "the output bitmap above -dMaxBitmap");
        assert_eq!(
            png(&["-dBandHeight=100"]),
            PASS_BYTES,
            "-dBandHeight: no change"
        );
        assert_eq!(
            budget("pbmraw", &[big], true, 1000),
            0,
            "the device path of pbmraw"
        );
        // The bitmap `-dMaxBitmap` is compared with: the output image at `-r`, the bits of its
        // pixel, the downscale factor; k plays no part. At 72 ppi a pixel is a point of the media
        // box.
        let bitmap = |media: &str, factor, bits| {
            let doc = one_page(media);
            let page = doc.page(1).expect("page 1").expect("page");
            output_bitmap(&page, &ifpdf_render::Options::new(72), factor, bits)
        };
        assert_eq!(bitmap("0 0 595 842", 1, 24), 595 * 842 * 3, "A4 png16m");
        assert_eq!(
            bitmap("0 0 600 800", 4, 8),
            (600 / 4) * (800 / 4),
            "a downscale factor of 4"
        );
        assert_eq!(bitmap("0 0 600 800", 1, 1), 600 * 800 / 8, "a 1-bit sample");
        // The CMYK and separation devices: the same rule for `ifpdf-separate`, the bitmap of the
        // four process samples at the bits of the device.
        let separate = |device: &str, extra: &[&str]| {
            let device = format!("-sDEVICE={device}");
            let mut args = vec![device.as_str(), "-r72", "-o", "out_%d.tif"];
            args.extend_from_slice(extra);
            let doc = one_page("0 0 600 800");
            let page = doc.page(1).expect("page 1").expect("page");
            let render = ifpdf_render::Options::new(72);
            super::super::raster::separate(&plan_of(&args), &page, &render)
                .expect("a CMYK device")
                .pass_bytes
        };
        for (device, extra, bytes) in [
            ("tiffsep", None, 600 * 800 * 4),
            ("tiffsep", Some("-dDownScaleFactor=2"), 300 * 400 * 4),
            ("tiffsep1", None, 600 * 800 * 4 / 8),
            ("tiff64nc", None, 600 * 800 * 4 * 2),
        ] {
            let with = |max: Option<u32>| {
                let max = max.map(|bytes| format!("-dMaxBitmap={bytes}"));
                let extra: Vec<&str> = extra.into_iter().chain(max.as_deref()).collect();
                separate(device, &extra)
            };
            let case = format!("{device} {extra:?}");
            assert_eq!(with(Some(bytes)), 0, "{case}: the bitmap at -dMaxBitmap");
            assert_eq!(with(Some(bytes - 1)), PASS_BYTES, "{case}: above it");
            assert_eq!(with(None), PASS_BYTES, "{case}: no switch");
        }
    }

    /// Beside a pair of axes the limits are those of the larger one, not of the default ppi of the
    /// device, which no page at a low resolution shows.
    #[test]
    fn limits_follow_the_larger_axis() {
        let plan = plan_of(&["-sDEVICE=png16m", "-r2400x1200", "-o", "out_%d.png"]);
        let (ours, want) = (
            render_options(&plan, 1, true),
            ifpdf_render::Options::new(2400),
        );
        assert_eq!((ours.limits, ours.color), (want.limits, want.color));
        assert_eq!(ours.axes(), [2400.0, 1200.0]);
    }

    /// A page file over its ceiling reaches the command line as `separate.limit` with
    /// the ceiling, any other failure as `internal.encode`.
    #[test]
    fn page_file_over_its_ceiling_is_separate_limit() {
        let image = Image {
            width: 16,
            height: 16,
            samples: Samples::Rgb,
            data: vec![0; 16 * 16 * 3],
        };
        let params = FileParams {
            resolution: [72.0; 2],
            quality: 75,
            compression: TiffCompression::None,
            icc: Vec::new(),
            icc_name: None,
            cap: 100,
        };
        let error = |format| {
            let error = page_file(&image, format, &params).expect_err("no file");
            encode_error("in.pdf", 3, error)
        };
        let limit = error(Format::Tiff);
        assert_eq!(limit.code, "separate.limit", "{}", limit.text);
        assert_eq!(
            limit.text,
            "in.pdf: page 3: the page file exceeds the limit of 100 bytes; lower the resolution"
        );
        assert_eq!(error(Format::Pbm).code, "internal.encode");
    }

    /// A one-page file of the media box `media`, without content.
    fn one_page(media: &str) -> ifpdf_model::Document {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [{media}] >>"),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        ifpdf_model::Document::open(
            ifpdf_model::Bytes::from(out),
            &ifpdf_model::Limits::default(),
        )
        .expect("the file opens")
    }
}
