//! `write`: the file of a converted document: the PDF/X-4 claim when R1 allows it, then the
//! output re-read and checked by the `ifpdf-conform` guard.
use ifpdf_conform::{
    Carrier, Claim, Error, Expect, Limits, Part, Report, RuleSet, WRITER, Written,
};
use ifpdf_cos::{ErrorKind, Layout, SaveOptions};
use ifpdf_model::Document;

use crate::convert::{self, Converted, Mode};

/// Save options: a full write, the layout by the version cap (classic below PDF 1.5),
/// compression, unreachable objects left out, the output verified.
const OPTIONS: SaveOptions = SaveOptions {
    layout: Layout::Auto,
    compress: true,
    strip_unreachable: true,
    verify: true,
    linearized: false,
    dense: false,
};

/// Write the converted document. Under `X4` with `converted.claimable` the claim
/// `pdfxid:GTS_PDFXVersion` `PDF/X-4` goes into the catalog packet; every claim left must
/// conform in the re-read output (`Expect::Conforms`), else the written claim is dropped again
/// and the error is `conform.writer`, or `output.write` of a failed output. No claim left: the file is written with no violation
/// beyond R1 (`Expect::NoNew`).
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_pdfx::{Mode, PdfxTarget, Policy};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let target = PdfxTarget {
///     mode: Mode::X4,
///     policy: Policy::Keep,
///     output_intent: None,
///     date: None,
///     title: None,
///     trapped: None,
///     fonts: None,
///     flatten: None,
/// };
/// let limits = ifpdf_conform::Limits::default();
/// let converted = ifpdf_pdfx::convert(&mut doc, &target, &limits)?;
/// let written = ifpdf_pdfx::write(&mut doc, &converted, &limits)?;
/// std::fs::write("output.pdf", &*written.saved.bytes)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn write(doc: &mut Document, converted: &Converted, limits: &Limits) -> Result<Written, Error> {
    // The caller asks for a linearized file and for numbers without gaps through the document.
    //
    let options = SaveOptions {
        linearized: doc.save_options().linearized,
        dense: doc.save_options().dense,
        ..OPTIONS
    };
    let sets: [&dyn RuleSet; 1] = [&crate::SET];
    let mut parts: Vec<&'static Part> = converted
        .judged
        .iter()
        .filter(|judged| judged.claimed && judged.allowed)
        .map(|judged| judged.part)
        .collect();
    let mut written_claim = false;
    if converted.mode == Mode::X4
        && converted.claimable
        && !parts.iter().any(|part| **part == crate::X4)
    {
        convert::batch(doc, |batch| crate::convert::claim(batch, crate::X4.name))?;
        parts.push(&crate::X4);
        written_claim = true;
    }
    if parts.is_empty() {
        let before: Vec<Report> = Vec::new();
        return ifpdf_conform::write_checked(doc, &sets, &Expect::NoNew(&before), &options, limits);
    }
    match ifpdf_conform::write_checked(doc, &sets, &Expect::Conforms(&parts), &options, limits) {
        Ok(written) => Ok(written),
        Err(error) => {
            if written_claim {
                let claim = Claim {
                    part: &crate::X4,
                    carrier: Carrier::Xmp,
                    value: crate::X4.name.to_owned(),
                };
                convert::batch(doc, |batch| crate::keep::drop_claim(batch, &claim))?;
            }
            // A failed or cancelled output says nothing of the claim.
            Err(
                if [WRITER, ErrorKind::Output.code()].contains(&error.code) {
                    error
                } else {
                    Error::new(
                        WRITER,
                        format!("the claimed output failed: {}", error.message),
                    )
                },
            )
        }
    }
}
