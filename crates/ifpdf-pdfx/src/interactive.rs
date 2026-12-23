//! The rules for actions, presentations and XFA of P3b: 15930-7 §6.18, 6.22, 6.26. Actions and
//! presentations are from the walk ([`Facts::objects`]) without filtering by class: 6.2, paragraph
//! 1 does not exempt actions and JavaScript; the catalog and pages are not appearances.
//! `/AlternatePresentations` and `/XFA` are read through `Document::get` (as in P1b).
//!
use ifpdf_conform::{Cause, Collector, Level, Place};
use ifpdf_model::{Dict, ObjId};

use crate::facts::{Facts, Got, got};
use crate::{streams, walk};

const XFA: &str = "pdfx.xfa";

/// A catalog dictionary by key and where it is: (object, path from it). `null` and no number —
/// `None`; not readable — a cause.
fn catalog_dict(facts: &Facts<'_>, key: &str) -> Result<Option<(Dict, Place)>, String> {
    let root = facts.doc.store().root();
    let found = got(facts.doc, facts.doc.catalog().get(key.as_bytes()));
    let place = |id: Option<ObjId>| match id {
        Some(id) => Place {
            object: Some(id),
            ..Place::default()
        },
        None => Place {
            object: root,
            key: Some(key.to_string()),
            ..Place::default()
        },
    };
    match (&found, found.dict()) {
        (Got::Missing, _) => Ok(None),
        (Got::Broken(reason), _) => Err(reason.clone()),
        (_, Some(dict)) => Ok(Some((dict.clone(), place(found.id())))),
        _ => Ok(None),
    }
}

/// A dictionary key: present and not `null` (a reference to a missing one — absent); not readable —
/// a cause.
fn has(facts: &Facts<'_>, dict: &Dict, key: &[u8]) -> Result<bool, String> {
    match got(facts.doc, dict.get(key)) {
        Got::Missing => Ok(false),
        Got::Broken(reason) => Err(reason),
        _ => Ok(true),
    }
}

/// `pdfx.actions`: no actions and no JavaScript (6.18, T15).
pub(crate) fn actions(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::ACTION);
}

/// `pdfx.presentations`: no `/AlternatePresentations` in `/Names`, no `/PresSteps` on pages (6.22).
pub(crate) fn presentations(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::PRESENTATIONS);
    let rule = walk::PRESENTATIONS;
    let found = catalog_dict(facts, "Names").and_then(|names| match names {
        Some((dict, place)) => Ok(has(facts, &dict, b"AlternatePresentations")?.then_some(place)),
        None => Ok(None),
    });
    match found {
        Ok(Some(place)) => out.finding(
            rule,
            Level::Error,
            place,
            "/AlternatePresentations in /Names of the catalog",
        ),
        Ok(None) => {}
        Err(reason) => out.unchecked(rule, reason, Cause::File),
    }
}

/// `pdfx.xfa`: the `/AcroForm` of the catalog has no `/XFA` (6.26).
pub(crate) fn xfa(facts: &Facts<'_>, out: &mut Collector) {
    let found = catalog_dict(facts, "AcroForm").and_then(|form| match form {
        Some((dict, place)) => Ok(has(facts, &dict, b"XFA")?.then_some(place)),
        None => Ok(None),
    });
    match found {
        Ok(Some(place)) => {
            out.finding(XFA, Level::Error, place, "/XFA in /AcroForm of the catalog")
        }
        Ok(None) => {}
        Err(reason) => out.unchecked(XFA, reason, Cause::File),
    }
}
