//! The `info [--repair] <file>` subcommand: the passport of `ifpdf_info::info` without a ticket
//! (R1). `Data` is JSON on stdout; notes are `Warning: <code>: <text>` lines on stderr. The input
//! is read with repair, as in gs mode: without the key the default kinds
//! (`RepairKind::by_default`); with `--repair` all.

use std::io::Write;

use ifpdf_model::{Bytes, Document};

use crate::gs::exec::repair_set;
use crate::gs::parse::REPAIR;
use crate::{BIN, CliError, fail};

pub(crate) fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    // `--repair` is an exact word, before or after the file; anything else is the file name.
    let repairs = args.iter().filter(|a| *a == REPAIR).count();
    let operands: Vec<&String> = args.iter().filter(|a| *a != REPAIR).collect();
    let ([path], 0 | 1) = (operands.as_slice(), repairs) else {
        return fail(
            &CliError::new(
                "cli.usage",
                format!("usage: {BIN} info [--repair] <file.pdf>"),
            ),
            err,
        );
    };
    match report(path, repairs == 1) {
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

/// Open the file and take the passport: JSON with a line feed and the warning lines.
pub(crate) fn report(path: &str, repair: bool) -> Result<(String, Vec<String>), CliError> {
    let doc = open(path, repair)?;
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
/// is `input.not_found`; it did not open — the core code. The document is for reporting: it has
/// the gs reading.
pub(crate) fn open(path: &str, repair: bool) -> Result<Document, CliError> {
    let bytes = std::fs::read(path)
        .map_err(|e| CliError::new("input.not_found", format!("{path}: {e}")))?;
    let repair = repair_set(false, repair);
    let mut doc =
        Document::open_gs_reading(Bytes::from(bytes), &ifpdf_model::Limits::default(), repair)
            .map_err(|e| CliError::new(e.kind.code(), format!("{path}: {}", e.message)))?;
    doc.set_external_files(crate::gs::exec::input_external_files(path, &[], &[], None));
    Ok(doc)
}
