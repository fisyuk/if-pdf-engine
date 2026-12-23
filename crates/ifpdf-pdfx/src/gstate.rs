//! The ExtGState and intent rules of P3b: 15930-7 §6.13, 6.20, 6.23. Holders and findings are from
//! the object walk with the T41 classes ([`Facts::objects`]); a holder of the class 'non-printing
//! only' gives no findings (15930-7 §6.2, paragraph 2). A broken or unread object — the rule is
//! `unchecked`, cause `File` (T4).
use ifpdf_conform::{Cause, Collector, Level, Place};

use crate::facts::Facts;
use crate::{streams, walk};

/// `pdfx.gs.transfer`: an ExtGState has no `/TR`, `/HTP`; `/TR2` only `/Default` (6.13).
pub(crate) fn transfer(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::TRANSFER);
}

/// `pdfx.gs.halftone`: `/HalftoneType` 1 or 5, without `/HalftoneName`; `/TransferFunction` only
/// where PDF Reference requires it (6.13, T12). Without the condition space the key of a primary
/// colourant is not decided — `unchecked` 'no `GTS_PDFX` intent' (T43).
pub(crate) fn halftone(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::HALFTONE);
    if let Some(text) = &facts.objects().halftone_unknown {
        out.unchecked(walk::HALFTONE, text.clone(), Cause::File);
    }
}

/// `pdfx.gs.blend_mode`: `/BM` — the modes of Tables 7.2, 7.3 of PDF Reference 1.6 or `Compatible`
/// (6.20).
pub(crate) fn blend_mode(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::BLEND);
}

/// `pdfx.intent`: the `/RI` of ExtGState and the `/Intent` of an image are one of four names
/// (6.23). The `ri` operand and `/Intent` of inline images come from the operator pass, which runs
/// with the `Content` rules. A scope is what a check reads: without the `Content` scope no content
/// stream is read, and this rule speaks for objects only. The conformance guard relies on this: a
/// write leaves content streams unchanged and the guard counts only new errors and new `unchecked`
/// results (DD5 ruling, 2026-12-06).
pub(crate) fn intent(facts: &Facts<'_>, out: &mut Collector) {
    streams::report(facts, out, walk::INTENT);
    if out.wants(crate::ops::UNKNOWN_OPERATOR) {
        crate::ops::report(facts, out, walk::INTENT);
    }
}

/// `pdfx.intent.forbidden` (X-1:2001, X-1a:2001; 15930-1 annex A, informative, T36): a
/// `warning` for `/RI` of an ExtGState and, once per stream, for the `ri` operator. The
/// operator half reads content streams, so it runs with the `Content` scope as
/// [`intent`] does.
pub(crate) fn intent_forbidden(facts: &Facts<'_>, out: &mut Collector) {
    const RULE: &str = walk::INTENT_FORBIDDEN;
    let objects = facts.objects();
    if let Some(text) = &objects.unread {
        out.unchecked(RULE, text.clone(), Cause::File);
    }
    for found in objects.found.iter().filter(|found| found.rule == RULE) {
        out.finding(
            RULE,
            Level::Warning,
            Place {
                object: Some(found.object),
                key: found.key.clone(),
                ..Place::default()
            },
            found.text.clone(),
        );
    }
    if out.wants(crate::ops::UNKNOWN_OPERATOR) {
        crate::ops::report(facts, out, RULE);
    }
}
