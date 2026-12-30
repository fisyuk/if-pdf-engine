//! The page decision of `-dPDFSTOPONERROR` before an input, shared by the devices that check a
//! page before they write: `pdfwrite`, `nullpage`, `txtwrite` and `bbox`. A model error stops (the
//! caller's `?`); so does a note whose text ends with [`GS_STOP`] or any other refusing
//! `pdf.gs_repair` note, but those with the never-stops mark ([`Outcome::lenient`]), the same for
//! every device (on the 606 rows where gs `tiff32nc` does not stop, neither `nullpage` nor
//! `txtwrite` does).

use ifpdf_content::Outcome;
use ifpdf_model::{GS_STOP, Warning};

use crate::CliError;

/// An interpreter note that stops: `pdf.malformed` with the note's text.
pub(crate) fn note(label: &str, number: u32, text: &str) -> CliError {
    CliError::new("pdf.malformed", format!("{label}: page {number}: {text}"))
}

/// The text of a note without the summary of its repeats (`… (more such cases: N)`).
fn base(warning: &Warning) -> &str {
    warning
        .text
        .rsplit_once(" (more such cases: ")
        .map_or(warning.text.as_str(), |(base, _)| base)
}

/// The first note of the outcome that ends with [`GS_STOP`] and has no never-stops
/// mark ([`Outcome::lenient`]).
pub(crate) fn stopped(outcome: &Outcome) -> Option<String> {
    outcome
        .warnings
        .iter()
        .chain(&outcome.repairs)
        .map(base)
        .find(|text| text.ends_with(GS_STOP) && !known(&outcome.lenient, text))
        .map(str::to_owned)
}

/// Whether `text` is in `list`.
pub(crate) fn known(list: &[String], text: &str) -> bool {
    list.iter().any(|t| t == text)
}

/// The first note of the outcome that stops the device: one that ends with [`GS_STOP`], or a
/// refused gs repair kind that is not lenient.
pub(crate) fn refusal(outcome: &Outcome) -> Option<String> {
    stopped(outcome).or_else(|| {
        outcome
            .refused
            .iter()
            .find(|text| !known(&outcome.lenient, text))
            .cloned()
    })
}

/// The check of page `number` of the input `label` by its outcome: the error of [`refusal`].
pub(crate) fn page(label: &str, number: u32, outcome: &Outcome) -> Result<(), CliError> {
    match refusal(outcome) {
        Some(text) => Err(note(label, number, &text)),
        None => Ok(()),
    }
}
