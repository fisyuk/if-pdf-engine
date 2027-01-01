//! The `txtwrite` device: the text of the selected pages in the formats 0–4 of
//! `-dTextFormat` (default 3). Positions are device coordinates of the page geometry at the
//! plan's resolution and box, as for the raster devices (decision 8).
mod collect;
mod layout;
mod xml;

use ifpdf_content::Options;
use ifpdf_model::{AnnotationChoice, Warning};

use super::cond;
use super::exec::{Opened, Report, repair_code};
use super::output::Output;
use super::plan::Plan;
use super::raster::{last, page_box, remove_user_units};
use crate::CliError;
use crate::files::Files;

/// `-dTextFormat`: 0–4, default 3 (the switch table refuses other values).
fn format(plan: &Plan) -> i64 {
    last(&plan.switches, "TextFormat")
        .and_then(|s| s.value.int())
        .unwrap_or(3)
}

pub fn run(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "the device needs an output file"))?;
    remove_user_units(plan, opened)?;
    stops(plan, opened)?;
    // The handler of the signals from the first new file on, as `pdfwrite`.
    let mut files = Files::new(report);
    let made = pages(plan, format(plan), output, opened, report, &files);
    let result = files.end(made);
    report.received = files.received();
    result
}

/// The interpreter options of the extraction run of a page: no annotation, the device of the
/// page geometry.
fn options(device: [f64; 6]) -> Options {
    Options {
        annotations: AnnotationChoice::None,
        device,
        ..Options::default()
    }
}

/// The tint check of `txtwrite`: every colourant.
fn every_colourant() -> ifpdf_content::TintCheck {
    ifpdf_color::function::tint_check(
        ifpdf_color::Limits::default(),
        ifpdf_color::function::TintTarget::Every,
    )
}

/// With `-dPDFSTOPONERROR` before an input, before anything is written (gs `txtwrite` stops where
/// `tiff32nc` does): a census run of each written page with the settings of the extraction run
/// but the annotations, read only without `-dShowAnnots=false` (`s1139_cut4` `gtxtstop_hide_p1`),
/// decided as `pdfwrite` ([`super::stop`]). Its notes are not printed: the extraction run prints
/// them.
fn stops(plan: &Plan, opened: &[Opened]) -> Result<(), CliError> {
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        if !source.keys.stop {
            continue;
        }
        for &number in &o.pages {
            let label = format!("{}: page {number}", o.label);
            let model = |e: ifpdf_model::Error| {
                CliError::new(e.kind.code(), format!("{label}: {}", e.message))
            };
            let page = doc
                .page(number as usize)
                .ok_or_else(|| CliError::new("pages.not_found", label.clone()))?
                .map_err(model)?;
            let geometry = geometry(plan, source, doc, number, &page, &label)?;
            stop(source, doc, &o.label, number, &page, geometry.value.device)?;
        }
    }
    Ok(())
}

/// The check of [`stops`] of page `number` of the input `label`; `bbox` runs it page by
/// page.
pub(super) fn stop(
    source: &super::plan::Source,
    doc: &ifpdf_model::Document,
    label: &str,
    number: u32,
    page: &ifpdf_model::Page<'_>,
    device: [f64; 6],
) -> Result<(), CliError> {
    let model = |e: ifpdf_model::Error| {
        CliError::new(
            e.kind.code(),
            format!("{label}: page {number}: {}", e.message),
        )
    };
    let options = Options {
        annotations: cond::annotations(&source.keys),
        ..options(device)
    };
    let mut read = cond::interpreter(doc, &source.keys, options).map_err(model)?;
    read.value.set_gs_reading(true);
    read.value.set_tint_check(every_colourant());
    let outcome = read.value.census(page, &mut Discard).map_err(model)?;
    super::stop::page(label, number, &outcome)
}

/// A sink that keeps nothing.
struct Discard;
impl ifpdf_content::Sink for Discard {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
}

/// The page geometry of the extraction run.
pub(super) fn geometry(
    plan: &Plan,
    source: &super::plan::Source,
    doc: &ifpdf_model::Document,
    number: u32,
    page: &ifpdf_model::Page<'_>,
    label: &str,
) -> Result<ifpdf_model::Read<ifpdf_render::Geometry>, CliError> {
    let mut options = ifpdf_render::Options::new(plan.ppi);
    options.resolution = plan.resolution;
    options.media = plan.media;
    options.page_box = page_box(&source.keys, doc, number, plan, label)?;
    ifpdf_render::geometry(page, &options)
        .map_err(|e| CliError::new(e.code(), format!("{label}: {e}")))
}

/// A warning line with the page and the object (decision 14).
pub(super) fn line(w: &Warning, label: &str, number: u32) -> String {
    match w.object {
        Some(id) => format!(
            "Warning: {}: {label}: page {number}: object {} {}: {}",
            w.code, id.num, id.r#gen, w.text
        ),
        None => format!("Warning: {}: {label}: page {number}: {}", w.code, w.text),
    }
}

fn pages(
    plan: &Plan,
    format: i64,
    output: &Output,
    opened: &[Opened],
    report: &mut Report,
    files: &Files,
) -> Result<(), CliError> {
    let font_limits = ifpdf_font::Limits::default();
    let library = ifpdf_font::Library::new(&font_limits.freetype)
        .map_err(|e| CliError::new("pdf.limit", e.to_string()))?;
    let resolution = plan
        .resolution
        .unwrap_or([f64::from(plan.ppi), f64::from(plan.ppi)]);
    let mut n = 0u32;
    let mut all = Vec::new();
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last_page)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        report
            .progress
            .push(format!("Processing pages {first} through {last_page}."));
        for &number in &o.pages {
            n += 1;
            // `Files::end` gives the error of a cancelled run.
            if report.cancel.is_cancelled() {
                return Ok(());
            }
            report.progress.push(format!("Page {number}"));
            let label = format!("{}: page {number}", o.label);
            let model = |e: ifpdf_model::Error| {
                CliError::new(e.kind.code(), format!("{label}: {}", e.message))
            };
            let page = doc
                .page(number as usize)
                .ok_or_else(|| CliError::new("pages.not_found", label.clone()))?
                .map_err(model)?;
            let geometry = geometry(plan, source, doc, number, &page, &label)?;
            let mut read = cond::interpreter(doc, &source.keys, options(geometry.value.device))
                .map_err(model)?;
            // The gs reading of what gs draws.
            read.value.set_gs_reading(true);
            read.value.set_tint_check(every_colourant());
            let fonts = ifpdf_font::Fonts::new(doc, &library, &font_limits)
                .map_err(|e| CliError::new("pdf.limit", format!("{label}: {e}")))?;
            let mut sink =
                collect::Collect::new(doc, fonts, resolution, geometry.value.device, &label);
            let outcome = read.value.run(&page, &mut sink);
            if let Some(e) = sink.error.take() {
                return Err(e);
            }
            let outcome = outcome.map_err(model)?;
            let mut warnings: Vec<Warning> = Vec::new();
            let page_warnings = read
                .warnings
                .into_iter()
                .chain(geometry.warnings)
                .chain(outcome.warnings)
                .chain(outcome.repairs)
                .chain(sink.warnings());
            for w in page_warnings {
                if !repair_code(w.code) && !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            for w in &warnings {
                report.warnings.push(line(w, &o.label, number));
            }
            let pieces = std::mem::take(&mut sink.pieces);
            // A layout step past its bound on broken input (principle 7).
            let limit = || {
                CliError::new(
                    "pdf.limit",
                    format!(
                        "{label}: the text layout passes {} steps on a page (txtwrite)",
                        collect::LIMIT
                    ),
                )
            };
            let text = |lines: Option<Vec<layout::Line>>| {
                lines
                    .and_then(|l| layout::text(&l, geometry.value.width))
                    .ok_or_else(limit)
            };
            let bytes = match format {
                0 => xml::format0(&pieces),
                1 => {
                    let lines = layout::lines(&pieces).ok_or_else(limit)?;
                    xml::format1(&layout::blocks(&lines).ok_or_else(limit)?)
                }
                2 => {
                    let text = text(layout::lines(&pieces))?;
                    let mut out = vec![0xFF, 0xFE];
                    for u in text.encode_utf16() {
                        out.extend_from_slice(&u.to_le_bytes());
                    }
                    out
                }
                4 => xml::format4(&pieces),
                _ => text(layout::lines(&pieces))?.into_bytes(),
            };
            match output {
                Output::File(t) if t.number.is_some() => files.put(&t.name(n), &bytes)?,
                _ => all.extend_from_slice(&bytes),
            }
        }
    }
    if n > 0 {
        match output {
            Output::Stdout => report.data = all,
            Output::File(t) if t.number.is_none() => files.put(&t.name(1), &all)?,
            Output::File(_) => {}
        }
    }
    Ok(())
}
