//! `pdfwrite`: the pipeline.
//!
//! 1. All inputs are opened and checked (R7, `gs::exec`).
//! 2. Each input has the pages by its input keys.
//! 3. The output document and the base keys: the first input — an edit of its document
//!    (`keep_pages`, then `links`; the pages a list goes back to or takes again — `again`), the
//!    following — a transfer of pages (`join`); `-dUse<Box>Box`, `-dNoUserUnit` — an edit of the
//!    input pages before the assembly.
//! 4. `plan::apply` (`plan::check` is earlier, when parsing the keys): the steps of the
//!    transformations, among them `-dNoOutputFonts` — text to outlines; then `plan::embed` — font
//!    embedding, the last edit before the write.
//!
//! 5. The edits of definition files (`gs::pdfmark`), in command-line order.
//!
//! 6. A full write through the claim guard (`guard`) → a file, a file per page (`%d`) or stdout.
//!    The files take the place of their targets at the end (`files`). The guard starts on the
//!    document of the first part right after opening, before the base keys (step 3). With one file
//!    a page an input is opened, prepared and checked once: each file is the document with one page
//!    kept, written inside `Document::all_or_nothing` and taken back, so file n is that of
//!    `-sPageList=n` but for the bookmarks (D3). With `-dPDFA` `ifpdf_pdfa::convert` and
//!    `ifpdf_pdfa::write_with` write instead of the guard.
//!
//! Without keys — a copy of the selected pages (C-3). The unreachable is not written — path (A):
//! if the output has fewer pages than the input, the output is a merge, or null `/Kids` items were
//! dropped, the write is with `strip_unreachable`, links to deleted pages and the structure of
//! their content go (`links`, `structure`); where pages of the first input are left out, so do the
//! gaps in the numbers (`SaveOptions::dense`). What the second and following inputs of a merge have
//! besides pages is joined by `join`.

mod again;
mod destination;
mod files;
pub mod guard;
pub(crate) mod join;
pub mod keys;
mod links;
mod member;
pub mod plan;
pub mod preset;
mod stop;
mod structure;
mod turn;

use std::collections::BTreeSet;
use std::sync::Arc;

use ifpdf_model::{
    BoxKind, Bytes, Corners, Document, ExternalFiles, Layout, Limits, Name, Object, Rect,
    SaveOptions, Spools, Version, Warning,
};

use ifpdf_content::edit::annots::{Annotations, GsKeys};

use crate::CliError;
use crate::gs::boxes;
use crate::gs::exec::{Opened, Report, repair_code, repair_set};
use crate::gs::output::Output;
use crate::gs::parse::Switch;
use crate::gs::pdfmark::{Definition, condition, marks};
use crate::gs::plan::{InputKeys, Plan};
use destination::{Conversion, Destinations};
use files::Files;
use guard::{Before, Watch};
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
    // input (the last item of a page list may walk down to a page drawn before); the assembly
    // takes them as one list.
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
    // Colour conversion: the refusals of keys and the profile space come before the assembly; the
    // printing condition of the first page is read here.
    //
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
    colours: Destinations<'a>,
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
            report.document = Some(document(&mut run, pieces, report, None)?);
        }
        Output::File(template) if template.number.is_none() => {
            files.write(&template.name(1), |spools| {
                document(&mut run, pieces, report, spools)
            })?;
        }
        Output::File(template) => {
            // `%d`: a file per page, numbers run through the inputs.
            for input in pieces.chunk_by(|a, b| a.index == b.index) {
                per_page(&mut run, input, report, files, |n| template.name(n))?;
            }
        }
    }
    Ok(())
}

/// A file per page of one input, whose pieces are `input`. The input is opened and prepared
/// once; the edits of a file are taken back after its write.
fn per_page(
    run: &mut Run<'_>,
    input: &[Piece<'_>],
    report: &mut Report,
    files: &mut Files,
    name: impl Fn(u32) -> String,
) -> Result<(), CliError> {
    let pages: Vec<u32> = input.iter().flat_map(|p| p.pages.iter().copied()).collect();
    let whole = Piece { pages, ..input[0] };
    let mut asks = Vec::with_capacity(whole.pages.len());
    for &page in &whole.pages {
        let one = Piece {
            pages: vec![page],
            ..whole
        };
        asks.push(asked(run, std::slice::from_ref(&one), report)?);
    }
    let mut doc = open(&whole)?;
    let result = page_files(run, &mut doc, &whole, asks, report, files, name);
    report.repairs.push((whole.index, doc.repair_warnings()));
    result
}

/// The files of [`per_page`] from the document `doc` of the input, with what each asks for.
fn page_files(
    run: &mut Run<'_>,
    doc: &mut Document,
    whole: &Piece<'_>,
    asks: Vec<Asked<'_>>,
    report: &mut Report,
    files: &mut Files,
    name: impl Fn(u32) -> String,
) -> Result<(), CliError> {
    let at = |e| model(whole.label, e);
    // On the document as opened.
    let before = match asks.iter().any(|asked| asked.claims == Claims::Guard) {
        true => guard::before(doc, &guard::SETS, whole.label)?,
        false => Before::Plain,
    };
    let mut warned = BTreeSet::new();
    let mends = prepare(doc, whole, &mut warned, report)?;
    // With one page nothing is left out, and the file keeps all.
    let mut book = None;
    if doc.page_count() > 1 {
        let labels = join::labels::Labels::read(doc);
        labels.drop_unread(doc).map_err(at)?;
        if labels.broken {
            report.warnings.push(broken_labels(whole.label));
        }
        if drop_outline(doc).map_err(at)? {
            report.warnings.push(format!(
                "Warning: pdfwrite.outline_dropped: {}: the files of single pages have no \
                 bookmarks",
                whole.label
            ));
        }
        book = Some((labels, links::Index::new(doc).map_err(at)?));
    }
    let options = *doc.save_options();
    for (&page, asked) in whole.pages.iter().zip(asks) {
        let n = run.definitions.before + 1;
        let target = u32::try_from(n)
            .map_err(|_| CliError::new("pages.none", "more output files than numbers"))?;
        files.write(&name(target), |spools| {
            // Not taken back with the edits.
            doc.set_save_options(options);
            doc.set_spools(spools);
            let edit = |doc: &mut Document| -> Result<Bytes, CliError> {
                let numbers = [page as usize];
                if book.is_some() {
                    // First, so that every later rebuild of the view reads the small tree.
                    doc.keep_pages(&numbers).map_err(at)?;
                }
                let (watch, unknown) = watched(doc, whole.label, &asked, &before)?;
                if let Some((labels, index)) = &mut book {
                    let annotating = asked.annotations.is_some();
                    select(
                        doc,
                        index,
                        &numbers,
                        (whole, annotating, false),
                        &mut warned,
                        report,
                    )?;
                    let mut output = join::labels::Output::default();
                    output.add(labels, &numbers);
                    doc.batch(|batch| output.write(batch)).map_err(at)?;
                }
                let built = Built {
                    strip: mends || book.is_some(),
                    dense: book.is_some(),
                    watch,
                    unknown,
                    more: 0,
                    tops: Vec::new(),
                };
                finish(run, doc, built, asked, whole, report)
            };
            let mut written = None;
            // The error carries the outcome out, so the edits are always taken back.
            let undone = doc.all_or_nothing(|doc| -> Result<(), ifpdf_model::Error> {
                written = Some(edit(doc));
                Err(ifpdf_model::Error::new(
                    ifpdf_model::ErrorKind::Unsupported,
                    "the edits of one file are taken back",
                ))
            });
            doc.set_spools(None);
            match (written, undone) {
                (Some(written), _) => written,
                (None, Err(e)) => Err(at(e)),
                (None, Ok(())) => Err(CliError::new("pages.none", "no pages selected")),
            }
        })?;
        run.definitions.before = n;
    }
    Ok(())
}

/// Take the bookmarks out of the catalog, and the page mode that shows them. The answer: there was
/// one.
fn drop_outline(doc: &mut Document) -> Result<bool, ifpdf_model::Error> {
    use join::names;
    let catalog = doc.catalog();
    if !catalog.contains_key(b"Outlines") {
        return Ok(false);
    }
    let first = names::look(doc, catalog.get(b"Outlines"), |outline| {
        outline
            .as_dict()
            .is_some_and(|outline| outline.contains_key(b"First"))
    });
    let mode = names::atom(doc, catalog.get(b"PageMode"));
    // What does not read goes too, with a line.
    let had = first.map_or(true, |first| first == Some(true));
    let shown = matches!(mode, Ok(Some(Object::Name(mode))) if mode.as_bytes() == b"UseOutlines");
    doc.batch(|batch| {
        names::set_catalog(batch, "Outlines", None)?;
        match shown {
            true => names::set_catalog(batch, "PageMode", None),
            false => Ok(()),
        }
    })?;
    Ok(had)
}

/// What the keys ask of one output document.
struct Asked<'p> {
    annotations: Option<(Annotations, &'p str)>,
    colors: Option<ifpdf_transform::ColorTarget>,
    /// The output intents that stay beside the conversion.
    kept: Option<destination::Profiles>,
    /// The profiles of the black step.
    black: Option<Arc<ifpdf_color::Profiles>>,
    claims: Claims,
}

/// What the keys ask of the output document of `pieces`.
fn asked<'p>(
    run: &mut Run<'p>,
    pieces: &[Piece<'_>],
    report: &mut Report,
) -> Result<Asked<'p>, CliError> {
    let plan = run.plan;
    let annotations = annotations(plan, pieces)?;
    let Conversion {
        target: colors,
        kept,
        black,
        apart,
    } = run.colours.of(pieces, report);
    let claims = if apart {
        Claims::Apart
    } else if colors.is_some() && kept.is_none() {
        Claims::Drop
    } else if plan::pdfa_keys(&plan.switches).is_some() {
        Claims::Judge
    } else {
        Claims::Guard
    };
    Ok(Asked {
        annotations,
        colors,
        kept,
        black,
        claims,
    })
}

/// The claims of the first part before the edits: their guard, or the lines of those dropped, and
/// the lines of the claims of unknown parts, which a conversion beside kept output intents drops.
fn watched(
    doc: &mut Document,
    label: &str,
    asked: &Asked<'_>,
    before: &Before,
) -> Result<(Watch, Vec<String>), CliError> {
    let watch = match asked.claims {
        Claims::Drop => guard::converted(doc, label)?,
        Claims::Apart => guard::joined(doc, label)?,
        Claims::Judge => Watch::Plain,
        Claims::Guard => before.watch(doc, label)?,
    };
    let unknown = match asked.kept.is_some() {
        true => guard::unknown(doc, label)?,
        false => Vec::new(),
    };
    Ok((watch, unknown))
}

/// The output document from the parts: assembly, version, `plan::apply`, font embedding, write
/// (steps 3–5) into `spools`, or into the memory without them.
fn document(
    run: &mut Run<'_>,
    pieces: &[Piece<'_>],
    report: &mut Report,
    spools: Option<Arc<dyn Spools>>,
) -> Result<Bytes, CliError> {
    let asked = asked(run, pieces, report)?;
    let (mut doc, built) = build(pieces, &asked, report)?;
    doc.set_spools(spools);
    let result = finish(run, &mut doc, built, asked, &pieces[0], report);
    // The output document is the document of the first part: its repair is after the write.
    //
    report
        .repairs
        .push((pieces[0].index, doc.repair_warnings()));
    result
}

/// The edits and the write of the assembled output document `doc`; `first` is its first part.
fn finish(
    run: &Run<'_>,
    doc: &mut Document,
    built: Built,
    asked: Asked<'_>,
    first: &Piece<'_>,
    report: &mut Report,
) -> Result<Bytes, CliError> {
    let Built {
        mut strip,
        dense,
        watch,
        unknown,
        more,
        tops,
    } = built;
    let Asked {
        annotations,
        colors,
        kept,
        black,
        claims,
    } = asked;
    let label = first.label;
    if let (Some(target), Some(profiles)) = (&colors, kept) {
        strip |= destination::keep_only(doc, &target.destination, profiles, label)?;
    }
    let removed = match claims {
        Claims::Apart => Some(destination::take_intents(doc, label)?),
        _ => None,
    };
    let (steps, saved, lines, dropped, marked) = save(
        run.plan,
        doc,
        Edits {
            strip,
            dense,
            watch,
            unknown,
            annotations: annotations.as_ref().map(|(a, _)| a),
            colors,
            black,
            removed,
            definitions: run.definitions,
            first: first.index,
            more,
            tops: &tops,
        },
        label,
    )?;
    // Order of lines: warnings of the `plan::apply` steps, embedding lines, write warnings,
    // `conform.dropped` lines.
    for line in steps {
        match line.ends_with(plan::OVERPRINT) {
            true => once(report, vec![line]),
            false => report.warnings.push(line),
        }
    }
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
        report.once(line);
    }
}

/// What happens to the PDF/X and PDF/A claims of the first part.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claims {
    /// Guarded from before the edits to the write ([`guard::before`]).
    Guard,
    /// Dropped before the edits: a colour conversion that drops the output intents
    /// ([`guard::converted`]).
    Drop,
    /// Dropped before the edits: a join of pages made for different print conditions, whose output
    /// has no output intent ([`guard::joined`]).
    Apart,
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
    /// [`SaveOptions::dense`].
    dense: bool,
    watch: Watch,
    /// The lines of the claims of unknown parts dropped beside a kept output intent.
    unknown: Vec<String>,
    annotations: Option<&'a Annotations>,
    colors: Option<ifpdf_transform::ColorTarget>,
    black: Option<Arc<ifpdf_color::Profiles>>,
    /// The output intents taken out of the catalog ([`Claims::Apart`]): the flattening goes by them.
    removed: Option<Vec<ifpdf_model::OutputIntent>>,
    definitions: Definitions<'a>,
    /// Input number of the first piece: its Info is the output's (C5, applying).
    first: usize,
    /// As in [`plan::Colours::more`].
    more: usize,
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
        dense,
        watch,
        unknown,
        annotations,
        colors,
        black,
        removed,
        definitions,
        first,
        more,
        tops,
    } = edits;
    version(doc, &plan.switches)?;
    // The conversion gives the profiles of a flattening too (D9).
    let target = colors.clone();
    let raster = plan::Raster {
        target: target.as_ref(),
        removed: removed.as_deref(),
    };
    let written = written(&plan.switches, doc.version().max(doc.header()))?;
    let steps = plan::apply(
        doc,
        &plan.switches,
        annotations,
        plan::Colours {
            target: colors,
            black,
            condition: condition(definitions.list),
            removed: raster.removed,
            more,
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
    // The writes of PDF/A and PDF/X read both from the document.
    let linearized = linearized(plan, &mut lines)?;
    let options = SaveOptions {
        linearized,
        dense,
        ..*doc.save_options()
    };
    doc.set_save_options(options);
    if let Some(keys) = plan::pdfx_keys(&plan.switches) {
        let saved = pdfx(plan, doc, &keys, raster, flattened, label, &mut lines)?;
        return Ok((steps.warnings, saved, lines, told(watch, unknown), marked));
    }
    // `-dPDFX` off: a level below the document lowers it, under `-dPDFA` too.
    flattened.extend(change_version(doc, plan, raster, label, &mut lines)?);
    if let Some(keys) = plan::pdfa_keys(&plan.switches) {
        let saved = pdfa(plan, doc, &keys, raster, flattened, label, &mut lines)?;
        return Ok((steps.warnings, saved, lines, told(watch, unknown), marked));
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
        dense,
        ..SaveOptions::default()
    };
    // The claims guard sees the document after the annotations step.
    let (saved, mut dropped) = guard::save(watch, doc, &options, label)?;
    dropped.extend(unknown);
    Ok((steps.warnings, saved, lines, dropped, marked))
}

/// The lines on the claims of the input dropped before the edits, by a colour conversion, by a join
/// or for want of a date, for the conversions to PDF/A and PDF/X: they tell only of the claims they
/// find.
fn told(watch: Watch, unknown: Vec<String>) -> Vec<String> {
    let mut lines = match watch {
        Watch::Dropped(dropped) => dropped,
        Watch::Plain | Watch::Guarded(_) => Vec::new(),
    };
    lines.extend(unknown);
    lines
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
    raster: plan::Raster<'_>,
    mut flattened: Vec<usize>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    let part1 = keys.part.name.starts_with("PDF/A-1");
    let flatten = if part1 {
        plan::pdfa_flatten(doc, &plan.switches, label, raster)?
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
    let at = place(error.page, error.object);
    CliError::new(code, format!("{label}: {}{at}", error.text))
}

/// The place of a message, after its text: ` (page 3, object 5 0)`, one of the two, or nothing.
fn place(page: Option<usize>, object: Option<ifpdf_model::ObjId>) -> String {
    let object = object.map(|id| format!("object {} {}", id.num, id.r#gen));
    let parts: Vec<String> = page
        .map(|page| format!("page {page}"))
        .into_iter()
        .chain(object)
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    format!(" ({})", parts.join(", "))
}

/// Conversion to PDF/X and its write: the mode and policy by the switches, the output intent
/// from the definition file, the date of the guard, if any (principle 5), the title `Untitled`
/// under `X4`, no `/Trapped` of the engine's own. Warnings go into `lines`; a `pdfx.*` or
/// `version.*` error is exit 1. `flattened` as in [`pdfa`].
fn pdfx(
    plan: &Plan,
    doc: &mut Document,
    keys: &plan::PdfxKeys,
    raster: plan::Raster<'_>,
    mut flattened: Vec<usize>,
    label: &str,
    lines: &mut Vec<String>,
) -> Result<ifpdf_model::Saved, CliError> {
    // A refused version change names its page in the text.
    let fail = |e: ifpdf_conform::Error| {
        let object = e.object.filter(|_| e.code.starts_with("version."));
        let at = place(None, object);
        CliError::new(e.code, format!("{label}: {}{at}", e.message))
    };
    let x4 = keys.mode == ifpdf_pdfx::Mode::X4;
    let flatten = if x4 {
        None
    } else {
        plan::version_flatten(doc, plan, label, true, raster)?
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
            let at = place(warning.page, warning.object);
            lines.push(format!(
                "Warning: {}: {label}: {}{at}",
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
    raster: plan::Raster<'_>,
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
    let flatten = plan::version_flatten(doc, plan, label, false, raster)?;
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
        let at = place(warning.page, warning.object);
        lines.push(format!(
            "Warning: {}: {label}: {}{at}",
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

/// Assembly (step 3): the first input — its document with the pages of its list, the following —
/// transfer of pages to its end. The result is the document, whether cleaning of the unreachable is
/// needed (path (A)) and the claims guard of the first part. The following parts are not guarded:
/// of their catalogs only what [`join`] carries goes to the output, never the XMP or the output
/// intents; a claim of the first part that it breaks goes at the write.
fn build(
    pieces: &[Piece<'_>],
    asked: &Asked<'_>,
    report: &mut Report,
) -> Result<(Document, Built), CliError> {
    let mut state = Assembly {
        annotating: asked.annotations.is_some(),
        strip: pieces.len() > 1,
        ..Assembly::default()
    };
    let first = pieces[0].index;
    // The pieces of an input are one selection with the whole list of its pages.
    //
    let whole: Vec<Piece<'_>> = pieces
        .chunk_by(|a, b| a.index == b.index)
        .map(|run| Piece {
            pages: run.iter().flat_map(|p| p.pages.iter().copied()).collect(),
            ..run[0]
        })
        .collect();
    for piece in &whole {
        let added = open(piece).and_then(|mut doc| {
            let added = add(&mut state, &mut doc, piece, asked, report);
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
        (Some(doc), Some(watch)) => Ok((
            doc,
            Built {
                strip: state.strip,
                dense: state.dense,
                watch,
                unknown: state.unknown,
                more: whole.len() - 1,
                tops: state.tops,
            },
        )),
        _ => Err(CliError::new("pages.none", "no pages selected")),
    }
}

/// What [`finish`] needs to know of the assembled document.
struct Built {
    /// The write cleans the unreachable.
    strip: bool,
    /// Pages of the first input are left out, and their numbers with them.
    dense: bool,
    watch: Watch,
    /// As in [`Edits::unknown`].
    unknown: Vec<String>,
    /// As in [`plan::Colours::more`].
    more: usize,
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
    /// As in [`Built::dense`].
    dense: bool,
    /// The warnings of an input come once, whatever its number of output files: the input
    /// number and the kind of the line.
    warned: BTreeSet<(usize, &'static str)>,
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

/// The line of destinations with a page number; without a `count` where the line tells of several
/// output files, each with its own.
fn integers(label: &str, count: Option<usize>) -> String {
    let count = count.map_or_else(String::new, |count| format!(": {count}"));
    format!(
        "Warning: pdf.gs_repair: {label}: page numbers in place of the page reference of a \
         destination read as pages of the input{count}"
    )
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

/// The document of a piece before its pages leave or go over: the mend of the page tree, its own
/// `/Info`, the members and repeated pages, the box checks and the base keys on the pages of the
/// piece. `warned`: as [`Assembly::warned`]. The answer: the write cleans the unreachable.
fn prepare(
    doc: &mut Document,
    piece: &Piece<'_>,
    warned: &mut BTreeSet<(usize, &'static str)>,
    report: &mut Report,
) -> Result<bool, CliError> {
    let at = |e| model(piece.label, e);
    // The page tree is mended before any edit (the members, the split, `base`, `keep_pages`), so
    // gs reads in the output the pages written; the warnings come once per input. The objects the
    // dropped items referred to are no longer reachable: written as on path (A), so a dropped
    // item's own object that does not read (`os_kid`) is not copied. Another mend throws nothing
    // out.
    let strip = !doc.null_kids().is_empty();
    let dropped = doc.drop_null_kids().map_err(at)?;
    if warned.insert((piece.index, "null_kids")) {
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
        && warned.insert((piece.index, "page_box"))
    {
        report.warnings.push(format!(
            "Warning: {}: {}: {text}",
            ifpdf_content::BY_STANDARD,
            piece.label
        ));
    }
    Ok(strip)
}

/// One input of [`build`]: with no output document yet, `doc` is edited to be it (the caller puts
/// it into `state`), else its pages go to the end of the output document.
fn add(
    state: &mut Assembly,
    doc: &mut Document,
    piece: &Piece<'_>,
    asked: &Asked<'_>,
    report: &mut Report,
) -> Result<(), CliError> {
    let at = |e| model(piece.label, e);
    if state.target.is_none() {
        // Before edits (the members, the split, `base`, `keep_pages`): otherwise
        // `conform.guard`.
        let before = match asked.claims {
            Claims::Guard => guard::before(doc, &guard::SETS, piece.label)?,
            Claims::Drop | Claims::Apart | Claims::Judge => Before::Plain,
        };
        let (watch, unknown) = watched(doc, piece.label, asked, &before)?;
        state.watch = Some(watch);
        state.unknown = unknown;
    }
    state.strip |= prepare(doc, piece, &mut state.warned, report)?;
    let numbers: Vec<usize> = piece.pages.iter().map(|&p| p as usize).collect();
    if state.target.is_none() && again::rise(&numbers) < numbers.len() {
        // A page without a number is neither moved nor copied, and none is put behind one.
        join::fields::pages(doc, &numbers).map_err(at)?;
    }
    if state.target.is_none() {
        let own = state.own_labels.insert(join::labels::Labels::read(doc));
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
            let count = doc.page_count();
            let (rise, rest) = numbers.split_at(again::rise(&numbers));
            if rest.is_empty() && rise.len() == count {
                return Ok(());
            }
            state.strip = true;
            state.relabel = true;
            state.dense = numbers.iter().collect::<BTreeSet<_>>().len() < count;
            if let Some(own) = &state.own_labels {
                own.drop_unread(doc).map_err(at)?;
            }
            // Read before the pages leave, with the nodes above them.
            let rest = again::Rest::read(doc, rise, rest).map_err(at)?;
            if rise.len() < count {
                let mut index = links::Index::new(doc).map_err(at)?;
                state.gone = index.gone(&numbers);
                doc.keep_pages(rise).map_err(at)?;
                rest.moved(doc).map_err(at)?;
                select(
                    doc,
                    &mut index,
                    &numbers,
                    (piece, state.annotating, true),
                    &mut state.warned,
                    report,
                )?;
            }
            let copied = rest.copies(doc, rise.len()).map_err(at)?;
            // As the lines of a join: the operation removes `/AcroForm`.
            let fields = copied.fields.filter(|_| !state.annotating);
            let form = copied.form.then(|| join::XFA.to_owned());
            for (code, text) in [("join_fields", fields), ("join_form", form)] {
                if let Some(text) = text {
                    let label = piece.label;
                    report
                        .warnings
                        .push(format!("Warning: pdfwrite.{code}: {label}: {text}"));
                }
            }
        }
        Some(target) => {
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
    }
    Ok(())
}

/// Take out of `doc`, whose page tree has the pages `numbers` (ascending) of the input of `piece`
/// alone, what leads to the others, by the `index` of the input.
/// `annotating`: the operation removes `/AcroForm`, so the widgets left out are not told of.
/// `one`: the selection is the only one made of the input.
/// `warned`: as [`Assembly::warned`].
fn select(
    doc: &mut Document,
    index: &mut links::Index,
    numbers: &[usize],
    (piece, annotating, one): (&Piece<'_>, bool, bool),
    warned: &mut BTreeSet<(usize, &'static str)>,
    report: &mut Report,
) -> Result<(), CliError> {
    if !annotating {
        for page in index.widgets(numbers) {
            report.warnings.push(format!(
                "Warning: edit.page_widgets: {}: widgets of removed page {page} stay /AcroForm \
                 fields",
                piece.label
            ));
        }
    }
    if index.broken_structure() && warned.insert((piece.index, "structure")) {
        report.warnings.push(format!(
            "Warning: pdfwrite.tree: {}: parts of the structure tree that repeat or do not read are \
             left out",
            piece.label
        ));
    }
    let dropped = index
        .select(doc, numbers)
        .map_err(|e| model(piece.label, e))?;
    if dropped.integers > 0 && warned.insert((piece.index, "integers")) {
        report
            .warnings
            .push(integers(piece.label, one.then_some(dropped.integers)));
    }
    if dropped.count > 0 {
        report.warnings.push(format!(
            "Warning: pdfwrite.page_ref: {}: references to removed pages removed (outlines, \
             destinations, links): {}",
            piece.label, dropped.count
        ));
    }
    Ok(())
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
