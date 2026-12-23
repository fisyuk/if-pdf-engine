//! The Helvetica drawn for a `Tf` whose name is not found is a repair of the rendering, no font
//! of the document; the PDF/A font check does not see it.
//!
mod common;

use common::content::{page, report, tail_of};
use ifpdf_pdfa::A2B;

/// A page shows `(Ham)` with the document font `/F` (Courier, not embedded, object 5) and then
/// with the name `/Nope` that its resources do not hold: the findings and `unchecked` of the font
/// rules (clause 6.2.11 of part 2) equal those of the twin without the second show. Catches the
/// substitute checked as a font of the document (a second not embedded font).
#[test]
fn name_not_found_is_no_font_of_the_check() {
    let courier = b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>".to_vec();
    let file = |content: &[u8]| page("/Font << /F 5 0 R >>", content, vec![courier.clone()]);
    let fonts = |content: &[u8]| {
        let report = report(&file(content), &A2B);
        let font = |rule: &str| tail_of(rule).starts_with("6.2.11");
        let findings: Vec<_> = report
            .findings
            .into_iter()
            .filter(|finding| font(finding.rule))
            .collect();
        let unchecked: Vec<_> = report
            .unchecked
            .into_iter()
            .filter(|unchecked| font(unchecked.rule))
            .collect();
        (findings, unchecked)
    };
    let case = fonts(b"BT /F 24 Tf (Ham) Tj /Nope 24 Tf (Ham) Tj ET");
    let twin = fonts(b"BT /F 24 Tf (Ham) Tj ET");
    assert!(!twin.0.is_empty(), "the twin's not embedded Courier");
    assert_eq!(case, twin);
}
