//! `write`: the file of a converted document, with the PDF/A claim when R1 allows it.
//!
use std::iter;

use ifpdf_conform::{Carrier, Claim, Error, Expect, Limits, RuleSet, WRITER, Written};
use ifpdf_cos::{ErrorKind, Layout, SaveOptions};
use ifpdf_model::Document;

use crate::convert::{self, Converted, xmp};

/// Save options by part: a full write; part 1 — a classic table (no xref streams, no `/ObjStm`),
/// parts 2 and 3 — `layout`; compression, unreachable objects left out, the output verified.
///
fn options(number: u8, layout: Layout, asked: SaveOptions) -> SaveOptions {
    SaveOptions {
        layout: if number == 1 { Layout::Classic } else { layout },
        compress: true,
        strip_unreachable: true,
        verify: true,
        linearized: asked.linearized,
        dense: asked.dense,
    }
}

/// Write the converted document. `converted.claimable`: the claim `pdfaid:part` and
/// `pdfaid:conformance` with the level letter of the target goes into the catalog packet written
/// anew from its model (none when the packet has it already: the input claimed the part and
/// conformed), then the output is re-read and must conform to it and to the parts of the PDF/X
/// claims that stay (`Expect::Conforms`); else the claim is dropped again and the error is
/// `conform.writer`, or `output.write` of a failed output. Not claimable: the file is written
/// without a claim, with no violation beyond R1 (`Expect::NoNew`).
pub fn write(doc: &mut Document, converted: &Converted, limits: &Limits) -> Result<Written, Error> {
    write_with(doc, converted, limits, Layout::Auto)
}

/// [`write`] with the layout of parts 2 and 3 (`Layout::Auto` — as the source); part 1 is
/// always written with a classic table (the CLI passes `-dWriteXRefStm=false` and
/// `-dWriteObjStms=false` as `Layout::Classic`).
///
/// # Examples
///
/// ```no_run
/// use ifpdf_model::{Bytes, Document, Limits};
/// use ifpdf_pdfa::{PdfaTarget, Policy};
///
/// let bytes = std::fs::read("input.pdf")?;
/// let mut doc = Document::open(Bytes::from(bytes), &Limits::default())?;
/// let target = PdfaTarget {
///     part: &ifpdf_pdfa::A2B,
///     policy: Policy::Keep,
///     output_intent: None,
///     device_defaults: None,
///     date: None,
///     flatten: None,
///     fonts: None,
/// };
/// let limits = ifpdf_conform::Limits::default();
/// let converted = ifpdf_pdfa::convert(&mut doc, &target, &limits)?;
/// let written = ifpdf_pdfa::write_with(&mut doc, &converted, &limits, ifpdf_cos::Layout::Classic)?;
/// std::fs::write("output.pdf", &*written.saved.bytes)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn write_with(
    doc: &mut Document,
    converted: &Converted,
    limits: &Limits,
    layout: Layout,
) -> Result<Written, Error> {
    let part = converted.part;
    let number = crate::parts::number(part)
        .ok_or_else(|| Error::new(convert::TARGET, part.name.to_owned()))?;
    // The caller asks for a linearized file and for numbers without gaps through the document.
    //
    let options = options(number, layout, *doc.save_options());
    let letter = part
        .name
        .chars()
        .last()
        .map(|letter| letter.to_ascii_uppercase().to_string())
        .unwrap_or_default();
    let sets: [&dyn RuleSet; 2] = [&crate::SET, &ifpdf_pdfx::SET];
    let others = &converted.pdfx;
    if !converted.claimable {
        let before: Vec<_> = iter::once(&converted.after)
            .chain(others)
            .cloned()
            .collect();
        return ifpdf_conform::write_checked(doc, &sets, &Expect::NoNew(&before), &options, limits);
    }
    // The packet of a file that claimed the part already keeps its claim.
    let claims = crate::claim::claims(doc);
    let writes = !claims
        .iter()
        .any(|claim| convert::claims_target(part, claim.part));
    if writes {
        let state = xmp::state(doc);
        let digit = number.to_string();
        // The claim is the catalog's alone: not in a packet another object names too.
        let apart = match &state {
            xmp::State::Within { id, .. } => crate::claim::shared(doc, *id),
            _ => false,
        };
        let edits = xmp::Edits {
            claim: Some((&digit, &letter)),
            apart,
            ..xmp::Edits::default()
        };
        convert::batch(doc, |batch| {
            xmp::rewrite_catalog(batch, &state, false, &edits).map(|_| ())
        })?;
    }
    let others = others.iter().filter_map(|report| report.part);
    let parts: Vec<_> = iter::once(part).chain(others).collect();
    match ifpdf_conform::write_checked(doc, &sets, &Expect::Conforms(&parts), &options, limits) {
        Ok(written) => Ok(written),
        Err(error) => {
            if writes {
                let claim = Claim {
                    part,
                    carrier: Carrier::Xmp,
                    value: format!("{number}{letter}"),
                };
                convert::batch(doc, |batch| crate::claim::drop_pdfaid(batch, &claim))?;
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
