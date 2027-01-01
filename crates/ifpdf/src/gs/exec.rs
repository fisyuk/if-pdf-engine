//! Execution of the plan: all inputs are opened and checked before the first output; the
//! pages are by the keys of each input; `nullpage` rewrites the selected pages with the
//! interpreter (`ifpdf_content::Interpreter::census`).

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use ifpdf_content::{Options, Sink};
use ifpdf_model::{
    AnnotationChoice, BoxKind, Bytes, Document, ExternalFiles, Limits, Page, Permit, REPAIRED_COPY,
    Repair, RepairKind, Warning,
};

use super::boxes;
use super::cond;
use super::condition::{self, Conditions};
use super::devices::Family;
use super::pages;
use super::parse::{Form, Input, Switch, Value};
use super::pdfmark;
use super::plan::{InputKeys, Plan, Source};
use super::simulated;
use super::switches::{Cond, Kind};
use crate::CliError;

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
    /// Where the external stream files of the input are read from ([`FileAccess::external_files`]):
    /// set on `doc` and on every document `pdfwrite` opens from `bytes`; `Off` for a blank or
    /// definition input.
    pub external_files: ExternalFiles,
    /// The printing conditions of the selected pages, read once per input ([`conditions`]);
    /// empty on a device or under a switch that does not ask for them.
    pub(crate) conditions: Conditions,
    /// On an RGB or gray device: the pages are drawn as in print, plates to a composite to the
    /// device, and not in the colour space of the device. On a CMYK composite: the spot inks are
    /// planes of the render, added into the four channels, and not drawn through their alternate.
    /// Decided once ([`simulated::decide`]).
    pub(crate) simulated: bool,
}

/// The progress lines, warnings and execution data.
#[derive(Default)]
pub struct Report {
    /// The cancel flag of the run: the raster devices put it into their resources and
    /// render options; set by SIGINT or SIGTERM when `signals` is on.
    pub cancel: ifpdf_host::Cancel,
    /// The raster run installs the signal handler ([`crate::run_with_signals`]), and `pdfwrite`
    /// and `txtwrite` with their first new file.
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
    /// The lines of the `bbox` device: to stderr, with or without `-q`, before the warnings and
    /// whether the run succeeds or not.
    pub boxes: Vec<String>,
    /// The device data to stdout (`-o -`): written after the progress lines, if the run succeeds.
    pub data: Vec<u8>,
    /// As `data`, the output document of `pdfwrite`: its bytes without a copy.
    pub document: Option<Bytes>,
    /// The repair warnings of documents that the device opened itself (`pdfwrite`):
    /// the input number and `Document::repair_warnings`.
    pub repairs: Vec<(usize, Vec<Warning>)>,
    /// The file of `-s<PREFIX>Omitted`, created empty at the start of the run ([`run`]); a
    /// raster device appends the line of each drawn page.
    pub omitted: Option<super::omitted::File>,
    /// The lines of `warnings`, for [`Report::once`].
    pub(crate) known: Lines,
}

impl Report {
    /// A line of `warnings`, unless it is there.
    pub(crate) fn once(&mut self, line: String) {
        self.known.once(&mut self.warnings, line);
    }
}

/// What a list of lines has, by a look-up. The list only grows, and lines go into it past this
/// set as well: each enters the set once, with the next question.
#[derive(Debug, Default)]
pub(crate) struct Lines {
    known: BTreeSet<String>,
    /// How many lines of the list are in the set.
    taken: usize,
}

impl Lines {
    /// Add `line` to `list` unless it is there.
    pub(crate) fn once(&mut self, list: &mut Vec<String>, line: String) {
        debug_assert!(self.taken <= list.len(), "the list only grows");
        for line in list.iter().skip(self.taken) {
            self.take(line);
        }
        if !self.known.contains(&line) {
            self.take(&line);
            list.push(line);
        }
        self.taken = list.len();
    }

    fn take(&mut self, line: &str) {
        #[cfg(test)]
        crate::pdfwrite::join::names::steps::add(1);
        self.known.insert(line.to_owned());
    }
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

/// The largest input the command line reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InputLimit {
    bytes: usize,
    /// The memory of the machine sets the bound, not `Limits::file_bytes`.
    machine: bool,
}

/// An input of this length is read on every machine.
const SMALL_INPUT: u64 = 256 << 20;

impl InputLimit {
    /// The bound of this machine, for a file and for standard input. `--memory` does not enter: it is
    /// the bound of the render.
    pub(crate) fn here() -> InputLimit {
        let (machine, _) = ifpdf_host::Resources::for_machine(1, ifpdf_host::physical_memory());
        InputLimit::of(Limits::default().file_bytes, machine.memory)
    }

    /// The lesser of `file_bytes` and what `memory` allows: `memory` is three quarters of that of the
    /// machine (`Resources::for_machine`), and [`SMALL_INPUT`] is always allowed.
    fn of(file_bytes: usize, memory: u64) -> InputLimit {
        let allowed = usize::try_from(memory.max(SMALL_INPUT)).unwrap_or(usize::MAX);
        InputLimit {
            bytes: file_bytes.min(allowed),
            machine: allowed < file_bytes,
        }
    }

    /// The bytes to read at most: one over the bound tells a longer input.
    fn cap(self) -> u64 {
        u64::try_from(self.bytes)
            .unwrap_or(u64::MAX)
            .saturating_add(1)
    }

    /// The refusal of a longer input that begins with `head`; a non-PDF is `input.not_pdf` here too.
    fn refusal(self, label: &str, head: &[u8]) -> CliError {
        if !pdf_head(head) {
            return CliError::new(
                "input.not_pdf",
                format!("{label}: only PDF input is supported"),
            );
        }
        let bytes = self.bytes;
        let why = match self.machine {
            true => ", the bound that the memory of this machine sets",
            false => "",
        };
        CliError::new(
            "pdf.limit",
            format!("{label}: input is larger than {bytes} bytes{why}"),
        )
    }
}

/// Read the input file. The size by metadata before reading: a file larger than the limit is not
/// read in full; a non-PDF is then `input.not_pdf` too.
pub(crate) fn read_file(path: &str, limit: InputLimit) -> Result<Vec<u8>, CliError> {
    let not_found = |e: std::io::Error| CliError::new("input.not_found", format!("{path}: {e}"));
    let file = std::fs::File::open(path).map_err(not_found)?;
    let len = file.metadata().map_err(not_found)?.len();
    if len >= limit.cap() {
        let mut head = Vec::new();
        file.take(head_len() as u64)
            .read_to_end(&mut head)
            .map_err(not_found)?;
        return Err(limit.refusal(path, &head));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.take(limit.cap())
        .read_to_end(&mut bytes)
        .map_err(not_found)?;
    // The file has grown since, or its metadata gave no length.
    if bytes.len() > limit.bytes {
        return Err(limit.refusal(path, &bytes));
    }
    Ok(bytes)
}

/// Open an input (R6, R7): no file — `input.not_found`; not a PDF — `input.not_pdf`; broken,
/// encrypted — the core code; no pages — `pages.*`.
pub fn open(source: &Source, stdin: &mut dyn Read) -> Result<Opened, CliError> {
    match open_input(source, false, &[], &[], None, false, stdin)? {
        (_, Some(e)) => Err(e),
        (opened, None) => Ok(opened),
    }
}

/// `-dSAFER` with any value but `false`.
pub(crate) fn is_safer(switch: &Switch) -> bool {
    switch.form == Form::D && switch.name == "SAFER" && switch.value != Value::Bool(false)
}

/// `-dNOSAFER` or `-dDELAYSAFER` with any value (`s1169_delaysafer`).
pub(crate) fn lifts_safer(switch: &Switch) -> bool {
    switch.form == Form::D && matches!(switch.name.as_str(), "NOSAFER" | "DELAYSAFER")
}

/// Which files one input may read by the gs file-access keys: one value for an external stream
/// file and for `file` of a definition file.
#[derive(Clone, Debug)]
pub(crate) struct FileAccess {
    /// `-dSAFER` stands on the line: the folder of the input is not read.
    safer: bool,
    /// The permitted paths; `None`: any local path.
    pub(crate) permits: Option<Vec<Permit>>,
}

/// The file access of the input behind the switches `before`; `first` are those before the first
/// input, `safer` says whether `-dSAFER` stands anywhere on the line ([`is_safer`]). A key of
/// [`lifts_safer`] acts only in `first`, on all inputs, and wins over `safer`; a permit key in
/// `before`, as gs takes them before each input, its paths from the current folder `cwd`. With no
/// current folder no key but `safer` is mapped. `-dDELAYSAFER` with a definition file is taken by
/// the one rule for both; in gs: `TO MEASURE`.
pub(crate) fn file_access(
    safer: bool,
    first: &[Switch],
    before: &[Switch],
    cwd: Option<&Path>,
) -> FileAccess {
    let permits = match cwd {
        None => Some(Vec::new()),
        Some(_) if first.iter().any(lifts_safer) => None,
        Some(cwd) => Some(
            before
                .iter()
                .filter(|s| {
                    s.form == Form::Silent
                        && pdfmark::PERMIT_READ.iter().any(|p| s.raw.starts_with(p))
                })
                .filter_map(|s| s.value.text())
                .flat_map(|value| Permit::list(value, cwd))
                .collect(),
        ),
    };
    FileAccess { safer, permits }
}

impl FileAccess {
    /// Where the external stream files of the input `label` are read from. Without a key an
    /// input read from a path reads only inside its folder, the absolute parent of the path;
    /// standard input (`-`), or a path with no parent, reads none. A permit adds its paths to
    /// that folder; `-dSAFER` takes the folder away, so that without a permit nothing is read.
    /// Standard input under a key has no folder.
    pub(crate) fn external_files(&self, label: &str) -> ExternalFiles {
        let folder = (label != "-")
            .then(|| std::path::absolute(label).ok())
            .flatten()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        match &self.permits {
            None => ExternalFiles::Anywhere { folder },
            Some(permits) if !permits.is_empty() => {
                let own = folder.as_deref().filter(|_| !self.safer);
                let permits = permits.iter().cloned().chain(own.map(Permit::below));
                ExternalFiles::Permitted {
                    permits: permits.collect(),
                    folder,
                }
            }
            Some(_) if self.safer => ExternalFiles::Off,
            Some(_) => folder.map_or(ExternalFiles::Off, ExternalFiles::InFolder),
        }
    }
}

/// [`open`] for [`run`]: a page selection error (`pages.*`) as the second element, the input
/// document stays, its repair lines are printed before `Error:`. `gs_reading` — the document is
/// for drawing and reporting (every device but `pdfwrite`): it is opened by
/// [`Document::open_gs_reading`], or with `-dPDFSTOPONERROR` before the input by
/// [`Document::open_gs_reading_stop`]. The selection is then the run of the document
/// (`Document::set_run`, D1), and the pages gs does not draw leave it after that, with their notes
/// (D2): the other pages keep their numbers. `gs_reading` holds the start size and whether it is a
/// fixed canvas: the page sizes of a page with no `/MediaBox` follow it along the run, from the
/// start of this input (`Document::set_page_sizes`). `None` — the default reading (`pdfwrite`),
/// opened by `Document::open_with`: without `-dPDFSTOPONERROR` before the input the selection is
/// the run of the document and the pages gs does not draw leave it with their notes, as under the
/// gs reading ([`gs_selection`]); with it such a page stays and the `pdfwrite` check of
/// `-dPDFSTOPONERROR` refuses it. `nullpage` — the device is `nullpage`: `-sPageList` is walked as
/// gs `nullpage` walks it (`pages::select_nullpage`). `safer`, `first` and `before`: `-dSAFER` on
/// the line, the switches before the first input and before this one, for the gs file-access keys
/// ([`file_access`]).
fn open_input(
    source: &Source,
    safer: bool,
    first: &[Switch],
    before: &[Switch],
    gs_reading: Option<([f64; 2], bool)>,
    nullpage: bool,
    stdin: &mut dyn Read,
) -> Result<(Opened, Option<CliError>), CliError> {
    let limit = InputLimit::here();
    let (label, bytes) = match &source.input {
        Input::File(path) => (path.clone(), read_file(path, limit)?),
        Input::Stdin => {
            let mut bytes = Vec::new();
            stdin
                .take(limit.cap())
                .read_to_end(&mut bytes)
                .map_err(|e| CliError::new("input.read", format!("stdin: {e}")))?;
            if bytes.len() > limit.bytes {
                return Err(limit.refusal("-", &bytes));
            }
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
            conditions: Conditions::default(),
            simulated: false,
        };
        return Ok((opened, None));
    }
    let cwd = std::env::current_dir();
    let access = file_access(safer, first, before, cwd.as_deref().ok());
    if !pdf_head(&bytes) && pdfmark::is_definition(&bytes) {
        let cwd =
            cwd.map_err(|e| CliError::new("input.read", format!("{label}: current folder: {e}")))?;
        let context = pdfmark::Context {
            label: &label,
            switches: before,
            cwd: &cwd,
            permits: access.permits.as_deref(),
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
            conditions: Conditions::default(),
            simulated: false,
        };
        return Ok((opened, None));
    }
    if !pdf_head(&bytes) {
        return Err(CliError::new(
            "input.not_pdf",
            format!("{label}: only PDF input is supported"),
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
    let external_files = access.external_files(&label);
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
        conditions: Conditions::default(),
        simulated: false,
    };
    Ok((opened, error))
}

/// The document of an input on a device that draws, opened once more, as [`open_input`] left it.
pub(super) fn reopened(plan: &Plan, keys: &InputKeys, o: &Opened) -> Result<Document, CliError> {
    let open = match keys.stop {
        true => Document::open_gs_reading_stop,
        false => Document::open_gs_reading,
    };
    let repair = repair_set(keys.stop, keys.repair);
    let mut doc = open(o.bytes.clone(), &Limits::default(), repair)
        .map_err(|e| repair_hint(model(&o.label, e), keys))?;
    doc.set_external_files(o.external_files.clone());
    gs_selection(&mut doc, keys, &mut o.pages.clone(), canvas(plan));
    Ok(doc)
}

/// The start size of a page with no `/MediaBox` and whether the canvas is fixed, for a document of
/// the gs reading: every device but `pdfwrite` draws by it, and the `pdfwrite` check of
/// `-dPDFSTOPONERROR` reads by it. On `nullpage` no canvas is fixed: gs is not measured there.
///
pub(crate) fn canvas(plan: &Plan) -> ([f64; 2], bool) {
    let fixed = plan.device.family != Family::Null
        && matches!(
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
/// `Default*` keys: `TO MEASURE`. On RGB and gray devices `OutputICC` is the device profile:
/// `RGB ` and `GRAY`.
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
        ("DefaultGrayProfile", _) | ("OutputICCProfile", Kind::Gray | Kind::GrayDevice) => b"GRAY",
        ("DefaultRGBProfile", _) | ("OutputICCProfile", Kind::Rgb | Kind::RgbDevice) => b"RGB ",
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
            Family::Null | Family::Pdfwrite | Family::Text | Family::Bbox => false,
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
    let mut programs = Vec::new();
    for (index, source) in plan.inputs.iter().enumerate() {
        if let Err(e) = run_programs(plan, index, &mut programs, report) {
            repair_lines(&opened, report);
            return Err(e);
        }
        let first = plan.before.first().map_or(&[][..], Vec::as_slice);
        let before = plan.before.get(index).map_or(&[][..], Vec::as_slice);
        // `pdfwrite` converts: it keeps the default reading and opens its pieces itself. The
        // start size, or the canvas, of a page with no `/MediaBox`.
        let gs_reading = (plan.device.family != Family::Pdfwrite).then(|| canvas(plan));
        let nullpage = plan.device.family == Family::Null;
        match open_input(
            source, plan.safer, first, before, gs_reading, nullpage, stdin,
        ) {
            Ok((o, error)) => {
                // A definition file's `print` and `=` text goes to stdout in command-line
                // order, also under `-q`; its warnings to stderr.
                if let Some(run) = &o.definition {
                    printed(run, report);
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
    let last = run_programs(plan, plan.inputs.len(), &mut programs, report);
    let result = match pages_error {
        _ if last.is_err() => last,
        Some(e) => Err(e),
        None => device(plan, &mut opened, &programs, report),
    };
    // Repair lines after the device runs, in input order.
    repair_lines(&opened, report);
    result
}

/// The text of `print` and `=` of a run and its warnings, in command-line order.
fn printed(run: &pdfmark::Run, report: &mut Report) {
    let at = report.progress.len();
    report
        .printed
        .extend(run.printed.lines().map(|line| (at, line.to_owned())));
    report.warnings.extend(run.warnings.iter().cloned());
}

/// Run the programs of marks of `-c` with `at` inputs before them, on every device: `file`
/// reads what it may read in a definition file at the same place.
fn run_programs(
    plan: &Plan,
    at: usize,
    out: &mut Vec<(usize, pdfmark::Definition)>,
    report: &mut Report,
) -> Result<(), CliError> {
    for program in plan.programs.iter().filter(|program| program.at == at) {
        let first = plan.before.first().filter(|_| at > 0);
        let first = first.unwrap_or(&program.switches);
        let cwd = std::env::current_dir()
            .map_err(|e| CliError::new("input.read", format!("-c: current folder: {e}")))?;
        let access = file_access(plan.safer, first, &program.switches, Some(&cwd));
        let context = pdfmark::Context {
            label: "-c",
            switches: &program.switches,
            cwd: &cwd,
            permits: access.permits.as_deref(),
        };
        let run = pdfmark::run_args(&program.args, &context)?;
        printed(&run, report);
        out.push((at, run.definition));
    }
    Ok(())
}

/// The file information of an input ([`cond::facts`]), once it is read.
type Facts = Option<Result<ifpdf_info::Data, CliError>>;

/// Whether the keys are asked for `o`: on the raster devices only with a page to draw.
///
fn asks(plan: &Plan, o: &Opened) -> bool {
    match plan.device.family {
        Family::Cmyk | Family::Rgb | Family::Gray => !o.pages.is_empty(),
        Family::Null | Family::Pdfwrite | Family::Text | Family::Bbox => true,
    }
}

/// Inputs opened: checks and the device.
fn device(
    plan: &Plan,
    opened: &mut [Opened],
    programs: &[(usize, pdfmark::Definition)],
    report: &mut Report,
) -> Result<(), CliError> {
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
    simulated::decide(plan, opened, report)?;
    let mut facts: Vec<Facts> = opened.iter().map(|_| None).collect();
    // A page left out leaves the run before the keys are checked. The file information comes
    // before the edit of `-dNoUserUnit`: `ifpdf-info` reads no edited document.
    let factor = match plan.device.family {
        Family::Cmyk => Some(super::raster::factor(plan)?),
        Family::Rgb | Family::Gray => Some(super::proof::factor(plan)?),
        Family::Null | Family::Pdfwrite | Family::Text | Family::Bbox => None,
    };
    if let Some(factor) = factor {
        for (index, slot) in facts.iter_mut().enumerate() {
            let (source, o) = (&plan.inputs[index], &opened[index]);
            let asked = plan.checks.iter().any(|check| match check.cond {
                Cond::Fonts | Cond::MaxSpots | Cond::CidType0 => check.from <= index,
                Cond::OutputIntent => false,
            });
            if let Some(doc) = o.doc.as_ref().filter(|_| asked && !o.pages.is_empty()) {
                *slot = Some(cond::facts(doc, &source.keys, plan.device.family));
            }
        }
        super::raster::leave_out_tiny(plan, opened, factor, report)?;
    }
    checks(plan, opened, facts, report)?;
    conditions(plan, opened, report);
    match plan.device.family {
        Family::Null => {
            opening_notes(opened, report);
            census(plan, opened, report)
        }
        Family::Pdfwrite => {
            opening_notes(opened, report);
            crate::pdfwrite::run(plan, opened, programs, report)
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
        Family::Bbox => {
            opening_notes(opened, report);
            super::bbox::run(plan, opened, report)
        }
    }
}

/// The opening warnings of each input with selected pages, for the devices whose own path does
/// not print them (`nullpage`, `txtwrite`, `bbox`, `pdfwrite`): a repair of the gs reading in the page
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
///
/// On the raster devices an input with no page to draw asks for nothing. `facts` has a slot per
/// input, by its index in `opened`.
fn checks(
    plan: &Plan,
    opened: &[Opened],
    mut facts: Vec<Facts>,
    report: &mut Report,
) -> Result<(), CliError> {
    /// The file information of an input: computed at its first font or spot condition, if not
    /// before, and reused by the later ones; an error is returned by the check that asks.
    fn known<'a>(
        slot: &'a mut Facts,
        doc: &Document,
        keys: &super::plan::InputKeys,
        family: Family,
    ) -> Result<&'a ifpdf_info::Data, CliError> {
        let data = match slot.take() {
            Some(read) => read?,
            None => cond::facts(doc, keys, family)?,
        };
        slot.insert(Ok(data)).as_ref().map_err(Clone::clone)
    }
    for check in &plan.checks {
        let sources = plan
            .inputs
            .iter()
            .zip(opened)
            .zip(facts.iter_mut())
            .skip(check.from);
        for ((source, o), slot) in sources {
            let Some(doc) = o.doc.as_ref().filter(|_| asks(plan, o)) else {
                continue;
            };
            let mut notes = Vec::new();
            let reason = match check.cond {
                Cond::Fonts => cond::fonts(
                    known(slot, doc, &source.keys, plan.device.family)?,
                    &o.pages,
                ),
                Cond::MaxSpots => cond::spots(
                    known(slot, doc, &source.keys, plan.device.family)?,
                    &o.pages,
                    check.switch.value.int().unwrap_or(0),
                ),
                Cond::OutputIntent if simulated::on_device(plan, o) => {
                    cond::device_intent(doc, &plan.switches, &mut notes)?
                }
                Cond::OutputIntent => {
                    let additive = simulated::additive(plan.kind);
                    cond::intent(doc, &plan.switches, additive, &mut notes)?
                }
                Cond::CidType0 => cond::cid_type0(
                    known(slot, doc, &source.keys, plan.device.family)?,
                    &o.pages,
                ),
            };
            if plan.device.family != Family::Pdfwrite {
                for w in notes.iter().filter(|w| !repair_code(w.code)) {
                    let line = format!("Warning: {}: {}: {}", w.code, o.label, w.text);
                    report.once(line);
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
    Ok(())
}

/// The printing conditions of the PDF/X inputs, read once per input for the CMYK devices and the
/// inputs drawn as in print, and their lines. `-dUsePDFX3Profile` in any form decides alone:
/// nothing is asked.
fn conditions(plan: &Plan, opened: &mut [Opened], report: &mut Report) {
    let key = |s: &Switch| s.name == "UsePDFX3Profile";
    let additive = simulated::additive(plan.kind);
    if !(plan.kind == Kind::Cmyk || additive) || plan.switches.iter().any(key) {
        return;
    }
    for o in opened {
        if additive && !o.simulated {
            continue;
        }
        let Some(doc) = &o.doc else { continue };
        o.conditions = condition::conditions(doc, &o.pages);
        for (page, w) in &o.conditions.notes {
            let page = page.map(|n| format!("page {n}: ")).unwrap_or_default();
            let line = format!("Warning: {}: {}: {page}{}", w.code, o.label, w.text);
            if !repair_code(w.code) {
                report.once(line);
            }
        }
        let lines = condition::lines(plan, &o.label, &o.conditions, &o.pages);
        report.warnings.extend(lines);
    }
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
            annotations: match stop || source.keys.screen {
                true => cond::annotations(&source.keys),
                false => AnnotationChoice::Print,
            },
            ..Options::default()
        };
        let mut read =
            cond::interpreter(doc, &source.keys, options).map_err(|e| model(&o.label, e))?;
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
            let label = format!("{}: page {number}", o.label);
            // The same question as on the other devices.
            super::raster::page_box(&source.keys, doc, number, plan, &label)?;
            report.progress.push(format!("Page {number}"));
            let page = doc
                .page(number as usize)
                .ok_or_else(|| CliError::new("pages.not_found", label.clone()))?
                .map_err(|e| model(&label, e))?;
            let outcome = read
                .value
                .census(&page, &mut Discard)
                .map_err(|e| model(&label, e))?;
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
            let limit = InputLimit::of(16, u64::MAX);
            read_file(&path, limit).err().map(|e| e.code.to_string())
        };
        assert_eq!(code(1023).as_deref(), Some("pdf.limit"));
        assert_eq!(code(1024).as_deref(), Some("input.not_pdf"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reading limit is the file limit, or what the memory of the machine allows where that
    /// is less, and never under 256 MiB, which every machine read before; the refusal names the
    /// memory only where it sets the bound.
    #[test]
    fn input_limit_of_a_machine() {
        let (mib, gib) = (1usize << 20, 1usize << 30);
        for (memory, bytes, machine) in [
            (96 * gib, 2 * gib, false),
            (2 * gib, 2 * gib, false),
            (gib, gib, true),
            (100 * mib, 256 * mib, true),
        ] {
            let limit = InputLimit::of(2 * gib, memory as u64);
            assert_eq!(limit, InputLimit { bytes, machine });
            let text = limit.refusal("a.pdf", b"%PDF-1.7").text;
            assert!(
                text.contains(&format!("larger than {bytes} bytes")),
                "{text}"
            );
            assert_eq!(text.contains("memory"), machine, "{text}");
        }
        let small = InputLimit::of(100, 0);
        assert_eq!((small.bytes, small.machine), (100, false));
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

    /// `-dNOSAFER` and `-dDELAYSAFER` act only before the first input, a permit on each input after
    /// it, `-dSAFER` on every input from anywhere on the line, also with no current folder. One
    /// value per input, and the `switch.ignored` lines of the plan.
    ///
    #[test]
    fn input_external_files_by_key_position() {
        let root = std::env::temp_dir().join(format!("pdfe-s1169-keys-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("folder");
        let _cleanup = Cleanup(root.clone());
        let at = |name: &str| root.join(name).to_str().expect("UTF-8").to_owned();
        let permit = format!("--permit-file-read={}", at("out.bin"));
        let settings = |line: &str, cwd: Option<&Path>| {
            let mut args = vec!["-sDEVICE=nullpage".to_owned()];
            args.extend(line.split_whitespace().map(|word| match word {
                "a" | "b" => at(&format!("{word}.pdf")),
                "permit" => permit.clone(),
                word => word.to_owned(),
            }));
            let items = super::super::parse::parse(&args, &mut |_| Err(String::new()))
                .expect("the line parses");
            let plan = super::super::plan::plan(&items, None).expect("the plan builds");
            let first = plan.before.first().map_or(&[][..], Vec::as_slice);
            let files: Vec<ExternalFiles> = plan
                .inputs
                .iter()
                .zip(&plan.before)
                .map(|(source, before)| {
                    let Input::File(label) = &source.input else {
                        panic!("a file input expected");
                    };
                    file_access(plan.safer, first, before, cwd).external_files(label)
                })
                .collect();
            (files, plan.warnings)
        };
        let folder = Some(root.clone());
        let out = Permit::file(&root.join("out.bin"));
        let own = ExternalFiles::InFolder(root.clone());
        let anywhere = ExternalFiles::Anywhere {
            folder: folder.clone(),
        };
        let permitted = |permits: Vec<Permit>| ExternalFiles::Permitted {
            folder: folder.clone(),
            permits,
        };
        let both = permitted(vec![out.clone(), Permit::below(&root)]);
        let only = permitted(vec![out]);
        let off = ExternalFiles::Off;
        let cwd = std::env::current_dir().expect("current folder");
        let cwd = Some(cwd.as_path());
        for (line, cwd, files, ignored) in [
            ("a b", cwd, [&own, &own], None),
            (
                "a -dNOSAFER permit b",
                cwd,
                [&own, &both],
                Some("-dNOSAFER"),
            ),
            ("-dNOSAFER a b", cwd, [&anywhere, &anywhere], None),
            ("-dDELAYSAFER a b", cwd, [&anywhere, &anywhere], None),
            ("a -dDELAYSAFER b", cwd, [&own, &own], Some("-dDELAYSAFER")),
            ("-dSAFER a b", cwd, [&off, &off], None),
            ("a b -dSAFER", cwd, [&off, &off], None),
            ("a permit b -dSAFER", cwd, [&off, &only], None),
            ("-dSAFER=false a b", cwd, [&own, &own], None),
            ("-dSAFER a -dSAFER=false b", cwd, [&off, &off], None),
            (
                "-dSAFER -dNOSAFER a b",
                cwd,
                [&anywhere, &anywhere],
                Some("-dSAFER"),
            ),
            ("-dSAFER a permit b", None, [&off, &off], None),
            ("a permit b", None, [&own, &own], None),
        ] {
            let (found, warnings) = settings(line, cwd);
            assert_eq!(found.iter().collect::<Vec<_>>(), files, "{line}");
            let ignored = ignored.map(|key| format!("Warning: switch.ignored: {key}"));
            assert_eq!(warnings, Vec::from_iter(ignored), "{line}");
        }
    }

    /// Each line enters the set once, whichever way it came into the list; the order is that of
    /// the first time.
    #[test]
    fn a_line_is_looked_up() {
        use crate::pdfwrite::join::names::steps;

        const MANY: usize = 1_000;
        let line = |n: usize| format!("line {n}");
        let mut report = Report::default();
        steps::take();
        for n in 0..MANY {
            report.warnings.push(line(2 * n));
            for _ in 0..2 {
                report.once(line(2 * n + 1));
                report.once(line(2 * n));
            }
        }
        let steps = steps::take();
        assert!(report.warnings.iter().cloned().eq((0..2 * MANY).map(line)));
        assert!(steps <= 2 * MANY, "{steps}");
    }
}
