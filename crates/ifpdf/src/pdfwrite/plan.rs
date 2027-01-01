//! Step 4 of the `pdfwrite` pipeline: the check of 'not ready' keys and the transformation steps
//! over the output document: `ifpdf_transform::Plan` from the keys and one call of
//! `ifpdf_transform::run`, then the steps of the neighbouring tasks — by 'Junction with
//! neighbouring tasks'. The order of the steps: `ifpdf_transform`, `images`, text to outlines.
//!
//!
//!
//!
//!

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_content::edit::annots::Annotations;
use ifpdf_font::embed::{self, Embed, Reason, Report, Unavailable};
use ifpdf_model::{Document, ErrorKind, ObjId, OutputIntent, Version, Warning};
use ifpdf_text_paths::{Invisible, TextPaths, Unembedded};
// The `Intent` of the field `ColorTarget::intent` is the `ifpdf_color` type (it is not at the root
// of `ifpdf_transform`).
use ifpdf_color::Intent;
use ifpdf_transform::{
    BlackPaint, Blend, ColorTarget, ImageEncode, KeepCmyk, Limits, Model, OutputIntentRule,
    Overprint, Sources, code,
};

use super::keys::{
    self, COLOUR_MANAGEMENT, COLOUR_UNSUPPORTED, PROFILES, State, UNSUPPORTED_WITH_CONVERSION,
};
use super::preset;

#[path = "images.rs"]
pub mod images;
use crate::CliError;
use crate::gs::cond::{Budget, Embedded, embedded, icc_space, intent_index};
use crate::gs::exec;
use crate::gs::parse::{Switch, Value};
use crate::gs::pdfmark::Condition;
use crate::gs::plan::Plan;
use crate::gs::switches::Kind;

/// The first key 'not ready' in order — code 1 before the write, no file; the text is by the
/// owner of the row.
pub fn check(switches: &[Switch]) -> Result<(), CliError> {
    for switch in switches {
        if let keys::Found::Row(key) = keys::find(switch)
            && key.state == State::NotReady
        {
            return Err(CliError::new(
                "switch.not_ready",
                format!("{}: {}", switch.raw, key.hint),
            ));
        }
    }
    Ok(())
}

/// The result of the steps [`apply`].
#[derive(Debug, Default)]
pub struct Steps {
    /// The `Warning:` lines of the steps in order.
    pub warnings: Vec<String>,
    /// A step removed content: the unreachable is not written.
    pub strip: bool,
    /// Pages (from 1) these steps made one image.
    pub flattened: Vec<usize>,
    /// The lines of `warnings`, for [`Steps::line_once`].
    known: exec::Lines,
}

/// The line of colours written in DeviceN, one for a run: no number, which differs from file to file
/// of `%d`.
pub(super) const OVERPRINT: &str = "ISO 32000-2, 8.6.7: colours under overprint mode 1 written in \
                                    DeviceN of the four process inks, so that they cover what lies \
                                    beneath";

/// What the steps go by besides the switches.
pub struct Colours<'a> {
    /// The conversion of `-sColorConversionStrategy` ([`colors`]).
    pub target: Option<ColorTarget>,
    /// The profiles of `-dBlackText` and `-dBlackVector`; `None`: those of the switches.
    pub black: Option<Arc<ifpdf_color::Profiles>>,
    /// The output condition of the definitions, applied to the document only after these steps.
    pub condition: Condition,
    /// As in [`Raster::removed`].
    pub removed: Option<&'a [OutputIntent]>,
    /// The number of inputs with pages in the document besides the first.
    pub more: usize,
}

/// What gives a page flattened after [`apply`] its colour besides the switches.
#[derive(Clone, Copy)]
pub struct Raster<'a> {
    /// The conversion of the document.
    pub target: Option<&'a ColorTarget>,
    /// The output intents taken out of the catalog, where a join has pages for different print
    /// conditions: each way flattens to the one it would find there. Their objects stay in the
    /// document until it is written.
    pub removed: Option<&'a [OutputIntent]>,
}

/// The transformation steps over the output document in the order of the module: one
/// `ifpdf_transform::run` with the fields `black`, `annotations`, `colors` (the result of
/// [`colors`]), `settings` and `flatten` — only if the plan has a step, without it the output is as
/// before; then `images`, text to outlines or the rotation of the pages; keys with a `Plan` field
/// that does not exist yet are 'not ready' ([`check`]). `label` is the label of the document in the
/// warning and error lines (in a merged one — of the first input), `written` the version the output
/// is written in, `strict` turns a `switch.ignored` line into an error. A step error is code 1, no
/// file.
///
///
pub fn apply(
    doc: &mut Document,
    switches: &[Switch],
    annotations: Option<&Annotations>,
    colours: Colours<'_>,
    written: Version,
    strict: bool,
    label: &str,
) -> Result<Steps, CliError> {
    let mut steps = Steps::default();
    let Colours {
        target: colors,
        black,
        condition,
        removed,
        more,
    } = colours;
    let raster = Raster {
        target: colors.as_ref(),
        removed,
    };
    // `Plan` is `#[non_exhaustive]`: fields one at a time.
    let mut plan = ifpdf_transform::Plan::default();
    plan.settings = settings(switches);
    plan.flatten = flatten(doc, switches, raster, condition, written, label)?;
    let fixed = fixed(doc, switches)?;
    plan.black = black_paint_of(switches, colors.is_some(), Kind::Cmyk, refused_here)?;
    if let (Some(step), Some(set)) = (&mut plan.black, black) {
        step.sources = set;
    }
    plan.annotations = annotations.cloned();
    plan.colors = colors;
    if let Some(scope) = inks(switches, plan.colors.as_ref())? {
        plan.inks = Some(ifpdf_transform::InksConvert {
            inks: vec!["*".to_string()],
            ..Default::default()
        });
        plan.inks_scope = scope;
    }
    // One switch sets both transforms' fields.
    plan.keep_unconverted = images::keep_unconverted(switches);
    if plan.settings != ifpdf_transform::Settings::default()
        || plan.black.is_some()
        || plan.annotations.is_some()
        || plan.colors.is_some()
        || plan.flatten.is_some()
    {
        // Flattening lays out the text of own appearances with the render's glyph gauge; a font
        // library that cannot start leaves no gauge, and such text refuses with
        // `annots.own_view`.
        let gauge = match plan.annotations {
            Some(_) => ifpdf_render::GaugeFonts::new(&ifpdf_render::Options::default())
                .ok()
                .map(Gauge),
            None => None,
        };
        let mut limits = Limits::default();
        limits.threads = threads();
        // `Report::black` is not printed, as in gs.
        let report = match &gauge {
            Some(gauge) => ifpdf_transform::run_gauged(doc, &plan, &limits, gauge),
            None => ifpdf_transform::run(doc, &plan, &limits),
        }
        .map_err(|e| transform_error(&e, label))?;
        steps.strip = report.strip_unreachable();
        if let Some(a) = &report.annotations {
            for w in &a.warnings {
                let place = w
                    .object
                    .map(|id| format!(" [obj {} {}]", id.num, id.r#gen))
                    .unwrap_or_default();
                steps.line(w.code, label, &format!("{}{place}", w.text));
            }
        }
        for w in &report.warnings {
            steps.line(
                &w.code,
                label,
                &format!("{}{}", w.message, places(&w.places)),
            );
        }
        if report.devicen + report.devicen_settings > 0 {
            // The report counts for the whole document and names no page.
            let label = match more {
                0 => label.to_owned(),
                1 => format!("{label} and 1 more input"),
                more => format!("{label} and {more} more inputs"),
            };
            steps.line(ifpdf_content::BY_STANDARD, &label, OVERPRINT);
        }
        // The rasters of this flattening stay open to the image step, as in gs.
        if let Some(flat) = &report.flatten {
            for w in &flat.warnings {
                steps.line(w.code, label, &w.text);
            }
            // The words of the conversion that flattens where this step does not.
            if let (Some(code), 1..) = (fixed, flat.pages.len()) {
                let text = format!("flatten: {} object(s)", flat.pages.len());
                steps.line(code, label, &text);
            }
            let pages = flat.pages.iter();
            let pages = pages.filter_map(|p| usize::try_from(p.page).ok());
            steps.flattened.extend(pages.map(|page| page + 1));
        }
    }
    images::run(doc, switches, label, &mut steps)?;
    if outlines(switches) {
        for w in text_paths(doc, label)? {
            steps.line(w.code, label, &w.text);
        }
    } else {
        rotate(doc, switches, strict, label, &mut steps)?;
    }
    Ok(steps)
}

/// `-dAutoRotatePages=/PageByPage` and `=/All`. After the flattening: a flattened page has
/// no text. Not beside `-dNoOutputFonts`, as in gs.
fn rotate(
    doc: &mut Document,
    switches: &[Switch],
    strict: bool,
    label: &str,
    steps: &mut Steps,
) -> Result<(), CliError> {
    let Some(switch) =
        last(switches, "AutoRotatePages").filter(|s| keys::state(s) == Some(State::Base))
    else {
        return Ok(());
    };
    let all = switch.value.text() == Some("All");
    let left = super::turn::run(doc, all, threads())
        .map_err(|e| CliError::new(e.kind.code(), format!("{label}: {}", e.message)))?;
    for (page, text) in left {
        let text = format!("page {page}: {text}");
        steps.warnings.push(preset::note(switch, &text, strict)?);
    }
    Ok(())
}

impl Steps {
    /// [`Steps::line`] unless the same line is already printed: a note both document transforms
    /// give for one mask.
    pub(crate) fn line_once(&mut self, code: &str, label: &str, text: &str) {
        if !exec::repair_code(code) {
            let line = format!("Warning: {code}: {label}: {text}");
            self.known.once(&mut self.warnings, line);
        }
    }

    /// A `Warning: <code>: <label>: <text>` line; repair codes only by the end line
    /// (`exec`).
    pub(crate) fn line(&mut self, code: &str, label: &str, text: &str) {
        if !exec::repair_code(code) {
            self.warnings
                .push(format!("Warning: {code}: {label}: {text}"));
        }
    }
}

/// The glyph gauge of flattening: the render's font library, a sink per document read.
///
struct Gauge(ifpdf_render::GaugeFonts);

impl ifpdf_transform::GlyphGauge for Gauge {
    fn sink<'d>(&'d self, doc: &'d Document) -> Box<dyn ifpdf_content::Sink + 'd> {
        Box::new(self.0.gauge(doc))
    }
}

/// Places as a line: ` [obj N G, …]`; without places — empty.
pub(crate) fn places(places: &[String]) -> String {
    if places.is_empty() {
        String::new()
    } else {
        format!(" [{}]", places.join(", "))
    }
}

/// A `run` error — code 1, no file, the code as is ([`static_code`]); the text is
/// `<label>: <text without the code> [places]`, as for [`text_paths`].
pub(crate) fn transform_error(e: &ifpdf_transform::Error, label: &str) -> CliError {
    CliError::new(
        static_code(&e.code),
        format!("{label}: {}{}", e.message, places(&e.places)),
    )
}

/// `-dNoOutputFonts`.
fn outlines(switches: &[Switch]) -> bool {
    acts(switches, "NoOutputFonts")
}

/// The last value of the key `name` applies, and its table row is done by a step.
fn acts(switches: &[Switch], name: &str) -> bool {
    last(switches, name).is_some_and(|s| keys::state(s) == Some(State::Base))
}

/// What leaves the graphics states. `-dPreserveHalftoneInfo` is `false` in gs without the key
/// too; here only the key removes halftones.
fn settings(switches: &[Switch]) -> ifpdf_transform::Settings {
    let mut settings = ifpdf_transform::Settings::default();
    settings.overprint = acts(switches, "PreserveOverprintSettings");
    settings.black_generation = acts(switches, "UCRandBGInfo");
    settings.transfer = acts(switches, "TransferFunctionInfo");
    settings.halftone = acts(switches, "PreserveHalftoneInfo");
    settings
}

/// `-dPDFX=1`, `=3` and `-dPDFA=1` flatten to their output condition: before the image step where it
/// is known there ([`flatten_to_condition`]), else after the definition file.
fn to_condition(switches: &[Switch]) -> bool {
    pdfx_keys(switches).is_some_and(|k| k.mode != ifpdf_pdfx::Mode::X4)
        || pdfa_keys(switches).is_some_and(|k| k.part.name == ifpdf_pdfa::A1B.name)
}

/// `-dHaveTransparency=false` acts by itself: not beside the keys of [`to_condition`].
fn flattens_on_request(switches: &[Switch]) -> bool {
    acts(switches, "HaveTransparency") && !to_condition(switches)
}

/// The last `-dCompatibilityLevel` lowers below 1.4; `-dPDFX` sets the version itself.
fn lowers(switches: &[Switch]) -> bool {
    pdfx_keys(switches).is_none()
        && super::level(switches)
            .is_ok_and(|v| v.is_some_and(|v| v < Version { major: 1, minor: 4 }))
}

/// Some page can be flattened under these switches.
fn flattens_pages(switches: &[Switch]) -> bool {
    acts(switches, "HaveTransparency") || to_condition(switches) || lowers(switches)
}

/// A level below 1.4 flattens as `-dHaveTransparency=false` where the document has a transparent
/// page, so that the image keys, the rotation and the outlines see the raster. Without one
/// [`change_version`](super::change_version) takes the keys of transparency out. Not under
/// `-dPDFA`: part 1 has [`flatten_to_condition`]. Beside a conversion that leaves objects as
/// written it flattens too: `ifpdf-transform` does not take both in one run.
///
fn flattens_for_level(doc: &Document, switches: &[Switch], converts: bool) -> bool {
    lowers(switches)
        && pdfa_keys(switches).is_none()
        && !(converts && images::keep_unconverted(switches))
        && transparent(doc, switches)
}

/// The document has a transparent page.
fn transparent(doc: &Document, switches: &[Switch]) -> bool {
    let limits = ifpdf_flatten::Limits::for_ppi(ppi(switches));
    ifpdf_flatten::transparent(doc, &limits, threads())
}

/// The code of the line on pages [`flatten`] made images under the keys of [`to_condition`]; `None`:
/// no line, as for the other keys that flatten.
fn fixed(doc: &Document, switches: &[Switch]) -> Result<Option<&'static str>, CliError> {
    Ok(match (pdfx_keys(switches), to_condition(switches)) {
        (_, false) => None,
        (Some(_), true) => Some(ifpdf_pdfx::FIXED),
        (None, true) => (!lowers_first(doc, switches)?).then_some(ifpdf_pdfa::FIXED),
    })
}

/// A level below 1.4 lowers the document: under `-dPDFA=1` the lowering flattens, before the
/// conversion to PDF/A.
fn lowers_first(doc: &Document, switches: &[Switch]) -> Result<bool, CliError> {
    let present = doc.version().max(doc.header());
    let change = super::change(switches, present)?;
    Ok(lowers(switches) && matches!(change, super::Change::Lower(_)))
}

/// The output condition of [`to_condition`] where the pages can become images before the image
/// step: the one [`version_flatten`] or [`pdfa_flatten`] would find after it. `given`: the
/// definitions, not yet in the document. `None`: no condition, or beside a conversion one that is
/// not its destination, which `ifpdf_transform` does not flatten to in the same run: these pages
/// are left to the later step.
fn condition_before(
    doc: &Document,
    switches: &[Switch],
    raster: Raster<'_>,
    given: &Condition,
    label: &str,
) -> Result<Option<Arc<[u8]>>, CliError> {
    let pdfx = pdfx_keys(switches);
    if pdfx
        .as_ref()
        .is_some_and(|keys| keys.mode == ifpdf_pdfx::Mode::X4)
    {
        return Ok(None);
    }
    let subtype: Option<&[u8]> = match pdfx {
        Some(_) => Some(b"GTS_PDFX"),
        None if lowers_first(doc, switches)? => None,
        None => Some(b"GTS_PDFA1"),
    };
    let of_definition = match (given, subtype) {
        (Condition::Document, _) => None,
        (Condition::NotCmyk(_), _) => Some(None),
        (Condition::Cmyk { profile, .. }, None) => Some(Some(profile.clone())),
        (Condition::Cmyk { pdfx, .. }, Some(b"GTS_PDFX")) => Some(pdfx.clone()),
        (Condition::Cmyk { pdfa, .. }, Some(_)) => Some(pdfa.clone()),
    };
    let of_document = || condition(doc, label, subtype, raster.removed);
    let Some(colors) = raster.target else {
        return of_definition.map_or_else(of_document, Ok);
    };
    if colors.model != Model::Cmyk {
        return Ok(None);
    }
    let own = || Some(colors.destination.clone());
    let found = match (of_definition, &colors.output_intent) {
        (Some(Some(profile)), _) => {
            return Ok(own().filter(|own| *own == profile));
        }
        (Some(None), _) | (None, Some(OutputIntentRule::Drop)) => false,
        // The intents stay: the first input is made for the destination.
        (None, None) => of_document()?.is_some(),
    };
    // PDF/A-1 has a condition of its own only.
    let last = subtype != Some(b"GTS_PDFA1");
    Ok(own().filter(|_| found || last))
}

/// The flattening to the output condition before the image step: `None` where a later step does it or
/// refuses, or no page is transparent.
fn flatten_to_condition(
    doc: &Document,
    switches: &[Switch],
    raster: Raster<'_>,
    given: &Condition,
    label: &str,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    let Some(condition) = condition_before(doc, switches, raster, given, label)? else {
        return Ok(None);
    };
    let two = Version { major: 2, minor: 0 };
    // `convert` refuses such a document (`pdfx.version`).
    let refused = pdfx_keys(switches).is_some() && doc.version().max(doc.header()) >= two;
    let keeps = raster.target.is_some() && images::keep_unconverted(switches);
    if refused || keeps || !transparent(doc, switches) {
        return Ok(None);
    }
    lowering(switches, raster.target, Some(condition)).map(Some)
}

/// `-dHaveTransparency=false` and a level below 1.4: the pages transparent by Annex Q become one
/// image. Beside `-dPDFX=1`, `=3` and `-dPDFA=1` too, in the output condition
/// ([`flatten_to_condition`]).
fn flatten(
    doc: &Document,
    switches: &[Switch],
    raster: Raster<'_>,
    given: Condition,
    written: Version,
    label: &str,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    if to_condition(switches) {
        return flatten_to_condition(doc, switches, raster, &given, label);
    }
    let colors = raster.target;
    if !flattens_on_request(switches) && !flattens_for_level(doc, switches, colors.is_some()) {
        return Ok(None);
    }
    let condition = match (colors, given) {
        (Some(_), _) | (None, Condition::NotCmyk(_)) => None,
        (None, Condition::Document) => condition(doc, label, None, raster.removed)?,
        (None, Condition::Cmyk { profile, .. }) => Some(profile),
    };
    let color = raster_color(switches, colors, condition)?;
    // `/DeviceN` of more than 8 colourants came with PDF 1.5.
    let few = written < (Version { major: 1, minor: 5 });
    Ok(Some(ifpdf_flatten::Flatten {
        ppi: ppi(switches),
        color,
        annotations: ifpdf_flatten::Annotations::Render,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: if few { 8 } else { 32 },
    }))
}

/// The colour of flattened pages, one rule for every way that flattens. Under a conversion the
/// profiles and the model are those of `colors`; else the sources are those of [`profiles`], their
/// spaces checked as by [`colors`](fn@colors). `condition` is the CMYK profile of the output
/// condition where the raster goes into it: DeviceCMYK keeps its numbers there, whatever
/// `-sDefaultCMYKProfile` (decision 2). Without both the raster is DeviceRGB as in gs, of
/// `-sOutputICCProfile` when that is an RGB profile.
fn raster_color(
    switches: &[Switch],
    colors: Option<&ColorTarget>,
    condition: Option<Arc<[u8]>>,
) -> Result<ifpdf_flatten::Color, CliError> {
    let mut color = match colors {
        Some(colors) => converted_color(colors),
        None => source_color(switches)?,
    };
    color.management = management(switches);
    if let Some(condition) = condition {
        (color.target, color.cmyk) = (ifpdf_flatten::Target::Cmyk, condition);
    } else if colors.is_none() {
        let given = read(switches, "OutputICCProfile")?;
        // The data space of the header: ICC.1:2010, 7.2.6, bytes 16-19.
        if let Some(given) = given.filter(|p| p.get(16..20) == Some(b"RGB ".as_slice())) {
            color.rgb = given;
        }
    }
    Ok(color)
}

/// The colour of a document under a conversion: its model and its profiles.
fn converted_color(colors: &ColorTarget) -> ifpdf_flatten::Color {
    let Sources { gray, rgb, cmyk } = colors.sources.clone();
    let mut color = ifpdf_flatten::Color {
        gray,
        rgb,
        cmyk,
        target: ifpdf_flatten::Target::Cmyk,
        bpc: colors.bpc,
        management: ifpdf_flatten::Management::default(),
    };
    let own = colors.destination.clone();
    match colors.model {
        Model::Gray => (color.target, color.gray) = (ifpdf_flatten::Target::Gray, own),
        Model::Rgb => (color.target, color.rgb) = (ifpdf_flatten::Target::Rgb, own),
        Model::Cmyk => color.cmyk = own,
    }
    color
}

/// The colour of a document without a conversion: DeviceRGB from the profiles of the keys.
fn source_color(switches: &[Switch]) -> Result<ifpdf_flatten::Color, CliError> {
    for switch in switches
        .iter()
        .filter(|s| is_last_of(switches, s, &PROFILES[..3]))
    {
        if let Some(path) = switch.value.text() {
            exec::profile(&switch.name, &switch.raw, path, Kind::Cmyk)?;
        }
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let or = |name: &str, bytes: &[u8]| -> Result<Arc<[u8]>, CliError> {
        Ok(read(switches, name)?.unwrap_or_else(|| Arc::from(bytes)))
    };
    Ok(ifpdf_flatten::Color {
        gray: or("DefaultGrayProfile", b.gray)?,
        rgb: or("DefaultRGBProfile", b.rgb)?,
        cmyk: or("DefaultCMYKProfile", b.cmyk)?,
        target: ifpdf_flatten::Target::Rgb,
        bpc: black_point(last(switches, "BlackPtComp").map(|s| &s.value)),
        management: ifpdf_flatten::Management::default(),
    })
}

/// The intents and the black of `-dRenderIntent` and `-dKPreserve`, and of the keys of the kinds with
/// the black point compensation; a value the key does not name is none.
fn management(switches: &[Switch]) -> ifpdf_flatten::Management {
    let value = |name: &str| last(switches, name).map(|s| &s.value);
    let mut management = ifpdf_flatten::Management::default();
    management.intent = intent(value("RenderIntent"));
    for (kind, [of_intent, of_point, of_black, _]) in KIND_KEYS {
        let at = kind.index();
        if let Some(slot) = management.kinds.get_mut(at) {
            *slot = intent(value(of_intent));
        }
        if let Some(slot) = management.kinds_bpc.get_mut(at) {
            *slot = kind_point(value(of_point));
        }
        if let Some(slot) = management.kinds_black.get_mut(at) {
            *slot = kind_black(value(of_black));
        }
    }
    management.keep_black = keep_black(value("KPreserve"));
    management
}

/// The keys of the kinds of marks: the intent, the black point compensation, the black, the profile.
const KIND_KEYS: [(ifpdf_color::Kind, [&str; 4]); 3] = [
    (
        ifpdf_color::Kind::Vector,
        [
            "VectorIntent",
            "VectorBlackPt",
            "VectorKPreserve",
            "VectorICCProfile",
        ],
    ),
    (
        ifpdf_color::Kind::Text,
        [
            "TextIntent",
            "TextBlackPt",
            "TextKPreserve",
            "TextICCProfile",
        ],
    ),
    (
        ifpdf_color::Kind::Image,
        [
            "ImageIntent",
            "ImageBlackPt",
            "ImageKPreserve",
            "ImageICCProfile",
        ],
    ),
];

/// The resolution of flattened pages: the larger value of `-r`, 720 without it, as in gs.
///
fn ppi(switches: &[Switch]) -> u32 {
    match last(switches, "r").map(|s| &s.value) {
        Some(Value::Res(x, y)) => x.max(*y).round().clamp(1.0, f64::from(u32::MAX)) as u32,
        _ => 720,
    }
}

fn uneven(value: &Value) -> bool {
    matches!(value, Value::Res(x, y) if x != y)
}

/// The keys that ask of a flattened page what its raster cannot give, a line each, where pages
/// (`flattened`) became images: two resolutions, `-dOverrideICC=true` (a strategy applies it before
/// the flattening), `-dUseFastColor=true`, the output profile of a kind of marks (an image has one
/// colour space, ISO 32000-2, Table 87). Called once per run, before the write: `strict` makes the
/// first an error.
pub fn beyond_a_raster(
    switches: &[Switch],
    flattened: &[usize],
    strict: bool,
) -> Result<Vec<String>, CliError> {
    if flattened.is_empty() {
        return Ok(Vec::new());
    }
    let mut lines = Vec::new();
    if let Some(r) = last(switches, "r").filter(|r| uneven(&r.value)) {
        let text = format!(
            "flattened pages have one resolution on both axes, {} here",
            ppi(switches)
        );
        lines.push(preset::note(r, &text, strict)?);
    }
    if let Some(key) = last(switches, "OverrideICC")
        && override_embedded(Some(&key.value))
        && conversion(switches).is_none()
    {
        let text = "the embedded profiles give the colour of flattened pages";
        lines.push(preset::note(key, text, strict)?);
    }
    if let Some(key) = last(switches, "UseFastColor")
        && key.value == Value::Bool(true)
    {
        let text = "the colour of flattened pages goes through ICC profiles";
        lines.push(preset::note(key, text, strict)?);
    }
    for (_, [.., name]) in KIND_KEYS {
        if let Some(key) = last(switches, name) {
            let text = "a flattened page has one output profile";
            lines.push(preset::note(key, text, strict)?);
        }
    }
    Ok(lines)
}

/// `-r<x>x<y>` of two values with `-dHaveTransparency=false`: the raster of a page has one
/// resolution. The switches alone decide, before an input is read.
pub(crate) fn one_resolution(switches: &[Switch]) -> Result<(), CliError> {
    match last(switches, "r") {
        Some(r) if acts(switches, "HaveTransparency") && uneven(&r.value) => Err(CliError::new(
            "switch.unsupported",
            format!(
                "{}: with -dHaveTransparency=false: one resolution for both axes",
                r.raw
            ),
        )),
        _ => Ok(()),
    }
}

/// Text to outlines in gs mode: invisible text is removed, a non-embedded font — the outlines of
/// the render's substitution. The error is the code `ifpdf-text-paths`, the text is `<label>:
/// <text and places>`.
fn text_paths(doc: &mut Document, label: &str) -> Result<Vec<Warning>, CliError> {
    let plan = TextPaths {
        invisible: Some(Invisible::Drop),
        unembedded: Some(Unembedded::Substitute),
        modified: None,
    };
    match ifpdf_text_paths::run(doc, &plan, &ifpdf_text_paths::Limits::default()) {
        Ok(report) => Ok(report.warnings),
        Err(e) => {
            // `Display` of the error is `<code>: <text and places>`: there is one code in the CLI
            // line.
            let full = e.to_string();
            let prefix = format!("{}: ", e.code);
            let rest = full.strip_prefix(&prefix).unwrap_or(&full);
            Err(CliError::new(e.code, format!("{label}: {rest}")))
        }
    }
}

/// The threads of the conversion: the cores of the machine. `-dNumRenderingThreads` has no action
/// here, as in gs; the output does not depend on the number.
fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    ifpdf_host::Resources::for_machine(cores, None).0.threads
}

/// The last key named `name`: the last value in the line applies.
fn last<'s>(switches: &'s [Switch], name: &str) -> Option<&'s Switch> {
    switches.iter().rev().find(|s| s.name == name)
}

/// `switch`, one of `switches`, is named by `names` and is [`last`] of its name: the profile
/// checks keep the line order and open only the value that acts.
fn is_last_of(switches: &[Switch], switch: &Switch, names: &[&str]) -> bool {
    names.contains(&switch.name.as_str())
        && last(switches, &switch.name).is_some_and(|l| std::ptr::eq(l, switch))
}

/// `-dBlackText`, `-dBlackVector` → [`BlackPaint`]: the step exists if the effective value of at
/// least one is `true`. Thresholds are the last `-dBlackThresholdL`, `-dBlackThresholdC`, without
/// them 90 and 3 (`U`, measurement §2); sources are [`profiles`], their output profile is P T9.
/// Before the step — the refusal of colour management keys and, without conversion (`converting`),
/// the check of the profile space: under conversion `-sDefault*Profile` was checked by [`colors`],
/// P — `run` (`transform.destination`); with a gray and RGB target the step writes in that model.
/// `kind` is the family the space of `-sOutputICCProfile` is checked for: that of the device on the
/// raster devices, CMYK on `pdfwrite`. This one is for the raster devices, with their list of
/// refused keys; `pdfwrite` has a shorter one ([`refused_here`]).
///
pub(crate) fn black(
    switches: &[Switch],
    converting: bool,
    kind: Kind,
) -> Result<Option<BlackPaint>, CliError> {
    black_paint_of(switches, converting, kind, |_, switch| {
        refused_with_black(switch)
    })
}

/// [`black`] with the keys `refused` names.
fn black_paint_of(
    switches: &[Switch],
    converting: bool,
    kind: Kind,
    refused: fn(&[Switch], &Switch) -> bool,
) -> Result<Option<BlackPaint>, CliError> {
    let (text, vector) = black_paint(switches);
    if !text && !vector {
        return Ok(None);
    }
    // `KPreserve` — only the effective (last) value, as in the plan.
    let kpreserve = last(switches, "KPreserve");
    for switch in switches
        .iter()
        .filter(|s| s.name != "KPreserve")
        .chain(kpreserve)
    {
        if refused(switches, switch) {
            return Err(CliError::new(
                "switch.unsupported",
                format!(
                    "{}: with -dBlackText or -dBlackVector: not supported",
                    switch.raw
                ),
            ));
        }
    }
    // The file and `acsp` are checked by `gs::exec::run` on any device, the space on
    // `pdfwrite` is not: a foreign one would silently make objects 'out of class'. Only the last
    // switch of each name is checked, the value that acts; an earlier one is not opened, as in
    // gs.
    for switch in switches
        .iter()
        .filter(|s| !converting && is_last_of(switches, s, &PROFILES))
    {
        if let Some(path) = switch.value.text() {
            exec::profile(&switch.name, &switch.raw, path, kind)?;
        }
    }
    let threshold = |name: &str, default: f64| {
        last(switches, name)
            .and_then(|s| number(&s.value))
            .unwrap_or(default)
    };
    Ok(Some(BlackPaint {
        text,
        vector,
        threshold_l: threshold("BlackThresholdL", 90.0),
        threshold_c: threshold("BlackThresholdC", 3.0),
        sources: profiles(switches)?,
    }))
}

/// A key that is a refusal with `-dBlackText`/`-dBlackVector`: the common line 'colour
/// management' without profiles, `-sICCProfilesDir` (gs looks for profile names in it, we from
/// the current folder), `-dKPreserve=1` and `=2`. A silent difference is worse than a refusal.
///
fn refused_with_black(switch: &Switch) -> bool {
    let name = switch.name.as_str();
    COLOUR_MANAGEMENT.contains(&name)
        || name == "ICCProfilesDir"
        || (name == "KPreserve" && matches!(switch.value.int(), Some(1 | 2)))
}

/// [`refused_with_black`] of `pdfwrite`: the keys measured to leave the black marks and the rest of
/// the file as gs has them pass; of `-dOverrideICC` the last value `true`, which moves the limit of
/// white the step reads through the embedded profile, stays a refusal.
fn refused_here(switches: &[Switch], switch: &Switch) -> bool {
    const PASS: [&str; 5] = [
        "KPreserve",
        "VectorIntent",
        "TextIntent",
        "ImageIntent",
        "UseFastColor",
    ];
    match switch.name.as_str() {
        "OverrideICC" => {
            override_embedded(Some(&switch.value)) && is_last_of(switches, switch, &["OverrideICC"])
        }
        name => !PASS.contains(&name) && refused_with_black(switch),
    }
}

/// A threshold number: integer or fractional (other values the key table does not let through).
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Real(r) => Some(*r),
        _ => None,
    }
}

/// The bytes of the file of the last profile key `name`; no key — `None`. The path is as in the
/// line, from the current folder; a read error is `profile.read`.
fn read(switches: &[Switch], name: &str) -> Result<Option<Arc<[u8]>>, CliError> {
    let Some(switch) = last(switches, name) else {
        return Ok(None);
    };
    let Some(path) = switch.value.text() else {
        return Ok(None);
    };
    std::fs::read(path)
        .map(|b| Some(Arc::from(b)))
        .map_err(|e| CliError::new("profile.read", format!("{}: {e}", switch.raw)))
}

/// The Device colour profiles from the bytes of the last `-sDefaultGrayProfile`,
/// `-sDefaultRGBProfile`,
/// `-sDefaultCMYKProfile`, `-sOutputICCProfile`; the missing ones are the built-in bytes (as
/// `gs::raster::profiles`), without keys — `ifpdf_color::Profiles::builtin()`. The path is as in the
/// line, from the current directory.
pub fn profiles(switches: &[Switch]) -> Result<Arc<ifpdf_color::Profiles>, CliError> {
    let named = |name: &&str| last(switches, name).is_some_and(|s| s.value.text().is_some());
    if !PROFILES.iter().any(named) {
        return Ok(ifpdf_color::Profiles::builtin());
    }
    let (Sources { gray, rgb, cmyk }, output) = slots(switches)?;
    Ok(Arc::new(ifpdf_color::Profiles::new(
        gray, rgb, cmyk, output,
    )))
}

/// The bytes of [`profiles`]: the sources and the output profile.
pub(super) fn slots(switches: &[Switch]) -> Result<(Sources, Arc<[u8]>), CliError> {
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let or = |name: &str, bytes: &[u8]| -> Result<Arc<[u8]>, CliError> {
        Ok(read(switches, name)?.unwrap_or_else(|| Arc::from(bytes)))
    };
    let sources = Sources::new(
        or("DefaultGrayProfile", b.gray)?,
        or("DefaultRGBProfile", b.rgb)?,
        or("DefaultCMYKProfile", b.cmyk)?,
    );
    Ok((sources, or("OutputICCProfile", b.output)?))
}

/// `-dPreserveSeparation=false`, `-dPreserveDeviceN=false` (ruling 5b): with a conversion
/// strategy the inks step converts spots of the named kinds whose alternate is the Device
/// space of the strategy, as gs does; other spots stay. Without a strategy gs writes spots
/// as DeviceRGB, which the engine does not do: `switch.unsupported`. Values: the last of
/// each key.
fn inks(
    switches: &[Switch],
    colors: Option<&ColorTarget>,
) -> Result<Option<ifpdf_transform::InksScope>, CliError> {
    let off = |name: &str| last(switches, name).filter(|s| s.value == Value::Bool(false));
    let (separation, device_n) = (off("PreserveSeparation"), off("PreserveDeviceN"));
    let Some(switch) = separation.or(device_n) else {
        return Ok(None);
    };
    if colors.is_none() {
        return Err(CliError::new(
            "switch.unsupported",
            format!(
                "{}: spots of this kind without -sColorConversionStrategy: not supported",
                switch.raw
            ),
        ));
    }
    let mut scope = ifpdf_transform::InksScope::default();
    scope.separation = separation.is_some();
    scope.device_n = device_n.is_some();
    scope.cmyk_alternate_only = true;
    Ok(Some(scope))
}

/// The colour conversion of the gs mode: the model is the last value of `-sColorConversionStrategy`
/// (`CMYK`, `Gray`, `RGB`), otherwise there is no conversion — `None`. Up to [`ColorTarget`] — the
/// refusals of keys on conversion (`switch.unsupported`, code 1) and the check of the space of
/// `-sDefault*Profile` (`profile.space`); the space of `-sOutputICCProfile` is checked by `run`
/// (`transform.destination`). The values are the last keys before the first input, as for
/// [`profiles`] and [`black`]. The destination, the sources and the rule of the output intents are
/// those of the switches only: `destination` gives what the file or a definition brings.
///
///
pub fn colors(switches: &[Switch]) -> Result<Option<ColorTarget>, CliError> {
    let Some((model, strategy)) = conversion(switches) else {
        return Ok(None);
    };
    for switch in switches {
        if let Some(reason) = refused_with_conversion(switches, switch) {
            return Err(CliError::new(
                "switch.unsupported",
                format!("{}: with {}: {reason}", switch.raw, strategy.raw),
            ));
        }
    }
    if model == Model::Cmyk
        && intent_index(switches).is_some()
        && let (Some(key), Some(output)) = (
            last(switches, "UsePDFX3Profile"),
            last(switches, "OutputICCProfile"),
        )
    {
        return Err(CliError::new(
            "switch.unsupported",
            format!(
                "{}: with {}: each names another destination",
                key.raw, output.raw
            ),
        ));
    }
    // The file and `acsp` are checked by `gs::exec::run`, the space on `pdfwrite` is not: a foreign
    // one would silently make a source of another N (as for [`black`]). Only the last switch of
    // each name is checked, the value that acts; an earlier one is not opened, as in gs.
    //
    for switch in switches
        .iter()
        .filter(|s| is_last_of(switches, s, &PROFILES[..3]))
    {
        if let Some(path) = switch.value.text() {
            exec::profile(&switch.name, &switch.raw, path, Kind::Cmyk)?;
        }
    }
    let builtin = ifpdf_render::Profiles::default();
    let b = builtin.bytes();
    let or = |name: &str, bytes: &[u8]| -> Result<Arc<[u8]>, CliError> {
        Ok(read(switches, name)?.unwrap_or_else(|| Arc::from(bytes)))
    };
    let destination = or(
        "OutputICCProfile",
        match model {
            Model::Gray => b.gray,
            Model::Rgb => b.rgb,
            // `=CMYK`: the output profile.
            Model::Cmyk => b.output,
        },
    )?;
    let sources = Sources::new(
        or("DefaultGrayProfile", b.gray)?,
        or("DefaultRGBProfile", b.rgb)?,
        or("DefaultCMYKProfile", b.cmyk)?,
    );
    let value = |name: &str| last(switches, name).map(|s| &s.value);
    let mut target = ColorTarget::new(destination, sources);
    target.model = model;
    target.override_embedded = override_embedded(value("OverrideICC"));
    target.intent = intent(value("RenderIntent"));
    target.bpc = black_point(value("BlackPtComp"));
    // `-dKPreserve`: at `=CMYK` the last value 1 or 2 is the lcms mode of every converted
    // kind (gs `pdfwrite` keeps K in fills, images, shadings and spot alternates alike); 0,
    // `=Gray` and `=RGB`: no action. The modes act at the perceptual, relative colorimetric
    // and saturation intents only, so with `-dRenderIntent=3` the output is as without the
    // key, as gs's.
    //
    if model == Model::Cmyk {
        target.keep_black.cmyk = keep_black(value("KPreserve"));
    }
    target.blend = Some(blend(value("BlendConversionStrategy")));
    // ISO 32000-2, 8.6.7, where gs writes DeviceCMYK; with gray and RGB the field has no action
    // (R7).
    target.overprint = Overprint::Visible;
    target.output_intent = Some(OutputIntentRule::Drop);
    target.image_encode = Some(ImageEncode::Flate);
    // R10: the claims, those of an unknown part too, are dropped before edits (`guard::converted`).
    target.claims_guarded = true;
    Ok(Some(target))
}

/// The conversion of the last `-sColorConversionStrategy`, own or of a `-dPDFSETTINGS` set, and
/// the switch that asks for it.
pub(crate) fn conversion(switches: &[Switch]) -> Option<(Model, &Switch)> {
    let strategy = last(switches, "ColorConversionStrategy")?;
    let model = match strategy.value.text()? {
        "CMYK" => Model::Cmyk,
        "Gray" => Model::Gray,
        "RGB" => Model::Rgb,
        _ => return None,
    };
    Some((model, strategy))
}

// What the value of a key means to `colors`; `None` is no key.

fn override_embedded(value: Option<&Value>) -> bool {
    value == Some(&Value::Bool(true))
}

fn intent(value: Option<&Value>) -> Option<Intent> {
    match value.and_then(Value::int)? {
        0 => Some(Intent::Perceptual),
        1 => Some(Intent::RelativeColorimetric),
        2 => Some(Intent::Saturation),
        3 => Some(Intent::AbsoluteColorimetric),
        _ => None,
    }
}

fn black_point(value: Option<&Value>) -> bool {
    value.and_then(Value::int) != Some(0)
}

fn keep_black(value: Option<&Value>) -> KeepCmyk {
    match value.and_then(Value::int) {
        Some(1) => KeepCmyk::LcmsKOnly,
        Some(2) => KeepCmyk::LcmsKPlane,
        _ => KeepCmyk::Off,
    }
}

/// The black point compensation of a kind; `None`: that of the page.
fn kind_point(value: Option<&Value>) -> Option<bool> {
    match value.and_then(Value::int)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The black of a kind; `None`: that of the page.
fn kind_black(value: Option<&Value>) -> Option<KeepCmyk> {
    matches!(value.and_then(Value::int), Some(0..=2)).then(|| keep_black(value))
}

fn blend(value: Option<&Value>) -> Blend {
    if value.and_then(Value::text) == Some("None") {
        Blend::Keep
    } else {
        Blend::Replace
    }
}

/// A colour key after the first input that would have acted or been refused before it: `before`
/// are the switches that act, `late` the key. A repeated or inert value is silent.
///
pub fn late_colour(before: &[Switch], late: &Switch) -> bool {
    let name = late.name.as_str();
    let converts = conversion(before).is_some_and(|(model, _)| {
        let early = last(before, name).map(|s| &s.value);
        let value = Some(&late.value);
        refused_with_conversion(std::slice::from_ref(late), late).is_some()
            || match name {
                "OverrideICC" => override_embedded(early) != override_embedded(value),
                "RenderIntent" => intent(early) != intent(value),
                "BlackPtComp" => black_point(early) != black_point(value),
                "BlendConversionStrategy" => blend(early) != blend(value),
                "KPreserve" if model == Model::Cmyk => keep_black(early) != keep_black(value),
                "UsePDFX3Profile" => early != value,
                _ => false,
            }
    });
    // The raster of flattened pages follows these keys too.
    let early = last(before, name).map(|s| &s.value);
    let value = Some(&late.value);
    let on = |value: Option<&Value>| value == Some(&Value::Bool(true));
    let acts_on_a_raster = match name {
        "BlackPtComp" => black_point(early) != black_point(value),
        "RenderIntent" | "VectorIntent" | "TextIntent" | "ImageIntent" => {
            intent(early) != intent(value)
        }
        // Not where the conversion gives a gray or an RGB raster.
        "KPreserve" => {
            keep_black(early) != keep_black(value)
                && (to_condition(before)
                    || conversion(before).is_none_or(|(model, _)| model == Model::Cmyk))
        }
        "VectorBlackPt" | "TextBlackPt" | "ImageBlackPt" => kind_point(early) != kind_point(value),
        "VectorKPreserve" | "TextKPreserve" | "ImageKPreserve" => {
            kind_black(early) != kind_black(value)
        }
        "VectorICCProfile" | "TextICCProfile" | "ImageICCProfile" => early != value,
        "OverrideICC" => override_embedded(early) != override_embedded(value),
        "UseFastColor" => on(early) != on(value),
        "r" => {
            ppi(before) != ppi(std::slice::from_ref(late))
                || (acts(before, "HaveTransparency") && uneven(&late.value))
        }
        _ => false,
    };
    let flattens = acts_on_a_raster && flattens_pages(before);
    let blackens = blackens(before)
        && (refused_here(std::slice::from_ref(late), late)
            || (name == "UsePDFX3Profile" && early != value));
    converts || flattens || blackens
}

/// `-dBlackText` or `-dBlackVector` acts.
pub(super) fn blackens(switches: &[Switch]) -> bool {
    let (text, vector) = black_paint(switches);
    text || vector
}

/// `-dBlackText` and `-dBlackVector`: the last value of each is `true`.
fn black_paint(switches: &[Switch]) -> (bool, bool) {
    let on = |name: &str| last(switches, name).is_some_and(|s| s.value == Value::Bool(true));
    (on("BlackText"), on("BlackVector"))
}

/// The cause of refusal of the key `switch` under conversion; `None` — the key is not a refusal.
/// `-dUseFastColor` — by the last value. `-dKPreserve` is not refused here: at `=CMYK` [`colors`]
/// maps it to the lcms modes.
///
fn refused_with_conversion(switches: &[Switch], switch: &Switch) -> Option<&'static str> {
    let name = switch.name.as_str();
    let is_last = || last(switches, name).is_some_and(|s| std::ptr::eq(s, switch));
    if name == "UseFastColor" && is_last() && switch.value == Value::Bool(true) {
        Some("conversion only through ICC profiles, not supported")
    } else if COLOUR_UNSUPPORTED.contains(&name) {
        Some(UNSUPPORTED_WITH_CONVERSION)
    } else if name == "ICCProfilesDir" {
        Some(
            "profile names and defaults are looked up in this folder, the engine reads profile paths from the current folder: not supported",
        )
    } else {
        None
    }
}

/// The `ifpdf-transform` code as `&'static str`: the constant [`code`] on a match, otherwise
/// a string leak (the process ends after the write or an error).
fn static_code(c: &str) -> &'static str {
    const CODES: [&str; 10] = [
        code::NOT_READY,
        code::CONTEXT,
        code::DESTINATION,
        code::INTENT_MISMATCH,
        code::GROUP_SPACE,
        code::IMAGE_ENCODE,
        code::MATTE,
        code::COLOR_KEY,
        code::BLACK_THRESHOLD,
        code::LIMIT,
    ];
    CODES
        .iter()
        .copied()
        .find(|k| *k == c)
        .unwrap_or_else(|| Box::leak(c.to_owned().into_boxed_str()))
}

/// Font embedding is the last edit before the write: after `apply` and the steps of the
/// neighbouring tasks. The result is the `Warning:` lines of the document in the order of R6;
/// the equal lines of different documents of the run are merged by `document`.
///
///
/// It is turned on by `-dEmbedAllFonts` (any value) and `-dEmbedSubstituteFonts=true`; the last
/// `-dEmbedSubstituteFonts=false` cancels both in any order (R1, measurement §5). The gs mode
/// (R2): 14 standard fonts — `never`, a non-embeddable one stays non-embedded with a line.
/// `-dPDFSETTINGS=/printer` and `/prepress` turn it on too and empty `never`.
pub fn embed(doc: &mut Document, plan: &Plan, label: &str) -> Result<Vec<String>, CliError> {
    let last = |name: &str| plan.switches.iter().rev().find(|s| s.name == name);
    let substitute = last("EmbedSubstituteFonts");
    let all = last("EmbedAllFonts");
    let set = preset::of(&plan.switches);
    let on = match substitute.map(|s| &s.value) {
        Some(Value::Bool(false)) => false,
        Some(_) => true,
        None => all.is_some() || set.embed,
    };
    if !on {
        return Ok(Vec::new());
    }
    let never = if set.embed {
        Vec::new()
    } else {
        embed::STANDARD_14.iter().map(|n| n.to_vec()).collect()
    };
    let order = Embed::new(never, Unavailable::Keep).with_whole(whole(&plan.switches));
    let limits = embed::Limits::default();
    let prepared = embed::prepare(doc, &order, &limits)
        .map_err(|e| CliError::new(e.code, format!("{label}: {}", e.text)))?;
    let report = prepared.report();
    let mut lines = report_lines(report, label);
    if report.embedded.is_empty() {
        return Ok(lines);
    }
    if all.is_some_and(|s| s.value == Value::Bool(false)) {
        lines.push(EMBED_ALL_FALSE.to_owned());
    }
    if let Some(text) = order.whole_refused(report, &limits) {
        if plan.strict {
            return Err(whole_refused(label));
        }
        lines.push(format!("Warning: {}: {label}: {text}", embed::LIMIT));
    }
    doc.batch(|b| prepared.apply(b)).map_err(|e| {
        let code = if e.kind == ErrorKind::Limit {
            embed::LIMIT
        } else {
            embed::PDF
        };
        CliError::new(code, format!("{label}: {e}"))
    })?;
    // `FontFile2` — PDF 1.1, `ToUnicode` — PDF 1.2 (ISO 32000-2, Table 120, 109; R5).
    doc.require_version(Version { major: 1, minor: 2 });
    Ok(lines)
}

/// The error of strict where the warning of [`Embed::whole_refused`] stands without it: no file is
/// written, so its text does not speak of subsets written.
pub(super) fn whole_refused(label: &str) -> CliError {
    let text = "the whole font programs of -dSubsetFonts=false go beyond the limit of bytes; \
         without that key or without -difPDFStrict subsets are written";
    CliError::new(embed::LIMIT, format!("{label}: {text}"))
}

/// Whole programs instead of subsets: the last `-dSubsetFonts` is false.
fn whole(switches: &[Switch]) -> bool {
    let last = switches.iter().rev().find(|s| s.name == "SubsetFonts");
    last.is_some_and(|s| s.value == Value::Bool(false))
}

/// The R6 line at the last `-dEmbedAllFonts=false`.
const EMBED_ALL_FALSE: &str = "Warning: pdfwrite.embed_all_fonts: -dEmbedAllFonts=false: on PDF \
     input substitutes are embedded as with true; -dEmbedSubstituteFonts=false \
     keeps them unembedded";

/// Embedding report lines (R6) in table row order; the names of embedded ones are `/BaseFont`
/// before the write (after it — with the subset tag), no name — `?`.
fn report_lines(report: &Report, label: &str) -> Vec<String> {
    let shown = |name: &str| if name.is_empty() { "?" } else { name }.to_owned();
    let mut lines = Vec::new();
    for kept in report.kept.iter().filter(|k| k.reason != Reason::Never) {
        let name = shown(&kept.name);
        let reason = match &kept.reason {
            Reason::Subset(text) | Reason::Refusal(text) => {
                format!("{}: {text}", kept.reason.code())
            }
            other => other.code().to_owned(),
        };
        lines.push(format!(
            "Warning: {}: {label}: font {name}: not embedded ({reason})",
            embed::UNAVAILABLE
        ));
    }
    for e in report.embedded.iter().filter(|e| e.symbolic) {
        lines.push(format!(
            "Warning: transform.embed_symbolic: {label}: font {}: symbolic font embedded with \
             a Latin substitute",
            shown(&e.name)
        ));
    }
    for e in report.embedded.iter().filter(|e| e.acroform) {
        lines.push(format!(
            "Warning: transform.embed_acroform: {label}: font {}: also used by /AcroForm /DR",
            shown(&e.name)
        ));
    }
    for e in report.embedded.iter().filter(|e| !e.notdef.is_empty()) {
        let hex: String = e.notdef.iter().map(|c| format!("{c:02X}")).collect();
        lines.push(format!(
            "Warning: transform.embed_notdef: {label}: font {}: codes drawn as .notdef: <{hex}>",
            shown(&e.name)
        ));
    }
    lines
}

/// PDF/A switches of a run.
#[derive(Debug, PartialEq)]
pub struct PdfaKeys {
    /// Level b of the part `-dPDFA` names.
    pub part: &'static ifpdf_conform::Part,
    pub policy: ifpdf_pdfa::Policy,
    /// `Warning: pdfa.policy: …` for a policy other than 0, 1, 2.
    pub warning: Option<String>,
    /// The layout `ifpdf_pdfa::write_with` gets for parts 2 and 3.
    pub layout: ifpdf_model::Layout,
}

/// Code of the warning on an unrecognized `-dPDFACompatibilityPolicy`.
pub const PDFA_POLICY: &str = "pdfa.policy";

/// `-dPDFA` and `-dPDFACompatibilityPolicy` (the last value of each before the first
/// input): `None` — no PDF/A (no switch, or `-dPDFA=0`). C1: `-dPDFA`, `=true`, `=false`
/// and `=1` — part 1, `=2`, `=3` — parts 2 and 3, level b (C2); other values are refused
/// by the key table. C3: policy 0 or none — `Keep`, 1 — `Remove`, 2 — `Fail`, any other
/// integer — `Keep` with a warning, as gs.
pub fn pdfa_keys(switches: &[Switch]) -> Option<PdfaKeys> {
    let last = |name: &str| switches.iter().rev().find(|s| s.name == name);
    let part = match &last("PDFA")?.value {
        Value::Bool(_) | Value::Int(1) => &ifpdf_pdfa::A1B,
        Value::Int(2) => &ifpdf_pdfa::A2B,
        Value::Int(3) => &ifpdf_pdfa::A3B,
        _ => return None,
    };
    let (policy, warning) = policy(switches);
    Some(PdfaKeys {
        part,
        policy,
        warning,
        layout: super::layout(switches),
    })
}

/// The last `-dPDFACompatibilityPolicy` by C3: 0 or none — `Keep`, 1 — `Remove`, 2 — `Fail`,
/// any other integer — `Keep` with the `pdfa.policy` warning, as gs.
fn policy(switches: &[Switch]) -> (ifpdf_pdfa::Policy, Option<String>) {
    let last = switches
        .iter()
        .rev()
        .find(|s| s.name == "PDFACompatibilityPolicy");
    match last.and_then(|s| s.value.int()) {
        None | Some(0) => (ifpdf_pdfa::Policy::Keep, None),
        Some(1) => (ifpdf_pdfa::Policy::Remove, None),
        Some(2) => (ifpdf_pdfa::Policy::Fail, None),
        Some(n) => (
            ifpdf_pdfa::Policy::Keep,
            Some(format!(
                "Warning: {PDFA_POLICY}: unrecognised -dPDFACompatibilityPolicy={n}: policy 0"
            )),
        ),
    }
}

/// `-dPDFX` and its policy: `None` — no PDF/X (no switch, or `-dPDFX=0`). Bare, `true`,
/// `false`, `2`, `3` → `X3`; `1` → `X1`; `4` → `X4`; the policy by the mapping of
/// [`pdfa_keys`].
pub struct PdfxKeys {
    pub mode: ifpdf_pdfx::Mode,
    pub policy: ifpdf_pdfx::Policy,
    /// `Warning: pdfa.policy: …` for a policy other than 0, 1, 2 (C3).
    pub warning: Option<String>,
}

/// [`PdfxKeys`] of the switches (the last value of each).
pub fn pdfx_keys(switches: &[Switch]) -> Option<PdfxKeys> {
    let last = |name: &str| switches.iter().rev().find(|s| s.name == name);
    let mode = match &last("PDFX")?.value {
        Value::Bool(_) | Value::Int(2) | Value::Int(3) => ifpdf_pdfx::Mode::X3,
        Value::Int(1) => ifpdf_pdfx::Mode::X1,
        Value::Int(4) => ifpdf_pdfx::Mode::X4,
        _ => return None,
    };
    let (policy, warning) = policy(switches);
    let policy = match policy {
        ifpdf_pdfa::Policy::Keep => ifpdf_pdfx::Policy::Keep,
        ifpdf_pdfa::Policy::Remove => ifpdf_pdfx::Policy::Remove,
        ifpdf_pdfa::Policy::Fail => ifpdf_pdfx::Policy::Fail,
    };
    Some(PdfxKeys {
        mode,
        policy,
        warning,
    })
}

/// The `fonts` of the PDF/X target: as [`pdfa_fonts`] by the policy.
pub fn pdfx_fonts(switches: &[Switch], policy: ifpdf_pdfx::Policy) -> Option<Embed> {
    let policy = match policy {
        ifpdf_pdfx::Policy::Keep => ifpdf_pdfa::Policy::Keep,
        ifpdf_pdfx::Policy::Remove => ifpdf_pdfa::Policy::Remove,
        ifpdf_pdfx::Policy::Fail => ifpdf_pdfa::Policy::Fail,
    };
    pdfa_fonts(switches, policy)
}

/// The `fonts` of the PDF/A target (C4): the order of [`embed`] for every font, the base
/// 14 included (PDF/A requires embedding, ISO 19005-2 6.2.11.4.1); an unavailable program
/// stays under `Keep` and refuses under `Remove` and `Fail`. `None` only when the last
/// `-dEmbedSubstituteFonts` is false, the rule of [`embed`].
pub fn pdfa_fonts(switches: &[Switch], policy: ifpdf_pdfa::Policy) -> Option<Embed> {
    let off = switches
        .iter()
        .rev()
        .find(|s| s.name == "EmbedSubstituteFonts")
        .is_some_and(|s| s.value == Value::Bool(false));
    if off {
        return None;
    }
    let unavailable = match policy {
        ifpdf_pdfa::Policy::Keep => Unavailable::Keep,
        ifpdf_pdfa::Policy::Remove | ifpdf_pdfa::Policy::Fail => Unavailable::Fail,
    };
    Some(Embed::new(Vec::new(), unavailable).with_whole(whole(switches)))
}

/// The `flatten` of a part 1 target (C4): when the catalog has a `GTS_PDFA1` intent whose
/// profile is CMYK (ICC header bytes 16–19), flattening to that profile; else `None`.
pub fn pdfa_flatten(
    doc: &Document,
    switches: &[Switch],
    label: &str,
    raster: Raster<'_>,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    let condition = condition(doc, label, Some(b"GTS_PDFA1"), raster.removed)?;
    condition
        .map(|cmyk| lowering(switches, raster.target, Some(cmyk)))
        .transpose()
}

/// The `flatten` of `-dPDFX` and of a lowering below PDF 1.4: under `-dPDFX` (`pdfx`) and `-dPDFA`
/// to the CMYK profile of the `GTS_PDFX` intent or, without `-dPDFX`, of the first PDF/X intent
/// that has one, else of the first that has one, else to the destination of `colors`
/// (`-sColorConversionStrategy=CMYK`), else `None`, and the lowering refuses where it must
/// flatten. The intents are those of the document, or `raster.removed` where a join took them out.
/// Without both keys the colour of `-dHaveTransparency=false`.
pub fn version_flatten(
    doc: &Document,
    plan: &Plan,
    label: &str,
    pdfx: bool,
    raster: Raster<'_>,
) -> Result<Option<ifpdf_flatten::Flatten>, CliError> {
    let switches = &plan.switches;
    let colors = raster.target;
    if pdfx || pdfa_keys(switches).is_some() {
        let subtype: Option<&[u8]> = if pdfx { Some(b"GTS_PDFX") } else { None };
        let converted = colors.filter(|c| c.model == Model::Cmyk);
        let output = condition(doc, label, subtype, raster.removed)?
            .or_else(|| converted.map(|c| c.destination.clone()));
        return output
            .map(|cmyk| lowering(switches, colors, Some(cmyk)))
            .transpose();
    }
    let condition = match colors {
        None => condition(doc, label, None, raster.removed)?,
        Some(_) => None,
    };
    Ok(Some(lowering(switches, colors, condition)?))
}

/// The flattening of a conversion that lowers the version. Printed annotations are drawn into the
/// raster of a transparent page, as in gs.
fn lowering(
    switches: &[Switch],
    colors: Option<&ColorTarget>,
    condition: Option<Arc<[u8]>>,
) -> Result<ifpdf_flatten::Flatten, CliError> {
    Ok(ifpdf_flatten::Flatten {
        ppi: ppi(switches),
        color: raster_color(switches, colors, condition)?,
        annotations: ifpdf_flatten::Annotations::Render,
        unavailable: Vec::new(),
        force: Vec::new(),
        max_channels: 8,
    })
}

/// `/S /GTS_PDFX`.
pub(super) fn is_pdfx(intent: &OutputIntent) -> bool {
    of_subtype(intent, b"GTS_PDFX")
}

fn of_subtype(intent: &OutputIntent, name: &[u8]) -> bool {
    (intent.subtype.as_ref()).is_some_and(|s| s.as_bytes() == name)
}

/// The CMYK profile of the first output intent with `subtype` that has one, of `removed` or, without
/// it, of the catalog. `None`: of the PDF/X intent (ISO 15930-7, 6.4.2.1: the others are ignored),
/// else of the first with one.
fn condition(
    doc: &Document,
    label: &str,
    subtype: Option<&[u8]>,
    removed: Option<&[OutputIntent]>,
) -> Result<Option<Arc<[u8]>>, CliError> {
    condition_within(doc, label, subtype, removed, Budget::new())
}

/// [`condition`] with one budget for the profiles of the call; many intents may name one.
///
fn condition_within(
    doc: &Document,
    label: &str,
    subtype: Option<&[u8]>,
    removed: Option<&[OutputIntent]>,
    mut budget: Budget,
) -> Result<Option<Arc<[u8]>>, CliError> {
    let at =
        |e: ifpdf_model::Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let mut intents = match removed {
        Some(removed) => removed.to_vec(),
        None => doc.output_intents().map_err(at)?.value,
    };
    if subtype.is_none() {
        // A stable sort.
        intents.sort_by_key(|intent| !is_pdfx(intent));
    }
    let mut refused = BTreeSet::new();
    for intent in &intents {
        let wanted = subtype.is_none_or(|want| of_subtype(intent, want));
        let Some(id) = intent.profile.filter(|_| wanted) else {
            continue;
        };
        if refused.contains(&id) {
            continue;
        }
        if let Some(bytes) = cmyk_profile(doc, id, label, &mut budget)? {
            return Ok(Some(Arc::from(bytes)));
        }
        refused.insert(id);
    }
    Ok(None)
}

/// The bytes of the profile stream `id` when it is a CMYK profile, within what is left of `budget`.
fn cmyk_profile(
    doc: &Document,
    id: ObjId,
    label: &str,
    budget: &mut Budget,
) -> Result<Option<Vec<u8>>, CliError> {
    let at =
        |e: ifpdf_model::Error| CliError::new(e.kind.code(), format!("{label}: {}", e.message));
    let Embedded::Bytes(bytes) = embedded(doc, id, budget).map_err(at)? else {
        return Ok(None);
    };
    #[cfg(test)]
    super::join::names::steps::add(bytes.len());
    Ok((icc_space(&bytes) == Some(b"CMYK")).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switches(line: &str) -> Vec<Switch> {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    /// E7: `-dPDFA` forms → part or off; policy integers → `Policy` and the `pdfa.policy`
    /// warning for 3 and −1, the same under `-dPDFX`; `-dPDFA=2 -dWriteXRefStm=false` → the
    /// classic layout. Catches
    /// bare `-dPDFA` taken as an error or as part 2, policy 3 refused, the layout switch
    /// dropped under `-dPDFA`.
    #[test]
    fn pdfa_switch_mapping() {
        let part = |line: &str| pdfa_keys(&switches(line)).map(|k| k.part.name);
        assert_eq!(part("-dPDFA"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=true"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=false"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=1"), Some(ifpdf_pdfa::A1B.name));
        assert_eq!(part("-dPDFA=2"), Some(ifpdf_pdfa::A2B.name));
        assert_eq!(part("-dPDFA=3"), Some(ifpdf_pdfa::A3B.name));
        assert_eq!(part("-dPDFA=0"), None);
        assert_eq!(part("-dPDFA=2 -dPDFA=0"), None);
        assert_eq!(part(""), None);
        let policy = |line: &str| {
            let keys = pdfa_keys(&switches(&format!("-dPDFA=2 {line}"))).expect("keys");
            (keys.policy, keys.warning)
        };
        use ifpdf_pdfa::Policy::{Fail, Keep, Remove};
        assert_eq!(policy(""), (Keep, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=0"), (Keep, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=1"), (Remove, None));
        assert_eq!(policy("-dPDFACompatibilityPolicy=2"), (Fail, None));
        for n in [3, -1] {
            assert_eq!(
                policy(&format!("-dPDFACompatibilityPolicy={n}")),
                (
                    Keep,
                    Some(format!(
                        "Warning: pdfa.policy: unrecognised -dPDFACompatibilityPolicy={n}: policy 0"
                    ))
                )
            );
        }
        // C1: `-dPDFX` takes the same mapping, the warning included.
        let pdfx = pdfx_keys(&switches("-dPDFX=4 -dPDFACompatibilityPolicy=7")).expect("keys");
        assert_eq!(
            (pdfx.policy, pdfx.warning),
            (
                ifpdf_pdfx::Policy::Keep,
                policy("-dPDFACompatibilityPolicy=7").1
            )
        );
        let layout = |line: &str| pdfa_keys(&switches(line)).map(|k| k.layout);
        assert_eq!(
            layout("-dPDFA=2 -dWriteXRefStm=false"),
            Some(ifpdf_model::Layout::Classic)
        );
        assert_eq!(layout("-dPDFA=2"), Some(ifpdf_model::Layout::Auto));
    }

    /// A hundred intents name one RGB profile, which is decoded once, and the CMYK profile
    /// after them is found.
    #[test]
    fn a_profile_of_many_intents_is_decoded_once() {
        const LONG: usize = 65_536;
        let intent = |profile: u32| format!("<< /S /X /DestOutputProfile {profile} 0 R >> ");
        let profile = |space: &str| {
            let data = format!("{}{space}{}", "x".repeat(16), "x".repeat(LONG - 20));
            format!("<< /N 4 /Length {LONG} >>\nstream\n{data}\nendstream")
        };
        let doc = super::super::join::tests::pdf(&[
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OutputIntents [{}{}] >>",
                intent(4).repeat(100),
                intent(5)
            ),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
            profile("RGB "),
            profile("CMYK"),
        ]);
        super::super::join::names::steps::take();
        let found = condition(&doc, "x", None, None).expect("decodes");
        let steps = super::super::join::names::steps::take();
        let found = found.expect("the profile of the last intent");
        assert_eq!(found.get(16..20), Some(&b"CMYK"[..]));
        assert!(steps <= 2 * LONG, "{steps}");
    }

    /// The profiles of one call share its budget: two of 4 KiB are read within their sum, and
    /// not within a byte less.
    #[test]
    fn the_profiles_of_a_call_share_a_budget() {
        const LONG: usize = 4096;
        let profile = |space: &str| {
            let data = format!("{}{space}{}", "x".repeat(16), "x".repeat(LONG - 20));
            format!("<< /N 4 /Length {LONG} >>\nstream\n{data}\nendstream")
        };
        let doc = super::super::join::tests::pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /OutputIntents [<< /S /X /DestOutputProfile 4 0 R >> \
             << /S /X /DestOutputProfile 5 0 R >>] >>"
                .into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
            profile("RGB "),
            profile("CMYK"),
        ]);
        let within = |bytes| condition_within(&doc, "x", None, None, Budget::of(bytes));
        let found = within(2 * LONG).expect("both fit").expect("the second");
        assert_eq!(found.get(16..20), Some(&b"CMYK"[..]));
        let error = within(2 * LONG - 1).expect_err("one byte short");
        assert_eq!(error.code, "pdf.limit");
        assert!(error.text.starts_with("x: "), "{}", error.text);
    }
}
