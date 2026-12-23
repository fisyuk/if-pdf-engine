//! `pdfx.base.beyond` (T19): the file structure beyond the base of an old part. A reader of PDF
//! Reference 1.3 or 1.4 reads neither object streams nor cross-reference streams (both PDF 1.5,
//! PDF Reference 1.6 §3.4.6, §3.4.7), so each of the two in the source file gives one `error`. New
//! dictionary keys are not checked here (T19: a reader of the base skips them); filters beyond the
//! base are `pdfx.filter.allowed` (T23); a newer `%PDF-` header is not a violation.
//!
use std::collections::BTreeSet;

use ifpdf_conform::{Collector, Level, Place};
use ifpdf_cos::{Entry, SectionKind};
use ifpdf_model::ObjId;

use crate::facts::Facts;

const BEYOND: &str = "pdfx.base.beyond";

fn place(num: u32, r#gen: u16) -> Place {
    Place {
        object: Some(ObjId::new(num, r#gen)),
        ..Place::default()
    }
}

/// `pdfx.base.beyond`: objects in object streams (every packed entry of the index), and
/// cross-reference streams (a section that is a stream, or a table with `/XRefStm`: a hybrid
/// section counts by the letter of T19, its stream is PDF 1.5 whatever the table holds). A document without a source
/// file has no file structure to check.
pub(crate) fn beyond(facts: &Facts<'_>, out: &mut Collector) {
    let store = facts.doc.store();
    let Some(file) = store.file() else {
        return;
    };
    let base = if crate::base13(facts.part) {
        "PDF 1.3"
    } else {
        "PDF 1.4"
    };
    let index = file.index();
    let mut containers = BTreeSet::new();
    let mut packed = 0usize;
    for entry in index.entries.values() {
        if let Entry::Packed { stream, .. } = entry {
            containers.insert(*stream);
            packed += 1;
        }
    }
    if let Some(&first) = containers.first() {
        out.finding(
            BEYOND,
            Level::Error,
            place(first, 0),
            format!(
                "{packed} objects in {} object streams (PDF 1.5), beyond the base {base}",
                containers.len()
            ),
        );
    }
    let streams: Vec<ObjId> = index
        .revisions
        .iter()
        .filter_map(|revision| match revision.kind {
            SectionKind::Stream(id) | SectionKind::Hybrid { stream: id, .. } => Some(id),
            SectionKind::Table | SectionKind::Rebuilt => None,
        })
        .collect();
    if let Some(first) = streams.first() {
        out.finding(
            BEYOND,
            Level::Error,
            place(first.num, first.r#gen),
            format!(
                "{} cross-reference streams (PDF 1.5), beyond the base {base}",
                streams.len()
            ),
        );
    }
}
