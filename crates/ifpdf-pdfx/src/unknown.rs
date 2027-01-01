//! PDF/X claims of a value that names no part of the set (note `pdfx.id.unknown`): reading and
//! removal. The guard does not see them; an edit that breaks every claim of the file removes them
//! by hand.
use ifpdf_conform::{Carrier, Claim, Error, Limits};
use ifpdf_model::{Batch, Document};

use crate::{claims, facts, keep};

/// The values of `GTS_PDFXVersion` that name no part of the set: the first of the packet, beside
/// its known values too, then `/Info`, an equal value once. An unreadable carrier gives none.
pub fn unknown_claims(doc: &Document, limits: &Limits) -> Vec<String> {
    let mut values: Vec<String> = facts::xmp_versions(doc, limits)
        .into_iter()
        .chain(facts::info_text(doc, b"GTS_PDFXVersion"))
        .filter(|value| claims::part_of(value).is_none())
        .collect();
    values.dedup();
    values
}

/// Remove the claim of the value `value` from both carriers, as [`crate::SET`] removes a known one:
/// with the Acrobat mirror and the conformance beside it; dates and output intents stay.
pub fn drop_unknown_claim(batch: &mut Batch<'_>, value: &str) -> Result<(), Error> {
    // `keep::drop_claim` finds the claim by its value alone: the part and the carrier are not read.
    let claim = Claim {
        part: &crate::X4,
        carrier: Carrier::Xmp,
        value: value.to_owned(),
    };
    keep::drop_claim(batch, &claim)
}
