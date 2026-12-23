//! Transparency of the old parts (design "P6", T39): `pdfx.transparency.*` over every object
//! (T2: only colour is exempt). On base PDF 1.3 (X-1:2001, X-1a:2001, X-3:2002) the keys are PDF
//! 1.4 ones a reader of the base skips: a `warning`; X-1a:2003 and X-3:2003 forbid them (15930-4
//! §6.16, 15930-6 §6.16): an `error`, a page group allowed.
use ifpdf_conform::{Cause, Collector, Level, Place};

use crate::facts::Facts;
use crate::walk;

/// Findings of `rule` from the walk, at the level of the part (T39).
fn report(facts: &Facts<'_>, out: &mut Collector, rule: &'static str) {
    let objects = facts.objects();
    if let Some(text) = &objects.unread {
        out.unchecked(rule, text.clone(), Cause::File);
    }
    let level = if crate::base13(facts.part) {
        Level::Warning
    } else {
        Level::Error
    };
    for found in objects.found.iter().filter(|found| found.rule == rule) {
        out.finding(
            rule,
            level,
            Place {
                object: Some(found.object),
                key: found.key.clone(),
                ..Place::default()
            },
            found.text.clone(),
        );
    }
}

/// `pdfx.transparency.smask`: `/SMask` of an ExtGState only `/None`; no `/SMask` on an image.
pub(crate) fn smask(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::T_SMASK);
}

/// `pdfx.transparency.group`: no transparency group on a form (on a page too, base 1.3).
pub(crate) fn group(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::T_GROUP);
}

/// `pdfx.transparency.blend`: `/BM` of an ExtGState `Normal` or `Compatible`.
pub(crate) fn blend(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::T_BLEND);
}

/// `pdfx.transparency.alpha`: `/CA` and `/ca` of an ExtGState 1.0.
pub(crate) fn alpha(facts: &Facts<'_>, out: &mut Collector) {
    report(facts, out, walk::T_ALPHA);
}
