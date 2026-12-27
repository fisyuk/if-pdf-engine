//! Execution of the plan: all inputs are opened and checked before the first output; the
//! pages are by the keys of each input; `nullpage` rewrites the selected pages with the
//! interpreter (`ifpdf_content::Interpreter::census`).

use std::io::Read;

use ifpdf_content::{Interpreter, Options, Sink};
use ifpdf_model::{
    BoxKind, Bytes, Document, ExternalFiles, Limits, Page, REPAIRED_COPY, Repair, RepairKind,
    Warning,
};

use super::boxes;
use super::cond;
use super::devices::Family;
use super::pages;
use super::parse::{Form, Input, Switch};
use super::pdfmark;
use super::plan::{InputKeys, Plan, Source};
use super::switches::{Cond, Kind};
use crate::CliError;
use crate::pdfwrite::preset;

/// An open input.
pub struct Opened {
    pub label: String,
    /// `None` — a dummy input (only PostScript white-space characters or empty, R6).
    pub doc: Option<Document>,
    /// The bytes of the input: `pdfwrite` opens a fresh document from them for every output (R8).
    pub bytes: Bytes,
    /// The selected pages, without the pages gs does not draw, on every device, `pdfwrite`
    /// included, but not under `-dPDFSTOPONERROR` before the input, where such a page refuses.
    ///
    pub pages: Vec<u32>,
    /// The notes of the selected pages gs does not draw (`Document::skipped_by_gs`), in page
    /// order: one per page; on `pdfwrite` too, not under `-dPDFSTOPONERROR`.
    pub skipped: Vec<Warning>,
    /// The `Warning: pages.not_found` line of `-sPageList` numbers past the page count, which
    /// are skipped: printed at the top of the device run.
    pub past: Option<String>,
    /// A definition file: its run; no document, no pages.
    pub definition: Option<pdfmark::Run>,
    /// Where the external stream files of the input are read from ([`input_external_files`]):
    /// set on `doc` and on every document `pdfwrite` opens from `bytes`; `Off` for a blank or
    /// definition input.
    pub external_files: ExternalFiles,
}

/// The progress lines, warnings and execution data.
#[derive(Default)]
pub struct Report {
    /// The cancel flag of the run: the raster devices put it into their resources and
    /// render options; set by SIGINT or SIGTERM when `signals` is on.
    pub cancel: ifpdf_host::Cancel,
    /// The raster run installs the signal handler ([`crate::run_with_signals`]).
    pub signals: bool,
    /// The signal that cancelled the run, if any.
    pub received: Option<i32>,
    /// To stdout (or to stderr with `-sstdout=%stderr`) without `-q`.
    pub progress: Vec<String>,
    /// `Warning: …` to stderr.
    pub warnings: Vec<String>,
    /// Lines of the `print` and `=` text of definition files, each with the number of
    /// progress lines before it: on the progress route, with or without `-q`.
    ///
    pub printed: Vec<(usize, String)>,
    /// The device data to stdout (`-o -`): written after the progress lines, if the run succeeds.
    pub data: Vec<u8>,
    /// The repair warnings of documents that the device opened itself (`pdfwrite`):
    /// the input number and `Document::repair_warnings`.
    pub repairs: Vec<(usize, Vec<Warning>)>,
    /// The file of `-s<PREFIX>Omitted`, created empty at the start of the run ([`run`]); a
    /// raster device appends the line of each drawn page.
    pub omitted: Option<super::omitted::File>,
}

/// The repair set of an input: the base set is all kinds with `--repair`, otherwise the default
/// kinds; with `-dPDFSTOPONERROR` before the input, the base set narrowed to the STOP kinds.
///
pub fn repair_set(stop: bool, repair: bool) -> Repair {
    let base = if repair {
        Repair::gs()
    } else {
        Repair::only(Repair::gs().kinds().filter(|kind| kind.by_default()))
    };
    if stop {
        Repair::only(base.kinds().filter(|kind| kind.stop()))
    } else {
        base
    }
}

/// The repair warning code: printed only by the end line ([`repair_lines`]).
pub(crate) fn repair_code(code: &str) -> bool {
    code.starts_with("pdf.repair_")
}

/// Repair lines: for each opened input in order, one line per code in `RepairKind`
/// order, the text of the first warning with this code among the documents of the
/// input (opened here and opened by the device).
fn repair_lines(opened: &[Opened], report: &mut Report) {
    for (index, o) in opened.iter().enumerate() {
        let mut all: Vec<Warning> = o
            .doc
            .as_ref()
            .map(Document::repair_warnings)
            .unwrap_or_default();
        for (_, warnings) in report.repairs.iter().filter(|(i, _)| *i == index) {
            all.extend(warnings.iter().cloned());
        }
        for kind in RepairKind::ALL {
            if let Some(w) = all.iter().find(|w| w.code == kind.code()) {
                report
                    .warnings
                    .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
            }
        }
    }
}

fn model(label: &str, e: ifpdf_model::Error) -> CliError {
    CliError::new(e.kind.code(), format!("{label}: {}", e.message))
}

/// The hint of an input that does not open, as malformed, without `--repair`: `--repair` may read
/// it, and with `-dPDFSTOPONERROR` before the input only without that switch. None when the text
/// already ends with the hint of its refusal.
fn repair_hint(mut error: CliError, keys: &InputKeys) -> CliError {
    if error.code == "pdf.malformed" && !keys.repair && !error.text.ends_with(REPAIRED_COPY) {
        let stop = if keys.stop {
            " and without -dPDFSTOPONERROR"
        } else {
            ""
        };
        error.text = format!(
            "{}; it may read with --repair{stop}, and {REPAIRED_COPY}",
            error.text
        );
    }
    error
}

/// PostScript white-space characters.
fn blank(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'\x0c' | b'\0'))
}

/// Header window with the length of `%PDF-`: `%PDF-` begins in the first `Limits::header_window`
/// bytes, as in the engine.
fn head_len() -> usize {
    Limits::default().header_window.saturating_add(4)
}

/// Start of a PDF file: `%PDF-` begins in the `Limits::header_window` window.
fn pdf_head(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(head_len())]
        .windows(5)
        .any(|w| w == b"%PDF-")
}

/// Read the input file. The size by metadata before reading: a file larger than the limit is not
/// read in full; a non-PDF is then `input.not_pdf` too.
fn read_file(path: &str, limit: usize) -> Result<Vec<u8>, CliError> {
    let not_found = |e: std::io::Error| CliError::new("input.not_found", format!("{path}: {e}"));
    let file = std::fs::File::open(path).map_err(not_found)?;
    let len = file.metadata().map_err(not_found)?.len();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    if len >= cap {
        let mut head = Vec::new();
        file.take(head_len() as u64)
            .read_to_end(&mut head)
            .map_err(not_found)?;
        if !pdf_head(&head) {
            return Err(CliError::new(
                "input.not_pdf",
                format!("{path}: only PDF input is supported"),
            ));
        }
        return Err(CliError::new(
            "pdf.limit",
            format!("{path}: input is larger than {limit} bytes"),
        ));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.take(cap).read_to_end(&mut bytes).map_err(not_found)?;
    Ok(bytes)
}

/// Open an input (R6, R7): no file — `input.not_found`; not a PDF — `input.not_pdf`; broken,
/// encrypted — the core code; no pages — `pages.*`.
pub fn open(source: &Source, stdin: &mut dyn Read) -> Result<Opened, CliError> {
    match open_input(source, &[], &[], None, false, stdin)? {
        (_, Some(e)) => Err(e),
        (opened, None) => Ok(opened),
    }
}

/// Where the external stream files of the input `label` are read from. With no gs file-access key
/// an input read from a path reads only inside its folder, the absolute parent of the path;
/// standard input (`-`), or a path with no parent, reads none. `first` are the switches before
/// the first input, `before` those before this one: a `-dNOSAFER` in `first` gives
/// [`ExternalFiles::Anywhere`], as gs takes it only before the first input; else the
/// `--permit-file-read` and `--permit-file-all` values of `before`, with their links resolved
/// against `cwd` ([`pdfmark::permits`]), give [`ExternalFiles::Permitted`], as gs takes them
/// before each input. Standard input under a key has no folder. With no current folder (`cwd`
/// `None`) no key is mapped.
///
pub(crate) fn input_external_files(
    label: &str,
    first: &[Switch],
    before: &[Switch],
    cwd: Option<&std::path::Path>,
) -> ExternalFiles {
    let folder = (label != "-")
        .then(|| std::path::absolute(label).ok())
        .flatten()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
    let nosafer = |s: &Switch| s.form == Form::D && s.name == "NOSAFER";
    let Some(cwd) = cwd else {
        return folder.map_or(ExternalFiles::Off, ExternalFiles::InFolder);
    };
    if first.iter().any(nosafer) {
        return ExternalFiles::Anywhere { folder };
    }
    let own: Vec<Switch> = before.iter().filter(|s| !nosafer(s)).cloned().collect();
    match pdfmark::permits(&own, cwd) {
        Some(permits) if !permits.is_empty() => ExternalFiles::Permitted { folder, permits },
        _ => folder.map_or(ExternalFiles::Off, ExternalFiles::InFolder),
    }
}

/// [`open`] for [`run`]: a page selection error (`pages.*`) as the second element, the input
/// document stays, its repair lines are printed before `Error:`. `gs_reading` — the document is
/// for drawing and reporting (every device but `pdfwrite`): it is opened by
/// [`Document::open_gs_reading`], or with `-dPDFSTOPONERROR` before the input by
/// [`Document::open_gs_reading_stop`]. The selection is then the run of the document
/// (`Document::set_run`, D1), and the pages gs does not draw leave it after that, with their
/// notes (D2): the other pages keep their numbers. `gs_reading` holds the start size and whether
/// it is a fixed canvas: the page sizes of a page with no `/MediaBox` follow it along the run,
/// from the start of this input (`Document::set_page_sizes`). `None` — the default reading
/// (`pdfwrite`), opened by `Document::open_with`: without `-dPDFSTOPONERROR` before the input the
/// selection is the run of the document and the pages gs does not draw leave it with their notes,
/// as under the gs reading ([`gs_selection`]); with it such a page stays and the `pdfwrite` check
/// of `-dPDFSTOPONERROR` refuses it. `nullpage` — the device is `nullpage`: `-sPageList` is
/// walked as gs `nullpage` walks it (`pages::select_nullpage`). `first` and `before`: the
/// switches before the first input and before this one, for the gs file-access keys
/// ([`input_external_files`]).
fn open_input(
    source: &Source,
    first: &[Switch],
    before: &[Switch],
    gs_reading: Option<([f64; 2], bool)>,
    nullpage: bool,
    stdin: &mut dyn Read,
) -> Result<(Opened, Option<CliError>), CliError> {
    let limit = ifpdf_model::Limits::default().file_bytes;
    let (label, bytes) = match &source.input {
        Input::File(path) => (path.clone(), read_file(path, limit)?),
        Input::Stdin => {
            let mut bytes = Vec::new();
            stdin
                .take(limit as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| CliError::new("input.read", format!("stdin: {e}")))?;
            ("-".to_owned(), bytes)
        }
    };
    if blank(&bytes) {
        let opened = Opened {
            label,
            doc: None,
            bytes: Bytes::from(bytes),
            pages: Vec::new(),
            skipped: Vec::new(),
            past: None,
            definition: None,
            external_files: ExternalFiles::Off,
        };
        return Ok((opened, None));
    }
    if !pdf_head(&bytes) && pdfmark::is_definition(&bytes) {
        let cwd = std::env::current_dir()
            .map_err(|e| CliError::new("input.read", format!("{label}: current folder: {e}")))?;
        let context = pdfmark::Context {
            label: &label,
            switches: before,
            cwd: &cwd,
        };
        let run = pdfmark::run(&bytes, &context)?;
        let opened = Opened {
            label,
            doc: None,
            bytes: Bytes::from(bytes),
            pages: Vec::new(),
            skipped: Vec::new(),
            past: None,
            definition: Some(run),
            external_files: ExternalFiles::Off,
        };
        return Ok((opened, None));
    }
    if !pdf_head(&bytes) {
        return Err(CliError::new(
            "input.not_pdf",
            format!("{label}: only PDF input is supported"),
        ));
    }
    if bytes.len() > limit {
        return Err(CliError::new(
            "pdf.limit",
            format!("{label}: input is larger than {limit} bytes"),
        ));
    }
    let bytes = Bytes::from(bytes);
    let k = &source.keys;
    let open = match (gs_reading, k.stop) {
        (Some(_), true) => Document::open_gs_reading_stop,
        (Some(_), false) => Document::open_gs_reading,
        (None, _) => Document::open_with,
    };
    let mut doc = open(
        bytes.clone(),
        &Limits::default(),
        repair_set(k.stop, k.repair),
    )
    .map_err(|e| repair_hint(model(&label, e), k))?;
    let cwd = std::env::current_dir().ok();
    let external_files = input_external_files(&label, first, before, cwd.as_deref());
    doc.set_external_files(external_files.clone());
    let count = u32::try_from(doc.page_count()).unwrap_or(u32::MAX);
    let select = if nullpage {
        pages::select_nullpage
    } else {
        pages::select
    };
    let (mut pages, past, error) = match select(k.first, k.last, k.list.as_deref(), count) {
        Ok(selection) => {
            let (past, error) = past_count(&label, k.list.as_deref(), k.stop, &selection, count);
            (selection.pages, past, error)
        }
        Err(e) => (
            Vec::new(),
            None,
            Some(CliError::new(e.code, format!("{label}: {}", e.text))),
        ),
    };
    let skipped = match gs_reading {
        Some(canvas) => gs_selection(&mut doc, k, &mut pages, canvas),
        // `pdfwrite`: the canvas is never read, `Document::set_page_sizes` returns at once under
        // the default reading.
        None if !k.stop => gs_selection(&mut doc, k, &mut pages, ([612.0, 792.0], false)),
        None => Vec::new(),
    };
    let opened = Opened {
        label,
        doc: Some(doc),
        bytes,
        pages,
        skipped,
        past,
        definition: None,
        external_files,
    };
    Ok((opened, error))
}

/// The start size of a page with no `/MediaBox` and whether the canvas is fixed, for a document
/// of the gs reading: every device but `pdfwrite` draws by it, and the `pdfwrite` check of
/// `-dPDFSTOPONERROR` reads by it.
pub(crate) fn canvas(plan: &Plan) -> ([f64; 2], bool) {
    let fixed = matches!(
        plan.media,
        ifpdf_separate::Media::Fixed { .. } | ifpdf_separate::Media::Fit { .. }
    );
    (plan.start, fixed)
}

/// The selection `pages` of a document of the gs reading: the run of the document, then the pages
/// gs does not draw leave `pages`, their notes returned in page order, then the page sizes along
/// the run from `canvas` ([`canvas`]). Every device but `pdfwrite` draws by it; the `pdfwrite`
/// check of `-dPDFSTOPONERROR` reads by it. `pdfwrite` without `-dPDFSTOPONERROR` selects by it on
/// a document of the default reading: the run and the pages left out as here, the page sizes
/// untouched.
pub(crate) fn gs_selection(
    doc: &mut Document,
    k: &InputKeys,
    pages: &mut Vec<u32>,
    (start, fixed): ([f64; 2], bool),
) -> Vec<Warning> {
    // The run first, then the pages gs does not draw: a stored box decides.
    let mut skipped = Vec::new();
    let run: Vec<usize> = pages.iter().map(|&page| page as usize).collect();
    doc.set_run(&run);
    pages.retain(|&page| match doc.skipped_by_gs(page as usize) {
        Some(note) => {
            skipped.push(note);
            false
        }
        None => true,
    });
    // The box the device takes, as `raster::page_box` chooses it and the render reads it: a box
    // that is not drawn is the MediaBox.
    let page_box = |page: &Page<'_>| {
        let chosen = boxes::choose(&k.boxes, |kind| boxes::drawn(page, kind));
        chosen.name.map_or(BoxKind::Media, |_| chosen.kind)
    };
    doc.set_page_sizes(start, fixed, !k.no_user_unit, &page_box);
    skipped
}

/// `-sPageList` numbers past the page count: under `-dPDFSTOPONERROR` before the input an error
/// naming the first of them (D3: gs draws the pages before it, then exits 1), otherwise
/// skipped, with one warning line for the input (D2: gs prints an error block per number to
/// stdout and exits 0).
fn past_count(
    label: &str,
    list: Option<&str>,
    stop: bool,
    selection: &pages::Selection,
    count: u32,
) -> (Option<String>, Option<CliError>) {
    let (Some(list), Some(first)) = (list, selection.first_past) else {
        return (None, None);
    };
    if stop {
        let text =
            format!("{label}: -sPageList={list}: page {first} not found; the document has {count}");
        return (None, Some(CliError::new("pages.not_found", text)));
    }
    let numbers = match selection.past {
        1 => format!("1 listed page number is not in the document: {first}"),
        k => format!("{k} listed page numbers are not in the document, the first is {first}"),
    };
    let has = if count == 1 { "page" } else { "pages" };
    let line = format!(
        "Warning: pages.not_found: {label}: -sPageList={list}: {numbers}; it has {count} {has}"
    );
    (Some(line), None)
}

/// The profile of a key: the file is read, the ICC header is 128 bytes and the signature `acsp` is
/// in bytes
/// 36–39 (ICC.1:2022, 7.2.1, 7.2.9). A profile that does not exist or is not ICC is an error
/// on any device, as in gs (255 for `-sOutputICCProfile`, 1 for `-sDefault*Profile`; for us — 1).
///
///
/// On CMYK, RGB and gray devices the profile space (header bytes 16–19, `cond::icc_space`) must
/// match the key: `DefaultGray` — `GRAY`, `DefaultRGB` — `RGB `, `DefaultCMYK` and `OutputICC` —
/// `CMYK`; otherwise `profile.space`, code 1 before the render, a deliberate difference: the
/// render will not take such a profile. Gs 10.08.0 gives an `OutputICC` profile of another
/// colour space code 255 on `png16m`, `pnggray`, `tiff32nc` and code 0 on `tiffsep`; the
/// `Default*` keys: `TO MEASURE`. On RGB and gray devices without the print proof `OutputICC` is
/// the device profile: `RGB ` and `GRAY`.
///
///
///
pub fn profile(name: &str, raw: &str, path: &str, kind: Kind) -> Result<(), CliError> {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(128).read_to_end(&mut head))
        .map_err(|e| CliError::new("profile.read", format!("{raw}: {e}")))?;
    if head.len() < 128 || &head[36..40] != b"acsp" {
        return Err(CliError::new(
            "profile.not_icc",
            format!("{raw}: not an ICC profile"),
        ));
    }
    // The profile of an object kind is CMYK of class `prtr`; the proof profile is RGB,
    // CMYK or Gray of class `mntr`, `prtr` or `scnr` (item 6). The class is bytes 12–15
    // of the header (ICC.1:2022, 7.2.5). The device link (item 7) is of class `link`,
    // CMYK on both sides: bytes 16–19 and 20–23 (7.2.6, 7.2.7). The keys come here on the
    // CMYK devices only (`plan::COLOR_PROFILE_KEYS`).
    let wrong = |code: &'static str, what: &str, got: &[u8], want: &str| {
        CliError::new(
            code,
            format!(
                "{raw}: the profile {what} is {:?}, the switch needs {want}",
                String::from_utf8_lossy(got).trim_end()
            ),
        )
    };
    let (spaces, classes): (&[&[u8]], &[&[u8]]) = match name {
        "VectorICCProfile" | "TextICCProfile" | "ImageICCProfile" => (&[b"CMYK"], &[b"prtr"]),
        "ProofProfile" => (&[b"RGB ", b"CMYK", b"GRAY"], &[b"mntr", b"prtr", b"scnr"]),
        "DeviceLinkProfile" => (&[b"CMYK"], &[b"link"]),
        _ => (&[], &[]),
    };
    if !spaces.is_empty() {
        let link = name == "DeviceLinkProfile";
        let space = cond::icc_space(&head).unwrap_or_default();
        let class = &head[12..16];
        // The class first for the link: a profile of another class has a connection
        // space, not a second device space, in bytes 20–23.
        if link && !classes.contains(&class) {
            return Err(wrong("profile.class", "class", class, "link"));
        }
        if !spaces.contains(&space) {
            return Err(wrong(
                "profile.space",
                "colour space",
                space,
                if link {
                    "CMYK"
                } else {
                    "CMYK, or RGB and GRAY as a proof"
                },
            ));
        }
        if link && &head[20..24] != b"CMYK" {
            return Err(wrong(
                "profile.space",
                "output colour space",
                &head[20..24],
                "CMYK",
            ));
        }
        if !classes.contains(&class) {
            return Err(wrong(
                "profile.class",
                "class",
                class,
                "prtr, or mntr and scnr as a proof",
            ));
        }
        return Ok(());
    }
    let want: &[u8] = match (name, kind) {
        ("DefaultGrayProfile", _) | ("OutputICCProfile", Kind::GrayDevice) => b"GRAY",
        ("DefaultRGBProfile", _) | ("OutputICCProfile", Kind::RgbDevice) => b"RGB ",
        ("DefaultCMYKProfile" | "OutputICCProfile", _) => b"CMYK",
        _ => return Ok(()),
    };
    let got = cond::icc_space(&head).unwrap_or_default();
    let checked = matches!(
        kind,
        Kind::Cmyk | Kind::Rgb | Kind::Gray | Kind::RgbDevice | Kind::GrayDevice
    );
    if checked && got != want {
        return Err(CliError::new(
            "profile.space",
            format!(
                "{raw}: the profile colour space is {:?}, the switch needs {:?}",
                String::from_utf8_lossy(got).trim_end(),
                String::from_utf8_lossy(want).trim_end()
            ),
        ));
    }
    Ok(())
}

/// Execute the plan: profiles, inputs, pages, conditions on the file, the device.
pub fn run(plan: &Plan, stdin: &mut dyn Read, report: &mut Report) -> Result<(), CliError> {
    // `-s<PREFIX>Omitted`: created empty before anything else, whatever the device, so that a
    // file of an earlier run never reads as this run's; a device that draws no page writes
    // nothing into it, with one warning.
    if let Some(path) = plan.omitted.as_deref() {
        report.omitted = Some(super::omitted::File::create(path)?);
        let draws = match plan.device.family {
            Family::Cmyk | Family::Rgb | Family::Gray => true,
            Family::Null | Family::Pdfwrite | Family::Text => false,
        };
        if !draws {
            report
                .warnings
                .push(super::omitted::no_lines(plan.device.name));
        }
    }
    // Keys before inputs (R10): profile files before the first input.
    for (name, raw, path) in &plan.profiles {
        profile(name, raw, path, plan.kind)?;
    }
    // All inputs before the first output (R7); a page error after all are opened.
    let mut opened = Vec::new();
    let mut pages_error = None;
    for (index, source) in plan.inputs.iter().enumerate() {
        let first = plan.before.first().map_or(&[][..], Vec::as_slice);
        let before = plan.before.get(index).map_or(&[][..], Vec::as_slice);
        // `pdfwrite` converts: it keeps the default reading and opens its pieces itself. The
        // start size, or the canvas, of a page with no `/MediaBox`.
        let gs_reading = (plan.device.family != Family::Pdfwrite).then(|| canvas(plan));
        let nullpage = plan.device.family == Family::Null;
        match open_input(source, first, before, gs_reading, nullpage, stdin) {
            Ok((o, error)) => {
                // A definition file's `print` and `=` text goes to stdout in command-line
                // order, also under `-q`; its warnings to stderr.
                if let Some(run) = &o.definition {
                    let at = report.progress.len();
                    report
                        .printed
                        .extend(run.printed.lines().map(|line| (at, line.to_owned())));
                    report.warnings.extend(run.warnings.iter().cloned());
                }
                // An input with a page error is in the list for the repair lines; the device does
                // not run.
                if let Some(e) = error {
                    pages_error.get_or_insert(e);
                }
                opened.push(o);
            }
            Err(e) => {
                // Repair lines of the opened inputs before `Error:`.
                repair_lines(&opened, report);
                return Err(e);
            }
        }
    }
    let result = match pages_error {
        Some(e) => Err(e),
        None => device(plan, &mut opened, report),
    };
    // Repair lines after the device runs, in input order.
    repair_lines(&opened, report);
    result
}

/// Inputs opened: checks and the device.
fn device(plan: &Plan, opened: &mut [Opened], report: &mut Report) -> Result<(), CliError> {
    let pdfwrite = plan.device.family == Family::Pdfwrite;
    // Before the `pdfwrite` refusal of no pages: gs prints its blocks there too.
    report
        .warnings
        .extend(opened.iter().filter_map(|o| o.past.clone()));
    if pdfwrite && opened.iter().all(|o| o.doc.is_none() || o.pages.is_empty()) {
        // The notes of the pages gs does not draw before the refusal, in the text of the loop
        // below.
        for o in opened.iter() {
            for w in &o.skipped {
                report
                    .warnings
                    .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
            }
        }
        // R8: without pages `pdfwrite` gives code 1, no file (gs writes an empty page).
        return Err(CliError::new("pages.none", "no pages selected"));
    }
    for o in opened.iter() {
        // Once per page gs does not draw, whatever the device prints of the open.
        for w in &o.skipped {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
        if o.doc.is_some() && o.pages.is_empty() {
            // Without the file name.
            report
                .warnings
                .push("Warning: pages.none: no pages selected".to_owned());
        }
    }
    checks(plan, opened, report)?;
    match plan.device.family {
        Family::Null => {
            opening_notes(opened, report);
            census(plan, opened, report)
        }
        Family::Pdfwrite => {
            opening_notes(opened, report);
            crate::pdfwrite::run(plan, opened, report)
        }
        Family::Cmyk | Family::Rgb | Family::Gray => {
            // SIGINT and SIGTERM cancel a raster run of the binary.
            let interrupts = report
                .signals
                .then(|| ifpdf_host::cancel_on_signals(&report.cancel));
            let result = match plan.device.family {
                Family::Cmyk => super::raster::run(plan, opened, report),
                _ => super::proof::run(plan, opened, report),
            };
            report.received = interrupts
                .as_ref()
                .and_then(ifpdf_host::Interrupts::received);
            // Restores the default signal actions before returning; on Windows the guard
            // holds no handler and has no `Drop`.
            #[cfg_attr(windows, allow(clippy::drop_non_drop))]
            drop(interrupts);
            result
        }
        Family::Text => {
            opening_notes(opened, report);
            super::txtwrite::run(plan, opened, report)
        }
    }
}

/// The opening warnings of each input with selected pages, for the devices whose own path does
/// not print them (`nullpage`, `txtwrite`, `pdfwrite`): a repair of the gs reading in the page
/// tree is not silent there, nor is a file read against the standard, such as an object stream
/// whose Flate data breaks with no object lost. Once per input in a run, whatever the number of
/// outputs. Repair codes — only by the end line, as for a raster.
fn opening_notes(opened: &[Opened], report: &mut Report) {
    for o in opened {
        let Some(doc) = &o.doc else { continue };
        if o.pages.is_empty() {
            continue;
        }
        for w in doc.warnings().iter().filter(|w| !repair_code(w.code)) {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
    }
}

/// Conditions on the file (R5), in key order. The notes of the `/OutputIntents` read of
/// `-dUsePDFX3Profile` go to `report`, once each, for the devices whose condition reads the array
/// (the CMYK, RGB and grey raster devices): a null item read as gs reads it is printed.
/// `nullpage` and `txtwrite` do not read `/OutputIntents` under the key; `pdfwrite` reads the
/// array itself.
fn checks(plan: &Plan, opened: &[Opened], report: &mut Report) -> Result<(), CliError> {
    /// The file information of an input: computed at its first font or spot condition, reused
    /// by the later ones; an error is returned by the check that computes it.
    fn known<'a>(
        slot: &'a mut Option<ifpdf_info::Data>,
        doc: &Document,
    ) -> Result<&'a ifpdf_info::Data, CliError> {
        let data = match slot.take() {
            Some(data) => data,
            None => cond::facts(doc)?,
        };
        Ok(slot.insert(data))
    }
    // One slot per input, by its index in `opened`.
    let mut facts: Vec<Option<ifpdf_info::Data>> = opened.iter().map(|_| None).collect();
    for check in &plan.checks {
        let sources = plan
            .inputs
            .iter()
            .zip(opened)
            .zip(facts.iter_mut())
            .skip(check.from);
        for ((source, o), slot) in sources {
            let Some(doc) = &o.doc else { continue };
            let mut notes = Vec::new();
            let reason = match check.cond {
                Cond::Printed if source.keys.screen => {
                    cond::printed(doc, &o.pages, !source.keys.hide_annots)?
                }
                Cond::Printed => None,
                Cond::Fonts => cond::fonts(known(slot, doc)?, &o.pages),
                Cond::MaxSpots => cond::spots(
                    known(slot, doc)?,
                    &o.pages,
                    check.switch.value.int().unwrap_or(0),
                ),
                Cond::OutputIntent if matches!(plan.kind, Kind::RgbDevice | Kind::GrayDevice) => {
                    cond::device_intent(doc, &plan.switches, &mut notes)?
                }
                Cond::OutputIntent => cond::intent(doc, &plan.switches, &mut notes)?,
                Cond::Halftone => cond::halftone(doc, &o.pages)?,
                Cond::CidType0 => cond::cid_type0(known(slot, doc)?, &o.pages),
            };
            if plan.device.family != Family::Pdfwrite {
                for w in notes.iter().filter(|w| !repair_code(w.code)) {
                    let line = format!("Warning: {}: {}: {}", w.code, o.label, w.text);
                    if !report.warnings.contains(&line) {
                        report.warnings.push(line);
                    }
                }
            }
            if let Some(reason) = reason {
                return Err(CliError::new(
                    "switch.unsupported",
                    format!("{}: {}: {reason}", check.switch.raw, o.label),
                ));
            }
        }
    }
    if plan.device.family == Family::Pdfwrite {
        preset_notes(plan, opened, report)?;
    }
    Ok(())
}

/// Notes N3 and N4 of `-dPDFSETTINGS`, each once a run with the first input and page that has
/// the setting. Nothing unreadable fails the run here.
fn preset_notes(plan: &Plan, opened: &[Opened], report: &mut Report) -> Result<(), CliError> {
    let Some((set, mut asks)) = preset::settings(&plan.switches) else {
        return Ok(());
    };
    for o in opened {
        let Some(doc) = &o.doc else { continue };
        let settings: Vec<cond::Setting> = asks.iter().map(|(setting, _)| *setting).collect();
        let found = cond::settings(doc, &o.pages, &settings)?;
        let mut pages = found.into_iter();
        let mut lines = Vec::new();
        asks.retain(|(_, text)| {
            let page = pages.next().flatten();
            lines.extend(page.map(|page| format!("{}: page {page}: {text}", o.label)));
            page.is_none()
        });
        for line in lines {
            report.warnings.push(preset::note(set, &line, plan.strict)?);
        }
        if asks.is_empty() {
            break;
        }
    }
    Ok(())
}

struct Discard;
impl Sink for Discard {
    fn omitted(&mut self, _: ifpdf_content::Omitted) {}
}

/// `nullpage`: a census of the selected pages without output; a read error is code 1 (R3). With
/// `-dPDFSTOPONERROR` before the input a page stops as on `pdfwrite` ([`super::stop`]): the
/// annotations read only without `-dShowAnnots=false` (`s1139_cut4` `gnullstop_hide_p1`), and
/// no kind in a pattern cell stops (`s1139_dev`).
fn census(plan: &Plan, opened: &[Opened], report: &mut Report) -> Result<(), CliError> {
    for (source, o) in plan.inputs.iter().zip(opened) {
        let Some(doc) = &o.doc else { continue };
        let (Some(first), Some(last)) = (o.pages.first(), o.pages.last()) else {
            continue;
        };
        let stop = source.keys.stop;
        let options = Options {
            annotations: !(stop && source.keys.hide_annots),
            ..Options::default()
        };
        let mut read = Interpreter::new(doc, options).map_err(|e| model(&o.label, e))?;
        // The gs reading of what gs draws.
        read.value.set_gs_reading(true);
        read.value.set_patterns_never_stop(stop);
        for w in read.warnings.iter().filter(|w| !repair_code(w.code)) {
            report
                .warnings
                .push(format!("Warning: {}: {}: {}", w.code, o.label, w.text));
        }
        report
            .progress
            .push(format!("Processing pages {first} through {last}."));
        for &number in &o.pages {
            report.progress.push(format!("Page {number}"));
            let page = doc
                .page(number as usize)
                .ok_or_else(|| {
                    CliError::new("pages.not_found", format!("{}: page {number}", o.label))
                })?
                .map_err(|e| model(&format!("{}: page {number}", o.label), e))?;
            let outcome = read
                .value
                .census(&page, &mut Discard)
                .map_err(|e| model(&format!("{}: page {number}", o.label), e))?;
            let all = outcome.warnings.iter().chain(&outcome.repairs);
            for w in all.filter(|w| !repair_code(w.code)) {
                report.warnings.push(format!(
                    "Warning: {}: {}: page {number}: {}",
                    w.code, o.label, w.text
                ));
            }
            if stop {
                super::stop::page(&o.label, number, &outcome)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Branch of large files of `read_file`: the header window is as for small ones; `%PDF-` from
    /// byte 1,023 is a PDF over the limit, from byte 1,024 not a PDF.
    #[test]
    fn large_file_header_window() {
        let dir = std::env::temp_dir().join(format!("pdfe-s161-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("folder");
        let code = |junk: usize| {
            let mut data = vec![b'x'; junk - 1];
            data.push(b'\n');
            data.extend_from_slice(b"%PDF-1.7\n%%EOF\n");
            let path = dir.join(format!("{junk}.pdf"));
            std::fs::write(&path, data).expect("file");
            let path = path.to_str().expect("UTF-8").to_owned();
            read_file(&path, 16).err().map(|e| e.code.to_string())
        };
        assert_eq!(code(1023).as_deref(), Some("pdf.limit"));
        assert_eq!(code(1024).as_deref(), Some("input.not_pdf"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `-dPDFSTOPONERROR` alone narrows the default kinds, so `objstm` (a 'STOP' kind outside the
    /// default set) comes only with `--repair`.
    #[test]
    fn stop_takes_objstm_only_with_repair() {
        assert!(!repair_set(true, false).contains(RepairKind::Objstm));
        assert!(repair_set(true, true).contains(RepairKind::Objstm));
    }

    //
    //
    struct Cleanup(std::path::PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `-dNOSAFER` acts only before the first input, a permit before each input after it; the
    /// permit as `pdfmark::permits` resolves it, its folder's real path joined with its name
    /// (the file need not exist).
    #[test]
    fn input_external_files_by_key_position() {
        let root = std::env::temp_dir().join(format!("pdfe-s1169-keys-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("folder");
        let _cleanup = Cleanup(root.clone());
        let at = |name: &str| root.join(name).to_str().expect("UTF-8").to_owned();
        let settings = |line: &[String]| {
            let items = super::super::parse::parse(line, &mut |_| Err(String::new()))
                .expect("the line parses");
            let plan = super::super::plan::plan(&items, None).expect("the plan builds");
            let cwd = std::env::current_dir().expect("current folder");
            let first = plan.before.first().map_or(&[][..], Vec::as_slice);
            plan.inputs
                .iter()
                .zip(&plan.before)
                .map(|(source, before)| {
                    let Input::File(label) = &source.input else {
                        panic!("a file input expected");
                    };
                    input_external_files(label, first, before, Some(&cwd))
                })
                .collect::<Vec<_>>()
        };
        let device = "-sDEVICE=nullpage".to_owned();
        let permit = format!("--permit-file-read={}", at("out.bin"));
        let after = settings(&[
            device.clone(),
            at("a.pdf"),
            "-dNOSAFER".to_owned(),
            permit,
            at("b.pdf"),
        ]);
        let resolved = std::fs::canonicalize(&root)
            .expect("real folder")
            .join("out.bin");
        assert_eq!(
            after,
            vec![
                ExternalFiles::InFolder(root.clone()),
                ExternalFiles::Permitted {
                    folder: Some(root.clone()),
                    permits: vec![(resolved, false)],
                },
            ]
        );
        let before = settings(&[device, "-dNOSAFER".to_owned(), at("a.pdf"), at("b.pdf")]);
        let anywhere = ExternalFiles::Anywhere {
            folder: Some(root.clone()),
        };
        assert_eq!(before, vec![anywhere.clone(), anywhere]);
    }
}
