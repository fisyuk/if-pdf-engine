//! `pdfwrite`: the pipeline.
//!
//! 1. All inputs are opened and checked (R7, `gs::exec`).
//! 2. Each input has the pages by its input keys.
//! 3. The output document and the base keys: the first input — an edit of its document
//!    (`remove_pages`), the following — a transfer of pages (`Transfer::pages`); `-dUse<Box>Box`,
//!    `-dNoUserUnit` — an edit of the input pages before the assembly.
//! 4. `plan::apply` (`plan::check` is earlier, when parsing the keys): the steps of the
//!    transformations, among them `-dNoOutputFonts` — text to outlines; then `plan::embed` — font
//!    embedding, the last edit before the write.
//!
//! 5. The edits of definition files (`gs::pdfmark`), in command-line order.
//!
//! 6. A full write through the claim guard (`guard`) → a file, a file per page (`%d`) or stdout.
//!    The files take the place of their targets at the end (`files`). The guard starts on the
//!    document of the first part right after opening, before the base keys (step 3). With `-dPDFA`
//!    `ifpdf_pdfa::convert` and `ifpdf_pdfa::write_with` write instead of the guard.
//!
//! Without keys — a copy of the selected pages (C-3). The unreachable is not written — path (A):
//! if the output has fewer pages than the input, the output is a merge, or null `/Kids` items were
//! dropped, the write is with `strip_unreachable`, links to deleted pages go (`links`). What the
//! second and following inputs of a merge have besides pages is joined by `join`.
//!

mod destination;
mod dests;
mod files;
pub mod guard;
pub(crate) mod join;
pub mod keys;
mod links;
mod member;
pub mod plan;
pub mod preset;
mod stop;
mod turn;

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_model::{
    BoxKind, Bytes, Corners, Document, ExternalFiles, Layout, Limits, Name, ObjId, Object, Rect,
    SaveOptions, Spools, Transfer, Version, Warning,
};

use ifpdf_content::edit::annots::{Annotations, GsKeys, Types};

use crate::CliError;
use crate::gs::boxes;
use crate::gs::exec::{Opened, Report, repair_code, repair_set};
use crate::gs::output::Output;
use crate::gs::parse::Switch;
use crate::gs::pdfmark::{Definition, condition, marks};
use crate::gs::plan::{InputKeys, Plan};
use destination::{Conversion, Destinations};
use files::Files;
use guard::{Starts, Watch};
use keys::State;

/// A part of the output: an input, its keys and the selected pages.
struct Piece<'a> {
    /// The input number in the plan: repair lines.
    index: usize,
    label: &'a str,
    bytes: &'a Bytes,
    keys: &'a InputKeys,
    pages: Vec<u32>,
    /// The input's selection after the pages gs does not draw leave it: the run of its document
    /// (`Document::set_run`), the same for each of its pieces and each page of `%d`. The pages
    /// written take the values of the run of the whole selection: every occurrence left out comes
    /// after every kept occurrence of its page object, and the run gives an occurrence values only
    /// from itself and the occurrences before it (a page named more than once by the value of its
    /// last place, all its places leaving together).
    run: &'a [u32],
    /// Where the external stream files of the input are read from (`Opened::external_files`).
    external_files: &'a ExternalFiles,
}

/// The trailer `/Info` of the output is a reference or absent (ISO 32000-2 Table 15): a direct
/// dictionary gets an object of its own, a value of another kind goes.
fn own_info(doc: &mut Document) -> Result<(), ifpdf_model::Error> {
    if matches!(
        doc.store().trailer().get(b"Info"),
        None | Some(Object::Ref(_))
    ) {
        return Ok(());
    }
    doc.batch(|batch| match batch.info()? {
        Some((at, info)) => batch.put_info(at, info),
        None => batch.set_trailer(Name::new("Info"), None),
    })
}

fn model(label: &str, e: ifpdf_model::Error) -> CliError {
    CliError::new(e.kind.code(), format!("{label}: {}", e.message))
}

/// Warnings to the report; repair codes only by the end line (`exec`).
fn warn<'w>(report: &mut Report, label: &str, warnings: impl IntoIterator<Item = &'w Warning>) {
    for w in warnings.into_iter().filter(|w| !repair_code(w.code)) {
        report
            .warnings
            .push(format!("Warning: {}: {label}: {}", w.code, w.text));
    }
}

/// Execute `pdfwrite` by the plan: the inputs are already opened and checked.
/// `programs` are the runs of the marks of `-c`, each with its number of inputs before it.
pub fn run(
    plan: &Plan,
    opened: &[Opened],
    programs: &[(usize, Definition)],
    report: &mut Report,
) -> Result<(), CliError> {
    let inputs: Vec<(usize, &InputKeys, &Opened)> = plan
        .inputs
        .iter()
        .zip(opened)
        .enumerate()
        .filter(|(_, (_, o))| o.doc.is_some() && !o.pages.is_empty())
        .map(|(index, (source, o))| (index, &source.keys, o))
        .collect();
    if inputs.is_empty() {
        return Err(CliError::new("pages.none", "no pages selected"));
    }
    // Progress lines as gs (R8): per input.
    for (_, _, o) in &inputs {
        let (first, last) = (o.pages[0], o.pages[o.pages.len() - 1]);
        report
            .progress
            .push(format!("Processing pages {first} through {last}."));
        for p in &o.pages {
            report.progress.push(format!("Page {p}"));
        }
    }
    // Where the pages of an input stop rising, the page after starts a second piece of the same
    // input, written by the transfer path of a repeated input (the last item of a page list may
    // walk down to a page drawn before).
    let mut pieces: Vec<Piece<'_>> = Vec::new();
    for &(index, keys, o) in &inputs {
        for run in o.pages.chunk_by(|a, b| a < b) {
            pieces.push(Piece {
                index,
                label: &o.label,
                bytes: &o.bytes,
                keys,
                pages: run.to_vec(),
                run: &o.pages,
                external_files: &o.external_files,
            });
        }
    }
    let output = plan
        .output
        .as_ref()
        .ok_or_else(|| CliError::new("output.none", "pdfwrite needs an output file"))?;
    // T312: the two conversions disagree on the version and the definition file.
    let named = |name: &str| plan.switches.iter().any(|s| s.name == name);
    if named("PDFA") && named("PDFX") {
        return Err(CliError::new(
            "switch.unsupported",
            "-dPDFA and -dPDFX together: give one of -dPDFA, -dPDFX",
        ));
    }
    // C3: an unrecognized policy is named once per run.
    let warning = plan::pdfa_keys(&plan.switches)
        .and_then(|k| k.warning)
        .or_else(|| plan::pdfx_keys(&plan.switches).and_then(|k| k.warning));
    if let Some(warning) = warning {
        report.warnings.push(warning);
    }
    // Definition files (C5) and the programs of `-c` by their places on the command line: their
    // edits go into every output document.
    let mut list: Vec<(marks::Place, &Definition)> = opened
        .iter()
        .enumerate()
        .filter_map(|(index, o)| {
            Some((marks::Place::At(index), &o.definition.as_ref()?.definition))
        })
        .chain(
            programs
                .iter()
                .map(|(at, run)| (marks::Place::Before(*at), run)),
        )
        .collect();
    list.sort_by_key(|(place, _)| place.key());
    if matches!(output, Output::File(template) if template.number.is_some()) {
        for (_, definition) in &list {
            marks::check_file_per_page(definition)?;
        }
    }
    let parts: Vec<(usize, usize)> = pieces.iter().map(|p| (p.index, p.pages.len())).collect();
    let definitions = Definitions {
        list: &list,
        pages: &marks::Pages::of(&parts),
        before: 0,
    };
    // `-dPDFSTOPONERROR` before an input: its pages are checked before anything is written.
    //
    stop::check(plan, &inputs)?;
    // Colour conversion: the refusals of keys and the profile space come before the assembly; at
    // `=CMYK` the printing condition is read here, once per input.
    let colours = Destinations::new(
        plan,
        inputs.iter().map(|&(index, _, o)| (index, o)),
        &condition(&list),
        matches!(output, Output::File(template) if template.number.is_some()),
        report,
    )?;
    let run = Run {
        plan,
        definitions,
        colours,
    };
    let mut files = Files::new(report);
    let result = emit(run, output, &pieces, report, &mut files).and_then(|()| files.commit());
    report.received = files.received();
    result
}

/// The definitions of the run for one output document.
#[derive(Clone, Copy)]
struct Definitions<'a> {
    list: &'a [(marks::Place, &'a Definition)],
    pages: &'a marks::Pages,
    /// The number of pages in the output files before this one.
    before: usize,
}

/// What the output documents of a run share.
struct Run<'a> {
    plan: &'a Plan,
    definitions: Definitions<'a>,
    /// The colour conversion; `None` without one.
    colours: Option<Destinations<'a>>,
}

/// Assemble and write the output: one file, a file per page or stdout. The files stand beside
/// their targets until [`Files::commit`].
fn emit(
    mut run: Run<'_>,
    output: &Output,
    pieces: &[Piece<'_>],
    report: &mut Report,
    files: &mut Files,
) -> Result<(), CliError> {
    match output {
        Output::Stdout => {
            let starts = &mut Starts::default();
            report.document = Some(document(&mut run, pieces, report, starts, None)?);
        }
        Output::File(template) if template.number.is_none() => {
            files.write(&template.name(1), |spools| {
                let starts = &mut Starts::default();
                document(&mut run, pieces, report, starts, spools)
            })?;
        }
        Output::File(template) => {
            // `%d`: a file per page, numbers run through the inputs. The guard checks each input
            // once.
            let mut starts = Starts::default();
            let mut n = 0u32;
            for piece in pieces {
                for &page in &piece.pages {
                    n += 1;
                    let one = Piece {
                        pages: vec![page],
                        ..*piece
                    };
                    let one = std::slice::from_ref(&one);
                    run.definitions.before = n as usize - 1;
                    files.write(&template.name(n), |spools| {
                        document(&mut run, one, report, &mut starts, spools)
                    })?;
                }
            }
        }
    }
    Ok(())
}

/// The output document from the parts: assembly, version, `plan::apply`, font embedding, write
/// (steps 3–5) into `spools`, or into the memory without them.
fn document(
    run: &mut Run<'_>,
    pieces: &[Piece<'_>],
    report: &mut Report,
    starts: &mut Starts,
    spools: Option<Arc<dyn Spools>>,
) -> Result<Bytes, CliError> {
    let plan = run.plan;
    let annotations = annotations(plan, pieces)?;
    let (colors, kept) = match &mut run.colours {
        Some(colours) => {
            let Conversion { target, kept } = colours.of(pieces, report);
            (Some(target), kept)
        }
        None => (None, None),
    };
    // R8: transfer loses the widgets of parts from the second on, while gs stamps their
    // appearances.
    let stamping = annotations
        .as_ref()
        .filter(|(a, _)| a.stamp != Types::None)
        .map(|(_, raw)| *raw);
    let keys = (stamping, annotations.is_some());
    let claims = if colors.is_some() && kept.is_none() {
        Claims::Drop
    } else if plan::pdfa_keys(&plan.switches).is_some() {
        Claims::Judge
    } else {
        Claims::Guard
    };
    let keys = (keys, kept.is_some());
    let Built {
        mut doc,
        mut strip,
        watch,
        unknown,
        tops,
    } = build(pieces, keys, claims, report, starts)?;
    doc.set_spools(spools);
    let label = pieces[0].label;
    if let (Some(target), Some(profiles)) = (&colors, kept) {
        strip |= destination::keep_only(&mut doc, &target.destination, profiles, label)?;
    }
    let saved = save(
        plan,
        &mut doc,
        Edits {
            strip,
            watch,
            unknown,
            annotations: annotations.as_ref().map(|(a, _)| a),
            colors,
            definitions: run.definitions,
            first: pieces[0].index,
            tops: &tops,
        },
        label,
    );
    // The output document is the document of the first part: its repair is after the write.
    //
    report
        .repairs
        .push((pieces[0].index, doc.repair_warnings()));
    let (steps, saved, lines, dropped, marked) = saved?;
    // Order of lines: warnings of the `plan::apply` steps, embedding lines, write warnings,
    // `conform.dropped` lines.
    report.warnings.extend(steps);
    // Lines of the marks, once per run too.
    once(report, marked);
    // Embedding lines: the same one — once per run (`%d`).
    once(report, lines);
    warn(report, label, &saved.warnings);
    // `conform.dropped` lines last, also once per run.
    once(report, dropped);
    Ok(saved.bytes)
}

/// Lines to the report; the same one once per run.
fn once(report: &mut Report, lines: Vec<String>) {
    for line in lines {
        if !report.warnings.contains(&line) {
            report.warnings.push(line);
        }
    }
}

/// What happens to the PDF/X and PDF/A claims of the first part.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claims {
    /// Guarded from before the edits to the write ([`guard::start`]).
    Guard,
    /// Dropped before the edits: a colour conversion that drops the output intents
    /// ([`guard::converted`]).
    Drop,
    /// Judged by the conversion to PDF/A on its result.
    Judge,
}

/// Result of `save`: warnings of the `plan::apply` steps, the write, embedding lines, lines
/// `conform.dropped`, lines of the marks.
type Written = (
    Vec<String>,
    ifpdf_model::Saved,
    Vec<String>,
    Vec<String>,
    Vec<String>,
);

/// What [`save`] does to the assembled document.
struct Edits<'a> {
    strip: bool,
    watch: Watch,
    /// The lines of the claims of unknown parts dropped beside a kept output intent.
    unknown: Vec<String>,
    annotations: Option<&'a Annotations>,
    colors: Option<ifpdf_transform::ColorTarget>,
    definitions: Definitions<'a>,
    /// Input number of the first piece: its Info is the output's (C5, applying).
    first: usize,
    /// The top-level bookmarks of each later input.
    tops: &'a [(usize, usize)],
}

/// The version, `plan::apply`, font embedding, the definition edits and the write of the
/// output document through the guard or, with `-dPDFA`, by `ifpdf_pdfa` (C4); the result is
/// the warnings of the `plan::apply` steps, the write, the embedding lines (with the PDF/A
/// lines after them) and the `conform.dropped` lines.
fn save(
    plan: &Plan,
    doc: &mut Document,
    edits: Edits<'_>,
    label: &str,
) -> Result<Written, CliError> {
    let Edits {
        strip,
        watch,
        unknown,
        annotations,
        colors,
        definitions,
        first,
        tops,
    } = edits;
    version(doc, &plan.switches)?;
    // The conversion gives the profiles of a flattening too (D9).
    let target = colors.clone();
    let written = written(&plan.switches, doc.version().max(doc.header()))?;
    let steps = plan::apply(
        doc,
        &plan.switches,
        annotations,
        plan::Colours {
            target: colors,
            condition: condition(definitions.list),
        },
        written,
        plan.strict,
        label,
    )?;
    let mut flattened = steps.flattened;
    let mut lines = plan::embed(doc, plan, label)?;
    // After `plan::apply`: colour conversion drops output intents (C4).
    let file = marks::File {
        pages: definitions.pages,
        before: definitions.before,
        first,
        tops,
    };
    let marked = marks::apply(doc, definitions.list, &file).map_err(|e| model(label, e))?;
    // The writes of PDF/A and PDF/X read it from the document.
    let linearized = linearized(plan, &mut lines)?;
    let options = SaveOptions {
        linearized,
        ..*doc.save_options()
    };
    doc.set_save_options(options);
    if let Some(keys) = plan::pdfx_keys(&plan.switches) {
        let saved = pdfx(
            plan,
            doc,
            &keys,
            target.as_ref(),
            flattened,
            label,
            &mut lines,
        )?;
        return Ok((steps.warnings, saved, lines, Vec::new(), marked));
    }
    // `-dPDFX` off: a level below the document lowers it, under `-dPDFA` too.
    flattened.extend(change_version(
        doc,
        plan,
        target.as_ref(),
        label,
        &mut lines,
    )?);
    if let Some(keys) = plan::pdfa_keys(&plan.switches) {
        let saved = pdfa(
            plan,
            doc,
            &keys,
            target.as_ref(),
            flattened,
            label,
            &mut lines,
        )?;
        // The claims a colour conversion dropped before the edits.
        let mut dropped = match watch {
            Watch::Dropped(dropped) => dropped,
            Watch::Plain | Watch::Guarded(_) => Vec::new(),
        };
        dropped.extend(unknown);
        return Ok((steps.warnings, saved, lines, dropped, marked));
    }
    lines.extend(plan::beyond_a_raster(
        &plan.switches,
        &flattened,
        plan.strict,
    )?);
    let options = SaveOptions {
        layout: layout(&plan.switches),
        // Removed and stamped annotations, `/AcroForm` — unreachable.
        strip_unreachable: strip || steps.strip,
        linearized,
        ..SaveOptions::default()
    };
    // The claims guard sees the document after the annotations step.
    let (saved, mut dropped) = guard::save(watch, doc, &options, label)?;
    dropped.extend(unknown);
    Ok((steps.warnings, saved, lines, dropped, marked))
}

/// Conversion to PDF/A and its write: the target by the switches, no output intent or device
/// defaults of its own (the definition file edits the catalog, as gs), no date (principle 5).
/// The warnings of `convert` go into `lines` as `Warning: <code>: <label>: <text>`; a
/// `pdfa.*` error is exit 1. `flattened`: the pages the steps before made images.
///
fn pdfa(
    plan: &Plan,
    doc: &mut Document,
    keys: &plan::PdfaKeys,
    colors: Option<&ifpdf_transform::ColorTarget>,
    mut flattened: Vec<usize>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    let part1 = keys.part.name.starts_with("PDF/A-1");
    let flatten = if part1 {
        plan::pdfa_flatten(doc, &plan.switches, label, colors)?
    } else {
        None
    };
    let target = ifpdf_pdfa::PdfaTarget {
        part: keys.part,
        policy: keys.policy,
        output_intent: None,
        device_defaults: None,
        date: None,
        flatten,
        fonts: plan::pdfa_fonts(&plan.switches, keys.policy),
    };
    let fail = |e: ifpdf_conform::Error| CliError::new(e.code, format!("{label}: {}", e.message));
    let limits = ifpdf_conform::Limits::default();
    let converted = ifpdf_pdfa::convert(doc, &target, &limits).map_err(fail)?;
    lines.extend(note_lines(&converted.warnings, plan.strict, label)?);
    flattened.extend(&converted.flattened);
    lines.extend(plan::beyond_a_raster(
        &plan.switches,
        &flattened,
        plan.strict,
    )?);
    let written = ifpdf_pdfa::write_with(doc, &converted, &limits, keys.layout).map_err(fail)?;
    Ok(written.saved)
}

/// The warnings of a PDF/A or PDF/X conversion as lines. Under strict the one of whole font programs
/// over the limit is an error, as in [`plan::embed`]; every other stays a warning.
fn note_lines(
    notes: &[ifpdf_conform::Note],
    strict: bool,
    label: &str,
) -> Result<Vec<String>, CliError> {
    let refused = |n: &ifpdf_conform::Note| n.code == ifpdf_font::embed::LIMIT;
    if strict && notes.iter().any(refused) {
        return Err(plan::whole_refused(label));
    }
    let line = |n: &ifpdf_conform::Note| format!("Warning: {}: {label}: {}", n.code, n.text);
    Ok(notes.iter().map(line).collect())
}

/// An error of `ifpdf-version` as a CLI error with its code.
fn version_error(label: &str, error: ifpdf_version::Error) -> CliError {
    let code = if error.code == ifpdf_version::LAYERS {
        ifpdf_version::LAYERS
    } else {
        ifpdf_version::LOWER
    };
    let page = error
        .page
        .map(|p| format!(" (page {p})"))
        .unwrap_or_default();
    CliError::new(code, format!("{label}: {}{page}", error.text))
}

/// Conversion to PDF/X and its write: the mode and policy by the switches, the output intent
/// from the definition file, the date of the guard, if any (principle 5), the title `Untitled`
/// under `X4`, no `/Trapped` of the engine's own. Warnings go into `lines`; a `pdfx.*` or
/// `version.*` error is exit 1. `flattened` as in [`pdfa`].
fn pdfx(
    plan: &Plan,
    doc: &mut Document,
    keys: &plan::PdfxKeys,
    colors: Option<&ifpdf_transform::ColorTarget>,
    mut flattened: Vec<usize>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    let fail = |e: ifpdf_conform::Error| CliError::new(e.code, format!("{label}: {}", e.message));
    let x4 = keys.mode == ifpdf_pdfx::Mode::X4;
    let flatten = if x4 {
        None
    } else {
        plan::version_flatten(doc, plan, label, true, colors)?
    };
    // No usable data date (`conform.date`): no edit date, as the guard then does not start
    // (principle 5); under `X4` R1 then withholds a claim that needs the dates.
    let date = match ifpdf_conform::date::after_data(doc) {
        Ok(date) => Some(date),
        Err(e) if e.code == ifpdf_conform::date::CODE => None,
        Err(e) => return Err(fail(e)),
    };
    let target = ifpdf_pdfx::PdfxTarget {
        mode: keys.mode,
        policy: keys.policy,
        output_intent: None,
        date,
        title: x4.then(|| "Untitled".to_owned()),
        trapped: None,
        fonts: plan::pdfx_fonts(&plan.switches, keys.policy),
        flatten,
    };
    let limits = ifpdf_conform::Limits::default();
    let converted = ifpdf_pdfx::convert(doc, &target, &limits).map_err(fail)?;
    if let Some(lowered) = &converted.lowered {
        flattened.extend(&lowered.flattened);
        for warning in &lowered.warnings {
            lines.push(format!(
                "Warning: {}: {label}: {}",
                warning.code, warning.text
            ));
        }
    }
    lines.extend(note_lines(&converted.warnings, plan.strict, label)?);
    lines.extend(plan::beyond_a_raster(
        &plan.switches,
        &flattened,
        plan.strict,
    )?);
    let written = ifpdf_pdfx::write(doc, &converted, &limits).map_err(fail)?;
    Ok(written.saved)
}

/// `-dCompatibilityLevel` without `-dPDFX`: below the document — the lowering of `ifpdf_version`
/// (flattening to the profile of [`plan::version_flatten`]); `2.0` — the header only
/// (`raise_to_2`). A refusal to lower to the level of a `-dPDFSETTINGS` set keeps the version
/// with a note; every refusal comes before an edit. The result is the pages (from 1) that became
/// images.
fn change_version(
    doc: &mut Document,
    plan: &Plan,
    colors: Option<&ifpdf_transform::ColorTarget>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<Vec<usize>, CliError> {
    let present = doc.version().max(doc.header());
    let wanted = match change(&plan.switches, present)? {
        Change::Raise => {
            ifpdf_version::raise_to_2(doc).map_err(|e| version_error(label, e))?;
            return Ok(Vec::new());
        }
        Change::Lower(wanted) => wanted,
        Change::Keep | Change::Require(_) => return Ok(Vec::new()),
    };
    let flatten = plan::version_flatten(doc, plan, label, false, colors)?;
    let ppi = flatten.as_ref().map_or(720, |f| f.ppi);
    let order = ifpdf_version::Lower {
        version: wanted,
        flatten,
    };
    let limits = ifpdf_version::Limits::for_ppi(ppi);
    let lowered = match ifpdf_version::lower(doc, &order, &limits) {
        Ok(lowered) => lowered,
        Err(e) => {
            let refusal = version_error(label, e);
            let Some(set) = preset::level(&plan.switches).filter(|_| !plan.strict) else {
                return Err(refusal);
            };
            let text = format!(
                "PDF {}.{} is kept: {}",
                present.major, present.minor, refusal.text
            );
            lines.push(preset::note(set, &text, false)?);
            return Ok(Vec::new());
        }
    };
    for warning in &lowered.warnings {
        lines.push(format!(
            "Warning: {}: {label}: {}",
            warning.code, warning.text
        ));
    }
    Ok(lowered.flattened)
}

/// The version of the last `-dCompatibilityLevel` (the `Version` rows).
fn level(switches: &[Switch]) -> Result<Option<Version>, CliError> {
    let Some(switch) = switches
        .iter()
        .rev()
        .find(|s| keys::state(s) == Some(State::Version))
    else {
        return Ok(None);
    };
    let (major, minor) = keys::level(&switch.value).ok_or_else(|| {
        CliError::new(
            "switch.value",
            format!("{}: a PDF version is expected", switch.raw),
        )
    })?;
    Ok(Some(Version { major, minor }))
}

/// Annotation keys. Without them in the line — `None`: a copy (S-3). Otherwise — the gs mode by
/// the input keys of the parts and the `raw` of the first annotation key in the line. A key after
/// the last input does not change values, as in gs; with `%d` a part is one — the keys of its
/// input (§4 item 4). Different values in parts — a refusal: the operation is for the whole
/// document.
fn annotations<'p>(
    plan: &'p Plan,
    pieces: &[Piece<'_>],
) -> Result<Option<(Annotations, &'p str)>, CliError> {
    let Some(first) = plan
        .switches
        .iter()
        .find(|s| ANNOT_KEYS.contains(&s.name.as_str()))
    else {
        return Ok(None);
    };
    let gs = |k: &InputKeys| GsKeys {
        preserve: !k.flatten_annots,
        show: !k.hide_annots,
        printed: !k.screen,
        preserve_types: None,
        show_types: None,
    };
    let keys = gs(pieces[0].keys);
    // The first different in order `PreserveAnnots`, `ShowAnnots`, `Printed` (R7).
    let differ =
        |value: fn(&GsKeys) -> bool| pieces.iter().any(|p| value(&gs(p.keys)) != value(&keys));
    let name = if differ(|k| k.preserve) {
        Some("PreserveAnnots")
    } else if differ(|k| k.show) {
        Some("ShowAnnots")
    } else if differ(|k| k.printed) {
        Some("Printed")
    } else {
        None
    };
    if let Some(name) = name {
        return Err(CliError::new(
            "switch.unsupported",
            format!("-d{name}: annotation keys differ between inputs"),
        ));
    }
    Ok(Some((Annotations::gs(&keys), first.raw.as_str())))
}

/// Annotation keys of `pdfwrite` (R5): any turns the operation on.
const ANNOT_KEYS: [&str; 4] = ["PreserveAnnots", "ShowAnnots", "Printed", "ShowAcroForm"];

/// Assembly (step 3): the first part — its document without the other pages, the following —
/// transfer of pages to its end. The result is the document, whether cleaning of the unreachable is
/// needed (path (A)) and the claims guard of the first part. The following parts are not guarded:
/// of their catalogs only what [`join`] carries goes to the output, never the XMP or the output
/// intents; a claim of the first part that it breaks goes at the write. `stamping` is the `raw` of
/// the annotation key if the operation stamps (R8), `annotating`: there is such a key; `claims`:
/// what happens to the claims of the first part, `converts`: a conversion beside kept output
/// intents, which drops the claims of unknown parts. `starts`: guard starts by input ([`Starts`]).
fn build(
    pieces: &[Piece<'_>],
    ((stamping, annotating), converts): ((Option<&str>, bool), bool),
    claims: Claims,
    report: &mut Report,
    starts: &mut Starts,
) -> Result<Built, CliError> {
    let mut state = Assembly {
        annotating,
        strip: pieces.len() > 1,
        ..Assembly::default()
    };
    let first = pieces[0].index;
    // The pieces of a later input are one call of the transfer with the whole list of its
    // pages.
    let joined: Vec<Piece<'_>> = pieces
        .chunk_by(|a, b| a.index == b.index)
        .filter(|run| run[0].index != first)
        .map(|run| Piece {
            pages: run.iter().flat_map(|p| p.pages.iter().copied()).collect(),
            ..run[0]
        })
        .collect();
    let own = pieces.iter().take_while(|piece| piece.index == first);
    for piece in own.chain(&joined) {
        let added = open(piece).and_then(|mut doc| {
            let added = add(
                &mut state,
                &mut doc,
                piece,
                first,
                (stamping, claims, converts),
                report,
                starts,
            );
            if state.target.is_none() && added.is_ok() {
                state.target = Some(doc);
            } else {
                report.repairs.push((piece.index, doc.repair_warnings()));
            }
            added
        });
        if let Err(error) = added {
            // The repairs of the output document too: on success `document` reports them after
            // the write.
            if let Some(target) = &state.target {
                report.repairs.push((first, target.repair_warnings()));
            }
            return Err(error);
        }
    }
    let labels = std::mem::take(&mut state.labels);
    if state.relabel && state.own_labels.as_ref().is_some_and(|own| own.broken) {
        report.warnings.push(broken_labels(pieces[0].label));
    }
    let join = state.join.take();
    if let Some(target) = &mut state.target
        && let Err(e) = join
            .map_or(Ok(false), |join| join.finish(target))
            .map(|xfa| {
                if xfa {
                    report.warnings.push(format!(
                        "Warning: pdfwrite.join_form: {}: {}",
                        pieces[0].label,
                        join::XFA
                    ));
                }
            })
            .and_then(|()| match state.relabel {
                true => target.batch(|batch| labels.write(batch)),
                false => Ok(()),
            })
    {
        report.repairs.push((first, target.repair_warnings()));
        return Err(model(pieces[0].label, e));
    }
    match (state.target, state.watch) {
        (Some(doc), Some(watch)) => Ok(Built {
            doc,
            strip: state.strip,
            watch,
            unknown: state.unknown,
            tops: state.tops,
        }),
        _ => Err(CliError::new("pages.none", "no pages selected")),
    }
}

/// The result of [`build`].
struct Built {
    doc: Document,
    /// The write cleans the unreachable.
    strip: bool,
    watch: Watch,
    /// As in [`Edits::unknown`].
    unknown: Vec<String>,
    /// The top-level bookmarks of each later input.
    tops: Vec<(usize, usize)>,
}

/// The output document while [`build`] puts it together.
#[derive(Default)]
struct Assembly {
    target: Option<Document>,
    /// An annotation key: the operation after [`build`] removes `/AcroForm`.
    annotating: bool,
    watch: Option<Watch>,
    /// As in [`Edits::unknown`].
    unknown: Vec<String>,
    /// The write cleans the unreachable (path (A)).
    strip: bool,
    /// The warnings of an input come once, whatever its number of pieces: the input number and
    /// the kind of the line.
    warned: BTreeSet<(usize, &'static str)>,
    /// The transfer lines of an input by its number and text: a later piece repeats them.
    given: BTreeSet<(usize, String)>,
    /// What the later inputs bring besides pages; begun by the first of them.
    join: Option<join::Join>,
    /// The top-level bookmarks of each later input, by its number.
    tops: Vec<(usize, usize)>,
    /// The labels of the output pages, written with [`Assembly::relabel`].
    labels: join::labels::Output,
    /// The labels of the first input, read before its pages leave.
    own_labels: Option<join::labels::Labels>,
    /// A page left the first input or another input is joined: the labels are written anew.
    ///
    relabel: bool,
    /// The destination names that the selection of the first input removed.
    gone: links::Used,
}

/// The line of a label tree that does not read whole.
fn broken_labels(label: &str) -> String {
    format!(
        "Warning: pdfwrite.tree: {label}: parts of the tree /PageLabels repeat or do not read; a \
         tree with a part that does not read counts as none"
    )
}

/// The document of a piece, opened with the repair set of its input.
fn open(piece: &Piece<'_>) -> Result<Document, CliError> {
    let repair = repair_set(piece.keys.stop, piece.keys.repair);
    let mut doc = Document::open_with(piece.bytes.clone(), &Limits::default(), repair)
        .map_err(|e| model(piece.label, e))?;
    doc.set_external_files(piece.external_files.clone());
    Ok(doc)
}

/// One piece of [`build`]: with no output document yet, `doc` is edited to be it (the caller puts
/// it into `state`), else its pages go to the end of the output document. `first` is the input
/// number of the output document.
fn add(
    state: &mut Assembly,
    doc: &mut Document,
    piece: &Piece<'_>,
    first: usize,
    (stamping, claims, converts): (Option<&str>, Claims, bool),
    report: &mut Report,
    starts: &mut Starts,
) -> Result<(), CliError> {
    let at = |e| model(piece.label, e);
    if state.target.is_none() {
        // Before edits (the members, the split, `base`, `remove_pages`): otherwise
        // `conform.guard`.
        state.watch = Some(match claims {
            Claims::Drop => guard::converted(doc, piece.label)?,
            Claims::Judge => Watch::Plain,
            Claims::Guard => guard::start(doc, &guard::SETS, piece.label, piece.index, starts)?,
        });
        if converts {
            state.unknown = guard::unknown(doc, piece.label)?;
        }
    }
    // The page tree is mended before any edit (the members, the split, `base`, `remove_pages`),
    // so gs reads in the output the pages written; the warnings come once per input. The objects
    // the dropped items referred to are no longer reachable: written as on path (A), so a dropped
    // item's own object that does not read (`os_kid`) is not copied. Another mend throws nothing
    // out.
    state.strip |= !doc.null_kids().is_empty();
    let dropped = doc.drop_null_kids().map_err(at)?;
    if state.warned.insert((piece.index, "null_kids")) {
        warn(report, piece.label, &dropped.warnings);
    }
    own_info(doc).map_err(at)?;
    // A single-reference member under a page key as the integer gs reads (D4); a page object
    // repeated with differing values, one page object per occurrence, by the run of the
    // input's whole selection (D3).
    member::integers(doc, piece.label, report)?;
    let run: Vec<usize> = piece.run.iter().map(|&p| p as usize).collect();
    doc.set_run(&run);
    doc.split_repeated_pages().map_err(at)?;
    // A `/MediaBox` or `/CropBox` of other than four items on a page it writes stops the
    // run (ISO 32000-2 §7.9.5); pages outside the selection are not read (D1).
    //
    for &n in &piece.pages {
        if let Some(Err(e)) = doc.check_box_arrays(n as usize) {
            return Err(CliError::new(
                e.kind.code(),
                format!("{}: page {n}: {}", piece.label, e.message),
            ));
        }
    }
    // A page once: a joined input may name it more than once.
    let once: BTreeSet<u32> = piece.pages.iter().copied().collect();
    let boxed = base(
        doc,
        &Piece {
            pages: once.into_iter().collect(),
            ..*piece
        },
    )?;
    if let Some(text) = boxed
        && state.warned.insert((piece.index, "page_box"))
    {
        report.warnings.push(format!(
            "Warning: {}: {}: {text}",
            ifpdf_content::BY_STANDARD,
            piece.label
        ));
    }
    let numbers: Vec<usize> = piece.pages.iter().map(|&p| p as usize).collect();
    if piece.index == first {
        let own = state
            .own_labels
            .get_or_insert_with(|| join::labels::Labels::read(doc));
        state.labels.add(own, &numbers);
    } else {
        let labels = join::labels::Labels::read(doc);
        if labels.broken {
            report.warnings.push(broken_labels(piece.label));
        }
        state.labels.add(&labels, &numbers);
        state.relabel = true;
        if let (Some(target), Some(own)) = (&mut state.target, &state.own_labels) {
            own.drop_unread(target).map_err(at)?;
        }
    }
    match state.target.as_mut() {
        None => {
            let keep: BTreeSet<usize> = numbers.iter().copied().collect();
            let gone: Vec<usize> = (1..=doc.page_count())
                .filter(|p| !keep.contains(p))
                .collect();
            if !gone.is_empty() {
                state.strip = true;
                state.relabel = true;
                if let Some(own) = &state.own_labels {
                    own.drop_unread(doc).map_err(at)?;
                }
                let ids = page_ids(doc, &gone).map_err(at)?;
                let removed = doc.remove_pages(&gone).map_err(at)?;
                // References to removed pages are removed below: their warning replaces its own; the
                // labels are written anew, nothing shifts.
                warn(
                    report,
                    piece.label,
                    removed
                        .warnings
                        .iter()
                        .filter(|w| !matches!(w.code, "edit.page_referenced" | "edit.page_labels"))
                        .filter(|w| !(state.annotating && w.code == "edit.page_widgets")),
                );
                let dropped = links::drop_refs(doc, &ids).map_err(at)?;
                let count = dropped.count;
                state.gone = dropped.gone;
                if count > 0 {
                    report.warnings.push(format!(
                        "Warning: pdfwrite.page_ref: {}: references to removed pages \
                         removed (outlines, destinations, links): {count}",
                        piece.label
                    ));
                }
            }
        }
        Some(target) if piece.index != first => {
            let gone = std::mem::take(&mut state.gone);
            let join = state.join.get_or_insert_with(|| join::Join::new(gone));
            let added = join.add(target, doc, &numbers).map_err(at)?;
            state.tops.push((piece.index, join.tops));
            for (code, text) in &added.lines {
                // As the two lines of the first input: the operation removes `/AcroForm` (D8).
                if state.annotating && *code == "pdfwrite.join_fields" {
                    continue;
                }
                report
                    .warnings
                    .push(format!("Warning: {code}: {}: {text}", piece.label));
            }
            warn(report, piece.label, &added.warnings);
        }
        Some(target) => {
            // Name trees of the output come from the first input: the named destinations of
            // this input are made explicit before the transfer.
            let named = dests::expand(doc, &piece.pages).map_err(at)?;
            if named.missing > 0 && state.warned.insert((piece.index, "named_missing")) {
                report.warnings.push(format!(
                    "Warning: pdfwrite.named_dest: {}: named destinations not found in \
                     the input removed from links: {}",
                    piece.label, named.missing
                ));
            }
            let place = target.page_count() + 1;
            let moved = Transfer::new(doc).pages(target, &numbers, place);
            let moved = moved.map_err(at)?;
            // R8: gs stamps the widget appearances of this input, the transfer loses them —
            // without a refusal an appearance would vanish silently. The counter does not tell
            // invisible ones apart: a refusal on them is superfluous, accepted.
            if let Some(raw) = stamping
                && moved.report.widgets_dropped > 0
            {
                return Err(CliError::new(
                    "switch.unsupported",
                    format!(
                        "{raw}: {}: widgets of this input are not carried into a merged output",
                        piece.label
                    ),
                ));
            }
            // `transfer.named_dest` counts the names left after the expansion above (outside
            // `/Dest`, `/A`, `/AA` of annotations and `/AA` of a page): in the output they lead
            // along the name trees of the first input.
            let from = report.warnings.len();
            warn(
                report,
                piece.label,
                moved
                    .warnings
                    .iter()
                    .filter(|w| w.code != "transfer.named_dest")
                    .filter(|w| !(state.annotating && w.code == "transfer.widget_dropped")),
            );
            for line in report.warnings.split_off(from) {
                if state.given.insert((piece.index, line.clone())) {
                    report.warnings.push(line);
                }
            }
            if moved.report.named_dests > 0 && state.warned.insert((piece.index, "named_left")) {
                report.warnings.push(format!(
                    "Warning: pdfwrite.named_dest: {}: named destinations left as is; they \
                     resolve by the first input's names: {}",
                    piece.label, moved.report.named_dests
                ));
            }
        }
    }
    Ok(())
}

/// Object numbers of the pages `numbers` that no other page holds (a direct page dictionary has no
/// reference), read by their dictionaries, not the page model: a page outside the selection is not
/// read; a page object that also stands on a kept page stays referred to (D3).
fn page_ids(doc: &Document, numbers: &[usize]) -> Result<BTreeSet<ObjId>, ifpdf_model::Error> {
    let id = |n: usize| -> Result<Option<ObjId>, ifpdf_model::Error> {
        Ok(match doc.page_value(n) {
            Some(page) => page?.id(),
            None => None,
        })
    };
    let mut ids = BTreeSet::new();
    for &n in numbers {
        ids.extend(id(n)?);
    }
    let gone: BTreeSet<usize> = numbers.iter().copied().collect();
    for n in (1..=doc.page_count()).filter(|n| !gone.contains(n)) {
        if let Some(kept) = id(n)? {
            ids.remove(&kept);
        }
    }
    Ok(ids)
}

/// Base keys on the pages of a part (R8): `-dUse<Box>Box` (several — a choice per page,
/// `crate::gs::boxes`), `-dNoUserUnit`. The answer: the first page whose box gs takes otherwise, and
/// the note on it.
fn base(doc: &mut Document, piece: &Piece<'_>) -> Result<Option<String>, CliError> {
    let at = |e| model(piece.label, e);
    let mut note = None;
    if !piece.keys.boxes.is_empty() {
        let mut edits = Vec::new();
        for &number in &piece.pages {
            let n = number as usize;
            let page = doc
                .page(n)
                .ok_or_else(|| {
                    CliError::new("pages.not_found", format!("{}: page {n}", piece.label))
                })?
                .map_err(at)?;
            let media = page
                .declared(BoxKind::Media)
                .map_err(at)?
                .value
                .map_or_else(|| page.media_box(), |c| c.normalized());
            // The box on every page, as on the raster: the read error of the selected one is
            // given by the read below, as with one key.
            let chosen = match boxes::select(&piece.keys.boxes, |k| boxes::declared(&page, k)) {
                Some((name, kind)) => page
                    .declared(kind)
                    .map_err(at)?
                    .value
                    .filter(|c| c.0[0] != c.0[2] && c.0[1] != c.0[3])
                    .map(|c| (name, kind, c)),
                None => None,
            };
            match chosen {
                // A box exists: MediaBox is the box clamped to MediaBox, as on the raster
                // ([`clip`]); other boxes are removed.
                Some((name, kind, corners)) => {
                    let (rect, gs) = clip(corners, media);
                    if gs && note.is_none() {
                        let text = ifpdf_render::page_box_note(kind);
                        note = Some(format!("page {n}: {text}"));
                    }
                    if rect.left == rect.right || rect.bottom == rect.top {
                        return Err(CliError::new(
                            "switch.unsupported",
                            format!(
                                "-d{name}: {}: page {n}: the box has no area inside MediaBox",
                                piece.label
                            ),
                        ));
                    }
                    edits.push((n, BoxKind::Media, Some(rect)));
                    for k in [BoxKind::Crop, BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
                        edits.push((n, k, None));
                    }
                }
                // None selected (no box or one of zero area): the page by MediaBox; Bleed, Trim,
                // Art removed, as in gs. CropBox stays: gs moves it into the clipping of the
                // content, we do not change the content (principle 1) — the render of the output
                // equals the render of the input, but the visible size is CropBox, while in gs it
                // is MediaBox.
                None => {
                    for k in [BoxKind::Bleed, BoxKind::Trim, BoxKind::Art] {
                        edits.push((n, k, None));
                    }
                }
            }
        }
        doc.set_boxes(&edits).map_err(at)?;
    }
    if piece.keys.no_user_unit {
        let pages: Vec<usize> = piece.pages.iter().map(|&p| p as usize).collect();
        doc.remove_user_units(&pages).map_err(at)?;
    }
    Ok(note)
}

/// A box clamped to MediaBox by the rule of the render ([`ifpdf_render::page_box`]), and whether gs
/// takes another one.
fn clip(corners: Corners, media: Rect) -> (Rect, bool) {
    let media = [media.left, media.bottom, media.right, media.top];
    let ([left, bottom, right, top], gs) = ifpdf_render::page_box(corners.0, media);
    let rect = Rect {
        left,
        bottom,
        right,
        top,
    };
    (rect, gs.is_some())
}

/// `-dCompatibilityLevel=N` (the `Version` rows): the output version is at least N; a level
/// below the document is lowered after the definition edits ([`change_version`]), `2.0` too;
/// under `-dPDFX` the mode sets the version ([`change`]).
fn version(doc: &mut Document, switches: &[Switch]) -> Result<(), CliError> {
    if let Change::Require(wanted) = change(switches, doc.version())? {
        doc.require_version(wanted);
    }
    Ok(())
}

/// What the switches do to the version of a document of version `document`.
///
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Change {
    /// The version stays.
    Keep,
    /// The output is at least this version (`require_version`).
    Require(Version),
    /// Lowered to this version: by the PDF/X conversion under `-dPDFX`, else by
    /// `ifpdf_version::lower`.
    Lower(Version),
    /// The header 2.0 (`raise_to_2`).
    Raise,
}

/// The [`Change`] of the switches: under `-dPDFX` the version of the mode, lowering only
/// (`-dCompatibilityLevel` does not count; a PDF 2.0 input is refused by the conversion);
/// else the last `-dCompatibilityLevel` against `document`; without one, under `-dPDFA` a
/// document of 2.0 or later is lowered to 1.7 (ISO 19005-2, 6.1.2: the header is `%PDF-1.n`).
fn change(switches: &[Switch], document: Version) -> Result<Change, CliError> {
    if let Some(keys) = plan::pdfx_keys(switches) {
        let goal = keys.mode.version();
        return Ok(if goal < document {
            Change::Lower(goal)
        } else {
            Change::Keep
        });
    }
    let two = Version { major: 2, minor: 0 };
    let Some(wanted) = level(switches)? else {
        return Ok(if document >= two && plan::pdfa_keys(switches).is_some() {
            Change::Lower(Version { major: 1, minor: 7 })
        } else {
            Change::Keep
        });
    };
    Ok(if wanted >= two {
        Change::Raise
    } else if wanted > document {
        Change::Require(wanted)
    } else if wanted < document {
        Change::Lower(wanted)
    } else {
        Change::Keep
    })
}

/// The version the output of a document of version `document` is written in.
fn written(switches: &[Switch], document: Version) -> Result<Version, CliError> {
    Ok(match change(switches, document)? {
        Change::Keep => document,
        Change::Require(version) | Change::Lower(version) => version,
        Change::Raise => Version { major: 2, minor: 0 },
    })
}

/// The last switch of the name.
fn last<'a>(switches: &'a [Switch], name: &str) -> Option<&'a Switch> {
    switches.iter().rev().find(|s| s.name == name)
}

/// Whether the output is linearized: the last `-dFastWebView`. Its tables are classic, so
/// `-dWriteObjStms=true` and `-dWriteXRefStm=true` with it are not applied and say so (D12).
fn linearized(plan: &Plan, lines: &mut Vec<String>) -> Result<bool, CliError> {
    let linearized =
        last(&plan.switches, "FastWebView").is_some_and(|s| keys::state(s) == Some(State::Linear));
    if linearized {
        for name in ["WriteXRefStm", "WriteObjStms"] {
            let asked =
                last(&plan.switches, name).filter(|s| keys::state(s) == Some(State::NoAction));
            if let Some(switch) = asked {
                let text = format!("{}: a linearized file has classic xref tables", switch.raw);
                if plan.strict {
                    return Err(CliError::new("switch.ignored", text));
                }
                lines.push(format!("Warning: switch.ignored: {text}"));
            }
        }
    }
    Ok(linearized)
}

/// Write layout: `-dWriteXRefStm=false` or `-dWriteObjStms=false` (the last
/// value of the key) — an xref table without object streams; otherwise as the input.
fn layout(switches: &[Switch]) -> Layout {
    let classic = ["WriteXRefStm", "WriteObjStms"]
        .iter()
        .any(|name| last(switches, name).is_some_and(|s| keys::state(s) == Some(State::Classic)));
    if classic {
        Layout::Classic
    } else {
        Layout::Auto
    }
}

#[cfg(test)]
mod tests {
    /// Strict turns the note of whole programs over the limit into an error, and no other
    /// note.
    #[test]
    fn strict_refuses_the_note_of_the_limit_only() {
        let note = |code: &'static str| ifpdf_conform::Note {
            code,
            text: "text".to_owned(),
        };
        let kept = [note("pdfa.kept")];
        let limit = [note("pdfa.kept"), note("transform.embed_limit")];
        let lines = |notes: &[_], strict| super::note_lines(notes, strict, "a.pdf");
        for strict in [false, true] {
            let lines = lines(&kept, strict).expect("a warning");
            assert_eq!(lines, ["Warning: pdfa.kept: a.pdf: text"]);
        }
        assert_eq!(lines(&limit, false).expect("warnings").len(), 2);
        let error = lines(&limit, true).expect_err("an error");
        assert_eq!(error.code, "transform.embed_limit");
    }

    use super::*;
    use crate::gs::parse::{Item, parse};

    fn switches(raw: &[&str]) -> Vec<Switch> {
        let args: Vec<String> = raw.iter().map(|s| (*s).to_owned()).collect();
        parse(&args, &mut |_| Err(String::new()))
            .expect("switches")
            .into_iter()
            .filter_map(|item| match item {
                Item::Switch(s) => Some(s),
                _ => None,
            })
            .collect()
    }

    fn change_of(raw: &[&str], document: Version) -> Change {
        change(&switches(raw), document).expect("a change")
    }

    /// E4: the target version from mode and level. `-dPDFX=3 -dCompatibilityLevel=1.4` → 1.3
    /// (lowered from 1.7, kept at 1.3); `-dCompatibilityLevel=1.3` on 1.7 → lowering; `=2.0`
    /// → raise; `-dPDFA=2` on 2.0 → 1.7, with `=2.0` → raise. Catches the level winning over the mode.
    #[test]
    fn version_from_mode_and_level() {
        let v = |minor| Version { major: 1, minor };
        let x3 = ["-dPDFX=3", "-dCompatibilityLevel=1.4"];
        assert_eq!(change_of(&x3, v(7)), Change::Lower(v(3)));
        assert_eq!(change_of(&x3, v(3)), Change::Keep);
        assert_eq!(
            change_of(&["-dCompatibilityLevel=1.3"], v(7)),
            Change::Lower(v(3))
        );
        assert_eq!(
            change_of(&["-dCompatibilityLevel=2.0"], v(7)),
            Change::Raise
        );
        let two = Version { major: 2, minor: 0 };
        assert_eq!(change_of(&["-dPDFA=2"], two), Change::Lower(v(7)));
        assert_eq!(change_of(&["-dPDFA=2"], v(7)), Change::Keep);
        let explicit = ["-dPDFA=2", "-dCompatibilityLevel=2.0"];
        assert_eq!(change_of(&explicit, two), Change::Raise);
    }
}
