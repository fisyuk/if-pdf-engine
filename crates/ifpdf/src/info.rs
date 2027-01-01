//! The `info [--repair] [-dSAFER] <file>` subcommand: the passport of `ifpdf_info::info` without a ticket
//! (R1). `Data` is JSON on stdout; notes are `Warning: <code>: <text>` lines on stderr. The input
//! is read with repair, as in gs mode: without the key the default kinds
//! (`RepairKind::by_default`); with `--repair` all. External stream files are read from the folder
//! of the input, as in gs mode, and with `-dSAFER` not at all.

use std::io::Write;

use ifpdf_model::{Bytes, Document};

use crate::gs::exec::{InputLimit, file_access, read_file, repair_set};
use crate::gs::parse::REPAIR;
use crate::{BIN, CliError, fail};

const SAFER: &str = "-dSAFER";

pub(crate) fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let Some(line) = Line::read(args) else {
        return fail(
            &CliError::new(
                "cli.usage",
                format!("usage: {BIN} info [--repair] [-dSAFER] <file.pdf>"),
            ),
            err,
        );
    };
    match report(&line) {
        Ok((json, notes)) => {
            for note in notes {
                let _ = writeln!(err, "{note}");
            }
            let _ = out.write_all(json.as_bytes());
            0
        }
        Err(e) => fail(&e, err),
    }
}

/// The words after `info`.
struct Line<'a> {
    path: &'a str,
    repair: bool,
    safer: bool,
}

impl<'a> Line<'a> {
    /// `--repair` and `-dSAFER` are exact words, each at most once, before or after the file;
    /// anything else is the file name.
    fn read(args: &'a [String]) -> Option<Line<'a>> {
        let once = |word: &str| match args.iter().filter(|a| *a == word).count() {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        let (repair, safer) = (once(REPAIR)?, once(SAFER)?);
        let mut operands = args.iter().filter(|a| *a != REPAIR && *a != SAFER);
        let path = operands.next()?;
        operands.next().is_none().then_some(Line {
            path,
            repair,
            safer,
        })
    }
}

/// Open the file and take the passport: JSON with a line feed and the warning lines.
fn report(line: &Line<'_>) -> Result<(String, Vec<String>), CliError> {
    let doc = open(line)?;
    let report = ifpdf_info::info(&doc, &ifpdf_info::Limits::default())
        .map_err(|e| CliError::new(e.kind.code(), e.message))?;
    let mut json = serde_json::to_string_pretty(&report.data)
        .map_err(|e| CliError::new("cli.json", e.to_string()))?;
    json.push('\n');
    let notes = report
        .notes
        .iter()
        .map(|n| format!("Warning: {}: {}", n.code, n.text))
        .collect();
    Ok((json, notes))
}

/// Read and open a PDF with the repair set (`info` has no `-dPDFSTOPONERROR`). No file
/// is `input.not_found`, one over the reading limit is refused unread; it did not open — the core
/// code. The document is for reporting: it has
/// the gs reading.
fn open(line: &Line<'_>) -> Result<Document, CliError> {
    let path = line.path;
    let bytes = read_file(path, InputLimit::here())?;
    let repair = repair_set(false, line.repair);
    let mut doc =
        Document::open_gs_reading(Bytes::from(bytes), &ifpdf_model::Limits::default(), repair)
            .map_err(|e| CliError::new(e.kind.code(), format!("{path}: {}", e.message)))?;
    doc.set_external_files(file_access(line.safer, &[], &[], None).external_files(path));
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `-dSAFER` reaches the document from either side of the file.
    #[test]
    fn safer_before_or_after_the_file() {
        let file =
            std::env::temp_dir().join(format!("ifpdf-s1369-info-{}.pdf", std::process::id()));
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>",
        ];
        let pdf = ifpdf_cos::testing::document(&objects.map(|object| object.as_bytes().to_vec()));
        std::fs::write(&file, pdf).expect("input");
        let name = file.to_str().expect("UTF-8");
        let off = [&["-dSAFER", name][..], &[name, "-dSAFER"], &[name]].map(|args| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let line = Line::read(&args).expect("a file");
            open(&line).map(|doc| doc.external_files_off())
        });
        let _ = std::fs::remove_file(&file);
        assert_eq!(off.map(|off| off.expect("opens")), [true, true, false]);
    }
}
