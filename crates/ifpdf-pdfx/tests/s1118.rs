//! The Helvetica drawn for a `Tf` whose name is not found is a repair of the rendering, no font
//! of the document; the PDF/X font rules do not see it.
//!
use ifpdf_conform::{Finding, Unchecked};
use ifpdf_pdfx::X4;

mod common;
use common::{paint, painted};

/// The page of the [`painted`] base, with no `/Font`, runs `BT /Nope 12 Tf (A) Tj ET`: the
/// findings and `unchecked` of the `pdfx.font.*` rules equal those of the twin `BT ET`. Catches
/// the substitute checked as a font of the document (a not embedded Helvetica).
#[test]
fn name_not_found_is_no_font_of_the_check() {
    let fonts = |content: &str| -> (Vec<Finding>, Vec<Unchecked>) {
        let mut base = painted();
        paint(&mut base, content);
        let report = base.report(Some(&X4));
        let font = |rule: &str| rule.starts_with("pdfx.font.");
        let findings = report
            .findings
            .into_iter()
            .filter(|finding| font(finding.rule))
            .collect();
        let unchecked = report
            .unchecked
            .into_iter()
            .filter(|unchecked| font(unchecked.rule))
            .collect();
        (findings, unchecked)
    };
    assert_eq!(fonts("BT /Nope 12 Tf (A) Tj ET"), fonts("BT ET"));
}
